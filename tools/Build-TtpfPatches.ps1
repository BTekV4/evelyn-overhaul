<#
.SYNOPSIS
  Extracts compact, self-verifying RDS5 .ttpfpatch delta files (format MTP1)
  from stock GTA 6 .ttpf stores vs patched Mandy Overhaul .ttpf stores.
  Zero stock texture chunks are copied into the patch files.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory = $true)]
    [string]$StockGameDir,
    [Parameter(Mandatory = $true)]
    [string]$PatchedGameDir,
    [Parameter(Mandatory = $true)]
    [string]$OutPatchDir
)

$ErrorActionPreference = 'Stop'

if (-not (Test-Path $OutPatchDir)) {
    New-Item -ItemType Directory -Force -Path $OutPatchDir | Out-Null
}

Add-Type -TypeDefinition @"
using System;
using System.IO;
using System.Text;
using System.Collections.Generic;
using System.Security.Cryptography;

public static class TtpfPatchBuilder {
    static byte[] ComputeSha256(string path) {
        using (var sha = SHA256.Create())
        using (var fs = File.OpenRead(path)) {
            return sha.ComputeHash(fs);
        }
    }

    static string Hex(byte[] bytes) {
        var sb = new StringBuilder(bytes.Length * 2);
        foreach (byte b in bytes) sb.Append(b.ToString("X2"));
        return sb.ToString();
    }

