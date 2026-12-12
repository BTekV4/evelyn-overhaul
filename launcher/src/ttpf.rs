//! Native Rust reader, verifier, and streaming applier for MTP1 `.ttpfpatch` RDS5 texture deltas.
//!
//! Never modifies any stock GTA 6 `.ttpf` archive; verifies stock SHA-256 before patching,
//! writes to a `.mtp1.tmp` sibling, verifies the rebuilt output SHA-256 bit-for-bit, and then
//! atomically replaces the target mirror file.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

#[derive(Debug)]
pub struct MtpPatch {
    pub stock_sha: [u8; 32],
    pub mod_sha: [u8; 32],
    pub n: u32,
    pub etpf_off: i64,
    pub rel_path: String,
    pub etpf_patches: Vec<(u64, u32, u32, u32, u32)>,
    pub chunk_patches: HashMap<usize, (u8, u16, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApplyOutcome {
    Patched,
    SkippedAlreadyPatched,
}

#[derive(Debug, Clone)]
pub struct VerifyResult {
    pub mirror_ok: bool,
    pub stock_ok: Option<bool>,
    pub message: String,
}

pub fn sha256_file(path: &Path) -> Result<[u8; 32], String> {
    let mut f = File::open(path).map_err(|e| format!("open {}: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    loop {
        let got = f.read(&mut buf).map_err(|e| format!("read {}: {e}", path.display()))?;
        if got == 0 {
            break;
        }
        hasher.update(&buf[..got]);
    }
    Ok(hasher.finalize().into())
}

pub fn hex_sha(bytes: &[u8; 32]) -> String {
    let mut out = String::with_capacity(64);
    for b in bytes {
        use std::fmt::Write as _;
        let _ = write!(&mut out, "{b:02X}");
    }
    out
}

fn read_u8<R: Read>(r: &mut R) -> Result<u8, String> {
    let mut b = [0u8; 1];
    r.read_exact(&mut b).map_err(|e| format!("read u8: {e}"))?;
    Ok(b[0])
}
fn read_u16<R: Read>(r: &mut R) -> Result<u16, String> {
    let mut b = [0u8; 2];
    r.read_exact(&mut b).map_err(|e| format!("read u16: {e}"))?;
    Ok(u16::from_le_bytes(b))
}
fn read_u32<R: Read>(r: &mut R) -> Result<u32, String> {
    let mut b = [0u8; 4];
    r.read_exact(&mut b).map_err(|e| format!("read u32: {e}"))?;
    Ok(u32::from_le_bytes(b))
}
fn read_u64<R: Read>(r: &mut R) -> Result<u64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| format!("read u64: {e}"))?;
    Ok(u64::from_le_bytes(b))
}
fn read_i64<R: Read>(r: &mut R) -> Result<i64, String> {
    let mut b = [0u8; 8];
    r.read_exact(&mut b).map_err(|e| format!("read i64: {e}"))?;
    Ok(i64::from_le_bytes(b))
}

pub fn read_patch(path: &Path) -> Result<MtpPatch, String> {
    let f = File::open(path).map_err(|e| format!("open patch {}: {e}", path.display()))?;
    let mut r = BufReader::new(f);

    let mut magic = [0u8; 4];
    r.read_exact(&mut magic)
        .map_err(|e| format!("read magic {}: {e}", path.display()))?;
    if &magic != b"MTP1" {
        return Err(format!("invalid .ttpfpatch magic in {}", path.display()));
    }
    let ver = read_u32(&mut r)?;
    if ver != 1 {
        return Err(format!("unsupported .ttpfpatch version {ver} in {}", path.display()));
    }
    let mut stock_sha = [0u8; 32];
    let mut mod_sha = [0u8; 32];
    r.read_exact(&mut stock_sha).map_err(|e| format!("read stock_sha: {e}"))?;
    r.read_exact(&mut mod_sha).map_err(|e| format!("read mod_sha: {e}"))?;
    let n = read_u32(&mut r)?;
    let etpf_off = read_i64(&mut r)?;

    let rel_len = read_u16(&mut r)? as usize;
    let mut rel_bytes = vec![0u8; rel_len];
    r.read_exact(&mut rel_bytes).map_err(|e| format!("read rel_path: {e}"))?;
    let rel_path = String::from_utf8(rel_bytes).map_err(|e| format!("invalid utf8 rel_path: {e}"))?;

    let etpf_count = read_u32(&mut r)? as usize;
    let mut etpf_patches = Vec::with_capacity(etpf_count);
    for _ in 0..etpf_count {
        let h = read_u64(&mut r)?;
        let d0 = read_u32(&mut r)?;
        let d1 = read_u32(&mut r)?;
        let d2 = read_u32(&mut r)?;
        let d3 = read_u32(&mut r)?;
        etpf_patches.push((h, d0, d1, d2, d3));
    }

    let chunk_count = read_u32(&mut r)? as usize;
    let mut chunk_patches = HashMap::with_capacity(chunk_count);
    for _ in 0..chunk_count {
        let c_idx = read_u32(&mut r)? as usize;
        let codec = read_u8(&mut r)?;
        let pad_len = read_u16(&mut r)?;
        let data_len = read_u32(&mut r)? as usize;
        let mut payload = vec![0u8; data_len];
        r.read_exact(&mut payload)
            .map_err(|e| format!("truncated chunk {c_idx} payload in {}: {e}", path.display()))?;
        chunk_patches.insert(c_idx, (codec, pad_len, payload));
    }

    Ok(MtpPatch {
        stock_sha,
        mod_sha,
        n,
        etpf_off,
        rel_path,
        etpf_patches,
        chunk_patches,
    })
}

pub fn verify_patch(
    patch_path: &Path,
    stock_root: Option<&Path>,
    mirror_root: &Path,
) -> Result<VerifyResult, String> {
    let p = read_patch(patch_path)?;
    let mirror_path = mirror_root.join(&p.rel_path);
    if !mirror_path.exists() {
        return Ok(VerifyResult {
            mirror_ok: false,
            stock_ok: None,
            message: format!("Missing in mirror: {}", p.rel_path),
        });
    }
    let m_sha = sha256_file(&mirror_path)?;
    let mirror_ok = m_sha == p.mod_sha;

    let stock_ok = if let Some(sr) = stock_root {
        let sp = sr.join(&p.rel_path);
        if sp.exists() {
            Some(sha256_file(&sp)? == p.stock_sha)
        } else {
            Some(false)
        }
    } else {
        None
    };

    let message = if mirror_ok {
        format!("OK ({})", p.rel_path)
    } else {
        format!(
            "SHA-256 mismatch on {} (got {}, expected {})",
            p.rel_path,
            &hex_sha(&m_sha)[..12],
            &hex_sha(&p.mod_sha)[..12]
        )
    };
    Ok(VerifyResult {
        mirror_ok,
        stock_ok,
        message,
    })
}

fn copy_span(src: &mut File, dst: &mut BufWriter<File>, start: u64, count: u64) -> Result<(), String> {
    src.seek(SeekFrom::Start(start))
        .map_err(|e| format!("seek {start}: {e}"))?;
    let mut buf = vec![0u8; 4 * 1024 * 1024];
    let mut rem = count;
    while rem > 0 {
        let want = (buf.len() as u64).min(rem) as usize;
        let got = src.read(&mut buf[..want]).map_err(|e| format!("read span: {e}"))?;
        if got == 0 {
            return Err("unexpected EOF while streaming RDS5 span".into());
        }
        dst.write_all(&buf[..got]).map_err(|e| format!("write span: {e}"))?;
        rem -= got as u64;
    }
    Ok(())
}

pub fn apply_patch(
    patch_path: &Path,
    stock_root: &Path,
    mirror_root: &Path,
) -> Result<(String, ApplyOutcome), String> {
    let p = read_patch(patch_path)?;
    let stock_path = stock_root.join(&p.rel_path);
    let mirror_path = mirror_root.join(&p.rel_path);
    if !stock_path.exists() {
        return Err(format!("Stock TTPF not found: {}", stock_path.display()));
    }
    if let Some(parent) = mirror_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create dir {}: {e}", parent.display()))?;
    }

