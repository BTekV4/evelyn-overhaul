//! Native 3-tab loadout wheel (`WEAPONS | ITEMS | CLOTHES`) tailored for Mandy Overhaul
//! (game build 1.0.2.1).
//!
//! - Cycles `WEAPONS -> ITEMS -> CLOTHES -> WEAPONS` on RB / Q (works uniformly across Xbox,
//!   PlayStation, and Keyboard+Mouse via `ioPad::SetButton` at `0x0439_EEB0`).
//! - Fixed 6 clothing slots: Top, Bra / Pasties, Bottoms, Underwear, Shoes, Accessories.
//! - Uses Mandy's exact skintone-matched nude pieces (`packs.rpf@3a60010`):
//!   - Top / Bra off: Mandy-tone nipples `0x768f_20fb` (`SLOT_BODYNIPPLES = 0x560b_fb65`) on top
//!     of Mandy's patched areola `bodyuppers` (`0x806b_7d17`).
//!   - Bottoms / Underwear off: Mandy-tone vagina `0x1ee1_efb2` (`SLOT_FEMALE_GENITALS = 0xc8bc_4e01`,
//!     exact skintone match to Mandy's `bodylowers` `0x2d33_8191`) + shared fr1 pubic hair `0x1058_a252`.
//! - Shares `mandy_swap.rs`'s `RVA_LOCK` hook (`tick_locked`) so there are zero duplicate hooks
//!   and zero conflicts with the story-outfit preserver.

use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};

use super::{log, mem, text_labels};

// Verified game RVAs (build 1.0.2.1).
const RVA_PUT_PIECE: usize = 0x0385_0C10;
const RVA_NATIVES_LOCK: usize = 0x0AAD_44E0;
const RVA_COMP_MUL: usize = 0x0ABB_EECC;
const RVA_COMP_TABLE: usize = 0x0ABB_EED8;
const RVA_COMP_POOL: usize = 0x0ABB_EEE8;
const RVA_UI_REFRESH_FIELD: usize = 0x044D_1200;
const RVA_UI_REFRESH_OBJECT: usize = 0x044D_11D0;
const RVA_PAD_SET_BUTTON: usize = 0x0439_EEB0;
const RVA_UI_EVENT: usize = 0x056B_6B10;
const RVA_UI_REPLY: usize = 0x0230_C540;
const RVA_UI_PUSH_EVENT: usize = 0x01B9_6760;

const PAD_SET_BUTTON_ENTRY: &[u8] = &[0xB8, 0x01, 0x00, 0x00, 0x00, 0xC4, 0xE2, 0x69, 0xF7, 0xC0];
const UI_EVENT_ENTRY: &[u8] = &[0x41, 0x56, 0x56, 0x57, 0x53];
const UI_REPLY_ENTRY: &[u8] = &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x40];
const PUSH_EVENT_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54];

const ENTRIES: &[(usize, &[u8])] = &[
    (RVA_PUT_PIECE, &[0x41, 0x57, 0x41, 0x56, 0x56]),
    (RVA_UI_REFRESH_FIELD, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89]),
    (RVA_UI_REFRESH_OBJECT, &[0x56, 0x57, 0x48, 0x83, 0xEC, 0x28, 0x48, 0x89]),
    (RVA_PAD_SET_BUTTON, PAD_SET_BUTTON_ENTRY),
    (RVA_UI_EVENT, UI_EVENT_ENTRY),
    (RVA_UI_REPLY, UI_REPLY_ENTRY),
    (RVA_UI_PUSH_EVENT, PUSH_EVENT_ENTRY),
];

const WHEEL_ROOT: u32 = 0xaae9_639c;
const SHOP_ROOT: u32 = 0x37a2_5411;
const TILE_TYPE: u64 = 0x1D_1AA6_6940;

const CHAN_SHOP_MENU: u32 = 0x4CE0_2008;
const CHAN_HUD_QUICK_SELECT: u32 = 0x2C79_0E9C;
const EV_ITEM_FOCUSED: u32 = 0x9847_50E7;
const EV_ITEM_UNFOCUSED: u32 = 0xDA4D_50F6;

// WeaponWheelRoot offsets (build 1.0.2.1).
const R_ITEMSLOTS: usize = 0x18;
const R_WEAPONSLOTS: usize = 0x20;
const R_CATEGORY: usize = 0x6C;
const R_ITEM_NAME: usize = 0x70;
const R_CENTRAL_NAME: usize = 0x78;
const R_FOCUS: usize = 0xFC;
const R_TAB_INDEX: usize = 0x104;
const R_TAB_WEAPONS: usize = 0x108;
const R_TAB_VEH_VIS: usize = 0x109;
const R_TAB_VEHICLE: usize = 0x10A;
const R_TAB_ITEMS: usize = 0x10B;
const R_ITEM_N: usize = 0x110;
const R_ITEM_OF: usize = 0x114;
const R_ITEM_COUNTER: usize = 0x118;
const R_USE_VISIBLE: usize = 0x13E;
const R_USE_ENABLED: usize = 0x13F;
const R_USE_LABEL: usize = 0x148;
const R_WEAR_VISIBLE: usize = 0x150;
const R_WEAR_ENABLED: usize = 0x151;
const R_QUICK_LEFT: usize = 0x190;
const R_QUICK_RIGHT: usize = 0x1A0;
const ROOT_SIZE: usize = 0x1B0;

const OUR_ROOT_FIELDS: &[usize] = &[
    R_CATEGORY,
    R_ITEM_NAME,
    R_ITEM_N,
    R_ITEM_OF,
    R_ITEM_COUNTER,
    R_USE_VISIBLE,
    R_USE_ENABLED,
    R_WEAR_VISIBLE,
    R_WEAR_ENABLED,
];

// Text hashes served by `text_labels`.
const WW_TAB_VEHICLE_LO: u32 = 0x155a_962c;
const WW_TAB_VEHICLE_UP: u32 = 0x8f4c_1e6f;
const WW_TAB_ITEMS_LO: u32 = 0xbdc3_1176;
const WW_TAB_ITEMS_UP: u32 = 0xf522_df79;
const TXT_CLOTHING: u32 = 0x73dd_5ef9;
const TXT_PROMPT_FALLBACK: u32 = 0xdd55_35f5;
const TXT_BRA: u32 = 0xBEBE_1001;
const TXT_UNDERWEAR: u32 = 0xBEBE_1002;
const TXT_ACCESSORIES: u32 = 0xBEBE_1003;

const TAB_WEAPONS: u8 = 0;
const TAB_ITEMS: u8 = 1;
const TAB_CLOTHES: u8 = 2;

