//! Native dynamic workout muscle + bodyweight scaling for Mandy (game build 1.0.2.1).
//!
//! Architecture (verified via Ghidra decompilation of `game_scarlett_master.exe` + `anim.rpf` +
//! `packs.rpf` + `expr_psin.bin` + live runtime telemetry):
//! - Protagonist workout muscle & bodyweight both live in `CPedAttributeComponent` (component
//!   slot `8` in `RVA_COMP_TABLE` / `RVA_COMP_POOL` `+0x80`/`+0x88`, matching `0x1408641a0`):
//!   - Slot `0x1D` (`29`, `MUSCLE` = `0xba36579a`, `min=0, def=0, max=100`)
//!   - Slot `0x0E` (`14`, `BODYWEIGHT` = `0x0e1fe309`, `min=0, def=40, max=100`)
//!   Each attribute entry holds `+0x18` = rank, `+0x20` = min_rank, `+0x24` = default_rank,
//!   `+0x28` = max_rank, `+0x2C` = xp, and `*(*(attr + 0x10) + 0x10)` = rank XP threshold table.
//! - Stock Lucia uses whole-body `bodyshapeoverride` (`0x1e047664`) presets that bake her entire
//!   body shape (breasts, hips, weight, muscle) into one override. Copying those onto Mandy would
//!   overwrite Mandy's body.
//! - Instead, we preserve Mandy's own curvy baseline (`0xd915aece`: `GCBreasts 0.4`,
//!   `gcweightbutt +0.2`, `gcweighthip +0.2`, `gcweightthigh +0.4`, `gcweightcalf +0.2`) at
//!   default `bodyweight = 40` (`w = 0.0`), and:
//!   1. Scale all 12 orthogonal `gcmuscle*` expression floats (`0x144F82240`, namespace `0x833288fb`)
//!      and their 12 female Shapes rig inputs (`0x144F95310`, verified 12/12 in `LOD0/2/3_Body_Shapes_Female`).
//!   2. Scale all 12 `gcweight*` expression floats AND both their positive (`pos_rig`) and negative
//!      (`neg_rig`) female Shapes rig inputs by Lucia's exact base-game Lean/Average/Heavy/Overweight
//!      deltas ON TOP OF Mandy's curvy baseline (keeping `GCBreasts 0.4` untouched).
//!   3. Swap Mandy's `bodyuppers`/`bodylowers` `0x31266ed5` normal/cavity maps via `0x143E495E0`
//!      among Baseline Mandy (`0x0edc2fe7`), Athletic (`0xad22b2c5`), Lucia Max Muscle Abs (`0xb81fa1e0`),
//!      and Heavy female (`0x452795e0`) based on live `(muscle, weight)`.
//! - Hooked on `0x141182D30` (post-apply bodyshape rebuild) AND polled on the script thread whenever
//!   `MUSCLE` or `BODYWEIGHT` changes, so physique persists across every outfit/wardrobe/undress change
//!   and stays synced onto cutscene/mirror Mandy peds from `player_ped()`.

use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use super::{log, mem};

// Verified RVAs (game build 1.0.2.1).
const RVA_APPLY_BODYSHAPE: usize = 0x0118_2D30;
/// First 16 bytes of `0x141182D30`:
/// `push r14; push rsi; push rdi; push rbx; sub rsp, 0x28; cmp dword ptr [rcx+0x160], 0` (0 RIP-rel).
const APPLY_BODYSHAPE_PROLOGUE: &[u8] = &[
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x83, 0xB9, 0x60, 0x01, 0x00, 0x00, 0x00,
];

/// Sole caller `0x142790733` (`FUN_142790680`): resolves the 4-texture `0x31266ed5` bodytype
/// normal/cavity map set `(b4932687, cca891ec, 05d6bb54, 677df1b8)` for `bodyuppers` / `bodylowers`.
/// First 17 bytes of `0x143E495E0`:
/// `push r14; push rsi; push rdi; push rbx; sub rsp, 0x28; mov edi, ecx; mov ebx, r9d; mov esi, r8d`
/// (0 RIP-rel instructions).
const RVA_LOOKUP_FLEX31266: usize = 0x03E4_95E0;
const LOOKUP_FLEX31266_PROLOGUE: &[u8] = &[
    0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x28, 0x89, 0xCF, 0x44, 0x89, 0xCB, 0x44, 0x89,
    0xC6,
];

const MANDY_BODYUPPERS: u32 = 0x2E98_3408; // Evelyn Andrews bodyuppers
const MANDY_BODYLOWERS: u32 = 0x26ED_03A6; // Evelyn Andrews bodylowers

const TIER_BASELINE: u32 = 0;
const TIER_ATHLETIC: u32 = 1;
const TIER_MAX_MUSCLE: u32 = 2;
const TIER_HEAVY: u32 = 3;

