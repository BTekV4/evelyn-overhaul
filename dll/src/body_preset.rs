//! Fixed body preset for the Evelyn Andrews swap: the 14 body controls of our previous Modmee
//! profile (the curvier body), applied to the played ped via the game's body-controls API.
//!
//! Body-controls API (store_of / dofs_of / set_param) and its RVAs follow the Modmee Character
//! Editor source (GPL-3.0-or-later, Modmee/modmee-character-editor), credited there to KLVS and
//! Z-ROX (`zrox-layout` bodyshape.rs). Game build 1.0.2.1.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};

use super::{log, mem};

const RVA_ENTITY_FROM_ID: usize = 0x04D9_FA40;
const ENTITY_FROM_ID_PROLOGUE: &[u8] = &[
    0x48, 0x83, 0xec, 0x28, 0xe8, 0x17, 0x00, 0x00, 0x00, 0x48, 0x85, 0xc0, 0x74, 0x09, 0x48, 0x8b,
];
const RVA_SET_FLOAT_PARAM: usize = 0x04F9_5310;
const SET_FLOAT_PARAM_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xec, 0x58,
];
const RVA_TYPE3: usize = 0x0ABC_3B18;
const RVA_TYPE1: usize = 0x099A_9FE8;
const RVA_TYPE2: usize = 0x0A95_DF30;
const DOF_BODY: u32 = 0x2DEE_FADD;

/// Body controls of our previous Modmee profile ("Modmee profile 2"): the curvier body.
const PRESET: [(u32, f32); 14] = [
    (0x0978_bf99, 0.40), // Hips fat: more
    (0x9e37_dc2e, 0.10), // Thighs muscle
    (0x2267_feeb, 0.85), // Butt muscle
    (0x4c92_b04a, 0.40), // Calves fat: more
    (0x377b_0101, 0.25), // Breasts: bigger
    (0x5a50_2ae2, 0.35), // Butt size
    (0x6c83_d62b, 0.10), // Hip width
    (0x8a7d_0c78, 0.10), // Breasts: round and high-set
    (0x798a_a11f, 0.10), // Calves muscle
    (0x9b89_a2b0, 1.00), // Chest: lower
    (0xf9bc_636e, 1.02), // Breasts: higher
    (0xa64a_2b22, 0.25), // Hips: higher
    (0xb65f_7951, 0.30), // Butt fat: more
    (0x525a_6395, 0.40), // Thighs fat: more
];

/// Muscle/weight channels also owned by `mandy_muscle` (when it is active, it sets them). 
const DYNAMIC_IDS: [u32; 7] = [
    0x0978_bf99, 0x9e37_dc2e, 0x2267_feeb, 0x4c92_b04a, 0x798a_a11f, 0xb65f_7951, 0x525a_6395,
];

static BASE: AtomicUsize = AtomicUsize::new(0);
static SITES_OK: AtomicBool = AtomicBool::new(false);
static LAST_POLL_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PED: AtomicUsize = AtomicUsize::new(0);
static SET_LOGS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    let ok = site_ok(base, RVA_ENTITY_FROM_ID, ENTITY_FROM_ID_PROLOGUE)
        && site_ok(base, RVA_SET_FLOAT_PARAM, SET_FLOAT_PARAM_PROLOGUE);
    SITES_OK.store(ok, Ordering::Release);
    log::line(format_args!(
        "body_preset: {} body controls preset, sites {}",
        PRESET.len(),
        if ok { "checked" } else { "NOT matched (preset idle)" }
    ));
}

fn site_ok(base: usize, rva: usize, prologue: &[u8]) -> bool {
    let mut buf = [0u8; 32];
    let n = prologue.len().min(buf.len());
    mem::bytes(base + rva, &mut buf[..n]) && &buf[..n] == prologue
}

#[inline]
fn entity_from_id(base: usize, id: u32) -> usize {
    let f: unsafe extern "system" fn(u32) -> usize =
        unsafe { std::mem::transmute(base + RVA_ENTITY_FROM_ID) };
    unsafe { f(id) }
}

#[inline]
fn set_float_param(base: usize, store: usize, id: u32, value: f32) {
    let f: unsafe extern "system" fn(usize, u32, f32) =
        unsafe { std::mem::transmute(base + RVA_SET_FLOAT_PARAM) };
    unsafe { f(store, id, value) }
}

fn slot_of(obj: usize, t: usize) -> usize {
    for k in 0..6 {
        let Some(s) = mem::u8(obj + 0x18 + t * 6 + k) else {
            return 0;
        };
        if s != 0x1E {
            return mem::u64(obj + 0xA0 + (s as usize) * 8)
                .map(|v| v as usize)
                .unwrap_or(0);
        }
    }
    0
}