const PAD_BTN_LB: u32 = 2;
const PAD_BTN_RB: u32 = 3;
const PAD_BTN_DPAD_DOWN: u32 = 14;
/// `_focusedIndex` when nothing is focused (written by the wheel script when the wheel closes).
const FOCUS_NONE: u32 = 0xA;

const BASE_VARIANT: u32 = 0x44E2_1C90; // joaat("base")
const MANDY_TOP: &[(u32, u32)] = &[(0xC4A5_0FF5, 0x560B_FB65)];
const MANDY_BOTTOM: &[(u32, u32)] = &[
    (0x1EE1_EFB2, 0xC8BC_4E01),
    (0x1058_A252, 0xA228_CC57),
];

const ITEMS: &[(&str, u32, &[u32])] = &[
    (
        "Top",
        0x3975_384e,
        &[
            0xb717_4333, 0x3f50_f104, 0x1b3e_549c, 0x70d4_be6a, 0xb82d_0dba,
            0xac64_1c9a, 0x690f_fee0, 0x96b7_9275, 0xe067_789f, 0xac82_ad6b,
        ],
    ),
    (
        "Bra / Pasties",
        TXT_BRA,
        &[0xa997_270c, 0x3459_6ce1, 0xb26e_035d, 0x1fa3_2872, 0xb448_9362],
    ),
    ("Bottoms", 0xe16f_0df6, &[0x1d4c_528a, 0x9173_11a8, 0xa0e3_ab7f]),
    ("Underwear", TXT_UNDERWEAR, &[0x768b_c00a, 0x4e34_7dc1]),
    ("Shoes", 0xb2e0_e00e, &[0xd7c6_badd, 0x777e_c6ef, 0x7b42_0f92]),
    (
        "Accessories",
        TXT_ACCESSORIES,
        &[0xd49a_5421, 0x284f_1925, 0xe42f_a6f7, 0x7fe8_4e9e, 0xb8f8_d0ae, 0x7939_aa29],
    ),
];

static ON: AtomicBool = AtomicBool::new(false);
static BASE: AtomicUsize = AtomicUsize::new(0);
static LAST_STEP: AtomicU64 = AtomicU64::new(0);
static LAST_KEEP: AtomicU64 = AtomicU64::new(0);
static SHOP_ACTIVE_UNTIL: AtomicU64 = AtomicU64::new(0);

static ROOT: AtomicUsize = AtomicUsize::new(0);
static TILE_TYPE_LIVE: AtomicU64 = AtomicU64::new(TILE_TYPE);
static ICON: AtomicU64 = AtomicU64::new(0);
static FOCUSED_SLOT: AtomicU8 = AtomicU8::new(255);
static FOCUS_SEEN: AtomicU32 = AtomicU32::new(u32::MAX);
static WLOG_COUNT: AtomicU32 = AtomicU32::new(0);
static TAB_STATE: AtomicU8 = AtomicU8::new(TAB_WEAPONS);
static SWALLOW_RB: AtomicBool = AtomicBool::new(false);
static CLOTHING_SWALLOW_UNTIL: AtomicU64 = AtomicU64::new(0);
static WHEEL_PAD: AtomicUsize = AtomicUsize::new(0);
static WHEEL_HELD: AtomicBool = AtomicBool::new(false);
static WHEEL_RELEASED_AT: AtomicU64 = AtomicU64::new(0);
static WAS_RB: AtomicBool = AtomicBool::new(false);
static WAS_DOWN: AtomicBool = AtomicBool::new(false);
static INPUT: AtomicU8 = AtomicU8::new(0);
static SELECT: AtomicU8 = AtomicU8::new(255);
static NEED_REDRAW: AtomicBool = AtomicBool::new(false);
static NEED_FULL_REDRAW: AtomicBool = AtomicBool::new(false);
static WHEEL_CTX: AtomicUsize = AtomicUsize::new(0);
static WHEEL_TID: AtomicU32 = AtomicU32::new(0);

static SLOT_TILE: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static PENDING: [AtomicUsize; 8] = [const { AtomicUsize::new(0) }; 8];
static PENDING_AT: AtomicU64 = AtomicU64::new(0);

static ORIG_PAD_SET_BUTTON: AtomicUsize = AtomicUsize::new(0);
static ORIG_UI_PUSH_EVENT: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static UNDRESS_ORIG_UI_EVENT: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static UNDRESS_ORIG_UI_REPLY: AtomicUsize = AtomicUsize::new(0);

#[derive(Clone, Copy, Default)]
struct NativeTileSnap {
    valid: bool,
    icon: u64,
    visible: u8,
    enabled: u8,
    active: u8,
    badge_1c: u8,
    equipped_1d: u8,
    empty: u8,
    ammo_type: u32,
    cur: u32,
    total: u32,
    counter_vis: u8,
    checked_88: u8,
}

#[derive(Clone, Copy, Default)]
struct NativeRootSnap {
    valid: bool,
    category: u32,
    item_name: u32,
    item_n: u32,
    item_of: u32,
    item_counter: u8,
    use_vis: u8,
    use_en: u8,
    wear_vis: u8,
    wear_en: u8,
}

static NATIVE_SNAP: Mutex<[NativeTileSnap; 8]> = Mutex::new([NativeTileSnap {
    valid: false,
    icon: 0,
    visible: 0,
    enabled: 0,
    active: 0,
    badge_1c: 0,
    equipped_1d: 0,
    empty: 1,
    ammo_type: 0,
    cur: 1,
    total: 1,
    counter_vis: 0,
    checked_88: 0,
}; 8]);

static NATIVE_ROOT_SNAP: Mutex<NativeRootSnap> = Mutex::new(NativeRootSnap {
    valid: false,
    category: 0,
    item_name: 0,
    item_n: 1,
    item_of: 1,
    item_counter: 0,
    use_vis: 0,
    use_en: 0,
    wear_vis: 0,
    wear_en: 0,
});

thread_local! {
    static IN_OURS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static PREV_FIELDS: std::cell::Cell<[usize; 2]> = const { std::cell::Cell::new([0, 0]) };
}

#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    item: u32,
    variant: u32,
    slot: u32,
}

struct Step {
    piece: Piece,
    add: bool,
}

struct State {
    queue: VecDeque<Vec<Step>>,
    taken: [Vec<Piece>; 6],
    model: u32,
    was_in_shop: bool,
    added: Vec<Piece>,
    readds: u32,
}

static STATE: Mutex<State> = Mutex::new(State {
    queue: VecDeque::new(),
    taken: [const { Vec::new() }; 6],
    model: 0,
    was_in_shop: false,
    added: Vec::new(),
    readds: 0,
});

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

unsafe extern "C" {
    fn mandy_ui_event_stub();
    fn mandy_ui_reply_stub();
}