    // 1. Verify stock SHA-256 before reading
    let stock_sha = sha256_file(&stock_path)?;
    if stock_sha != p.stock_sha {
        return Err(format!(
            "Stock SHA-256 mismatch for {}! Expected build 1.0.2.1 ({}), got {}.",
            p.rel_path,
            &hex_sha(&p.stock_sha)[..16],
            &hex_sha(&stock_sha)[..16]
        ));
    }

    // 2. Idempotency: if mirror target already matches expected patched SHA-256, skip rebuild
    if mirror_path.exists() && sha256_file(&mirror_path)? == p.mod_sha {
        return Ok((p.rel_path, ApplyOutcome::SkippedAlreadyPatched));
    }

    let tmp_path = mirror_path.with_extension("ttpf.mtp1.tmp");
    if tmp_path.exists() {
        let _ = fs::remove_file(&tmp_path);
    }

    let build_res = (|| -> Result<(), String> {
        let mut src = File::open(&stock_path).map_err(|e| format!("open {}: {e}", stock_path.display()))?;
        let mut hdr = [0u8; 24];
        src.read_exact(&mut hdr).map_err(|e| format!("read RDS5 hdr: {e}"))?;
        if &hdr[0..4] != b"RDS5" {
            return Err(format!("Bad RDS5 magic in {}", stock_path.display()));
        }
        let n = u32::from_le_bytes(hdr[4..8].try_into().unwrap());
        let etpf_off = (u32::from_le_bytes(hdr[16..20].try_into().unwrap()) as i64) << 8;
        if n != p.n || etpf_off != p.etpf_off {
            return Err(format!("RDS5 geometry mismatch in {}", p.rel_path));
        }

        let n_usize = n as usize;
        let mut ca = vec![0u32; n_usize];
        let mut cb = vec![0u32; n_usize];
        let mut tbl_bytes = vec![0u8; n_usize * 8];
        src.read_exact(&mut tbl_bytes).map_err(|e| format!("read chunk table: {e}"))?;
        for i in 0..n_usize {
            ca[i] = u32::from_le_bytes(tbl_bytes[i * 8..i * 8 + 4].try_into().unwrap());
            cb[i] = u32::from_le_bytes(tbl_bytes[i * 8 + 4..i * 8 + 8].try_into().unwrap());
        }

        let mut p_start = vec![0u64; n_usize];
        let mut p_end = vec![0u64; n_usize];
        let mut prev_c = etpf_off as u64;
        for i in 0..n_usize {
            let cend = ((ca[i] & 0x03FF_FFFFu32) as u64) << 8;
            p_start[i] = prev_c;
            p_end[i] = cend;
            prev_c = cend;
        }

        // Read [24 + 8*n, p_end[0]) into memory so we can patch ETPF descriptors if needed
        let tbl_end = 24u64 + 8u64 * (n_usize as u64);
        let chunk0_len = p_end[0]
            .checked_sub(tbl_end)
            .ok_or_else(|| format!("invalid chunk0 bounds in {}", p.rel_path))? as usize;
        src.seek(SeekFrom::Start(tbl_end))
            .map_err(|e| format!("seek chunk0: {e}"))?;
        let mut chunk0_buf = vec![0u8; chunk0_len];
        src.read_exact(&mut chunk0_buf)
            .map_err(|e| format!("read chunk0: {e}"))?;

        if !p.etpf_patches.is_empty() {
            let rel_etpf = ((etpf_off as u64) - tbl_end) as usize;
            if &chunk0_buf[rel_etpf..rel_etpf + 4] != b"ETPF" {
                return Err(format!("Bad ETPF magic in {}", p.rel_path));
            }
            let cnt = u32::from_le_bytes(chunk0_buf[rel_etpf + 8..rel_etpf + 12].try_into().unwrap()) as usize;
            let desc_base = rel_etpf + 16;
            let hash_base = desc_base + cnt * 16;
            let mut h2i = HashMap::with_capacity(cnt);
            for i in 0..cnt {
                let h_val = u64::from_le_bytes(
                    chunk0_buf[hash_base + i * 8..hash_base + i * 8 + 8]
                        .try_into()
                        .unwrap(),
                );
                h2i.insert(h_val, i);
            }
            for &(h, d0, d1, d2, d3) in &p.etpf_patches {
                let &ti = h2i
                    .get(&h)
                    .ok_or_else(|| format!("ETPF hash not found: 0x{h:016X}"))?;
                let off = desc_base + ti * 16;
                chunk0_buf[off..off + 4].copy_from_slice(&d0.to_le_bytes());
                chunk0_buf[off + 4..off + 8].copy_from_slice(&d1.to_le_bytes());
                chunk0_buf[off + 8..off + 12].copy_from_slice(&d2.to_le_bytes());
                chunk0_buf[off + 12..off + 16].copy_from_slice(&d3.to_le_bytes());
            }
        }

        // Recompute chunk table offsets and codec/pad bits for chunks 1..n-2
        let mut new_ca = ca.clone();
        let mut new_cb = cb.clone();
        let mut cur_off = p_end[0];
        for c in 1..(n_usize - 1) {
            let len = if let Some(&(codec, pad_len, ref payload)) = p.chunk_patches.get(&c) {
                new_ca[c - 1] = (new_ca[c - 1] & !(0xFu32 << 26)) | (((codec as u32) & 0xFu32) << 26);
                new_cb[c - 1] = (new_cb[c - 1] & 0x000F_FFFFu32) | (((pad_len as u32) & 0xFFFu32) << 20);
                payload.len() as u64
            } else {
                p_end[c] - p_start[c]
            };
            cur_off += len;
            if (cur_off & 0xFF) != 0 {
                return Err(format!("Unaligned chunk end at chunk {c}"));
            }
            let off_pages = cur_off >> 8;
            if off_pages > 0x03FF_FFFF {
                return Err("RDS5 page offset overflow".into());
            }
            new_ca[c] = (new_ca[c] & !0x03FF_FFFFu32) | (off_pages as u32);
        }

        let dst_file = File::create(&tmp_path).map_err(|e| format!("create {}: {e}", tmp_path.display()))?;
        let mut dst = BufWriter::with_capacity(4 * 1024 * 1024, dst_file);
        dst.write_all(&hdr).map_err(|e| format!("write hdr: {e}"))?;
        for i in 0..n_usize {
            dst.write_all(&new_ca[i].to_le_bytes()).map_err(|e| format!("write ca: {e}"))?;
            dst.write_all(&new_cb[i].to_le_bytes()).map_err(|e| format!("write cb: {e}"))?;
        }
        dst.write_all(&chunk0_buf).map_err(|e| format!("write chunk0: {e}"))?;

        let mut c = 1usize;
        while c < n_usize - 1 {
            if let Some((_, _, payload)) = p.chunk_patches.get(&c) {
                dst.write_all(payload).map_err(|e| format!("write chunk {c}: {e}"))?;
                c += 1;
            } else {
                let run_start = p_start[c];
                while c < n_usize - 1 && !p.chunk_patches.contains_key(&c) {
                    c += 1;
                }
                let run_end = p_end[c - 1];
                if run_end > run_start {
                    copy_span(&mut src, &mut dst, run_start, run_end - run_start)?;
                }
            }
        }
        dst.flush().map_err(|e| format!("flush: {e}"))?;
        let final_len = dst
            .into_inner()
            .map_err(|e| format!("flush inner: {e}"))?
            .metadata()
            .map_err(|e| format!("metadata: {e}"))?
            .len();
        if final_len != cur_off {
            return Err(format!("Rebuilt size mismatch: {final_len} vs {cur_off}"));
        }
        Ok(())
    })();