/// Exact 40-byte PSO `0x31266ed5` layout verified from `packs.rpf@387e010.bin` schema and
/// `0x142790680` lines 47窶・4 (which only reads `+0x08`, `+0x10`, `+0x18`, `+0x20`).
#[repr(C)]
struct FlexTex31266 {
    vtable: u64,
    b4932687: u64,  // +0x08: shared pose/flex wrinkle normal (slot 0x92)
    cca891ec: u64,  // +0x10: bodytype sculpted normal map (abs/obliques/heavy, slot 0x91)
    d5d6bb54: u64,  // +0x18: matching bodytype cavity/mask map (slot 0x93)
    d677df1b8: u64, // +0x20: shared micro-detail/pore normal (slot 0x94)
}

/// native in-game female athletic/toned (`0xad22b2c5`), Lucia Max Muscle abs (`0xb81fa1e0`),
/// and Heavy/Overweight (`0x452795e0`) `0x31266ed5` sets, verified from `packs.rpf@63b7010.bin`
/// (`0x492eee75`, `0x07d27af3`) and decoded BC5 normal maps in `ttdb_peds_0_3..3_3.ttpf`.
/// Preserves Mandy's diffuse/areolas 100%.
static UPPER_ATHLETIC: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x3639_210E_AB79_1B13,
    cca891ec: 0x8A91_A429_84FC_FC70,
    d5d6bb54: 0xEE17_934D_D460_4B17,
    d677df1b8: 0x9D6B_09AC_E2D8_6289,
};
static UPPER_MAX_MUSCLE: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x3639_210E_AB79_1B13,
    cca891ec: 0xC52E_C15A_883B_DFC3,
    d5d6bb54: 0x5135_FFD9_A126_C9A8,
    d677df1b8: 0x9D6B_09AC_E2D8_6289,
};
static UPPER_HEAVY: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x3639_210E_AB79_1B13,
    cca891ec: 0x567B_4B5E_7D3D_356A,
    d5d6bb54: 0x3447_79A1_D243_14FD,
    d677df1b8: 0x9D6B_09AC_E2D8_6289,
};
static LOWER_ATHLETIC: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x36B1_9C78_29A1_5CFD,
    cca891ec: 0xACF8_EA52_F8C9_2050,
    d5d6bb54: 0xE8AE_2703_0C87_2FF3,
    d677df1b8: 0xB7A8_92D9_4937_FDF0,
};
static LOWER_MAX_MUSCLE: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x36B1_9C78_29A1_5CFD,
    cca891ec: 0x8286_C5E8_E51B_7F6A,
    d5d6bb54: 0x1F70_802F_69D9_CDB3,
    d677df1b8: 0xB7A8_92D9_4937_FDF0,
};
static LOWER_HEAVY: FlexTex31266 = FlexTex31266 {
    vtable: 0,
    b4932687: 0x36B1_9C78_29A1_5CFD,
    cca891ec: 0x7D26_0222_9C5E_A1F3,
    d5d6bb54: 0x6AD9_3594_BC3B_8F3A,
    d677df1b8: 0xB7A8_92D9_4937_FDF0,
};

// Component pool globals (verified in `0x1408641a0`).
const RVA_COMP_MUL: usize = 0x0ABB_EECC;
const RVA_COMP_TABLE: usize = 0x0ABB_EED8;
const RVA_COMP_POOL: usize = 0x0ABB_EEE8;
const ATTR_WEIGHT_IDX: usize = 0x0E; // 14 == BODYWEIGHT (0x0e1fe309, min=0, def=40, max=100)
const ATTR_MUSCLE_IDX: usize = 0x1D; // 29 == MUSCLE     (0xba36579a, min=0, def=0,  max=100)

// Entity component table & expression/rig setters (verified in `0x141183650`, `0x144d9fa40`,
// `0x144db7870`, `0x144f82240`, `0x144f95310`).
const RVA_GET_ENT_TBL: usize = 0x04D9_FA40;
const RVA_EXPR_COMP_IDX: usize = 0x0ABC_3B18;
const RVA_RIG_PARENT_IDX: usize = 0x099A_9FE8;
const RVA_RIG_COMP_IDX: usize = 0x0A95_DF30;
const RVA_SET_EXPR_FLOAT: usize = 0x04F8_2240;
const RVA_SET_RIG_FLOAT: usize = 0x04F9_5310;

const NS_BODY_EXPR: u64 = 0x8332_88FB;