std::arch::global_asm!(
    ".globl mandy_ui_event_stub",
    ".p2align 4",
    "mandy_ui_event_stub:",
    "push rcx", "push rdx", "push r8", "push r9", "push rax", "push r10", "push r11",
    "sub rsp, 0x60",
    "movups [rsp + 0x20], xmm0", "movups [rsp + 0x30], xmm1",
    "movups [rsp + 0x40], xmm2", "movups [rsp + 0x50], xmm3",
    "xor ecx, ecx",
    "call {probe}",
    "movups xmm0, [rsp + 0x20]", "movups xmm1, [rsp + 0x30]",
    "movups xmm2, [rsp + 0x40]", "movups xmm3, [rsp + 0x50]",
    "add rsp, 0x60",
    "pop r11", "pop r10", "pop rax", "pop r9", "pop r8", "pop rdx", "pop rcx",
    "jmp qword ptr [rip + UNDRESS_ORIG_UI_EVENT]",

    ".globl mandy_ui_reply_stub",
    ".p2align 4",
    "mandy_ui_reply_stub:",
    "push rcx", "push rdx", "push r8", "push r9", "push rax", "push r10", "push r11",
    "sub rsp, 0x60",
    "movups [rsp + 0x20], xmm0", "movups [rsp + 0x30], xmm1",
    "movups [rsp + 0x40], xmm2", "movups [rsp + 0x50], xmm3",
    "mov ecx, 1",
    "call {probe}",
    "movups xmm0, [rsp + 0x20]", "movups xmm1, [rsp + 0x30]",
    "movups xmm2, [rsp + 0x40]", "movups xmm3, [rsp + 0x50]",
    "add rsp, 0x60",
    "pop r11", "pop r10", "pop rax", "pop r9", "pop r8", "pop rdx", "pop rcx",
    "jmp qword ptr [rip + UNDRESS_ORIG_UI_REPLY]",
    probe = sym ui_probe_entry,
);

extern "C" fn ui_probe_entry(is_object: u32, root_ptr: u64, addr: u64) {
    let root_hash = mem::read::<u32>(root_ptr as usize).unwrap_or(0);
    if root_hash == WHEEL_ROOT {
        on_wheel_refresh(is_object != 0, addr as usize);
    } else if root_hash == SHOP_ROOT {
        SHOP_ACTIVE_UNTIL.store(log::ms().saturating_add(1500), Ordering::Relaxed);
    }
}

fn base() -> usize {
    BASE.load(Ordering::Relaxed)
}

fn write<T: Copy>(at: usize, v: T) {
    unsafe { (at as *mut T).write_unaligned(v) }
}

fn player_model(ped: usize) -> u32 {
    mem::read::<usize>(ped + 0x20)
        .and_then(|mi| mem::read::<u32>(mi + 0x21C))
        .unwrap_or(0)
}

fn worn(ped: usize) -> Vec<Piece> {
    let b = base();
    let mut out = Vec::new();
    let Some(handle) = mem::read::<u32>(ped + 0x9C) else { return out };
    if handle & 0x3E_0000 != 0x6_0000 {
        return out;
    }
    let (Some(mul), Some(table), Some(pool)) = (
        mem::read::<u32>(b + RVA_COMP_MUL),
        mem::read::<usize>(b + RVA_COMP_TABLE),
        mem::read::<usize>(b + RVA_COMP_POOL),
    ) else {
        return out;
    };
    let idx = ((handle & 0x1_FFFF).wrapping_mul(mul)).wrapping_add(7) as usize;
    let Some(e) = mem::read::<u16>(table + idx * 2).filter(|&e| e != 0xFFFF) else { return out };
    let (Some(stride), Some(first)) = (mem::read::<u64>(pool + 0x78), mem::read::<u64>(pool + 0x70)) else {
        return out;
    };
    let v = (e as u64).wrapping_mul(stride).wrapping_add(first) as usize;
    let count = mem::read::<u32>(v + 0x160).unwrap_or(0).min(400) as usize;
    for i in 0..count {
        let Some(page) = mem::read::<usize>(v + 0x168 + (i / 3) * 8) else { break };
        let Some(item) = mem::read::<usize>(page + (i % 3) * 0x28 + 8) else { continue };
        if let Some(w) = mem::read::<[u32; 4]>(item) {
            out.push(Piece { item: w[0], variant: w[1], slot: w[3] });
        }
    }
    out
}

fn item_of(slot: u32) -> Option<usize> {
    ITEMS.iter().position(|(_, _, slots)| slots.contains(&slot))
}

fn nude_for(i: usize) -> &'static [(u32, u32)] {
    match i {
        0 | 1 => MANDY_TOP,
        2 | 3 => MANDY_BOTTOM,
        _ => &[],
    }
}

pub(crate) fn in_shop_or_wardrobe(now: u64) -> bool {
    now < SHOP_ACTIVE_UNTIL.load(Ordering::Relaxed)
}

pub(crate) fn is_slot_taken(slot: u32) -> bool {
    let Ok(st) = STATE.try_lock() else { return false };
    st.taken.iter().flatten().any(|p| p.slot == slot)
}

pub(crate) fn reset_session() {
    if let Ok(mut st) = STATE.lock() {
        st.taken = Default::default();
        st.queue.clear();
        st.added.clear();
        st.readds = 0;
        st.model = 0;
        st.was_in_shop = false;
    }
    leave_clothes_tab(TAB_WEAPONS, false);
    ROOT.store(0, Ordering::Relaxed);
}

fn thread_block() -> usize {
    let Some(index) = crate::larp_loader::title_tls_index() else { return 0 };
    let tls: usize;
    unsafe {
        std::arch::asm!(
            "mov {}, qword ptr gs:[0x58]",
            out(reg) tls,
            options(nostack, readonly, preserves_flags)
        )
    };
    if tls == 0 { 0 } else { mem::read::<usize>(tls + index as usize * 8).unwrap_or(0) }
}

fn script_ctx() -> usize {
    let b = thread_block();
    if b == 0 { 0 } else { mem::read::<usize>(b + 0x1470).unwrap_or(0) }
}

fn holds_natives_lock() -> bool {
    let b = thread_block();
    let Some(id) = (b != 0).then(|| mem::read::<u32>(b + 0x1454)).flatten() else { return false };
    id != u32::MAX && mem::read::<u64>(base() + RVA_NATIVES_LOCK).is_some_and(|w| (w >> 32) as u32 == id)
}

fn type_of(object: usize) -> Option<u64> {
    mem::read::<usize>(object).filter(|&p| p > 0x10000).and_then(|p| mem::read::<u64>(p))
}

fn script_type(t: u64) -> bool {
    (0x1..0x80).contains(&(t >> 32)) && t & 0x7 == 0
}

