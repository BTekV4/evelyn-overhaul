<#
.SYNOPSIS
  Automated installer & verifier for the the Xbox title Mandy Total Conversion Overhaul (WIP).

.DESCRIPTION
  Safely builds an isolated hard-linked game mirror (NEVER modifying your stock game folder),
  applies all 6 self-verifying RDS5 .ttpfpatch texture deltas, optionally packs RPF text/UI/voice
  overlays via vicerpf, and deploys the universal VODKA + LARP mandy_overhaul.dll.

.PARAMETER StockGameDir
  Path to your unmodified the Xbox title (Xbox Series X/S build 1.0.2.1) folder containing game_scarlett_master.exe.
  This directory is treated as strictly READ-ONLY.

.PARAMETER MirrorGameDir
  Path to the isolated patched game folder to create/update (e.g. C:\Games\XboxTitle\game-mandy-overhaul).
  Must NOT be the same folder as StockGameDir.

.PARAMETER LauncherDir
  Optional path to your VODKA (recommended) or LARP installation folder.
  When provided, installs release\mandy_overhaul.dll into <LauncherDir>\mods\ and checks for
  conflicting mods (such as bbc_mods.dll).

.PARAMETER VoicePackDir
  Optional path to the extracted Mandy AI Voice Pack directory (containing pack\story000\story000.rpf\audio\...).
  When omitted, installs Lite Mode (all textures, UI/story text rewrites, blips, and DLL; stock voice audio).

.PARAMETER ViceRpfExe
  Optional path to vicerpf.exe (used to pack data.rpf, textures.rpf, and pack\story000\story000.rpf).
  If omitted, searches PATH and .\tools\vicerpf.exe.

.PARAMETER SkipTtpf
  Skip applying the 6 .ttpfpatch texture store patches.

.PARAMETER SkipRpf
  Skip rebuilding data.rpf, textures.rpf, and pack\story000\story000.rpf with vicerpf.

.PARAMETER SkipMirror
  Skip creating/syncing hardlinks for unmodified stock files into MirrorGameDir (writes only the patched files).

.PARAMETER AllowFullCopy
  Allow falling back to full file copy (~140 GB) if NTFS hardlinking fails (e.g. cross-volume or read-only ACL).
  Without this switch, the installer fails fast instead of silently copying 140 GB of game data.

.PARAMETER VerifyOnly
  Verify SHA-256 hashes of the 6 .ttpf files in MirrorGameDir (and StockGameDir if provided) without modifying files.

.EXAMPLE
  # Lite install (textures + text/UI + DLL) on VODKA:
  .\Install-MandyOverhaul.ps1 -StockGameDir "D:\Games\XboxTitle" -MirrorGameDir "D:\Games\XboxTitle-Mandy" -LauncherDir "D:\Games\VODKA-Mandy" -ViceRpfExe "D:\Tools\vicerpf.exe"

.EXAMPLE
  # Full install including the separately downloaded 3.3 GB AI Voice Pack:
  .\Install-MandyOverhaul.ps1 -StockGameDir "D:\Games\XboxTitle" -MirrorGameDir "D:\Games\XboxTitle-Mandy" -LauncherDir "D:\Games\VODKA-Mandy" -VoicePackDir "D:\Downloads\mandy-voice-pack" -ViceRpfExe "D:\Tools\vicerpf.exe"

.EXAMPLE
  # Verify an existing patched mirror:
  .\Install-MandyOverhaul.ps1 -StockGameDir "D:\Games\XboxTitle" -MirrorGameDir "D:\Games\XboxTitle-Mandy" -VerifyOnly
#>
[CmdletBinding()]
param(
    [string]$StockGameDir = '',
    [Parameter(Mandatory = $true)]
    [string]$MirrorGameDir,
    [string]$LauncherDir = '',
    [string]$VoicePackDir = '',
    [string]$ViceRpfExe = '',
    [switch]$SkipTtpf,
    [switch]$SkipRpf,
    [switch]$SkipMirror,
    [switch]$AllowFullCopy,
    [switch]$VerifyOnly
)