/// Exact 12 orthogonal muscle channels: `(expr_hash, rig_hash, mandy_stock_baseline)`.
/// Verified 1:1 from `expr_psin.bin` and confirmed 12/12 in `LOD0/2/3_Body_Shapes_Female`.
const MUSCLE_CHANNELS: [(u32, u32, f32); 12] = [
    (0x9ce1_3ca4, 0x083e_8443, 0.0), // gcmuscleback
    (0x9e38_a73e, 0x860a_629a, 0.0), // gcmusclebelly
    (0x1342_f586, 0x2267_feeb, 0.85), // gcmusclebutt (Evelyn preset 0.85 -> scales to 1.0)
    (0x38e8_3680, 0x798a_a11f, 0.1), // gcmusclecalf (Evelyn preset 0.1 -> scales to 1.0)
    (0xacc9_e540, 0xf8ca_1901, 0.0), // gcmusclechest
    (0x10e5_dba7, 0x33c4_e1ea, 0.0), // gcmuscleforearm
    (0x2bae_83f2, 0xfc1a_aed3, 0.0), // gcmusclehip
    (0x020f_bae0, 0x3f08_8cd7, 0.0), // gcmusclemuffin
    (0xaf12_3d68, 0x97d1_11cf, 0.0), // gcmuscleneck
    (0xf499_2b1f, 0xab82_da7b, 0.0), // gcmuscleshoulder
    (0x5e04_6bf7, 0x9e37_dc2e, 0.1), // gcmusclethigh (Evelyn preset 0.1 -> scales to 1.0)
    (0x7f76_781d, 0x3765_7a6b, 0.0), // gcmuscleupperarm
];

/// Exact 12 weight channels: `(expr_hash, pos_rig_hash, neg_rig_hash, mandy_base, lucia_heavy_delta, lean_delta)`.
/// Verified 12/12 in `expr_psin.bin` and Lucia's base-game `packs.rpf` presets:
/// - `mandy_base`: Mandy stock preset `0xd915aece` (`butt=0.2, hip=0.2, thigh=0.4, calf=0.2`)
/// - `lucia_heavy_delta`: exact `Lucia Overweight (0x29a6278b) - Lucia Average (0x9d40f390)`
/// - `lean_delta`: pulls toward Lucia Lean (`0xedec524e`, `-0.20`) while preserving Mandy's curves.
const WEIGHT_CHANNELS: [(u32, u32, u32, f32, f32, f32); 12] = [
    (0x8d9f_6acf, 0x722b_3991, 0xe794_22cf, 0.00, 0.25, -0.20), // gcweightback
    (0x3ce4_43f0, 0xefc8_58c0, 0x74a5_940e, 0.00, 0.30, -0.20), // gcweightbelly
    (0x7d60_5fdc, 0xb65f_7951, 0x1d70_bfc2, 0.30, 0.30, -0.20), // gcweightbutt (Evelyn preset 0.30)
    (0x04c1_466f, 0x4c92_b04a, 0xb392_5c52, 0.40, 0.35, -0.20), // gcweightcalf (Evelyn preset 0.40)
    (0x4c36_e931, 0xfbc1_8785, 0x4716_4eb7, 0.20, 0.24, -0.20), // gcweightchest (Evelyn preset 0.20)
    (0xd58e_f471, 0x7e5f_130b, 0x49c5_ac98, 0.00, 0.25, -0.20), // gcweightforearm
    (0x15d0_a4a8, 0x0978_bf99, 0x596b_89f1, 0.40, 0.30, -0.20), // gcweighthip (Evelyn preset 0.40)
    (0xde96_eab6, 0xb0c8_1e7f, 0x9ffe_c641, 0.00, 0.30, -0.20), // gcweightmuffin
    (0x9ced_fc34, 0x3346_33c1, 0xefc4_dbff, 0.00, 0.30, -0.20), // gcweightneck
    (0x4fa3_7eea, 0x6d82_64ca, 0xfb03_9566, 0.00, 0.25, -0.20), // gcweightshoulder
    (0x8ab1_6cde, 0x525a_6395, 0x7636_ca63, 0.40, 0.25, -0.25), // gcweightthigh (Evelyn preset 0.40)
    (0x488a_afc9, 0xc8a4_1369, 0x5a70_29e5, 0.00, 0.25, -0.20), // gcweightupperarm
];

static BASE: AtomicUsize = AtomicUsize::new(0);
static ORIG_APPLY_BODYSHAPE: AtomicUsize = AtomicUsize::new(0);
static ORIG_LOOKUP_FLEX31266: AtomicUsize = AtomicUsize::new(0);

static LAST_POLL_MS: AtomicU64 = AtomicU64::new(0);
static LAST_PLAYER_PED: AtomicUsize = AtomicUsize::new(0);
static LAST_MUSCLE_XP: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_MUSCLE_RANK: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_WEIGHT_XP: AtomicI32 = AtomicI32::new(i32::MIN);
static LAST_WEIGHT_RANK: AtomicI32 = AtomicI32::new(i32::MIN);
static CACHED_T_BITS: AtomicU32 = AtomicU32::new(0); // f32::to_bits(0.0)
static CACHED_W_BITS: AtomicU32 = AtomicU32::new(0); // f32::to_bits(0.0)
/// Desired body normal-map tier: 0 = Baseline, 1 = Athletic, 2 = Max Muscle Abs, 3 = Heavy.
static DESIRED_NORMAL_TIER: AtomicU32 = AtomicU32::new(TIER_BASELINE);
/// Last tier committed via composer refresh (`u32::MAX` = not yet synced this session).
static APPLIED_NORMAL_TIER: AtomicU32 = AtomicU32::new(u32::MAX);
static LOG_COUNT: AtomicU32 = AtomicU32::new(0);
/// True once the module has written its 24 muscle/weight channels (the body-preset skips those ids).
static CONTROL_OK: AtomicBool = AtomicBool::new(false);