fn is_root(r: usize) -> bool {
    r > 0x10000
        && type_of(r + R_QUICK_LEFT).is_some_and(|t| {
            script_type(t) && t != TILE_TYPE_LIVE.load(Ordering::Relaxed) && type_of(r + R_QUICK_RIGHT) == Some(t)
        })
        && mem::read::<usize>(r + R_ITEMSLOTS).is_some_and(|p| p > 0x10000)
        && mem::read::<usize>(r + R_WEAPONSLOTS).is_some_and(|p| p > 0x10000)
}

fn tile_slot(t: usize) -> Option<u32> {
    let ty = mem::read::<u64>(t)?;
    let (slot, item) = (mem::read::<u32>(t + 8)?, mem::read::<u32>(t + 0xC)?);
    if slot != item || slot >= 8 {
        return None;
    }
    if ty != TILE_TYPE_LIVE.load(Ordering::Relaxed) {
        if !script_type(ty) || slot == 0 {
            return None;
        }
        TILE_TYPE_LIVE.store(ty, Ordering::Relaxed);
    }
    Some(slot)
}

fn swallow_quick_select() -> bool {
    ON.load(Ordering::Relaxed)
        && (TAB_STATE.load(Ordering::Relaxed) == TAB_CLOTHES
            || log::ms() < CLOTHING_SWALLOW_UNTIL.load(Ordering::Relaxed))
}

fn on_clothes_tab() -> bool {
    TAB_STATE.load(Ordering::Relaxed) == TAB_CLOTHES
}

fn desired_tab_flags(tab: u8) -> [u8; 4] {
    match tab {
        TAB_ITEMS => [0, 1, 1, 0],
        TAB_CLOTHES => [0, 1, 0, 1],
        _ => [1, 1, 0, 0],
    }
}

fn sync_tab_bar(r: usize) {
    let want = desired_tab_flags(TAB_STATE.load(Ordering::Relaxed));
    let offs = [R_TAB_WEAPONS, R_TAB_VEH_VIS, R_TAB_VEHICLE, R_TAB_ITEMS];
    let mut any = false;
    for k in 0..4 {
        if mem::read::<u8>(r + offs[k]) != Some(want[k]) {
            any = true;
            break;
        }
    }
    if !any {
        return;
    }
    IN_OURS.with(|flag| flag.set(true));
    for k in 0..4 {
        if mem::read::<u8>(r + offs[k]) != Some(want[k]) {
            write(r + offs[k], want[k]);
            refresh_field(r + offs[k]);
        }
    }
    IN_OURS.with(|flag| flag.set(false));
}

fn leave_clothes_tab(new_tab: u8, grace_swallow: bool) {
    let was = TAB_STATE.swap(new_tab, Ordering::Relaxed);
    if grace_swallow {
        CLOTHING_SWALLOW_UNTIL.store(log::ms().saturating_add(250), Ordering::Relaxed);
    }
    if was == TAB_CLOTHES {
        text_labels::set_label(TXT_PROMPT_FALLBACK, None);
        FOCUSED_SLOT.store(255, Ordering::Relaxed);
        wlog(format_args!("left CLOTHES tab -> {new_tab} (grace={grace_swallow})"));
    }
}

fn wlog(args: std::fmt::Arguments<'_>) {
    if WLOG_COUNT.fetch_add(1, Ordering::Relaxed) < 300 {
        log::line(format_args!("undress wheel: {args}"));
    }
}

fn worn_mask() -> u8 {
    let Some(ped) = crate::mandy_swap::player_ped() else { return 0 };
    let mut mask = 0u8;
    for p in worn(ped) {
        if let Some(i) = item_of(p.slot) {
            mask |= 1 << i;
        }
    }
    mask
}

fn snapshot_native_tile(tile: usize, slot: usize) {
    let snap = NativeTileSnap {
        valid: true,
        icon: mem::read::<u64>(tile + 0x10).unwrap_or(0),
        visible: mem::read::<u8>(tile + 0x18).unwrap_or(1),
        enabled: mem::read::<u8>(tile + 0x19).unwrap_or(0),
        active: mem::read::<u8>(tile + 0x1A).unwrap_or(0),
        badge_1c: mem::read::<u8>(tile + 0x1C).unwrap_or(0),
        equipped_1d: mem::read::<u8>(tile + 0x1D).unwrap_or(0),
        empty: mem::read::<u8>(tile + 0x1F).unwrap_or(1),
        ammo_type: mem::read::<u32>(tile + 0x20).unwrap_or(0),
        cur: mem::read::<u32>(tile + 0x70).unwrap_or(1),
        total: mem::read::<u32>(tile + 0x74).unwrap_or(1),
        counter_vis: mem::read::<u8>(tile + 0x78).unwrap_or(0),
        checked_88: mem::read::<u8>(tile + 0x88).unwrap_or(0),
    };
    NATIVE_SNAP.lock().unwrap_or_else(|e| e.into_inner())[slot] = snap;
}

fn restore_native_tile(tile: usize, snap: NativeTileSnap) {
    write(tile + 0x10, snap.icon);
    write(tile + 0x18, snap.visible);
    write(tile + 0x19, snap.enabled);
    write(tile + 0x1A, snap.active);
    write(tile + 0x1C, snap.badge_1c);
    write(tile + 0x1D, snap.equipped_1d);
    write(tile + 0x1F, snap.empty);
    write(tile + 0x20, snap.ammo_type);
    write(tile + 0x70, snap.cur);
    write(tile + 0x74, snap.total);
    write(tile + 0x78, snap.counter_vis);
    write(tile + 0x88, snap.checked_88);
}

fn snapshot_native_root(r: usize) {
    let snap = NativeRootSnap {
        valid: true,
        category: mem::read::<u32>(r + R_CATEGORY).unwrap_or(0),
        item_name: mem::read::<u32>(r + R_ITEM_NAME).unwrap_or(0),
        item_n: mem::read::<u32>(r + R_ITEM_N).unwrap_or(1),
        item_of: mem::read::<u32>(r + R_ITEM_OF).unwrap_or(1),
        item_counter: mem::read::<u8>(r + R_ITEM_COUNTER).unwrap_or(0),
        use_vis: mem::read::<u8>(r + R_USE_VISIBLE).unwrap_or(0),
        use_en: mem::read::<u8>(r + R_USE_ENABLED).unwrap_or(0),
        wear_vis: mem::read::<u8>(r + R_WEAR_VISIBLE).unwrap_or(0),
        wear_en: mem::read::<u8>(r + R_WEAR_ENABLED).unwrap_or(0),
    };
    *NATIVE_ROOT_SNAP.lock().unwrap_or_else(|e| e.into_inner()) = snap;
}