    if let Err(e) = build_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(e);
    }

    // Verify patched output SHA-256 before replacing mirror target
    let out_sha = sha256_file(&tmp_path)?;
    if out_sha != p.mod_sha {
        let _ = fs::remove_file(&tmp_path);
        return Err(format!(
            "Patched SHA-256 mismatch for {}! Expected {}, got {}.",
            p.rel_path,
            &hex_sha(&p.mod_sha)[..16],
            &hex_sha(&out_sha)[..16]
        ));
    }

    // Break any existing hardlink and atomically move into place
    if mirror_path.exists() {
        fs::remove_file(&mirror_path).map_err(|e| format!("remove old {}: {e}", mirror_path.display()))?;
    }
    fs::rename(&tmp_path, &mirror_path).map_err(|e| format!("rename to {}: {e}", mirror_path.display()))?;

    // Re-verify stock file untouched
    let stock_after = sha256_file(&stock_path)?;
    if stock_after != p.stock_sha {
        return Err(format!("CRITICAL: stock file changed unexpectedly: {}", stock_path.display()));
    }

    Ok((p.rel_path, ApplyOutcome::Patched))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn parse_real_ttpfpatch_headers() {
        let patch_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("patches")
            .join("ttpf");
        if !patch_dir.exists() {
            return;
        }
        let mut count = 0;
        for entry in fs::read_dir(&patch_dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|s| s.to_str()) == Some("ttpfpatch") {
                let p = read_patch(&path).expect("valid MTP1 patch");
                assert!(p.n > 100);
                assert!(!p.chunk_patches.is_empty());
                assert!(p.rel_path.ends_with(".ttpf"));
                count += 1;
            }
        }
        assert_eq!(count, 6);
    }
}