    public static void BuildPatch(string relPath, string stockPath, string modPath, string outPatchPath) {
        byte[] stockSha = ComputeSha256(stockPath);
        byte[] modSha   = ComputeSha256(modPath);

        var etpfPatches  = new List<Tuple<ulong, uint, uint, uint, uint>>();
        var chunkPatches = new List<Tuple<uint, byte, ushort, byte[]>>();
        uint n;
        long etpfOff;

        using (var fsS = File.OpenRead(stockPath))
        using (var fsM = File.OpenRead(modPath))
        using (var brS = new BinaryReader(fsS))
        using (var brM = new BinaryReader(fsM)) {
            byte[] hS = brS.ReadBytes(24);
            byte[] hM = brM.ReadBytes(24);
            if (hS[0] != 'R' || hS[1] != 'D' || hS[2] != 'S' || hS[3] != '5')
                throw new Exception("Bad RDS5 magic in stock: " + stockPath);
            for (int i = 0; i < 24; i++)
                if (hS[i] != hM[i]) throw new Exception("RDS5 header differs at byte " + i + " in " + relPath);

            n = BitConverter.ToUInt32(hS, 4);
            etpfOff = ((long)BitConverter.ToUInt32(hS, 16)) << 8;

            uint[] caS = new uint[n], cbS = new uint[n];
            uint[] caM = new uint[n], cbM = new uint[n];
            for (int i = 0; i < n; i++) { caS[i] = brS.ReadUInt32(); cbS[i] = brS.ReadUInt32(); }
            for (int i = 0; i < n; i++) { caM[i] = brM.ReadUInt32(); cbM[i] = brM.ReadUInt32(); }

            long[] psS = new long[n], peS = new long[n];
            long[] psM = new long[n], peM = new long[n];
            long prevS = etpfOff, prevM = etpfOff;
            for (int i = 0; i < n; i++) {
                long cs = ((long)(caS[i] & 0x03FFFFFFu)) << 8;
                long cm = ((long)(caM[i] & 0x03FFFFFFu)) << 8;
                psS[i] = prevS; peS[i] = cs; prevS = cs;
                psM[i] = prevM; peM[i] = cm; prevM = cm;
            }
            if (peS[0] != peM[0]) throw new Exception("Chunk 0 end differs in " + relPath);
            if (caS[n - 1] != caM[n - 1] || cbS[n - 1] != cbM[n - 1])
                throw new Exception("Sentinel entry n-1 differs in " + relPath);
            if (fsS.Length != peS[n - 2] || fsM.Length != peM[n - 2])
                throw new Exception("Unexpected trailing bytes after chunk n-2 in " + relPath);

            // Compare ETPF descriptors
            fsS.Position = etpfOff;
            fsM.Position = etpfOff;
            byte[] ehS = brS.ReadBytes(16);
            byte[] ehM = brM.ReadBytes(16);
            if (ehS[0] != 'E' || ehS[1] != 'T' || ehS[2] != 'P' || ehS[3] != 'F')
                throw new Exception("Bad ETPF magic in " + relPath);
            for (int i = 0; i < 16; i++)
                if (ehS[i] != ehM[i]) throw new Exception("ETPF header differs in " + relPath);

            uint cnt = BitConverter.ToUInt32(ehS, 8);
            uint[,] dS = new uint[cnt, 4];
            uint[,] dM = new uint[cnt, 4];
            for (int i = 0; i < cnt; i++) for (int j = 0; j < 4; j++) dS[i, j] = brS.ReadUInt32();
            for (int i = 0; i < cnt; i++) for (int j = 0; j < 4; j++) dM[i, j] = brM.ReadUInt32();

            ulong[] hArrS = new ulong[cnt];
            ulong[] hArrM = new ulong[cnt];
            for (int i = 0; i < cnt; i++) hArrS[i] = brS.ReadUInt64();
            for (int i = 0; i < cnt; i++) hArrM[i] = brM.ReadUInt64();

            for (int i = 0; i < cnt; i++) {
                if (hArrS[i] != hArrM[i]) throw new Exception("ETPF hash table order changed at " + i);
                if (dS[i, 0] != dM[i, 0] || dS[i, 1] != dM[i, 1] || dS[i, 2] != dM[i, 2] || dS[i, 3] != dM[i, 3]) {
                    etpfPatches.Add(Tuple.Create(hArrM[i], dM[i, 0], dM[i, 1], dM[i, 2], dM[i, 3]));
                }
            }

            // Compare chunks 1..n-2 (byte-exact + codec/pad metadata in entry c-1)
            for (int c = 1; c < n - 1; c++) {
                long lenS = peS[c] - psS[c];
                long lenM = peM[c] - psM[c];
                byte codecS = (byte)((caS[c - 1] >> 26) & 0xFu);
                byte codecM = (byte)((caM[c - 1] >> 26) & 0xFu);
                ushort padS = (ushort)((cbS[c - 1] >> 20) & 0xFFFu);
                ushort padM = (ushort)((cbM[c - 1] >> 20) & 0xFFFu);

                bool diff = (lenS != lenM || codecS != codecM || padS != padM);
                byte[] bM = null;
                if (!diff && lenM > 0) {
                    fsS.Position = psS[c];
                    fsM.Position = psM[c];
                    byte[] bS = brS.ReadBytes((int)lenS);
                    bM = brM.ReadBytes((int)lenM);
                    for (int k = 0; k < bS.Length; k++) {
                        if (bS[k] != bM[k]) { diff = true; break; }
                    }
                }
                if (diff) {
                    if (bM == null) {
                        fsM.Position = psM[c];
                        bM = brM.ReadBytes((int)lenM);
                    }
                    chunkPatches.Add(Tuple.Create((uint)c, codecM, padM, bM));
                }
            }
        }

        // Write MTP1 binary patch file
        using (var outFs = File.Create(outPatchPath))
        using (var bw = new BinaryWriter(outFs)) {
            bw.Write(Encoding.ASCII.GetBytes("MTP1"));
            bw.Write((uint)1);
            bw.Write(stockSha);
            bw.Write(modSha);
            bw.Write(n);
            bw.Write(etpfOff);

            byte[] relBytes = Encoding.UTF8.GetBytes(relPath);
            bw.Write((ushort)relBytes.Length);
            bw.Write(relBytes);

            bw.Write((uint)etpfPatches.Count);
            foreach (var ep in etpfPatches) {
                bw.Write(ep.Item1);
                bw.Write(ep.Item2);
                bw.Write(ep.Item3);
                bw.Write(ep.Item4);
                bw.Write(ep.Item5);
            }

            bw.Write((uint)chunkPatches.Count);
            foreach (var cp in chunkPatches) {
                bw.Write(cp.Item1);
                bw.Write(cp.Item2);
                bw.Write(cp.Item3);
                bw.Write((uint)cp.Item4.Length);
                bw.Write(cp.Item4);
            }
        }

        long outSize = new FileInfo(outPatchPath).Length;
        Console.WriteLine(string.Format("  [OK] {0} -> {1} ({2:N0} B; {3} ETPF, {4} chunks)",
            relPath, Path.GetFileName(outPatchPath), outSize, etpfPatches.Count, chunkPatches.Count));
        Console.WriteLine(string.Format("       stock={0}", Hex(stockSha)));
        Console.WriteLine(string.Format("       mod  ={0}", Hex(modSha)));
    }
}
"@

$targets = @(
    @('data\ttdb\ui\ttdb_ui.ttpf',                   'ttdb_ui.ttpfpatch'),
    @('data\ttdb\peds\ttdb_peds_1_3.ttpf',           'ttdb_peds_1_3.ttpfpatch'),
    @('data\ttdb\interiors\ttdb_interiors_0_3.ttpf', 'ttdb_interiors_0_3.ttpfpatch'),
    @('data\ttdb\interiors\ttdb_interiors_1_3.ttpf', 'ttdb_interiors_1_3.ttpfpatch'),
    @('data\ttdb\interiors\ttdb_interiors_2_3.ttpf', 'ttdb_interiors_2_3.ttpfpatch'),
    @('data\ttdb\props\ttdb_props_0_3.ttpf',         'ttdb_props_0_3.ttpfpatch')
)

Write-Output "Building MTP1 .ttpfpatch files into $OutPatchDir..."
foreach ($t in $targets) {
    $rel   = $t[0]
    $pname = $t[1]
    $sPath = Join-Path $StockGameDir $rel
    $mPath = Join-Path $PatchedGameDir $rel
    $oPath = Join-Path $OutPatchDir $pname
    [TtpfPatchBuilder]::BuildPatch($rel, $sPath, $mPath, $oPath)
}
Write-Output 'All 6 .ttpfpatch files built successfully.'