$ErrorActionPreference = 'Stop'
$repoRoot = Split-Path -Parent $MyInvocation.MyCommand.Path

# 1. Process safety guard
$running = Get-Process -Name 'game_scarlett_master', 'vodka', 'larp' -ErrorAction SilentlyContinue
if ($running) {
    $names = ($running | Select-Object -ExpandProperty ProcessName -Unique) -join ', '
    throw "Refusing to run while game/emulator process is active: $names. Close it first."
}

# 2. Load native C# helpers (MTP1 patcher + NTFS hardlink helper)
Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Text;
using System.Collections.Generic;
using System.Security.Cryptography;
using System.Runtime.InteropServices;

public static class MandyInstallerNative {
    [DllImport("kernel32.dll", SetLastError = true, CharSet = CharSet.Unicode)]
    static extern bool CreateHardLinkW(string lpFileName, string lpExistingFileName, IntPtr lpSecurityAttributes);

    public static int TryHardLink(string dstPath, string srcPath) {
        return CreateHardLinkW(dstPath, srcPath, IntPtr.Zero) ? 0 : Marshal.GetLastWin32Error();
    }

    public static byte[] ComputeSha256(string path) {
        using (var sha = SHA256.Create())
        using (var fs = File.OpenRead(path)) {
            return sha.ComputeHash(fs);
        }
    }

    public static bool BytesEqual(byte[] a, byte[] b) {
        if (a == null || b == null || a.Length != b.Length) return false;
        for (int i = 0; i < a.Length; i++) if (a[i] != b[i]) return false;
        return true;
    }

    public static string Hex(byte[] bytes) {
        var sb = new StringBuilder(bytes.Length * 2);
        foreach (byte b in bytes) sb.Append(b.ToString("X2"));
        return sb.ToString();
    }

    public class MtpHeader {
        public byte[] StockSha;
        public byte[] ModSha;
        public uint N;
        public long EtpfOff;
        public string RelPath;
        public List<Tuple<ulong, uint, uint, uint, uint>> EtpfPatches;
        public Dictionary<int, Tuple<byte, ushort, byte[]>> ChunkPatches;
    }

    public static MtpHeader ReadPatch(string patchPath) {
        var h = new MtpHeader();
        h.EtpfPatches = new List<Tuple<ulong, uint, uint, uint, uint>>();
        h.ChunkPatches = new Dictionary<int, Tuple<byte, ushort, byte[]>>();

        using (var fs = File.OpenRead(patchPath))
        using (var br = new BinaryReader(fs)) {
            byte[] magic = br.ReadBytes(4);
            if (magic.Length != 4 || magic[0] != 'M' || magic[1] != 'T' || magic[2] != 'P' || magic[3] != '1')
                throw new Exception("Invalid .ttpfpatch magic in " + patchPath);
            uint ver = br.ReadUInt32();
            if (ver != 1) throw new Exception("Unsupported .ttpfpatch version " + ver + " in " + patchPath);
            h.StockSha = br.ReadBytes(32);
            h.ModSha   = br.ReadBytes(32);
            h.N        = br.ReadUInt32();
            h.EtpfOff  = br.ReadInt64();
            ushort relLen = br.ReadUInt16();
            h.RelPath = Encoding.UTF8.GetString(br.ReadBytes(relLen));

            uint etpfCount = br.ReadUInt32();
            for (uint i = 0; i < etpfCount; i++) {
                ulong hash = br.ReadUInt64();
                uint d0 = br.ReadUInt32(), d1 = br.ReadUInt32(), d2 = br.ReadUInt32(), d3 = br.ReadUInt32();
                h.EtpfPatches.Add(Tuple.Create(hash, d0, d1, d2, d3));
            }
            uint chunkCount = br.ReadUInt32();
            for (uint i = 0; i < chunkCount; i++) {
                uint cIdx = br.ReadUInt32();
                byte codec = br.ReadByte();
                ushort padLen = br.ReadUInt16();
                uint dataLen = br.ReadUInt32();
                byte[] payload = br.ReadBytes((int)dataLen);
                if (payload.Length != dataLen) throw new EndOfStreamException("Truncated chunk payload in " + patchPath);
                h.ChunkPatches[(int)cIdx] = Tuple.Create(codec, padLen, payload);
            }
        }
        return h;
    }