fn restore_native_root(r: usize) {
    let snap = *NATIVE_ROOT_SNAP.lock().unwrap_or_else(|e| e.into_inner());
    if !snap.valid {
        return;
    }
    write(r + R_CATEGORY, snap.category);
    write(r + R_ITEM_NAME, snap.item_name);
    write(r + R_ITEM_N, snap.item_n);
    write(r + R_ITEM_OF, snap.item_of);
    write(r + R_ITEM_COUNTER, snap.item_counter);
    write(r + R_USE_VISIBLE, snap.use_vis);
    write(r + R_USE_ENABLED, snap.use_en);
    write(r + R_WEAR_VISIBLE, snap.wear_vis);
    write(r + R_WEAR_ENABLED, snap.wear_en);
    for &o in OUR_ROOT_FIELDS {
        refresh_field(r + o);
    }
}

fn set_focused(slot: u8) {
    let was = FOCUSED_SLOT.swap(slot, Ordering::Relaxed);
    if was != slot && slot == 255 {
        text_labels::set_label(TXT_PROMPT_FALLBACK, None);
    }
}

fn on_wheel_refresh(object_refresh: bool, address: usize) {
    if !ON.load(Ordering::Relaxed) || IN_OURS.with(|f| f.get()) || !holds_natives_lock() {
        return;
    }
    let ctx = script_ctx();
    if ctx != 0 {
        WHEEL_CTX.store(ctx, Ordering::Relaxed);
        WHEEL_TID.store(unsafe { GetCurrentThreadId() }, Ordering::Relaxed);
    }
    if object_refresh {
        if let Some(slot) = tile_slot(address) {
            on_tile(address, slot as usize);
        }
    } else {
        on_field(address);
    }
}

fn update_game_tab(r: usize) -> bool {
    let game_items = mem::read::<u32>(r + R_TAB_INDEX).unwrap_or(0) != 0;
    if !game_items {
        if TAB_STATE.load(Ordering::Relaxed) != TAB_WEAPONS {
            leave_clothes_tab(TAB_WEAPONS, false);
        }
    } else if TAB_STATE.load(Ordering::Relaxed) == TAB_WEAPONS {
        TAB_STATE.store(TAB_ITEMS, Ordering::Relaxed);
    }
    sync_tab_bar(r);
    game_items
}

fn on_tile(tile: usize, slot: usize) {
    let r = ROOT.load(Ordering::Relaxed);
    if r == 0 || !is_root(r) {
        PENDING[slot].store(tile, Ordering::Relaxed);
        PENDING_AT.store(log::ms(), Ordering::Relaxed);
        return;
    }
    PENDING[slot].store(0, Ordering::Relaxed);
    let game_items = update_game_tab(r);
    if !game_items {
        return;
    }
    SLOT_TILE[slot].store(tile, Ordering::Relaxed);
    if !on_clothes_tab() {
        if ICON.load(Ordering::Relaxed) == 0
            && mem::read::<u8>(tile + 0x1F) == Some(0)
            && let Some(icon) = mem::read::<u64>(tile + 0x10).filter(|&i| i != 0)
        {
            ICON.store(icon, Ordering::Relaxed);
        }
        snapshot_native_tile(tile, slot);
        return;
    }
    if slot < ITEMS.len() {
        let mask = worn_mask();
        write_clothing_tile(tile, (mask >> slot) & 1 != 0);
    } else {
        write_empty_tile(tile);
    }
}

fn fill_pending() {
    if PENDING.iter().all(|p| p.load(Ordering::Relaxed) == 0) {
        return;
    }
    let fresh = log::ms().saturating_sub(PENDING_AT.load(Ordering::Relaxed)) <= 250;
    let tiles: Vec<(usize, usize)> = (0..8)
        .map(|k| (k, PENDING[k].swap(0, Ordering::Relaxed)))
        .filter(|&(_, t)| t != 0)
        .collect();
    if !fresh {
        return;
    }
    let clothes = on_clothes_tab();
    for (k, t) in tiles {
        if tile_slot(t) != Some(k as u32) {
            continue;
        }
        on_tile(t, k);
        if clothes {
            IN_OURS.with(|f| f.set(true));
            refresh_object(t);
            IN_OURS.with(|f| f.set(false));
        }
    }
}

fn write_clothing_tile(tile: usize, is_worn: bool) {
    let icon = ICON.load(Ordering::Relaxed);
    write(tile + 0x10, icon);
    write(tile + 0x18, 1u8);
    write(tile + 0x19, 1u8);
    write(tile + 0x1A, 1u8);
    write(tile + 0x1C, 0u8);
    write(tile + 0x1D, 0u8);
    write(tile + 0x1F, 0u8);
    write(tile + 0x20, 0u32);
    write(tile + 0x70, 1u32);
    write(tile + 0x74, 1u32);
    write(tile + 0x78, 0u8);
    write(tile + 0x88, is_worn as u8);
}

fn write_empty_tile(tile: usize) {
    write(tile + 0x10, 0u64);
    write(tile + 0x18, 1u8);
    write(tile + 0x19, 0u8);
    write(tile + 0x1A, 0u8);
    write(tile + 0x1C, 0u8);
    write(tile + 0x1D, 0u8);
    write(tile + 0x1F, 1u8);
    write(tile + 0x20, 0u32);
    write(tile + 0x70, 1u32);
    write(tile + 0x74, 1u32);
    write(tile + 0x78, 0u8);
    write(tile + 0x88, 0u8);
}

fn paint_clothes_focus(r: usize, f: usize) {
    IN_OURS.with(|flag| flag.set(true));
    write(r + R_CENTRAL_NAME, 0u64);
    refresh_field(r + R_CENTRAL_NAME);
    write(r + R_USE_LABEL, 0u64);
    refresh_field(r + R_USE_LABEL);
    if f < ITEMS.len() {
        set_focused(f as u8);
        let state = layer_state(f);
        let tile = SLOT_TILE[f].load(Ordering::Relaxed);
        if tile_slot(tile) == Some(f as u32) {
            write_clothing_tile(tile, state.0);
            refresh_object(tile);
        }
        for &o in OUR_ROOT_FIELDS {
            write_root_field(r, o, f, state);
            refresh_field(r + o);
        }
    } else {
        set_focused(255);
        if f < 8 {
            let tile = SLOT_TILE[f].load(Ordering::Relaxed);
            if tile_slot(tile) == Some(f as u32) {
                write_empty_tile(tile);
                refresh_object(tile);
            }
        }
        for &o in OUR_ROOT_FIELDS {
            write_empty_root_field(r, o);
            refresh_field(r + o);
        }
    }
    IN_OURS.with(|flag| flag.set(false));
}