pub fn controlling() -> bool {
    CONTROL_OK.load(Ordering::Acquire)
}
static FLEX_LOG_COUNT: AtomicU32 = AtomicU32::new(0);

#[inline]
fn normal_tier_for(muscle_t: f32, weight_w: f32) -> u32 {
    if weight_w >= 0.70 {
        if muscle_t >= 0.70 {
            TIER_ATHLETIC
        } else {
            TIER_HEAVY
        }
    } else if muscle_t >= 0.70 {
        TIER_MAX_MUSCLE
    } else if muscle_t >= 0.35 {
        TIER_ATHLETIC
    } else {
        TIER_BASELINE
    }
}

#[derive(Clone, Copy)]
struct AttrStat {
    xp: i32,
    rank: i32,
    min_rank: i32,
    def_rank: i32,
    max_rank: i32,
    min_xp: i32,
    def_xp: i32,
    max_xp: i32,
    has_xp_table: bool,
}

impl AttrStat {
    /// Linear `0.0..=1.0` normalization (for `MUSCLE`: `min..max`).
    fn norm_01(&self) -> f32 {
        if self.has_xp_table && self.max_xp > self.min_xp {
            let num = i64::from(self.xp) - i64::from(self.min_xp);
            let den = i64::from(self.max_xp) - i64::from(self.min_xp);
            (num as f32 / den as f32).clamp(0.0, 1.0)
        } else if self.max_rank > self.min_rank {
            let num = i64::from(self.rank) - i64::from(self.min_rank);
            let den = i64::from(self.max_rank) - i64::from(self.min_rank);
            (num as f32 / den as f32).clamp(0.0, 1.0)
        } else {
            0.0
        }
    }

    /// Piecewise-linear `-1.0..=+1.0` normalization centered at `def_rank` (`40` -> `0.0` =
    /// Mandy's natural curvy baseline; `100` -> `+1.0` = full Lucia-scaled overweight; `0` -> `-1.0` = lean).
    fn norm_centered(&self) -> f32 {
        if self.has_xp_table && self.max_xp > self.min_xp {
            let (cur, lo, mid, hi) = (
                i64::from(self.xp),
                i64::from(self.min_xp),
                i64::from(self.def_xp),
                i64::from(self.max_xp),
            );
            if cur >= mid && hi > mid {
                ((cur - mid) as f32 / (hi - mid) as f32).clamp(0.0, 1.0)
            } else if cur < mid && mid > lo {
                -(((mid - cur) as f32 / (mid - lo) as f32).clamp(0.0, 1.0))
            } else {
                0.0
            }
        } else {
            let (cur, lo, mid, hi) = (
                i64::from(self.rank),
                i64::from(self.min_rank),
                i64::from(self.def_rank),
                i64::from(self.max_rank),
            );
            if cur >= mid && hi > mid {
                ((cur - mid) as f32 / (hi - mid) as f32).clamp(0.0, 1.0)
            } else if cur < mid && mid > lo {
                -(((mid - cur) as f32 / (mid - lo) as f32).clamp(0.0, 1.0))
            } else {
                0.0
            }
        }
    }
}

fn ped_attr_comp(ped: usize) -> Option<usize> {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 || ped < 0x1_0000 {
        return None;
    }
    let handle = mem::read::<u32>(ped + 0x9C)?;
    if (handle & 0x3E_0000) != 0x6_0000 {
        return None;
    }
    let mul = mem::read::<u32>(b + RVA_COMP_MUL)?;
    let table = mem::read::<usize>(b + RVA_COMP_TABLE)?;
    let pool = mem::read::<usize>(b + RVA_COMP_POOL)?;
    if table < 0x1_0000 || pool < 0x1_0000 {
        return None;
    }
    // Exact slot +8 lookup from `0x1408641a0`.
    let idx = ((handle & 0x1_FFFF).wrapping_mul(mul)).wrapping_add(8) as usize;
    let entry = mem::read::<u16>(table + idx * 2).filter(|&e| e != 0xFFFF)?;
    let stride = mem::read::<u64>(pool + 0x88)?;
    let first = mem::read::<u64>(pool + 0x80)?;
    let attr_comp = (entry as u64).wrapping_mul(stride).wrapping_add(first) as usize;
    (attr_comp >= 0x1_0000).then_some(attr_comp)
}