    public static string VerifyTarget(string patchPath, string stockRoot, string mirrorRoot) {
        var p = ReadPatch(patchPath);
        string mirrorPath = Path.Combine(mirrorRoot, p.RelPath);
        if (!File.Exists(mirrorPath)) return "MISSING: " + p.RelPath;

        byte[] mSha = ComputeSha256(mirrorPath);
        bool mirrorOk = BytesEqual(mSha, p.ModSha);
        string stockStatus = "stock-skipped";
        if (!string.IsNullOrEmpty(stockRoot)) {
            string stockPath = Path.Combine(stockRoot, p.RelPath);
            if (!File.Exists(stockPath)) return "STOCK-MISSING: " + p.RelPath;
            byte[] sSha = ComputeSha256(stockPath);
            stockStatus = BytesEqual(sSha, p.StockSha) ? "stock=OK" : ("stock=MISMATCH(" + Hex(sSha) + ")");
        }
        if (mirrorOk) {
            return string.Format("[PASS] {0} (mirror=MATCH, {1})", p.RelPath, stockStatus);
        }
        return string.Format("[FAIL] {0} (mirror={1}, expected={2}, {3})", p.RelPath, Hex(mSha), Hex(p.ModSha), stockStatus);
    }

    public static void ApplyPatch(string patchPath, string stockRoot, string mirrorRoot) {
        var p = ReadPatch(patchPath);
        string stockPath  = Path.Combine(stockRoot, p.RelPath);
        string mirrorPath = Path.Combine(mirrorRoot, p.RelPath);
        if (!File.Exists(stockPath))
            throw new FileNotFoundException("Stock TTPF not found: " + stockPath);

        string mirrorDir = Path.GetDirectoryName(mirrorPath);
        if (!Directory.Exists(mirrorDir)) Directory.CreateDirectory(mirrorDir);

        // Verify stock hash BEFORE touching anything
        byte[] stockSha = ComputeSha256(stockPath);
        if (!BytesEqual(stockSha, p.StockSha)) {
            throw new Exception(string.Format(
                "Stock SHA-256 mismatch for {0}! Expected {1} (build 1.0.2.1), got {2}.",
                p.RelPath, Hex(p.StockSha), Hex(stockSha)));
        }

        // Idempotency check: if mirror already matches expected output hash, skip rebuild
        if (File.Exists(mirrorPath)) {
            byte[] curMirrorSha = ComputeSha256(mirrorPath);
            if (BytesEqual(curMirrorSha, p.ModSha)) {
                Console.WriteLine(string.Format("  [SKIP] {0} already patched (SHA-256 verified)", p.RelPath));
                return;
            }
        }

        string tmpPath = mirrorPath + ".mtp1.tmp";
        if (File.Exists(tmpPath)) File.Delete(tmpPath);

        try {
            using (var src = File.OpenRead(stockPath))
            using (var br = new BinaryReader(src)) {
                byte[] hdr = br.ReadBytes(24);
                if (hdr[0] != 'R' || hdr[1] != 'D' || hdr[2] != 'S' || hdr[3] != '5')
                    throw new Exception("Bad RDS5 magic in " + stockPath);
                uint n = BitConverter.ToUInt32(hdr, 4);
                long etpfOff = ((long)BitConverter.ToUInt32(hdr, 16)) << 8;
                if (n != p.N || etpfOff != p.EtpfOff)
                    throw new Exception("RDS5 geometry mismatch in " + p.RelPath);

                uint[] ca = new uint[n], cb = new uint[n];
                for (int i = 0; i < n; i++) { ca[i] = br.ReadUInt32(); cb[i] = br.ReadUInt32(); }

                long[] pStart = new long[n], pEnd = new long[n];
                long prevC = etpfOff;
                for (int i = 0; i < n; i++) {
                    long cend = ((long)(ca[i] & 0x03FFFFFFu)) << 8;
                    pStart[i] = prevC; pEnd[i] = cend; prevC = cend;
                }

                // Read [24 + 8*n, pEnd[0]) into memory so we can patch ETPF descriptors if needed
                long tblEnd = 24L + 8L * n;
                long chunk0Len = pEnd[0] - tblEnd;
                src.Position = tblEnd;
                byte[] chunk0Buf = br.ReadBytes((int)chunk0Len);
                if (chunk0Buf.Length != chunk0Len) throw new EndOfStreamException();

                if (p.EtpfPatches.Count > 0) {
                    int relEtpf = (int)(etpfOff - tblEnd);
                    if (chunk0Buf[relEtpf] != 'E' || chunk0Buf[relEtpf + 1] != 'T' ||
                        chunk0Buf[relEtpf + 2] != 'P' || chunk0Buf[relEtpf + 3] != 'F')
                        throw new Exception("Bad ETPF magic in " + p.RelPath);
                    uint cnt = BitConverter.ToUInt32(chunk0Buf, relEtpf + 8);
                    int descBase = relEtpf + 16;
                    int hashBase = descBase + (int)(cnt * 16);
                    var h2i = new Dictionary<ulong, int>((int)cnt);
                    for (int i = 0; i < cnt; i++) {
                        ulong hVal = BitConverter.ToUInt64(chunk0Buf, hashBase + i * 8);
                        h2i[hVal] = i;
                    }
                    foreach (var ep in p.EtpfPatches) {
                        int ti;
                        if (!h2i.TryGetValue(ep.Item1, out ti))
                            throw new Exception("ETPF hash not found: 0x" + ep.Item1.ToString("X16"));
                        int off = descBase + ti * 16;
                        Buffer.BlockCopy(BitConverter.GetBytes(ep.Item2), 0, chunk0Buf, off + 0,  4);
                        Buffer.BlockCopy(BitConverter.GetBytes(ep.Item3), 0, chunk0Buf, off + 4,  4);
                        Buffer.BlockCopy(BitConverter.GetBytes(ep.Item4), 0, chunk0Buf, off + 8,  4);
                        Buffer.BlockCopy(BitConverter.GetBytes(ep.Item5), 0, chunk0Buf, off + 12, 4);
                    }
                }

                // Recompute chunk table offsets & codec/pad metadata for chunks 1..n-2
                uint[] newCa = (uint[])ca.Clone();
                uint[] newCb = (uint[])cb.Clone();
                long curOff = pEnd[0];
                for (int c = 1; c < n - 1; c++) {
                    long len;
                    Tuple<byte, ushort, byte[]> cp;
                    if (p.ChunkPatches.TryGetValue(c, out cp)) {
                        len = cp.Item3.Length;
                        newCa[c - 1] = (newCa[c - 1] & ~(0xFu << 26)) | (((uint)(cp.Item1 & 0xFu)) << 26);
                        newCb[c - 1] = (newCb[c - 1] & 0x000FFFFFu) | (((uint)(cp.Item2 & 0xFFFu)) << 20);
                    } else {
                        len = pEnd[c] - pStart[c];
                    }
                    curOff += len;
                    if ((curOff & 0xFFL) != 0) throw new Exception("Unaligned chunk end at chunk " + c);
                    uint offPages = (uint)(curOff >> 8);
                    if (offPages > 0x03FFFFFFu) throw new Exception("RDS5 page offset overflow!");
                    newCa[c] = (newCa[c] & ~0x03FFFFFFu) | offPages;
                }

                using (var dst = File.Create(tmpPath))
                using (var bw = new BinaryWriter(dst)) {
                    bw.Write(hdr);
                    for (int i = 0; i < n; i++) { bw.Write(newCa[i]); bw.Write(newCb[i]); }
                    dst.Write(chunk0Buf, 0, chunk0Buf.Length);

                    int c = 1;
                    while (c < n - 1) {
                        Tuple<byte, ushort, byte[]> cp;
                        if (p.ChunkPatches.TryGetValue(c, out cp)) {
                            dst.Write(cp.Item3, 0, cp.Item3.Length);
                            c++;
                        } else {
                            long runStart = pStart[c];
                            while (c < n - 1 && !p.ChunkPatches.ContainsKey(c)) c++;
                            long runEnd = pEnd[c - 1];
                            if (runEnd > runStart) CopySpan(src, dst, runStart, runEnd - runStart);
                        }
                    }
                    dst.Flush();
                    if (dst.Length != curOff)
                        throw new Exception("Rebuilt size mismatch: " + dst.Length + " vs " + curOff);
                }
            }

            // Verify patched output SHA-256 BEFORE replacing mirror file
            byte[] outSha = ComputeSha256(tmpPath);
            if (!BytesEqual(outSha, p.ModSha)) {
                throw new Exception(string.Format(
                    "Patched SHA-256 mismatch for {0}! Expected {1}, got {2}.",
                    p.RelPath, Hex(p.ModSha), Hex(outSha)));
            }

            // Break any existing hardlink in mirror and move atomically
            if (File.Exists(mirrorPath)) File.Delete(mirrorPath);
            File.Move(tmpPath, mirrorPath);

            // Re-verify stock untouched
            byte[] stockShaAfter = ComputeSha256(stockPath);
            if (!BytesEqual(stockShaAfter, p.StockSha)) {
                throw new Exception("CRITICAL: Stock file hash changed during patch: " + stockPath);
            }

            Console.WriteLine(string.Format("  [OK]   {0} ({1} ETPF, {2} chunks, SHA-256 verified)",
                p.RelPath, p.EtpfPatches.Count, p.ChunkPatches.Count));
        } finally {
            if (File.Exists(tmpPath)) File.Delete(tmpPath);
        }
    }