fn on_field(addr: usize) {
    let [p1, p2] = PREV_FIELDS.with(|p| {
        let v = p.get();
        p.set([addr, v[0]]);
        v
    });
    if addr.wrapping_sub(p1) == 4 && p1.wrapping_sub(p2) == 4 {
        let r = addr.wrapping_sub(R_ITEM_COUNTER);
        if r != ROOT.load(Ordering::Relaxed) && is_root(r) {
            ROOT.store(r, Ordering::Relaxed);
            wlog(format_args!("root at {r:#x}"));
        }
    }
    let r = ROOT.load(Ordering::Relaxed);
    if r == 0 || addr < r || addr >= r + ROOT_SIZE || !is_root(r) {
        return;
    }
    let off = addr - r;
    if matches!(off, R_TAB_WEAPONS | R_TAB_VEH_VIS | R_TAB_VEHICLE | R_TAB_ITEMS) {
        let _ = update_game_tab(r);
        let want = desired_tab_flags(TAB_STATE.load(Ordering::Relaxed));
        write(addr, want[off - R_TAB_WEAPONS]);
        return;
    }
    let game_items = update_game_tab(r);
    fill_pending();
    if !game_items || !on_clothes_tab() {
        return;
    }
    if off == R_FOCUS {
        let f = mem::read::<u32>(addr).unwrap_or(u32::MAX);
        if FOCUS_SEEN.swap(f, Ordering::Relaxed) != f {
            wlog(format_args!("CLOTHES focus {f}"));
        }
        if f == FOCUS_NONE {
            let was = FOCUSED_SLOT.load(Ordering::Relaxed) as usize;
            if was < ITEMS.len() {
                SELECT.store(was as u8, Ordering::Relaxed);
                wlog(format_args!("picked {} (wheel closed on slot {was})", ITEMS[was].0));
            }
            leave_clothes_tab(TAB_ITEMS, true);
            sync_tab_bar(r);
            return;
        }
        paint_clothes_focus(r, f as usize);
        return;
    }
    let f = mem::read::<u32>(r + R_FOCUS).unwrap_or(FOCUS_NONE) as usize;
    if f == FOCUS_NONE as usize {
        return;
    }
    if off == R_CENTRAL_NAME || off == R_USE_LABEL {
        write(r + off, 0u64);
        return;
    }
    if OUR_ROOT_FIELDS.contains(&off) {
        if f < ITEMS.len() {
            set_focused(f as u8);
            let state = if matches!(off, R_USE_VISIBLE | R_USE_ENABLED) {
                layer_state(f)
            } else {
                (false, false)
            };
            write_root_field(r, off, f, state);
        } else {
            set_focused(255);
            write_empty_root_field(r, off);
        }
    }
}

fn write_root_field(r: usize, off: usize, i: usize, (worn_here, taken_here): (bool, bool)) {
    let usable = (worn_here || taken_here) as u8;
    match off {
        R_CATEGORY => write(r + off, TXT_CLOTHING),
        R_ITEM_NAME => write(r + off, ITEMS[i].1),
        R_ITEM_N => write(r + off, 1u32),
        R_ITEM_OF => write(r + off, 1u32),
        R_ITEM_COUNTER => write(r + off, 0u8),
        R_USE_VISIBLE | R_USE_ENABLED => write(r + off, usable),
        R_WEAR_VISIBLE | R_WEAR_ENABLED => write(r + off, 0u8),
        _ => return,
    }
    if off == R_USE_VISIBLE {
        text_labels::set_label(TXT_PROMPT_FALLBACK, Some(if worn_here { c"Take Off" } else { c"Put On" }));
    }
}

fn write_empty_root_field(r: usize, off: usize) {
    match off {
        R_CATEGORY => write(r + off, TXT_CLOTHING),
        R_ITEM_NAME => write(r + off, 0u32),
        R_ITEM_N => write(r + off, 1u32),
        R_ITEM_OF => write(r + off, 1u32),
        R_ITEM_COUNTER => write(r + off, 0u8),
        R_USE_VISIBLE | R_USE_ENABLED | R_WEAR_VISIBLE | R_WEAR_ENABLED => write(r + off, 0u8),
        _ => return,
    }
    if off == R_USE_VISIBLE {
        text_labels::set_label(TXT_PROMPT_FALLBACK, None);
    }
}

fn refresh_field(addr: usize) {
    unsafe {
        let f: extern "win64" fn(u32, usize) = std::mem::transmute(base() + RVA_UI_REFRESH_FIELD);
        f(WHEEL_ROOT, addr);
    }
}

fn refresh_object(addr: usize) {
    unsafe {
        let f: extern "win64" fn(u32, usize) = std::mem::transmute(base() + RVA_UI_REFRESH_OBJECT);
        f(WHEEL_ROOT, addr);
    }
}

fn redraw() {
    let full = NEED_FULL_REDRAW.load(Ordering::Relaxed);
    let partial = NEED_REDRAW.load(Ordering::Relaxed);
    if !full && !partial {
        return;
    }
    let ctx = WHEEL_CTX.load(Ordering::Relaxed);
    if ctx == 0 || script_ctx() != ctx || !holds_natives_lock() {
        return;
    }
    NEED_FULL_REDRAW.store(false, Ordering::Relaxed);
    NEED_REDRAW.store(false, Ordering::Relaxed);
    let r = ROOT.load(Ordering::Relaxed);
    if !is_root(r) || mem::read::<u32>(r + R_TAB_INDEX).unwrap_or(0) == 0 {
        return;
    }
    let clothes = on_clothes_tab();
    sync_tab_bar(r);
    if full {
        if clothes {
            snapshot_native_root(r);
            let mask = worn_mask();
            IN_OURS.with(|flag| flag.set(true));
            for slot in 0..8 {
                let tile = SLOT_TILE[slot].load(Ordering::Relaxed);
                if tile_slot(tile) == Some(slot as u32) {
                    if slot < ITEMS.len() {
                        write_clothing_tile(tile, (mask >> slot) & 1 != 0);
                    } else {
                        write_empty_tile(tile);
                    }
                    refresh_object(tile);
                }
            }
            let f = mem::read::<u32>(r + R_FOCUS).unwrap_or(FOCUS_NONE) as usize;
            IN_OURS.with(|flag| flag.set(false));
            paint_clothes_focus(r, f);
            wlog(format_args!("entered CLOTHES tab via RB (focus={f}, mask={mask:06b})"));
        } else {
            text_labels::set_label(TXT_PROMPT_FALLBACK, None);
            FOCUSED_SLOT.store(255, Ordering::Relaxed);
            let snaps = *NATIVE_SNAP.lock().unwrap_or_else(|e| e.into_inner());
            IN_OURS.with(|flag| flag.set(true));
            for slot in 0..8 {
                let tile = SLOT_TILE[slot].load(Ordering::Relaxed);
                if snaps[slot].valid && tile_slot(tile) == Some(slot as u32) {
                    restore_native_tile(tile, snaps[slot]);
                    refresh_object(tile);
                }
            }
            restore_native_root(r);
            IN_OURS.with(|flag| flag.set(false));
        }
        return;
    }
    if !clothes || !WHEEL_HELD.load(Ordering::Relaxed) {
        return;
    }
    let f = mem::read::<u32>(r + R_FOCUS).unwrap_or(FOCUS_NONE) as usize;
    if f < 8 {
        paint_clothes_focus(r, f);
    }
}