/// Pure read-only inspection of a `CPedAttributeComponent` slot (`ATTR_MUSCLE_IDX` or `ATTR_WEIGHT_IDX`).
fn read_ped_attr(ped: usize, slot_idx: usize) -> Option<AttrStat> {
    let attr_comp = ped_attr_comp(ped)?;
    let attr = mem::read::<usize>(attr_comp + 0x30 + slot_idx * 8).filter(|&p| p >= 0x1_0000)?;
    // Verified in `0x1418af670` and live memory: `min_rank` can be `-1` (0xFFFF_FFFF) and is
    // clamped to `>= 0` before indexing the threshold table; `max_rank` is `100`.
    let rank = mem::read::<i32>(attr + 0x18)?;
    let min_rank = mem::read::<i32>(attr + 0x20)?.max(0);
    let max_rank = mem::read::<i32>(attr + 0x28)?.max(min_rank);
    let def_rank = mem::read::<i32>(attr + 0x24)?.clamp(min_rank, max_rank);
    let xp = mem::read::<i32>(attr + 0x2C)?;

    let mut min_xp = 0i32;
    let mut def_xp = 0i32;
    let mut max_xp = 0i32;
    let mut has_xp_table = false;

    if let Some(meta) = mem::read::<usize>(attr + 0x10).filter(|&p| p >= 0x1_0000) {
        if let Some(tbl) = mem::read::<usize>(meta + 0x10).filter(|&p| p >= 0x1_0000) {
            let count = mem::read::<u16>(tbl + 0x10).unwrap_or(0) as usize;
            let arr = mem::read::<usize>(tbl + 0x08).unwrap_or(0);
            if count > 0 && arr >= 0x1_0000 {
                let lo = (min_rank as usize).min(count - 1);
                let mid = (def_rank as usize).min(count - 1);
                let hi = (max_rank as usize).min(count - 1);
                if let (Some(lo_xp), Some(mid_xp), Some(hi_xp)) = (
                    mem::read::<i32>(arr + lo * 4),
                    mem::read::<i32>(arr + mid * 4),
                    mem::read::<i32>(arr + hi * 4),
                ) {
                    if hi_xp > lo_xp {
                        min_xp = lo_xp;
                        def_xp = mid_xp;
                        max_xp = hi_xp;
                        has_xp_table = true;
                    }
                }
            }
        }
    }

    Some(AttrStat { xp, rank, min_rank, def_rank, max_rank, min_xp, def_xp, max_xp, has_xp_table })
}

/// Bounded 6-slot scan matching `0x141183650` / `0x144db7870` (never loops infinitely).
fn lookup_ent_component(ent_tbl: usize, comp_idx_byte: u8) -> Option<usize> {
    let base_off = 0x18 + (comp_idx_byte as usize) * 6;
    for k in 0..6 {
        let slot = mem::read::<u8>(ent_tbl + base_off + k)?;
        if slot != 0x1E {
            return mem::read::<usize>(ent_tbl + 0xA0 + (slot as usize) * 8).filter(|&p| p >= 0x1_0000);
        }
    }
    None
}

/// Writes Mandy's 12 orthogonal `gcmuscle*` channels (`t in 0.0..=1.0`) AND 12 `gcweight*`
/// channels (`w in -1.0..=1.0`, relative to Mandy's curvy baseline `0xd915aece` using Lucia's
/// native base-game Lean/Average/Heavy/Overweight deltas) to both the expression store
/// (`0x833288fb`) and the female Shapes rig (`0x2deefadd`, clearing the opposite pos/neg rig).
/// Leaves `GCBreasts` (`0.4`) 100% untouched.
fn write_physique_channels(ped: usize, t: f32, w: f32) -> (bool, bool) {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 || ped < 0x1_0000 {
        return (false, false);
    }
    let Some(ped_handle) = mem::read::<u32>(ped + 0x9C) else {
        return (false, false);
    };
    let get_ent_tbl: unsafe extern "system" fn(u32) -> usize =
        unsafe { std::mem::transmute(b + RVA_GET_ENT_TBL) };
    let ent_tbl = unsafe { get_ent_tbl(ped_handle) };
    if ent_tbl < 0x1_0000 {
        return (false, false);
    }

    let t = t.clamp(0.0, 1.0);
    let w = w.clamp(-1.0, 1.0);
    let mut expr_ok = false;
    let mut rig_ok = false;

    // 1. Expression store (`expr_comp + 0xA8`, `0x144F82240(store, (ns<<32)|hash, f32, 2)`).
    if let Some(idx) = mem::read::<u8>(b + RVA_EXPR_COMP_IDX) {
        if let Some(expr_comp) = lookup_ent_component(ent_tbl, idx) {
            let set_expr: unsafe extern "system" fn(usize, u64, f32, u32) =
                unsafe { std::mem::transmute(b + RVA_SET_EXPR_FLOAT) };
            let store = expr_comp + 0xA8;
            for &(expr_hash, _, base_val) in &MUSCLE_CHANNELS {
                let val = base_val + (1.0 - base_val) * t;
                let key64 = (NS_BODY_EXPR << 32) | u64::from(expr_hash);
                unsafe { set_expr(store, key64, val, 2) };
            }
            for &(expr_hash, _, _, base_val, heavy_delta, lean_delta) in &WEIGHT_CHANNELS {
                let val = if w >= 0.0 {
                    (base_val + heavy_delta * w).clamp(-1.0, 1.0)
                } else {
                    (base_val + lean_delta * (-w)).clamp(-1.0, 1.0)
                };
                let key64 = (NS_BODY_EXPR << 32) | u64::from(expr_hash);
                unsafe { set_expr(store, key64, val, 2) };
            }
            expr_ok = true;
        }
    }

    // 2. Female Shapes rig inputs (`0x144F95310(rig_comp, rig_hash, f32)`).
    if let (Some(p_idx), Some(r_idx)) = (
        mem::read::<u8>(b + RVA_RIG_PARENT_IDX),
        mem::read::<u8>(b + RVA_RIG_COMP_IDX),
    ) {
        if let Some(parent_comp) = lookup_ent_component(ent_tbl, p_idx) {
            if let Some(rig_holder) = mem::read::<usize>(parent_comp + 0x18).filter(|&p| p >= 0x1_0000) {
                if let Some(u) = mem::read::<u8>(rig_holder + 0xC0 + r_idx as usize).filter(|&u| u != 0xFF) {
                    if let Some(rig_comp) = mem::read::<usize>(rig_holder + 0x10 + (u as usize) * 8).filter(|&p| p >= 0x1_0000) {
                        let set_rig: unsafe extern "system" fn(usize, u32, f32) =
                            unsafe { std::mem::transmute(b + RVA_SET_RIG_FLOAT) };
                        for &(_, rig_hash, base_val) in &MUSCLE_CHANNELS {
                            let val = base_val + (1.0 - base_val) * t;
                            unsafe { set_rig(rig_comp, rig_hash, val) };
                        }
                        for &(_, pos_rig, neg_rig, base_val, heavy_delta, lean_delta) in &WEIGHT_CHANNELS {
                            let val = if w >= 0.0 {
                                (base_val + heavy_delta * w).clamp(-1.0, 1.0)
                            } else {
                                (base_val + lean_delta * (-w)).clamp(-1.0, 1.0)
                            };
                            if val >= 0.0 {
                                unsafe { set_rig(rig_comp, pos_rig, val) };
                                unsafe { set_rig(rig_comp, neg_rig, 0.0) };
                            } else {
                                unsafe { set_rig(rig_comp, pos_rig, 0.0) };
                                unsafe { set_rig(rig_comp, neg_rig, -val) };
                            }
                        }
                        rig_ok = true;
                    }
                }
            }
        }
    }

    (expr_ok, rig_ok)
}

