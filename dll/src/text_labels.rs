//! Minimal UI text lookup override (`RVA_TEXT_LOOKUP = 0x0375_D280`, game build 1.0.2.1).
//!
//! Used by the native `CLOTHES` loadout-wheel tab (`undress.rs`) to label its top-bar pills,
//! clothing categories (`Bra / Pasties`, `Underwear`, `Accessories`), and dynamic `Take Off` /
//! `Put On` prompts without touching any stock game text archives.

use std::ffi::{CStr, c_char, c_void};
use std::sync::RwLock;
use std::sync::atomic::{AtomicUsize, Ordering};

use super::log;

const RVA_TEXT_LOOKUP: usize = 0x0375_D280;
const PROLOGUE_TEXT_LOOKUP: &[u8] = &[
    0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40, 0x45, 0x31, 0xC9, 0x31, 0xF6,
];

static ORIG_TEXT_LOOKUP: AtomicUsize = AtomicUsize::new(0);
static LABELS: RwLock<Vec<(u32, &'static CStr)>> = RwLock::new(Vec::new());

/// Registers or clears a C-string override returned by the game's text lookup for `hash`.
pub fn set_label(hash: u32, text: Option<&'static CStr>) {
    let mut map = LABELS.write().unwrap_or_else(|e| e.into_inner());
    if let Some(pos) = map.iter().position(|&(h, _)| h == hash) {
        match text {
            Some(t) => map[pos].1 = t,
            None => {
                map.swap_remove(pos);
            }
        }
    } else if let Some(t) = text {
        map.push((hash, t));
    }
}

unsafe extern "system" fn hook_text_lookup(
    ctx: *mut c_void,
    hash: u32,
    flag: u32,
) -> *const c_char {
    // Shared read lock allows concurrent UI + script lookups with zero 1-frame flicker.
    let hit = {
        let map = LABELS.read().unwrap_or_else(|e| e.into_inner());
        map.iter().find(|&&(h, _)| h == hash).map(|&(_, text)| text.as_ptr())
    };
    if let Some(ptr) = hit {
        return ptr;
    }
    type Orig = unsafe extern "system" fn(*mut c_void, u32, u32) -> *const c_char;
    let orig: Orig = unsafe { std::mem::transmute(ORIG_TEXT_LOOKUP.load(Ordering::Acquire)) };
    unsafe { orig(ctx, hash, flag) }
}

pub fn install(base: usize) {
    // SAFETY: runs once before any title thread starts; `crate::larp_loader::detour` verifies
    // the exact 12-byte prologue (0 RIP-relative bytes) before patching.
    match unsafe {
        crate::larp_loader::detour(
            base + RVA_TEXT_LOOKUP,
            PROLOGUE_TEXT_LOOKUP,
            &[],
            hook_text_lookup as *const () as usize,
            &ORIG_TEXT_LOOKUP,
        )
    } {
        Ok(()) => {
            log::line(format_args!("text_labels: RVA_TEXT_LOOKUP hook placed"));
        }
        Err(e) => {
            log::line(format_args!("text_labels: hook failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: text_labels hook failed: {e}");
        }
    }
}