fn layer_state(i: usize) -> (bool, bool) {
    let Some(ped) = crate::mandy_swap::player_ped() else { return (false, false) };
    let w = worn(ped).iter().any(|p| item_of(p.slot) == Some(i));
    let t = !STATE.lock().unwrap_or_else(|e| e.into_inner()).taken[i].is_empty();
    (w, t)
}

pub(crate) fn redraw_due() -> bool {
    if !ON.load(Ordering::Relaxed) {
        return false;
    }
    (NEED_REDRAW.load(Ordering::Relaxed) || NEED_FULL_REDRAW.load(Ordering::Relaxed))
        && WHEEL_TID.load(Ordering::Relaxed) == unsafe { GetCurrentThreadId() }
}

/// Runs inside `mandy_swap::script_tick()` while `RVA_NATIVES_LOCK` is already held.
pub(crate) fn tick_locked(now: u64, do_redraw: bool, do_work: bool) {
    if !ON.load(Ordering::Relaxed) {
        return;
    }
    if do_redraw {
        redraw();
    }
    if do_work {
        work(now);
    }
}

fn work(now: u64) {
    let Some(player) = crate::mandy_swap::player_ped() else { return };

    if on_clothes_tab() && !WHEEL_HELD.load(Ordering::Relaxed) {
        let rel = WHEEL_RELEASED_AT.load(Ordering::Relaxed);
        if rel != 0 && now.saturating_sub(rel) > 400 {
            leave_clothes_tab(TAB_ITEMS, false);
        }
    }

    let picked = SELECT.swap(255, Ordering::Relaxed);
    if (picked as usize) < ITEMS.len() {
        use_item(player, picked as usize);
        NEED_REDRAW.store(true, Ordering::Relaxed);
    }

    if INPUT.swap(0, Ordering::Relaxed) == 1 && on_clothes_tab() {
        let r = ROOT.load(Ordering::Relaxed);
        let live_f = if is_root(r) {
            mem::read::<u32>(r + R_FOCUS).unwrap_or(FOCUS_NONE) as usize
        } else {
            usize::MAX
        };
        let slot = if live_f < ITEMS.len() {
            live_f
        } else {
            FOCUSED_SLOT.load(Ordering::Relaxed) as usize
        };
        if slot < ITEMS.len() {
            set_focused(slot as u8);
            use_item(player, slot);
            NEED_REDRAW.store(true, Ordering::Relaxed);
        }
    }

    let in_shop = in_shop_or_wardrobe(now);
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let model = player_model(player);
    if st.model != model {
        st.taken = Default::default();
        st.queue.clear();
        st.added.clear();
        st.readds = 0;
        st.model = model;
        if crate::mandy_swap::on_lucias_model(player) {
            crate::mandy_swap::ensure_mandy_nude_files();
        }
    }

    if now.saturating_sub(LAST_STEP.load(Ordering::Relaxed)) >= 200
        && let Some(batch) = st.queue.pop_front()
    {
        LAST_STEP.store(now, Ordering::Relaxed);
        drop(st);
        apply_batch(player, &batch);
        if on_clothes_tab() && (FOCUSED_SLOT.load(Ordering::Relaxed) as usize) < ITEMS.len() {
            NEED_REDRAW.store(true, Ordering::Relaxed);
        }
        return;
    }

    if in_shop {
        st.was_in_shop = true;
        return;
    }
    if st.was_in_shop {
        st.was_in_shop = false;
        let now_worn = worn(player);
        for (idx, group) in st.taken.iter_mut().enumerate() {
            if !group.is_empty() && now_worn.iter().any(|w| item_of(w.slot) == Some(idx)) {
                group.clear();
            }
        }
    }

    if st.queue.is_empty() && now.saturating_sub(LAST_KEEP.load(Ordering::Relaxed)) >= 1000 {
        LAST_KEEP.store(now, Ordering::Relaxed);
        let now_worn = worn(player);
        let again: Vec<Step> = st
            .taken
            .iter()
            .flatten()
            .filter(|p| now_worn.iter().any(|w| w.item == p.item))
            .map(|p| Step { piece: *p, add: false })
            .collect();
        if !again.is_empty() {
            st.queue.push_back(again);
        }
        if st.taken.iter().any(|t| !t.is_empty()) && st.readds < 5 {
            let lost: Vec<Step> = st
                .added
                .iter()
                .filter(|p| !now_worn.iter().any(|w| w.item == p.item) && crate::mandy_swap::item_def_exists_pub(p.item))
                .map(|p| Step { piece: *p, add: true })
                .collect();
            if !lost.is_empty() {
                st.readds += 1;
                st.queue.push_back(lost);
            }
        }
    }
}

fn use_item(player: usize, i: usize) {
    let list = worn(player);
    let pieces: Vec<Piece> = list.iter().copied().filter(|p| item_of(p.slot) == Some(i)).collect();
    let mut st = STATE.lock().unwrap_or_else(|e| e.into_inner());
    if !pieces.is_empty() {
        log::line(format_args!(
            "undress {}: taking off {} piece(s)",
            ITEMS[i].0,
            pieces.len()
        ));
        let mut batch: Vec<Step> = pieces.iter().copied().map(|piece| Step { piece, add: false }).collect();
        st.taken[i].extend(pieces);
        if crate::mandy_swap::on_lucias_model(player) {
            let need_pack = nude_for(i).iter().any(|&(item, _)| !crate::mandy_swap::item_def_exists_pub(item));
            if need_pack {
                crate::mandy_swap::ensure_mandy_nude_files();
                st.readds = 0;
            }
            for &(item, slot) in nude_for(i) {
                if !list.iter().any(|p| p.item == item) {
                    for p in &list {
                        if p.slot == slot && p.item != item {
                            batch.push(Step { piece: *p, add: false });
                        }
                    }
                    let piece = Piece { item, variant: BASE_VARIANT, slot };
                    if !st.added.iter().any(|p| p.item == item) {
                        st.added.push(piece);
                    }
                    if crate::mandy_swap::item_def_exists_pub(item) {
                        batch.push(Step { piece, add: true });
                    }
                }
            }
        }
        if !batch.is_empty() {
            st.queue.push_back(batch);
        }
    } else if !st.taken[i].is_empty() {
        let back = std::mem::take(&mut st.taken[i]);
        log::line(format_args!(
            "undress {}: putting {} piece(s) back on",
            ITEMS[i].0,
            back.len()
        ));
        let batch: Vec<Step> = back.into_iter().map(|piece| Step { piece, add: true }).collect();
        st.queue.push_back(batch);
    }
}