/// Applies live `(muscle, weight)` to `ped`. For non-player cutscene/mirror `LUCIA_MODEL` peds,
/// always reads live stats from `player_ped()` (falling back to cached values) and NEVER clobbers
/// `CACHED_T_BITS`, `CACHED_W_BITS`, or `DESIRED_NORMAL_TIER`.
fn apply_for_mandy_ped(ped: usize, reason: &str) {
    let player = crate::mandy_swap::player_ped();
    let is_player = player == Some(ped);
    let stat_src = if is_player {
        ped
    } else if let Some(p) = player.filter(|&p| crate::mandy_swap::on_lucias_model(p)) {
        p
    } else {
        ped
    };

    let m_stat = read_ped_attr(stat_src, ATTR_MUSCLE_IDX);
    let w_stat = read_ped_attr(stat_src, ATTR_WEIGHT_IDX);

    let t = if let Some(s) = m_stat {
        let v = s.norm_01();
        if is_player {
            CACHED_T_BITS.store(v.to_bits(), Ordering::Relaxed);
        }
        v
    } else {
        f32::from_bits(CACHED_T_BITS.load(Ordering::Relaxed))
    };

    let w = if let Some(s) = w_stat {
        let v = s.norm_centered();
        if is_player {
            CACHED_W_BITS.store(v.to_bits(), Ordering::Relaxed);
        }
        v
    } else {
        f32::from_bits(CACHED_W_BITS.load(Ordering::Relaxed))
    };

    let tier = normal_tier_for(t, w);
    if is_player {
        DESIRED_NORMAL_TIER.store(tier, Ordering::Release);
    }

    let (expr_ok, rig_ok) = write_physique_channels(ped, t, w);
    if expr_ok || rig_ok {
        CONTROL_OK.store(true, Ordering::Release);
    }

    if reason != "rebuild" || LOG_COUNT.fetch_add(1, Ordering::Relaxed) < 40 {
        log::line(format_args!(
            "mandy_muscle [{reason}]: ped={ped:#x} is_player={is_player} t={t:.3} w={w:+.3} tier={tier} expr={expr_ok} rig={rig_ok}"
        ));
    }
}