    static void CopySpan(FileStream src, FileStream dst, long start, long count) {
        src.Position = start;
        byte[] buf = new byte[4 * 1024 * 1024];
        long rem = count;
        while (rem > 0) {
            int want = (int)Math.Min(buf.Length, rem);
            int got = src.Read(buf, 0, want);
            if (got <= 0) throw new EndOfStreamException();
            dst.Write(buf, 0, got);
            rem -= got;
        }
    }
}
"@

$ttpfPatchDir = Join-Path $repoRoot 'patches\ttpf'
$patchFiles = Get-ChildItem -Path $ttpfPatchDir -Filter '*.ttpfpatch' | Sort-Object Name
if ($patchFiles.Count -eq 0) {
    throw "No .ttpfpatch files found in $ttpfPatchDir"
}

# Verify-only mode
if ($VerifyOnly) {
    Write-Output "=== Verifying Mandy Overhaul TTPF patches in $MirrorGameDir ==="
    $failed = 0
    foreach ($pf in $patchFiles) {
        $res = [MandyInstallerNative]::VerifyTarget($pf.FullName, $StockGameDir, $MirrorGameDir)
        Write-Output "  $res"
        if ($res -notmatch '^\[PASS\]') { $failed++ }
    }
    if ($failed -gt 0) {
        throw "Verification failed on $failed TTPF archive(s)."
    }
    Write-Output "All $($patchFiles.Count) TTPF archives passed SHA-256 verification."
    exit 0
}