fn apply_batch(ped: usize, batch: &[Step]) {
    if batch.is_empty() {
        return;
    }
    let raw: Vec<(u32, u32, bool)> = batch.iter().map(|s| (s.piece.item, s.piece.variant, s.add)).collect();
    let res = crate::mandy_swap::apply_pieces_atomic_pub(ped, &raw);
    log::line(format_args!("undress atomic ({} step(s)) -> {res:?}", batch.len()));
}

unsafe extern "win64" fn hook_pad_set_button(pad: usize, btn: u32, mut pressed: u32) {
    if ON.load(Ordering::Relaxed) {
        let down = pressed != 0;
        if btn == PAD_BTN_LB {
            if down {
                WHEEL_PAD.store(pad, Ordering::Relaxed);
                WHEEL_HELD.store(true, Ordering::Relaxed);
                WHEEL_RELEASED_AT.store(0, Ordering::Relaxed);
            } else if WHEEL_PAD.load(Ordering::Relaxed) == pad {
                if WHEEL_HELD.swap(false, Ordering::Relaxed) {
                    WHEEL_RELEASED_AT.store(log::ms(), Ordering::Relaxed);
                }
            }
        } else if WHEEL_PAD.load(Ordering::Relaxed) == pad {
            if btn == PAD_BTN_RB {
                let was = WAS_RB.swap(down, Ordering::Relaxed);
                if WHEEL_HELD.load(Ordering::Relaxed) && down && !was && TAB_STATE.load(Ordering::Relaxed) == TAB_ITEMS {
                    TAB_STATE.store(TAB_CLOTHES, Ordering::Relaxed);
                    SWALLOW_RB.store(true, Ordering::Relaxed);
                    NEED_FULL_REDRAW.store(true, Ordering::Relaxed);
                }
                if SWALLOW_RB.load(Ordering::Relaxed) {
                    if !down {
                        SWALLOW_RB.store(false, Ordering::Relaxed);
                    }
                    pressed = 0;
                }
            } else if btn == PAD_BTN_DPAD_DOWN {
                let was = WAS_DOWN.swap(down, Ordering::Relaxed);
                if WHEEL_HELD.load(Ordering::Relaxed) && on_clothes_tab() {
                    if down && !was {
                        INPUT.store(1, Ordering::Relaxed);
                    }
                    pressed = 0;
                }
            }
        }
    }
    let orig: unsafe extern "win64" fn(usize, u32, u32) =
        unsafe { std::mem::transmute(ORIG_PAD_SET_BUTTON.load(Ordering::Acquire)) };
    unsafe { orig(pad, btn, pressed) };
}

unsafe extern "win64" fn hook_ui_push_event(mgr: usize, channel: u32, ev_ptr: *const [u32; 6]) {
    if channel == CHAN_HUD_QUICK_SELECT && swallow_quick_select() {
        let pass_focus = mem::read::<[u32; 6]>(ev_ptr as usize)
            .is_some_and(|ev| matches!(ev[0], EV_ITEM_FOCUSED | EV_ITEM_UNFOCUSED));
        if !pass_focus {
            return;
        }
    }
    if channel == CHAN_SHOP_MENU {
        SHOP_ACTIVE_UNTIL.store(log::ms().saturating_add(1500), Ordering::Relaxed);
    }
    let orig: unsafe extern "win64" fn(usize, u32, *const [u32; 6]) =
        unsafe { std::mem::transmute(ORIG_UI_PUSH_EVENT.load(Ordering::Acquire)) };
    unsafe { orig(mgr, channel, ev_ptr) };
}

pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    for &(rva, entry) in ENTRIES {
        let mut found = vec![0u8; entry.len()];
        if !mem::bytes(base + rva, &mut found) || found != entry {
            log::line(format_args!("undress: entry mismatch at +{rva:#x}; left off"));
            crate::tracing::warn!("mandy-overhaul: undress entry mismatch at +{rva:#x}; left off");
            return;
        }
    }

    let hooks: Result<(), String> = (|| unsafe {
        crate::larp_loader::detour(
            base + RVA_PAD_SET_BUTTON,
            PAD_SET_BUTTON_ENTRY,
            &[],
            hook_pad_set_button as *const () as usize,
            &ORIG_PAD_SET_BUTTON,
        )
        .map_err(|e| format!("pad_set_button: {e}"))?;
        crate::larp_loader::detour(
            base + RVA_UI_EVENT,
            UI_EVENT_ENTRY,
            &[],
            mandy_ui_event_stub as *const () as usize,
            &UNDRESS_ORIG_UI_EVENT,
        )
        .map_err(|e| format!("ui_event: {e}"))?;
        crate::larp_loader::detour(
            base + RVA_UI_REPLY,
            UI_REPLY_ENTRY,
            &[],
            mandy_ui_reply_stub as *const () as usize,
            &UNDRESS_ORIG_UI_REPLY,
        )
        .map_err(|e| format!("ui_reply: {e}"))?;
        crate::larp_loader::detour(
            base + RVA_UI_PUSH_EVENT,
            PUSH_EVENT_ENTRY,
            &[],
            hook_ui_push_event as *const () as usize,
            &ORIG_UI_PUSH_EVENT,
        )
        .map_err(|e| format!("ui_push_event: {e}"))?;
        Ok(())
    })();

    if let Err(e) = hooks {
        log::line(format_args!("undress: hook install failed: {e}"));
        crate::tracing::warn!("mandy-overhaul: undress hooks failed: {e}");
        return;
    }

    text_labels::set_label(TXT_BRA, Some(c"Bra / Pasties"));
    text_labels::set_label(TXT_UNDERWEAR, Some(c"Underwear"));
    text_labels::set_label(TXT_ACCESSORIES, Some(c"Accessories"));
    text_labels::set_label(WW_TAB_VEHICLE_LO, Some(c"ITEMS"));
    text_labels::set_label(WW_TAB_VEHICLE_UP, Some(c"ITEMS"));
    text_labels::set_label(WW_TAB_ITEMS_LO, Some(c"CLOTHES"));
    text_labels::set_label(WW_TAB_ITEMS_UP, Some(c"CLOTHES"));
    ON.store(true, Ordering::Release);
    log::line(format_args!("undress: installed (3-tab WEAPONS|ITEMS|CLOTHES, Mandy skintone nipples 0x768f20fb + vagina 0x1ee1efb2)"));
    crate::tracing::info!("mandy-overhaul: native CLOTHES wheel (Mandy skintone nude pieces) installed");
}