/// Hook on `0x143E495E0(variant, piece_id, bodytype_tag, store)`: swaps Mandy's `bodyuppers`
/// (`0x806B_7D17`) and `bodylowers` (`0x2D33_8191`) `0x31266ed5` normal/cavity set to Lucia's
/// native athletic (`0xad22b2c5`), Max Muscle abs (`0xb81fa1e0`), or Heavy (`0x452795e0`) maps
/// based on live `(muscle, weight)` tier.
unsafe extern "system" fn hook_lookup_flex31266(
    variant: u32,
    piece_id: u32,
    bodytype_tag: u32,
    store: u32,
) -> usize {
    type Orig = unsafe extern "system" fn(u32, u32, u32, u32) -> usize;
    let orig: Orig = unsafe { std::mem::transmute(ORIG_LOOKUP_FLEX31266.load(Ordering::Acquire)) };
    let res = unsafe { orig(variant, piece_id, bodytype_tag, store) };
    if res == 0 {
        return 0;
    }
    if piece_id != MANDY_BODYUPPERS && piece_id != MANDY_BODYLOWERS {
        return res;
    }
    let tier = DESIRED_NORMAL_TIER.load(Ordering::Acquire);
    let out: *const FlexTex31266 = match (piece_id, tier) {
        (MANDY_BODYUPPERS, TIER_ATHLETIC) => &UPPER_ATHLETIC,
        (MANDY_BODYUPPERS, TIER_MAX_MUSCLE) => &UPPER_MAX_MUSCLE,
        (MANDY_BODYUPPERS, TIER_HEAVY) => &UPPER_HEAVY,
        (MANDY_BODYLOWERS, TIER_ATHLETIC) => &LOWER_ATHLETIC,
        (MANDY_BODYLOWERS, TIER_MAX_MUSCLE) => &LOWER_MAX_MUSCLE,
        (MANDY_BODYLOWERS, TIER_HEAVY) => &LOWER_HEAVY,
        _ => return res,
    };
    if FLEX_LOG_COUNT.fetch_add(1, Ordering::Relaxed) < 80 {
        let f = unsafe { &*out };
        log::line(format_args!(
            "mandy_muscle [flex31266]: piece={piece_id:#010x} tag={bodytype_tag:#010x} -> tier={tier} cca8={:#018x} mask={:#018x}",
            f.cca891ec, f.d5d6bb54
        ));
    }
    out as usize
}

/// Triggers a clean single-piece composer refresh on `MANDY_BODYUPPERS` so `0x142790680` /
/// `0x143E495E0` re-binds the updated bodytype normal & cavity textures without touching clothes
/// or undressed slots.
fn sync_normal_tier_if_needed(ped: usize, desired: u32, reason: &str) {
    let applied = APPLIED_NORMAL_TIER.load(Ordering::Relaxed);
    if applied == desired {
        return;
    }
    // On initial spawn at baseline tier 0, Mandy already starts with stock smooth normals.
    if applied == u32::MAX && desired == TIER_BASELINE {
        APPLIED_NORMAL_TIER.store(TIER_BASELINE, Ordering::Release);
        return;
    }
    match crate::mandy_swap::apply_pieces_atomic_pub(ped, &[(MANDY_BODYUPPERS, 0, true)]) {
        Ok(()) => {
            APPLIED_NORMAL_TIER.store(desired, Ordering::Release);
            log::line(format_args!(
                "mandy_muscle [{reason}]: normal-map tier {applied} -> {desired} composer refresh Ok"
            ));
        }
        Err(code) => {
            log::line(format_args!(
                "mandy_muscle [{reason}]: normal-map tier {applied} -> {desired} refresh deferred (err={code})"
            ));
        }
    }
}

/// Post-hook on `0x141182D30(ped_cloth_comp, apply_shapes)`: lets the game apply Mandy's full
/// base body shape first, then immediately overlays her live workout muscle + weight channels.
unsafe extern "system" fn hook_apply_bodyshape(ped_cloth_comp: usize, apply_shapes: u32) {
    type Orig = unsafe extern "system" fn(usize, u32);
    let orig: Orig = unsafe { std::mem::transmute(ORIG_APPLY_BODYSHAPE.load(Ordering::Acquire)) };
    unsafe { orig(ped_cloth_comp, apply_shapes) };

    if (apply_shapes & 0xFF) == 0 || ped_cloth_comp < 0x1_0000 {
        return;
    }
    if mem::read::<u32>(ped_cloth_comp + 0x160).unwrap_or(0) == 0 {
        return;
    }
    let Some(raw_ped) = mem::read::<u64>(ped_cloth_comp + 8) else {
        return;
    };
    let ped = (raw_ped & !0xF) as usize;
    if ped < 0x1_0000 || !crate::mandy_swap::on_lucias_model(ped) {
        return;
    }
    apply_for_mandy_ped(ped, "rebuild");
    // The game just reset the body-controls to the stock shape: re-apply our body preset at once
    // (otherwise the 1 s poll fixes it a moment later, visible as the chest changing size).
    let _ = crate::body_preset::apply_ped(ped);
}

