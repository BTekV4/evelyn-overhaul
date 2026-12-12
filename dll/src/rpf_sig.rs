//! In-memory RPF9 archive signature check bypass (build 1.0.2.1).
//!
//! At RVA `0x008E_C200`:
//!   8A 42 08    mov al, [rdx+8]
//!   A8 01       test al, 1
//!   0F 94 C2    sete dl
//!   E9 ..       jmp <open_archive>
//!
//! Replacing `sete dl` (`0F 94 C2`) at `+0x008E_C205` with `xor dl, dl; nop` (`30 D2 90`) lets
//! rebuilt RPF9 archives (e.g. `pack/story000/story000.rpf`) mount cleanly without modifying any
//! game executable on disk.

use super::{hook, log, mem};

const RVA_SIG_CHECK: usize = 0x008E_C200;
const EXPECTED_9: [u8; 9] = [0x8A, 0x42, 0x08, 0xA8, 0x01, 0x0F, 0x94, 0xC2, 0xE9];
const ALREADY_PATCHED_9: [u8; 9] = [0x8A, 0x42, 0x08, 0xA8, 0x01, 0x30, 0xD2, 0x90, 0xE9];
const RVA_PATCH: usize = RVA_SIG_CHECK + 5;
const OLD_3: [u8; 3] = [0x0F, 0x94, 0xC2];
const NEW_3: [u8; 3] = [0x30, 0xD2, 0x90];

pub fn install(base: usize) {
    let mut found = [0u8; 9];
    if !mem::bytes(base + RVA_SIG_CHECK, &mut found) {
        log::line(format_args!("rpf_sig: failed to read bytes at +{RVA_SIG_CHECK:#x}: NOT patched"));
        crate::tracing::warn!("mandy-overhaul: rpf_sig read failed; rebuilt RPF9 archives may not mount");
        return;
    }
    if found == ALREADY_PATCHED_9 {
        log::line(format_args!("rpf_sig: +{RVA_PATCH:#x} already bypassed (30 D2 90); skipping"));
        crate::tracing::info!("mandy-overhaul: RPF9 signature bypass already active");
        return;
    }
    if found != EXPECTED_9 {
        log::line(format_args!(
            "rpf_sig: bytes at +{RVA_SIG_CHECK:#x} were {found:02x?}, expected {EXPECTED_9:02x?}: NOT patched"
        ));
        crate::tracing::warn!("mandy-overhaul: rpf_sig pattern mismatch; rebuilt RPF9 archives may not mount");
        return;
    }
    let patch = hook::Patch {
        at: base + RVA_PATCH,
        expected: OLD_3.to_vec(),
        new: NEW_3.to_vec(),
        what: "rpf9 signature bypass",
    };
    match hook::write_all(&[patch]) {
        Ok(()) => {
            log::line(format_args!("rpf_sig: patched +{RVA_PATCH:#x} (0F 94 C2 -> 30 D2 90)"));
            crate::tracing::info!("mandy-overhaul: RPF9 signature bypass installed");
        }
        Err(e) => {
            log::line(format_args!("rpf_sig: patch failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: rpf_sig patch failed: {e}");
        }
    }
}