/// The ped's "body controls" store (Modmee `store_of`).
fn store_of(base: usize, ped: usize) -> Option<usize> {
    if ped < 0x1_0000 {
        return None;
    }
    let eid = mem::u32(ped + 0x9C)?;
    let ent = entity_from_id(base, eid);
    if ent < 0x1_0000 {
        return None;
    }
    let t3 = mem::u8(base + RVA_TYPE3)? as usize;
    let t1 = mem::u8(base + RVA_TYPE1)? as usize;
    let t2 = mem::u8(base + RVA_TYPE2)? as usize;
    let x = slot_of(ent, t3);
    if x == 0 {
        return None;
    }
    let obj = mem::u64(x + 8)? as usize;
    if obj == 0 {
        return None;
    }
    let a = slot_of(obj, t1);
    if a == 0 {
        return None;
    }
    let c = mem::u64(a + 0x18)? as usize;
    if c == 0 {
        return None;
    }
    let i = mem::u8(c + 0xC0 + t2)?;
    if i == 0xFF {
        return None;
    }
    let s = mem::u64(c + 0x10 + (i as usize) * 8)? as usize;
    if s == 0 { None } else { Some(s) }
}

/// `(control id, value)` for the body (DOF_BODY) controls of the store (Modmee `dofs_of`).
fn dof_values(s: usize) -> Vec<(u32, f32)> {
    let mut out = Vec::new();
    let Some(list) = mem::u64(s + 0x20).map(|v| v as usize) else {
        return out;
    };
    let Some(n) = mem::u32(s + 0x50) else {
        return out;
    };
    if list < 0x1_0000 || n == 0 || n > 50_000 {
        return out;
    }
    let frame = mem::u64(s + 0x68).unwrap_or(0) as usize;
    if frame < 0x1_0000 {
        return out;
    }
    for k in 0..n as usize {
        let Some(id) = mem::u32(list + k * 12) else { break };
        let Some(ty) = mem::u32(list + k * 12 + 4) else { break };
        let Some(slot) = mem::read::<u16>(list + k * 12 + 0xA) else { break };
        if ty != DOF_BODY {
            continue;
        }
        if let Some(v) = mem::read::<f32>(frame + (slot as usize) * 4) {
            if v.is_finite() {
                out.push((id, v));
            }
        }
    }
    out
}

/// Compares the ped's body controls with the preset and writes back any that differ.
/// Returns `(set, found)`. Callable from the bodyshape re-apply hook (no throttle).
pub fn apply_ped(ped: usize) -> (usize, usize) {
    if !SITES_OK.load(Ordering::Acquire) {
        return (0, 0);
    }
    if ped < 0x1_0000 || !crate::mandy_swap::on_lucias_model(ped) {
        return (0, 0);
    }
    let base = BASE.load(Ordering::Relaxed);
    let Some(s) = store_of(base, ped) else {
        return (0, 0);
    };
    let cur = dof_values(s);
    if cur.is_empty() {
        return (0, 0);
    }
    let muscle_on = crate::mandy_muscle::controlling();
    let mut set = 0usize;
    let mut found = 0usize;
    for &(id, want) in &PRESET {
        if muscle_on && DYNAMIC_IDS.contains(&id) {
            continue;
        }
        if let Some(&(_, v)) = cur.iter().find(|(i, _)| *i == id) {
            found += 1;
            if (v - want).abs() > 0.002 {
                set_float_param(base, s, id, want);
                set += 1;
                if SET_LOGS.fetch_add(1, Ordering::Relaxed) < 40 {
                    log::line(format_args!(
                        "body_preset: id={id:08x} was={v:.4} -> {want:.4} ped={ped:#x}"
                    ));
                }
            }
        }
    }
    (set, found)
}

/// Polls the played ped once a second and re-applies our preset body controls when they differ.
pub fn tick(now: u64) {
    if now.saturating_sub(LAST_POLL_MS.load(Ordering::Relaxed)) < 1000 {
        return;
    }
    LAST_POLL_MS.store(now, Ordering::Relaxed);
    let Some(ped) = crate::mandy_swap::player_ped() else {
        return;
    };
    let (set, found) = apply_ped(ped);
    let ped_changed = LAST_PED.swap(ped, Ordering::Relaxed) != ped;
    if set > 0 || ped_changed {
        log::line(format_args!(
            "body_preset: ped={ped:#x} set={set} found={found}/{}",
            PRESET.len()
        ));
    }
}