/// Called from `mandy_swap`'s script-thread tick: polls `MUSCLE` (`attr 0x1D`) and `BODYWEIGHT`
/// (`attr 0x0E`, `def=40`, `0..100`) every 250 ms and reapplies live whenever either changes.
pub fn tick(now: u64) {
    if now.saturating_sub(LAST_POLL_MS.load(Ordering::Relaxed)) < 250 {
        return;
    }
    LAST_POLL_MS.store(now, Ordering::Relaxed);

    let Some(ped) = crate::mandy_swap::player_ped() else {
        return;
    };
    if !crate::mandy_swap::on_lucias_model(ped) {
        return;
    }

    let Some(m) = read_ped_attr(ped, ATTR_MUSCLE_IDX) else {
        return;
    };
    let w_opt = read_ped_attr(ped, ATTR_WEIGHT_IDX);
    let t = m.norm_01();
    let w = w_opt.map(|s| s.norm_centered()).unwrap_or(0.0);
    let desired_tier = normal_tier_for(t, w);
    DESIRED_NORMAL_TIER.store(desired_tier, Ordering::Release);

    let ped_changed = LAST_PLAYER_PED.swap(ped, Ordering::Relaxed) != ped;
    let m_xp_changed = LAST_MUSCLE_XP.swap(m.xp, Ordering::Relaxed) != m.xp;
    let m_rank_changed = LAST_MUSCLE_RANK.swap(m.rank, Ordering::Relaxed) != m.rank;
    let (w_xp, w_rank) = w_opt.map(|s| (s.xp, s.rank)).unwrap_or((i32::MIN, i32::MIN));
    let w_xp_changed = LAST_WEIGHT_XP.swap(w_xp, Ordering::Relaxed) != w_xp;
    let w_rank_changed = LAST_WEIGHT_RANK.swap(w_rank, Ordering::Relaxed) != w_rank;

    if ped_changed || m_xp_changed || m_rank_changed || w_xp_changed || w_rank_changed {
        CACHED_T_BITS.store(t.to_bits(), Ordering::Relaxed);
        CACHED_W_BITS.store(w.to_bits(), Ordering::Relaxed);
        let (expr_ok, rig_ok) = write_physique_channels(ped, t, w);
        log::line(format_args!(
            "mandy_muscle [live-update]: ped={ped:#x} muscle={}/{} (t={t:.3}) weight={}/{} (w={w:+.3}) tier={desired_tier} expr={expr_ok} rig={rig_ok}",
            m.rank, m.xp, w_rank, w_xp
        ));
    }
    // Always ensure the active body normal-map tier is synced (handles deferred refreshes & save loads).
    sync_normal_tier_if_needed(ped, desired_tier, "live-update");
}

/// Resets cached tracking when a new session or save starts.
pub fn reset_session() {
    LAST_PLAYER_PED.store(0, Ordering::Relaxed);
    LAST_MUSCLE_XP.store(i32::MIN, Ordering::Relaxed);
    LAST_MUSCLE_RANK.store(i32::MIN, Ordering::Relaxed);
    LAST_WEIGHT_XP.store(i32::MIN, Ordering::Relaxed);
    LAST_WEIGHT_RANK.store(i32::MIN, Ordering::Relaxed);
    CACHED_T_BITS.store(0, Ordering::Relaxed);
    CACHED_W_BITS.store(0, Ordering::Relaxed);
    DESIRED_NORMAL_TIER.store(TIER_BASELINE, Ordering::Release);
    APPLIED_NORMAL_TIER.store(u32::MAX, Ordering::Release);
    LOG_COUNT.store(0, Ordering::Relaxed);
    FLEX_LOG_COUNT.store(0, Ordering::Relaxed);
}

pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    // SAFETY: runs once before any title thread starts; prologue is 16 bytes with 0 RIP-rel.
    match unsafe {
        crate::larp_loader::detour(
            base + RVA_APPLY_BODYSHAPE,
            APPLY_BODYSHAPE_PROLOGUE,
            &[],
            hook_apply_bodyshape as *const () as usize,
            &ORIG_APPLY_BODYSHAPE,
        )
    } {
        Ok(()) => {
            log::line(format_args!("mandy_muscle: bodyshape apply hook placed at +{RVA_APPLY_BODYSHAPE:#x}"));
            crate::tracing::info!("mandy-overhaul: native dynamic muscle + bodyweight scaling installed");
        }
        Err(e) => {
            log::line(format_args!("mandy_muscle: hook failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: mandy_muscle hook failed: {e}");
        }
    }
    // SAFETY: runs once before any title thread starts; prologue is 17 bytes with 0 RIP-rel.
    match unsafe {
        crate::larp_loader::detour(
            base + RVA_LOOKUP_FLEX31266,
            LOOKUP_FLEX31266_PROLOGUE,
            &[],
            hook_lookup_flex31266 as *const () as usize,
            &ORIG_LOOKUP_FLEX31266,
        )
    } {
        Ok(()) => {
            log::line(format_args!("mandy_muscle: flex31266 normal-map hook placed at +{RVA_LOOKUP_FLEX31266:#x}"));
            crate::tracing::info!("mandy-overhaul: native body normal-map hook installed");
        }
        Err(e) => {
            log::line(format_args!("mandy_muscle: flex31266 hook failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: flex31266 hook failed: {e}");
        }
    }
}