# Validate paths for install mode
if ([string]::IsNullOrWhiteSpace($StockGameDir)) {
    throw "-StockGameDir is required unless -VerifyOnly is specified."
}
$stockFull  = [System.IO.Path]::GetFullPath($StockGameDir).TrimEnd('\')
$mirrorFull = [System.IO.Path]::GetFullPath($MirrorGameDir).TrimEnd('\')
if ($stockFull.Equals($mirrorFull, [System.StringComparison]::OrdinalIgnoreCase)) {
    throw "MirrorGameDir MUST be a separate folder from StockGameDir. Never patch stock game in place!"
}
$stockExe = Join-Path $stockFull 'game_scarlett_master.exe'
if (-not (Test-Path $stockExe)) {
    throw "game_scarlett_master.exe not found in StockGameDir: $stockFull"
}

# List of relative paths that will be replaced (never hardlink these from stock)
$patchedRelSet = New-Object 'System.Collections.Generic.HashSet[string]' ([System.StringComparer]::OrdinalIgnoreCase)
foreach ($pf in $patchFiles) {
    $hdr = [MandyInstallerNative]::ReadPatch($pf.FullName)
    [void]$patchedRelSet.Add($hdr.RelPath)
}
if (-not $SkipRpf) {
    [void]$patchedRelSet.Add('data.rpf')
    [void]$patchedRelSet.Add('textures.rpf')
    [void]$patchedRelSet.Add('pack\story000\story000.rpf')
}

# 3. Create / sync isolated hard-linked mirror
if (-not $SkipMirror) {
    Write-Output "[1/4] Preparing isolated game mirror at $mirrorFull (stock untouched)..."
    if (-not (Test-Path $mirrorFull)) {
        New-Item -ItemType Directory -Force -Path $mirrorFull | Out-Null
    }
    $linkedCount = 0
    $copiedCount = 0
    $skippedExisting = 0
    $stockFiles = Get-ChildItem -Path $stockFull -Recurse -File
    foreach ($sf in $stockFiles) {
        $rel = $sf.FullName.Substring($stockFull.Length + 1)
        if ($patchedRelSet.Contains($rel)) { continue }
        $dst = Join-Path $mirrorFull $rel
        if (Test-Path $dst) {
            $skippedExisting++
            continue
        }
        $dstDir = Split-Path -Parent $dst
        if (-not (Test-Path $dstDir)) {
            New-Item -ItemType Directory -Force -Path $dstDir | Out-Null
        }
        $hlErr = [MandyInstallerNative]::TryHardLink($dst, $sf.FullName)
        if ($hlErr -eq 0) {
            $linkedCount++
        } else {
            if (-not $AllowFullCopy) {
                $hint = switch ($hlErr) {
                    17 { 'MirrorGameDir is on a different drive/volume than StockGameDir. Place MirrorGameDir on the same NTFS volume for instant zero-space hardlinks.' }
                    5  { 'Access denied creating NTFS hardlink (Windows requires Write Attributes permission on stock files, or an elevated shell).' }
                    default { "NTFS CreateHardLinkW failed with Win32 error $hlErr." }
                }
                throw "Failed to hardlink '$rel' (Win32 error $hlErr): $hint Refusing to silently copy ~140 GB of stock game files. Re-run with -AllowFullCopy if you intentionally want a full copy, or -SkipMirror if your mirror already exists."
            }
            Copy-Item -Path $sf.FullName -Destination $dst -Force
            $copiedCount++
        }
    }
    Write-Output "  Mirror ready: $linkedCount hardlinked, $copiedCount copied, $skippedExisting already present."
} else {
    Write-Output "[1/4] Skipping mirror hardlink sync (-SkipMirror); ensuring $mirrorFull exists..."
    if (-not (Test-Path $mirrorFull)) {
        New-Item -ItemType Directory -Force -Path $mirrorFull | Out-Null
    }
}

# 4. Apply all 6 .ttpfpatch files
if (-not $SkipTtpf) {
    Write-Output "[2/4] Applying $($patchFiles.Count) RDS5 .ttpfpatch texture store patches..."
    foreach ($pf in $patchFiles) {
        [MandyInstallerNative]::ApplyPatch($pf.FullName, $stockFull, $mirrorFull)
    }
} else {
    Write-Output '[2/4] Skipping .ttpfpatch application (-SkipTtpf).'
}

# 5. Pack RPF overlays (data.rpf, textures.rpf, pack\story000\story000.rpf) via vicerpf
if (-not $SkipRpf) {
    Write-Output '[3/4] Packing RPF overlays (text, UI blips, and optional AI voice pack)...'
    $vrExe = $ViceRpfExe
    if ([string]::IsNullOrWhiteSpace($vrExe)) {
        $localVr = Join-Path $repoRoot 'tools\vicerpf.exe'
        if (Test-Path $localVr) {
            $vrExe = $localVr
        } else {
            $cmd = Get-Command 'vicerpf.exe' -ErrorAction SilentlyContinue
            if ($cmd) { $vrExe = $cmd.Source }
        }
    }
    if ([string]::IsNullOrWhiteSpace($vrExe) -or -not (Test-Path $vrExe)) {
        throw "vicerpf.exe not found. Pass -ViceRpfExe <path-to-vicerpf.exe>, place it on PATH, or pass -SkipRpf to apply only .ttpf patches and the DLL."
    }

    $rpfLiteDir = Join-Path $repoRoot 'patches\rpf_lite'
    if (-not (Test-Path $rpfLiteDir)) {
        throw "Missing patches\rpf_lite directory at $rpfLiteDir"
    }

    $tmpWork = Join-Path $mirrorFull '.mandy_rpf_work'
    $tmpStage = Join-Path $tmpWork 'stage'
    $tmpOut   = Join-Path $tmpWork 'out'
    if (Test-Path $tmpWork) { Remove-Item -Recurse -Force $tmpWork }
    New-Item -ItemType Directory -Force -Path $tmpStage, $tmpOut | Out-Null

    try {
        # Stage rpf_lite files
        $liteFiles = Get-ChildItem -Path $rpfLiteDir -Recurse -File
        foreach ($lf in $liteFiles) {
            $rel = $lf.FullName.Substring($rpfLiteDir.Length + 1)
            $dst = Join-Path $tmpStage $rel
            $dDir = Split-Path -Parent $dst
            if (-not (Test-Path $dDir)) { New-Item -ItemType Directory -Force -Path $dDir | Out-Null }
            if ([MandyInstallerNative]::TryHardLink($dst, $lf.FullName) -ne 0) {
                Copy-Item -Path $lf.FullName -Destination $dst -Force
            }
        }
        Write-Output "  Staged $($liteFiles.Count) Lite RPF overlay files (data.rpf, textures.rpf, story000 subtitles)."

        # Optionally merge VoicePackDir (audio/sfx .awc + cutscene banks)
        if (-not [string]::IsNullOrWhiteSpace($VoicePackDir)) {
            $vpFull = [System.IO.Path]::GetFullPath($VoicePackDir).TrimEnd('\')
            if (-not (Test-Path $vpFull)) {
                throw "VoicePackDir not found: $vpFull"
            }
            $vpFiles = Get-ChildItem -Path $vpFull -Recurse -File
            $vpAdded = 0
            foreach ($vf in $vpFiles) {
                $rel = $vf.FullName.Substring($vpFull.Length + 1)
                $dst = Join-Path $tmpStage $rel
                if (Test-Path $dst) { continue } # Keep rpf_lite minimal JSONs authoritative
                $dDir = Split-Path -Parent $dst
                if (-not (Test-Path $dDir)) { New-Item -ItemType Directory -Force -Path $dDir | Out-Null }
                if ([MandyInstallerNative]::TryHardLink($dst, $vf.FullName) -ne 0) {
                    Copy-Item -Path $vf.FullName -Destination $dst -Force
                }
                $vpAdded++
            }
            Write-Output "  Merged $vpAdded Voice Pack audio files from $vpFull."
        } else {
            Write-Output '  Mode: LITE (no -VoicePackDir supplied; stock voice audio retained).'
        }

        Write-Output '  Validating staged overlay with vicerpf mod check...'
        & $vrExe mod check --exe $stockExe $stockFull $tmpStage
        if ($LASTEXITCODE -ne 0) {
            throw "vicerpf mod check failed with exit code $LASTEXITCODE."
        }

        Write-Output '  Rebuilding patched RPF archives with vicerpf mod pack (this may take a few minutes)...'
        & $vrExe mod pack --exe $stockExe -o $tmpOut $stockFull $tmpStage
        if ($LASTEXITCODE -ne 0) {
            throw "vicerpf mod pack failed with exit code $LASTEXITCODE."
        }

        $builtRpfs = Get-ChildItem -Path $tmpOut -Recurse -Filter '*.rpf' -File
        foreach ($rf in $builtRpfs) {
            $rel = $rf.FullName.Substring($tmpOut.Length + 1)
            $dst = Join-Path $mirrorFull $rel
            $dDir = Split-Path -Parent $dst
            if (-not (Test-Path $dDir)) { New-Item -ItemType Directory -Force -Path $dDir | Out-Null }
            if (Test-Path $dst) { Remove-Item -Force $dst }
            Move-Item -Force -Path $rf.FullName -Destination $dst
            Write-Output "  [OK]   Installed rebuilt $rel ($($rf.Length) bytes)"
        }
    } finally {
        if (Test-Path $tmpWork) { Remove-Item -Recurse -Force $tmpWork }
    }
} else {
    Write-Output '[3/4] Skipping RPF packing (-SkipRpf).'
}

# 6. Deploy universal VODKA + LARP DLL
if (-not [string]::IsNullOrWhiteSpace($LauncherDir)) {
    Write-Output "[4/4] Deploying mandy_overhaul.dll into $LauncherDir..."
    $launcherFull = [System.IO.Path]::GetFullPath($LauncherDir).TrimEnd('\')
    if (-not (Test-Path $launcherFull)) {
        throw "LauncherDir not found: $launcherFull"
    }
    $dllSrc = Join-Path $repoRoot 'release\mandy_overhaul.dll'
    if (-not (Test-Path $dllSrc)) {
        throw "Prebuilt DLL not found at $dllSrc. Build it with 'cargo build --release' inside dll\."
    }

    $modsDir = Join-Path $launcherFull 'mods'
    if (-not (Test-Path $modsDir)) {
        New-Item -ItemType Directory -Force -Path $modsDir | Out-Null
    }
    $dllDst = Join-Path $modsDir 'mandy_overhaul.dll'
    Copy-Item -Force -Path $dllSrc -Destination $dllDst
    $dllSha = (Get-FileHash -Algorithm SHA256 -Path $dllDst).Hash
    Write-Output "  [OK]   Deployed $dllDst (SHA-256: $dllSha)"

    # Incompatibility & loader checks
    $otherDlls = Get-ChildItem -Path $modsDir -Filter '*.dll' -File | Where-Object { $_.Name -ne 'mandy_overhaul.dll' }
    if ($otherDlls) {
        Write-Warning '========================================================================='
        Write-Warning 'MOD COMPATIBILITY WARNING: Other DLL mod(s) detected in mods\:'
        foreach ($od in $otherDlls) {
            Write-Warning "  - $($od.Name)"
        }
        Write-Warning 'Mandy Overhaul is a TOTAL CONVERSION that hooks protagonist ped swap,'
        Write-Warning 'wardrobe/undress, hair catalog, muscle/weight shapes, text labels, and'
        Write-Warning 'RPF signature bypass. Running it alongside BBC Mods (bbc_mods.dll) or'
        Write-Warning 'other gameplay/wardrobe/swap DLLs is UNSUPPORTED and may crash or conflict.'
        Write-Warning 'Use a dedicated standalone VODKA or LARP copy for Mandy Overhaul!'
        Write-Warning '========================================================================='
    }

    $xinputShim = Join-Path $launcherFull 'xinput1_4.dll'
    if (-not (Test-Path $xinputShim)) {
        Write-Warning "xinput1_4.dll mod loader was not found in $launcherFull. Ensure your VODKA/LARP mod loader is installed so mods\mandy_overhaul.dll is loaded at startup."
    }
} else {
    Write-Output '[4/4] Skipping DLL deployment (no -LauncherDir specified).'
}

Write-Output ''
Write-Output '========================================================================='
Write-Output 'Mandy Total Conversion Overhaul installation complete!'
Write-Output "  Patched game mirror : $mirrorFull"
Write-Output "  Stock game folder   : $stockFull (UNTOUCHED)"
Write-Output '  Next step           : Point your VODKA launcher-config.json "gameDir" (or LARP'
Write-Output "                        game path) at `"$mirrorFull`" and launch!"
Write-Output '========================================================================='
