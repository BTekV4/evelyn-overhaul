//! Mandy protagonist swap + Story/Mission Outfit Preserver (game build 1.0.2.1).
//!
//! 1. Every `LUCIA_MODEL` ped (player & cutscene peds) is dressed in Mandy's look (`MANDY_KEY`),
//!    giving Mandy's face, head, hair, eyes, brows, lashes, skin tone, nails, and body shape.
//! 2. Whenever the game dresses or builds Lucia in a Lucia story/mission look (e.g., prison
//!    jumpsuit, prison ankle monitor, community service vest, heist gear, cutscene outfits),
//!    we capture that original look, keep its files loaded, extract ONLY its wearable clothing &
//!    accessory pieces (verified against `RVA_ITEM_DEF` slot hashes + `LUCIA_BODY` exclusion),
//!    and atomically swap Mandy's default clothes for those exact story clothing pieces on the
//!    game's script thread under `RVA_NATIVES_LOCK`.
//! 3. NPC Mandy peds (`MANDY_KEY`) are swapped to Lucia (`swap_places`), so there are no twin Mandys.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use super::hook::{self, Patch, Regs};
use super::{log, mem};

// --- Verified game RVAs (build 1.0.2.1) ---
const MAP_COUNT: usize = 0x076d_5cd4;
const MAP_BUCKETS: usize = 0x076d_5cd8;
const IN_USE: usize = 0x076d_5cc0;
const RECORDS: usize = 0x076d_5c98;
const STRIDE: usize = 0x076d_5ca0;
const BUCKET: usize = 0x58;
const NO_MODEL: u32 = 0x3f_ffff;
const RECORD_WARDROBE: usize = 0x21c;
const MOST_LOOKS: usize = 128;

const RVA_PLAYER_PED: usize = 0x0ab5_6e38;
const CREATE_PLAYER: usize = 0x0267_38d0;
const CREATE_PLAYER_PROLOGUE: [u8; 10] = [0x56, 0x57, 0x53, 0x48, 0x81, 0xEC, 0xC0, 0x01, 0x00, 0x00];
const APPLY_OUTFIT: usize = 0x0277_8520;
const APPLY_OUTFIT_PROLOGUE: [u8; 19] = [
    0x41, 0x57, 0x41, 0x56, 0x41, 0x55, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x81, 0xEC, 0x08, 0x01, 0x00, 0x00,
];
const BUILD_PED: usize = 0x00dc_3fb0;
const BUILD_PED_PROLOGUE: [u8; 14] = [0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53, 0x48, 0x83, 0xEC, 0x60];
const WRAPPER_DRESS_SITE: usize = 0x019e_4ec8;
const EVERY_FRAME_SITE: usize = 0x021f_1fe4;
const EVERY_FRAME_TARGET: usize = 0x00c4_ce10;
const DEFAULT_LOOK: usize = 0x05b5_6080;
const LOAD_LOOK: usize = 0x05ba_fa20;

// Composer / piece inspection RVAs.
const RVA_COMPOSER_LOCK: usize = 0x0789_5ab8;
const RVA_REQ_ALLOC: usize = 0x01ad_8d40;
const RVA_REQ_RELEASE: usize = 0x01ad_8a70;
const RVA_REQ_CLEAR: usize = 0x0277_50b0;
const RVA_REQ_ADD_LOOK: usize = 0x0277_5560;
const RVA_REQ_GET: usize = 0x0277_2490;
const RVA_ITEM_DEF: usize = 0x0006_5fb0;
const RVA_IS_BODY_SLOT: usize = 0x011d_6060;
const SLOT_BODYNIPPLES: u32 = 0x560b_fb65;
const LUCIA_NIPPLES: u32 = 0xc4a5_0ff5;

/// Lucia's bare-layer items carried by revealing outfits (e.g. ExtendedShops NPC clothing) ->
/// Evelyn's tone-matched equivalents: (lucia item, evelyn item, slot). Without the swap they
/// are dropped as body and the skin shows nothing where they should be.
const NUDE_SWAP: [(u32, u32, u32); 2] = [
    (0x5ba5_864b, 0x1ee1_efb2, 0xc8bc_4e01),      // female genitals -> tone-model piece (Evelyn's 0x30724411 has no holder loaded)
    (0x1058_a252, 0x1058_a252, 0xa228_cc57),      // shared fr1 pubic hair
];

/// Evelyn's anatomy worn with every look, dressed or not (what Modmee's anatomy did for the played
/// body): her nipples, vulva and pubic hair, so any revealing outfit shows them.
const EVELYN_ANATOMY: [(u32, u32); 3] = [
    (LUCIA_NIPPLES, SLOT_BODYNIPPLES),
    (0x1ee1_efb2, 0xc8bc_4e01),
    (0x1058_a252, 0xa228_cc57),
];
static NUDE_SWAP_LOGS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
const BASE_VARIANT: u32 = 0x44e2_1c90;

// Atomic clothing request & worn-list RVAs (verified against 0x143850c10).
const RVA_PUT_PIECE: usize = 0x0385_0c10;
const PUT_PIECE_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56];
const RVA_GET_PED_COMP: usize = 0x00fe_83b0;
const RVA_GET_PED_FLAGS: usize = 0x04ef_6280;
const RVA_COMP_USE_REQ: usize = 0x00ab_f950;
const RVA_GET_REQ_INFO: usize = 0x04e5_9150;
const RVA_REQ_INIT: usize = 0x01aa_b2b0;
const RVA_REQ_ATTACH: usize = 0x01ad_8a60;
const RVA_REQ_REMOVE: usize = 0x0277_7040;
const RVA_REQ_ADD: usize = 0x01d8_e120;
const RVA_REQ_SUBMIT: usize = 0x0279_93d0;
const RVA_PED_POOL: usize = 0x0abb_6918;
const RVA_CB1_INVOKE: usize = 0x0279_9230;
const RVA_CB1_COPY: usize = 0x0236_c450;
const RVA_CB2_INVOKE: usize = 0x0279_9220;
const RVA_CB2_COPY: usize = 0x013b_41f0;
const RVA_CB_NOOP: usize = 0x0000_4380;
const RVA_COMP_MUL: usize = 0x0abb_eecc;
const RVA_COMP_TABLE: usize = 0x0abb_eed8;
const RVA_COMP_POOL: usize = 0x0abb_eee8;

// Natives lock hook (script thread execution).
const RVA_LOCK: usize = 0x0000_4b40;
const LOCK_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x56];
const RVA_UNLOCK: usize = 0x04d9_dab0;
const RVA_NATIVES_LOCK: usize = 0x0aad_44e0;

// --- Character & body hashes ---
const LUCIA_KEY: u64 = 0x6b13_b6b4_3f95_9856;
// EVELYN ANDREWS swap: model key = murmur3_x64_128("cs_evelyn_andrews") low 64 bits
// (same hash family as Mandy's key: murmur3_x64_128("cs_mandy") == 0x9546_0bfd_b390_7738).
const MANDY_KEY: u64 = 0x0f44_9c92_0c32_c876;
/// Dancer ped model (`packs.rpf@3a60010`) that registers BOTH Mandy's skintone-matched nipples
/// (`0x768f_20fb`) AND Mandy's skintone-matched female genitals (`0x1ee1_efb2`, lower diffuse
/// `0x02c1b0930d8c1f3f`, byte-for-byte identical to Mandy's `bodylowers` `0x2d33_8191`).
// Tone model ("dancer", packs.rpf@3a60010): registers the skintone-matched nude pieces.
// Evelyn's skin tone is within 1 RGB unit of it (179/136/122 upper / 174/136/125 lower vs 181/138/123
// and 175/136/124), so its nipples 0x768f20fb (exactly Evelyn's nearest, BARE_NEAREST 0x2e983408->0x768f20fb)
// and genitals 0x1ee1efb2 are used for her too.
const MANDY_TONE_MODEL_KEY: u64 = 0x60c2_ed33_168c_a0ab;

const MANDY_BODY_UPPERS: u32 = 0x2e98_3408; // Evelyn bodyuppers (modmee: upper 2e983408)
const MANDY_BODY_LOWERS: u32 = 0x26ed_03a6; // Evelyn bodylowers (modmee: lower 26ed03a6)
const MANDY_HEAD: u32 = 0xae75_d3a9;        // Evelyn head (modmee: head ae75d3a9)
const MANDY_DEFAULT_TANK: u32 = 0;
const MANDY_DEFAULT_SHORTS: u32 = 0;
const MANDY_DEFAULT_NECKLACE: u32 = 0;

const LUCIA_BODY_UPPERS: u32 = 0x492e_ee75;
const LUCIA_BODY_LOWERS: u32 = 0x07d2_7af3;

/// Mandy's own body/head/hair/shape/nude pieces: NEVER copied onto NPC Lucia during reverse swap.
const MANDY_BODY: [u32; 9] = [
    MANDY_BODY_UPPERS,
    MANDY_BODY_LOWERS,
    MANDY_HEAD,
    0xbf17_95af, // Evelyn default hair (hair kit BF1795AF)
    0,           // hair color: not identified yet
    0,           // bodyshape preset: not identified yet
    0x768f_20fb, // tone-matched nipples (same piece as Evelyn's nearest)
    0x1ee1_efb2, // tone-matched female genitals (skin 175/136/124 vs Evelyn 174/136/125)
    0x1058_a252, // shared fr1 pubic hair
];

/// Lucia's own body/head/invisible-bra/nude pieces: NEVER copied onto Mandy.
#[rustfmt::skip]
const LUCIA_BODY: [u32; 28] = [
    0x0156_dbab, 0x06be_d6f8, 0x07d2_7af3, 0x144e_6ee3, 0x1c2a_333b, 0x1da9_07af, 0x202c_c73f, 0x343c_3d48,
    0x4086_335a, 0x492e_ee75, 0x4940_0ca6, 0x5ba5_864b, 0x5ca5_6403, 0x5f68_91a8, 0x6675_a3a8, 0x998d_7603,
    0x9b09_8d4e, 0xa4ee_28a8, 0xabc6_37da, 0xb669_3d58, 0xc4a5_0ff5, 0xc692_bc3f, 0xcd0b_9b15, 0xdc18_0dce,
    0xdd50_0b66, 0xdde9_3772, 0xf058_5a87, 0xf4bb_0664,
];

/// Shared nude/invisible-underlayer pieces that the game's outfit composer often attaches even onto
/// pure Mandy custom outfits (`has_mandy_body == true`). Still excluded by `LUCIA_BODY` when copying
/// story clothing onto Mandy, but MUST NOT by themselves trigger swapping a valid Mandy custom outfit
/// back to `MANDY_LOOK` (default crop top & shorts).
const LUCIA_NUDE_OR_INVIS: [u32; 3] = [
    0x5ba5_864b, // female genitals
    0xc4a5_0ff5, // nipples
    0x4940_0ca6, // invisible bra underlayer
];

/// Strictly wearable outer/under clothing & accessory slots (verified against decoded Lucia & Mandy PSOs).
/// NEVER includes Heads, EYES, eyecaps, teeth, bodyuppers, bodylowers, brows, lashes, SKINTONE,
/// Hair, haircolor, fingernails, toenails, BODYNIPPLES, bodygenitals, bodyhairgenitals, piercings,
/// or any body-shape region parameter.
#[rustfmt::skip]
const CLOTHING_SLOTS: &[u32] = &[
    // Tops & outerwear
    0xb717_4333, // Tshirts
    0x3f50_f104, // Tanktops
    0x1b3e_549c, // shirts
    0x70d4_be6a, // Hoodies
    0xb82d_0dba, // Jackets
    0xac64_1c9a, // GILETS (hi-vis vest)
    0xe06d_30ce, // Coats
    0x485e_e834, // Vests
    0x1f46_faee, // Sweaters
    0x690f_fee0, // outer top variant
    0x96b7_9275, // bodice
    0x1b2a_e76c, // outer layer
    // One-pieces / jumpsuits / dresses / uniforms
    0xac82_ad6b, // Fullbody (boilersuit / jumpsuit / romper / scuba)
    0x8024_7d56, // Jumpsuits
    0xe067_789f, // dress
    0xa292_6f9b, // Dresses
    0xa90a_e93c, // Overalls
    0xbcfe_ad6c, // Rompers
    0xf2a8_5059, // Bodysuits
    // Bottoms
    0x1d4c_528a, // Pants
    0x9173_11a8, // Shorts
    0xa0e3_ab7f, // Skirts
    // Footwear
    0xd7c6_badd, // Shoes
    0x777e_c6ef, // Boots
    0x7b42_0f92, // socks
    // Underwear & swimwear
    0xa997_270c, // Bras
    0x3459_6ce1, // basetops
    0xb26e_035d, // lingerie
    0x1fa3_2872, // Swimsuit
    0x768b_c00a, // undies
    0x4e34_7dc1, // basebottoms
    // Mission / prison / wearable accessories
    0xc612_ee21, // ankletsprison (prison ankle monitor)
    0x76f0_e272, // apronwaist
    0xcb93_90d3, // beltattachmentmilitary
    0x192e_2c0b, // braceletbangle
    0x284f_1925, // Necklaces
    0x5fc2_9285, // Neckwear
    0xe42f_a6f7, // Bracelets
    0x7fe8_4e9e, // watches
    0xd49a_5421, // SHADES
    0xaa76_2282, // specs
    0xb8f8_d0ae, // Bandanas
    0x7939_aa29, // Rings
    0x9925_c067, // HATS
    0x119f_1244, // helmets
    0x7505_ef42, // Masks
    0x7a4c_dfc3, // goggles
    0xbcc9_a791, // Headphones
    0x2a22_b906, // Scarves
    0xa6d1_34c6, // Belts
    0xbf71_8b3a, // WRAPS
    0xeabe_0032, // Gloves
    0xa0d2_7180, // backpacks
    0xf8bb_65be, // ArmorTorso
    0x2385_8dce, // ArmorArm
    0x2558_4db6, // camera
    0xa478_703e, // Lights
    0xf964_bfb7, // tags
];

/// Work boots (`bootswork_fr1_005_mid_fh_full`) whose static PSO slot is 0 (inherited from parent).
const KNOWN_EXTRA_CLOTHING: &[u32] = &[0x80af_50fc];

/// Additional strictly wearable clothing/accessory slots (bikinis, swimwear, stockings, leggings,
/// earrings, glasses, bags, chokers, caps, pasties, etc.) used by both protagonist custom outfits
/// and NPC scene outfits. Strictly clothing & wearable accessories ONLY — never body/head/hair/skin.
#[rustfmt::skip]
const EXTRA_CLOTHING_SLOTS: &[u32] = &[
    0x8ac8_0303, // earrings
    0x05cb_9f45, // glasses
    0x05e4_7ca6, // eyewear
    0x1a5c_8a82, // ties
    0x6bc9_3976, // bags
    0x647d_89bd, // chokers
    0xb712_aa9f, // stockings
    0x4217_f5c3, // tights
    0x4741_de6a, // wristbands
    0xf9ad_1a06, // headwear
    0xf9ca_e184, // caps
    0xc295_9683, // hoods
    0xb6db_b95b, // bikinis
    0x70dd_e480, // swimwear
    0x0129_0b85, // swimsuits
    0x889e_f311, // purses
    0x8d15_0d40, // handbags
    0xf408_b0aa, // leggings
    0xcec8_ada4, // armwear
    0xe883_28f4, // legwear
    0x0070_9f57, // footwear
    0x6bf6_6a42, // eyepatch
    0xa902_11c3, // visors
    0xb448_9362, // tapes (X-pasties)
];

/// Clothing slots that cover the chest (so `LUCIA_NIPPLES` is not needed when one is present).
#[rustfmt::skip]
const NPC_CHEST_COVERING_SLOTS: &[u32] = &[
    0xb717_4333, 0x3f50_f104, 0x1b3e_549c, 0x70d4_be6a, 0xb82d_0dba, 0xac64_1c9a, 0x690f_fee0,
    0x96b7_9275, 0xe067_789f, 0xac82_ad6b, 0xa292_6f9b, 0x8024_7d56, 0xa90a_e93c, 0xbcfe_ad6c,
    0xf2a8_5059, 0xe06d_30ce, 0x485e_e834, 0x1f46_faee, 0x1b2a_e76c, 0xa997_270c, 0x3459_6ce1,
    0xb26e_035d, 0x1fa3_2872, 0xb6db_b95b, 0x70dd_e480, 0x0129_0b85,
];

fn is_body_slot(slot: u32) -> bool {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 || slot == 0 {
        return false;
    }
    let f: extern "win64" fn(u32) -> u8 = unsafe { std::mem::transmute(b + RVA_IS_BODY_SLOT) };
    f(slot) != 0
}

fn is_wearable_clothing_slot(slot: u32) -> bool {
    (CLOTHING_SLOTS.contains(&slot) || EXTRA_CLOTHING_SLOTS.contains(&slot)) && !is_body_slot(slot)
}

fn is_npc_chest_covering_slot(slot: u32) -> bool {
    NPC_CHEST_COVERING_SLOTS.contains(&slot)
}

// --- Global state ---
static BASE: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static MANDY_ORIG_LOCK: AtomicUsize = AtomicUsize::new(0);
#[unsafe(no_mangle)]
static MANDY_NATIVES_LOCK: AtomicUsize = AtomicUsize::new(usize::MAX);

static LUCIA_RECORD: AtomicUsize = AtomicUsize::new(0);
static LUCIA_NUMBER: AtomicUsize = AtomicUsize::new(NO_MODEL as usize);
static LUCIA_OWN_LOOK: AtomicUsize = AtomicUsize::new(0);
static MANDY_RECORD: AtomicUsize = AtomicUsize::new(0);
static MANDY_NUMBER: AtomicUsize = AtomicUsize::new(NO_MODEL as usize);
static MANDY_LOOK: AtomicUsize = AtomicUsize::new(0);
static MANDY_FILED: AtomicUsize = AtomicUsize::new(0);
static READY: AtomicBool = AtomicBool::new(false);
static BUSY: AtomicBool = AtomicBool::new(false);
static MANDY_LOADED: AtomicBool = AtomicBool::new(false);
static MANDY_NUDE_PACK_REQ: AtomicBool = AtomicBool::new(false);
static MANDY_NUDE_PACK_ASKED: AtomicBool = AtomicBool::new(false);
static STAND_IN_ASKED: AtomicBool = AtomicBool::new(false);

static HAS_WORK: AtomicBool = AtomicBool::new(false);
static HAS_STORY: AtomicBool = AtomicBool::new(false);
static HAS_NPC_WORK: AtomicBool = AtomicBool::new(false);
static HAS_NPC_STORY: AtomicBool = AtomicBool::new(false);
static IN_FRAME_TICK: AtomicBool = AtomicBool::new(false);
static WAS_IN_SHOP: AtomicBool = AtomicBool::new(false);
static LAST_SHOP_MS: AtomicU64 = AtomicU64::new(0);
/// The shop only signals while its UI changes: keep the session open this long after the last one.
const SHOP_EXIT_GRACE_MS: u64 = 8_000;
/// Fixed epoch for a clone dressed from the player's custom outfit: dress it once, then leave it.
const CLONE_CUSTOM_EPOCH: u64 = u64::MAX;
static FRAME_TICKS: AtomicU64 = AtomicU64::new(0);
static LAST_RESOLVE_MS: AtomicU64 = AtomicU64::new(0);
static LAST_SCRIPT_MS: AtomicU64 = AtomicU64::new(0);
static LAST_STORY_MS: AtomicU64 = AtomicU64::new(0);
static LAST_WATCHDOG_MS: AtomicU64 = AtomicU64::new(0);
static LAST_CUSTOM_SCAN_MS: AtomicU64 = AtomicU64::new(0);
static CUSTOM_EPOCH: AtomicU64 = AtomicU64::new(0);
static CUSTOM_RECOVERIES: AtomicU32 = AtomicU32::new(0);
static PLAYER_DIAG_LOGS: AtomicU32 = AtomicU32::new(0);
static GEN_SEQ: AtomicU64 = AtomicU64::new(1);

static WEARS_LAST: Mutex<Option<((u64, [u8; 12], u8, u32), Instant)>> = Mutex::new(None);
const WEARS_RUN: Duration = Duration::from_millis(1000);

type Pieces = Vec<(u32, u32)>;
type ClothingList = Vec<(u32, u32, u32)>; // (item, variant, slot)
static PIECES_SEEN: Mutex<Vec<((u32, u32), Pieces)>> = Mutex::new(Vec::new());
static ASKED_LOOKS: Mutex<Vec<((u32, u32, u32), usize)>> = Mutex::new(Vec::new());
static LUCIA_PEDS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static MANDY_PEDS: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());

#[derive(Clone)]
struct StoryTarget {
    epoch: u64,
    id: u32,
    filed: u32,
    look_ptr: usize,
    raw_pieces: Option<Pieces>,
    clothing: Option<ClothingList>,
    captured_ms: u64,
    captured_frame: u64,
}

#[derive(Clone, Copy)]
struct ApplyStatus {
    epoch: u64,
    done: bool,
    attempts: u32,
    busy_retries: u32,
    recoveries: u32,
    last_attempt_ms: u64,
}

impl ApplyStatus {
    fn fresh(epoch: u64) -> Self {
        Self { epoch, done: false, attempts: 0, busy_retries: 0, recoveries: 0, last_attempt_ms: 0 }
    }
}

// Player protagonist outfit state — completely isolated from non-player clone LUCIA_MODEL peds
// so clone peds spawned during gameplay, mirrors, or Map/Pause can NEVER evict or re-arm the player.
static PLAYER_TARGET: Mutex<Option<StoryTarget>> = Mutex::new(None);
static PLAYER_STATUS: Mutex<Option<(usize, ApplyStatus)>> = Mutex::new(None);
static PLAYER_CUSTOM_CLOTHING: Mutex<Option<ClothingList>> = Mutex::new(None);

// Fallback target captured during BUILD_PED (ped == 0) for initial save load / newly built peds.
static INITIAL_BUILD_TARGET: Mutex<Option<StoryTarget>> = Mutex::new(None);

// Non-player LUCIA_MODEL clone ped state (cutscene/mirror/UI clone peds).
static CLONE_TARGETS: Mutex<Vec<(usize, StoryTarget)>> = Mutex::new(Vec::new());
static CLONE_STATUS: Mutex<Vec<(usize, ApplyStatus)>> = Mutex::new(Vec::new());

// Reverse NPC Outfit Preserver state (Mandy's mission/scene clothing transferred onto NPC Lucia).
static NPC_LATEST_STORY: Mutex<Option<StoryTarget>> = Mutex::new(None);
static NPC_PED_TARGETS: Mutex<Vec<(usize, StoryTarget)>> = Mutex::new(Vec::new());
static NPC_PED_STATUS: Mutex<Vec<(usize, ApplyStatus)>> = Mutex::new(Vec::new());

thread_local! {
    static IN_SCRIPT_TICK: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[derive(Clone, Copy)]
struct WornPiece {
    item: u32,
    variant: u32,
    slot: u32,
}

#[derive(Clone, Copy)]
struct Step {
    item: u32,
    variant: u32,
    add: bool,
}

// --- Native lock detour stub (executes script_tick on game script threads) ---
unsafe extern "C" {
    fn mandy_lock_stub();
}

std::arch::global_asm!(
    ".globl mandy_lock_stub",
    ".p2align 4",
    "mandy_lock_stub:",
    "cmp rcx, qword ptr [rip + MANDY_NATIVES_LOCK]",
    "jne 2f",
    "push rcx",
    "push rdx",
    "push r8",
    "push r9",
    "push rax",
    "push r10",
    "push r11",
    "sub rsp, 0x60",
    "movups [rsp + 0x20], xmm0",
    "movups [rsp + 0x30], xmm1",
    "movups [rsp + 0x40], xmm2",
    "movups [rsp + 0x50], xmm3",
    "call {tick}",
    "movups xmm0, [rsp + 0x20]",
    "movups xmm1, [rsp + 0x30]",
    "movups xmm2, [rsp + 0x40]",
    "movups xmm3, [rsp + 0x50]",
    "add rsp, 0x60",
    "pop r11",
    "pop r10",
    "pop rax",
    "pop r9",
    "pop r8",
    "pop rdx",
    "pop rcx",
    "2:",
    "jmp qword ptr [rip + MANDY_ORIG_LOCK]",
    tick = sym script_tick,
);

fn at(rva: usize) -> usize {
    BASE.load(Ordering::Relaxed) + rva
}

#[derive(Clone, Copy)]
struct Model {
    number: u32,
    record: usize,
}

fn record_of(number: u32) -> Option<usize> {
    if number == NO_MODEL {
        return None;
    }
    let in_use = mem::u64(at(IN_USE))? as usize;
    if mem::u8(in_use + (number >> 3) as usize)? >> (number & 7) & 1 == 0 {
        return None;
    }
    let records = mem::u64(at(RECORDS))? as usize;
    let stride = mem::u32(at(STRIDE))? as usize;
    if records == 0 {
        return None;
    }
    let record = mem::u64(records + number as usize * stride)? as usize;
    (record != 0).then_some(record)
}

fn lookup(key: u64) -> Option<Model> {
    let buckets = u64::from(mem::u32(at(MAP_COUNT))?);
    if key == 0 || buckets == 0 {
        return None;
    }
    let bucket = at(MAP_BUCKETS) + (key % buckets) as usize * BUCKET;
    let entries = (mem::u32(bucket + 4)? as usize).min(1 << 20);
    let (keys, numbers) = (mem::u64(bucket + 8)? as usize, mem::u64(bucket + 0x18)? as usize);
    let i = (0..entries).find(|&i| mem::u64(keys + i * 8) == Some(key))?;
    let number = mem::u32(numbers + i * 4)? & NO_MODEL;
    Some(Model { number, record: record_of(number)? })
}

type DefaultLook = unsafe extern "C" fn(*mut u8, u32, u32);
type LoadLook = unsafe extern "C" fn(*mut u8, u32, *const u8, u8);

fn look_of(number: u32, index: usize) -> ([u8; 16], u32) {
    let mut look = [0u8; 16];
    let f: DefaultLook = unsafe { std::mem::transmute(at(DEFAULT_LOOK)) };
    unsafe { f(look.as_mut_ptr(), number, index as u32) };
    (look, u32::from_le_bytes([look[4], look[5], look[6], look[7]]))
}

fn ask_files(number: u32, look: usize) {
    let out: &'static mut [u8; 0x40] = Box::leak(Box::new([0u8; 0x40]));
    let f: LoadLook = unsafe { std::mem::transmute(at(LOAD_LOOK)) };
    unsafe { f(out.as_mut_ptr(), number, look as *const u8, 1) };
}

/// Ensures both Lucia's and Mandy's models are discovered and Mandy's look 0 is loaded.
fn ensure_ready() -> bool {
    if READY.load(Ordering::Acquire) {
        return true;
    }
    let Some(lucia) = lookup(LUCIA_KEY) else { return false };
    let Some(mandy) = lookup(MANDY_KEY) else { return false };
    if BUSY.swap(true, Ordering::AcqRel) {
        return false;
    }
    if !READY.load(Ordering::Acquire) {
        let lucia_look: &'static mut [u8; 16] = Box::leak(Box::new(look_of(lucia.number, 0).0));
        LUCIA_OWN_LOOK.store(lucia_look.as_ptr() as usize, Ordering::Relaxed);
        LUCIA_NUMBER.store(lucia.number as usize, Ordering::Relaxed);
        LUCIA_RECORD.store(lucia.record, Ordering::Relaxed);

        let filed = mem::u32(mandy.record + RECORD_WARDROBE).unwrap_or(0);
        let mut count = 0usize;
        let mut first = 0u32;
        while filed != 0 && count < MOST_LOOKS {
            let (l, under) = look_of(mandy.number, count);
            let id = u32::from_le_bytes([l[0], l[1], l[2], l[3]]);
            if under != filed || (count > 0 && id == first) {
                break;
            }
            if count == 0 {
                first = id;
            }
            count += 1;
        }
        if count > 0 {
            let (mandy0, _) = look_of(mandy.number, 0);
            let kept: &'static mut [u8; 16] = Box::leak(Box::new(mandy0));
            let look_ptr = kept.as_ptr() as usize;
            MANDY_LOOK.store(look_ptr, Ordering::Relaxed);
            MANDY_FILED.store(filed as usize, Ordering::Relaxed);
            MANDY_NUMBER.store(mandy.number as usize, Ordering::Relaxed);
            MANDY_RECORD.store(mandy.record, Ordering::Relaxed);
            ask_files(lucia.number, look_ptr);
            MANDY_LOADED.store(true, Ordering::Relaxed);
            READY.store(true, Ordering::Release);
            log::line(format_args!(
                "ready: Lucia model {} (rec {:#x}) -> Mandy model {} (rec {:#x}, {count} looks, look0={:02x?})",
                lucia.number,
                lucia.record,
                mandy.number,
                mandy.record,
                &mandy0[..12]
            ));
            ensure_mandy_nude_files();
        }
    }
    BUSY.store(false, Ordering::Release);
    READY.load(Ordering::Acquire)
}

/// Requests streaming of `packs.rpf@3a60010` (`MANDY_TONE_MODEL_KEY`) + Lucia's own look 0 on
/// the next `every_frame_tick` (outside `RVA_NATIVES_LOCK` to avoid lock-order inversion).
pub(crate) fn ensure_mandy_nude_files() {
    if !MANDY_NUDE_PACK_ASKED.load(Ordering::Acquire) {
        MANDY_NUDE_PACK_REQ.store(true, Ordering::Release);
    }
}

/// Runs from `every_frame_tick` (outside `RVA_NATIVES_LOCK`) when `MANDY_NUDE_PACK_REQ` is set.
fn drain_mandy_nude_pack_request() {
    if !MANDY_NUDE_PACK_REQ.swap(false, Ordering::AcqRel) {
        return;
    }
    if MANDY_NUDE_PACK_ASKED.swap(true, Ordering::AcqRel) {
        return;
    }
    let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed) as u32;
    if lucia_num == NO_MODEL {
        MANDY_NUDE_PACK_ASKED.store(false, Ordering::Release);
        MANDY_NUDE_PACK_REQ.store(true, Ordering::Release);
        return;
    }
    let lucia_own = LUCIA_OWN_LOOK.load(Ordering::Relaxed);
    if lucia_own != 0 {
        ask_files(lucia_num, lucia_own);
    }
    if let Some(tone) = lookup(MANDY_TONE_MODEL_KEY) {
        let filed = mem::u32(tone.record + RECORD_WARDROBE).unwrap_or(0);
        let mut count = 0usize;
        let mut first = 0u32;
        while count < 64 {
            let (l, under) = look_of(tone.number, count);
            let id = u32::from_le_bytes([l[0], l[1], l[2], l[3]]);
            if (filed != 0 && under != filed) || (count > 0 && id == first) {
                break;
            }
            if count == 0 {
                first = id;
            }
            let kept: &'static mut [u8; 16] = Box::leak(Box::new(l));
            let ptr = kept.as_ptr() as usize;
            ask_files(lucia_num, ptr);
            if tone.number != lucia_num {
                ask_files(tone.number, ptr);
            }
            count += 1;
        }
        log::line(format_args!(
            "mandy_nude: requested Mandy-tone pack (packs.rpf@3a60010, {count} looks) onto lucia={lucia_num} & tone={}",
            tone.number
        ));
    } else {
        MANDY_NUDE_PACK_ASKED.store(false, Ordering::Release);
    }
}

fn has_mandy_body(pieces: &[(u32, u32)]) -> bool {
    let has = |id: u32| pieces.iter().any(|&(c, _)| c == id);
    has(MANDY_BODY_UPPERS) && has(MANDY_BODY_LOWERS) && has(MANDY_HEAD)
}

fn has_lucia_body(pieces: &[(u32, u32)]) -> bool {
    pieces.iter().any(|&(c, _)| LUCIA_BODY.contains(&c))
}

/// True when `pieces` contains any of Lucia's actual head/torso/leg/eye/hand meshes
/// (i.e. `LUCIA_BODY` minus the 3 shared nude/invisible-underlayer pieces that the game's
/// outfit composer frequently attaches even onto pure Mandy custom outfits).
fn has_lucia_core_body(pieces: &[(u32, u32)]) -> bool {
    pieces.iter().any(|&(c, _)| LUCIA_BODY.contains(&c) && !LUCIA_NUDE_OR_INVIS.contains(&c))
}

/// True when `clothing` is Mandy's default crop-top + jean-shorts + gold-necklace look.
fn is_mandy_default_look(clothing: &[(u32, u32, u32)]) -> bool {
    let has = |id: u32| id != 0 && clothing.iter().any(|&(ci, _, _)| ci == id);
    has(MANDY_DEFAULT_TANK) && has(MANDY_DEFAULT_SHORTS) && has(MANDY_DEFAULT_NECKLACE)
}

fn is_mandy_default_worn(cur: &[WornPiece]) -> bool {
    let has = |id: u32| id != 0 && cur.iter().any(|w| w.item == id);
    has(MANDY_DEFAULT_TANK) && has(MANDY_DEFAULT_SHORTS) && has(MANDY_DEFAULT_NECKLACE)
}

fn diag_player(args: std::fmt::Arguments) {
    let n = PLAYER_DIAG_LOGS.fetch_add(1, Ordering::Relaxed);
    if n < 250 {
        log::line(args);
    }
}

/// Calls the game's look composer (under `RVA_COMPOSER_LOCK`) to enumerate `(item, variant)` pairs.
/// Must NOT be called while holding `RVA_NATIVES_LOCK`.
fn look_pieces(asked: u64) -> Option<Pieces> {
    let (Some(id), Some(filed)) = (mem::u32(asked as usize), mem::u32(asked as usize + 4)) else {
        return None;
    };
    if let Ok(seen) = PIECES_SEEN.lock() {
        if let Some((_, pieces)) = seen.iter().find(|s| s.0 == (id, filed)) {
            return Some(pieces.clone());
        }
    }
    type Alloc = unsafe extern "C" fn(*mut u32, *mut u8, u8);
    type OnState = unsafe extern "C" fn(u32);
    type AddLook = unsafe extern "C" fn(u32, *const u8, u8, u32) -> u8;
    type Get = unsafe extern "C" fn(u32) -> u64;
    type Lock = unsafe extern "C" fn(usize);

    let (alloc, release, clear, add_look, get, lock, unlock): (Alloc, OnState, OnState, AddLook, Get, Lock, Lock) = unsafe {
        (
            std::mem::transmute(at(RVA_REQ_ALLOC)),
            std::mem::transmute(at(RVA_REQ_RELEASE)),
            std::mem::transmute(at(RVA_REQ_CLEAR)),
            std::mem::transmute(at(RVA_REQ_ADD_LOOK)),
            std::mem::transmute(at(RVA_REQ_GET)),
            std::mem::transmute(at(RVA_LOCK)),
            std::mem::transmute(at(RVA_UNLOCK)),
        )
    };
    let the_lock = at(RVA_COMPOSER_LOCK);
    let (mut state, mut reused) = (0u32, 0u8);
    let mut pieces: Option<Pieces> = None;
    unsafe {
        lock(the_lock);
        alloc(&mut state, &mut reused, 1);
        if state != 0 && state != u32::MAX {
            clear(state);
            add_look(state, asked as *const u8, 0, 0);
            let entry = get(state) as usize;
            if entry >= 0x1_0000 {
                if let (Some(count), Some(pairs)) = (mem::u32(entry + 0x4c).filter(|n| *n <= 128), mem::u64(entry + 0x50)) {
                    pieces = (0..count as usize)
                        .map(|i| Some((mem::u32(pairs as usize + i * 8)?, mem::u32(pairs as usize + i * 8 + 4)?)))
                        .collect();
                }
            }
            clear(state);
            release(state);
        }
        unlock(the_lock);
    }
    if let Some(ref p) = pieces {
        if !p.is_empty() {
            if let Ok(mut seen) = PIECES_SEEN.lock() {
                if seen.len() < 4096 {
                    seen.push(((id, filed), p.clone()));
                }
            }
        }
    }
    pieces
}

fn item_def_ptr(item: u32) -> usize {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return 0;
    }
    let f: extern "win64" fn(u8, u32) -> usize = unsafe { std::mem::transmute(b + RVA_ITEM_DEF) };
    f(0, item)
}

/// Lock-free `ItemDef` slot lookup with up to 4 hops of `+0x04` parent inheritance when `+0x18 == 0`.
fn item_def_slot(item: u32) -> Option<u32> {
    let mut cur = item;
    for hop in 0..4 {
        let def = item_def_ptr(cur);
        if def < 0x1_0000 {
            return if hop > 0 && KNOWN_EXTRA_CLOTHING.contains(&item) {
                Some(0)
            } else {
                None
            };
        }
        let slot = mem::u32(def + 0x18)?;
        if slot != 0 {
            return Some(slot);
        }
        let parent = mem::u32(def + 0x04).unwrap_or(0);
        if parent == 0 || parent == cur {
            return Some(0);
        }
        cur = parent;
    }
    Some(0)
}

fn item_def_exists(item: u32) -> bool {
    item_def_ptr(item) >= 0x1_0000
}

fn is_clothing_piece_for(item: u32, slot: u32, excluded_body: &[u32]) -> bool {
    if excluded_body.contains(&item) {
        return false;
    }
    if is_body_slot(slot) {
        return false;
    }
    CLOTHING_SLOTS.contains(&slot)
        || EXTRA_CLOTHING_SLOTS.contains(&slot)
        || KNOWN_EXTRA_CLOTHING.contains(&item)
}

/// Lock-free extraction of wearable clothing from a piece list (never touches `RVA_COMPOSER_LOCK`).
fn extract_clothing_from_pieces(
    raw: &[(u32, u32)],
    excluded_body: &[u32],
    also_exclude_mandy: bool,
) -> (ClothingList, usize, Vec<String>) {
    let mut missing = 0usize;
    let mut kept = Vec::new();
    let mut summary = Vec::new();
    for &(item, variant) in raw {
        if let Some(&(_, ev, slot)) = NUDE_SWAP.iter().find(|&&(src, _, _)| src == item) {
            if item_def_exists(ev) {
                kept.push((ev, variant, slot));
                summary.push(format!("{item:08x}->{ev:08x}[nude swap]"));
                if NUDE_SWAP_LOGS.fetch_add(1, Ordering::Relaxed) < 40 {
                    log::line(format_args!("nude-swap: {item:08x} -> {ev:08x} (slot {slot:08x}) kept"));
                }
                continue;
            }
        }
        if excluded_body.contains(&item) || (also_exclude_mandy && MANDY_BODY.contains(&item)) {
            summary.push(format!("{item:08x}:{variant:08x}[BODY->skip]"));
            continue;
        }
        match item_def_slot(item) {
            None => {
                missing += 1;
            }
            Some(slot) => {
                if is_clothing_piece_for(item, slot, excluded_body) {
                    kept.push((item, variant, slot));
                    summary.push(format!("{item:08x}:{variant:08x}[slot={slot:08x}->KEEP]"));
                } else {
                    summary.push(format!("{item:08x}:{variant:08x}[slot={slot:08x}->skip]"));
                }
            }
        }
    }
    // Modmee's anatomy for a body-swap look: the body's own bare layers always worn.
    for &(item, slot) in &EVELYN_ANATOMY {
        if item_def_exists(item) && !kept.iter().any(|&(k, _, _)| k == item) {
            kept.push((item, BASE_VARIANT, slot));
        }
    }
    (kept, missing, summary)
}

/// Evelyn's bare-layer pieces (as worn on the swapped body): kept in live-worn snapshots so a
/// revealing outfit does not lose its nipples/genitals on a re-snapshot.
const EVELYN_NUDE: [u32; 3] = [LUCIA_NIPPLES, 0x1ee1_efb2, 0x1058_a252];

/// Lock-free extraction of wearable clothing from a live ped's `worn()` list.
fn extract_worn_clothing(cur: &[WornPiece]) -> ClothingList {
    cur.iter()
        .filter(|w| {
            EVELYN_NUDE.contains(&w.item)
                || (!LUCIA_BODY.contains(&w.item)
                    && !MANDY_BODY.contains(&w.item)
                    && (is_wearable_clothing_slot(w.slot) || KNOWN_EXTRA_CLOTHING.contains(&w.item)))
        })
        .map(|w| (w.item, w.variant, w.slot))
        .collect()
}

/// Lock-free resolution of `t.clothing` from `t.raw_pieces` via `RVA_ITEM_DEF` + `RVA_IS_BODY_SLOT`.
/// Safe to call from `outfit_entered`, `build_entered`, `every_frame_tick`, AND `script_tick`.
fn resolve_clothing_from_raw(
    t: &mut StoryTarget,
    now: u64,
    excluded_body: &[u32],
    also_exclude_mandy: bool,
    tag: &str,
) -> bool {
    if t.clothing.is_some() {
        return true;
    }
    let Some(ref raw) = t.raw_pieces else {
        return false;
    };
    let (kept, missing, summary) = extract_clothing_from_pieces(raw, excluded_body, also_exclude_mandy);
    let elapsed_frames = FRAME_TICKS.load(Ordering::Relaxed).saturating_sub(t.captured_frame);
    if missing > 0 && now.saturating_sub(t.captured_ms) < 3500 && elapsed_frames < 210 {
        return false;
    }
    if missing > 0 && elapsed_frames < 60 && now.saturating_sub(t.captured_ms) < 15_000 {
        return false;
    }
    log::line(format_args!(
        "{tag} resolved (epoch={} id={:#010x} filed={:#010x} total={} kept={} missing={}): {}",
        t.epoch,
        t.id,
        t.filed,
        raw.len(),
        kept.len(),
        missing,
        summary.join(" ")
    ));
    t.clothing = Some(kept);
    true
}

/// Persists a 16-byte copy of a captured look (deduplicated by `(model_num, id, filed)`) and asks
/// the game to stream its files for `model_num` so its clothing `ItemDef`s remain loaded.
fn persist_and_ask_look_for_model(model_num: u32, orig_appearance: u64, id: u32, filed: u32) -> usize {
    let mut raw = [0u8; 16];
    let _ = mem::bytes(orig_appearance as usize, &mut raw[..12]);
    if let Ok(mut asked) = ASKED_LOOKS.lock() {
        if let Some(&(_, ptr)) = asked.iter().find(|&&(k, _)| k == (model_num, id, filed)) {
            return ptr;
        }
        let leaked: &'static mut [u8; 16] = Box::leak(Box::new(raw));
        let ptr = leaked.as_ptr() as usize;
        if asked.len() < 256 {
            asked.push(((model_num, id, filed), ptr));
        }
        drop(asked);
        if model_num != NO_MODEL {
            ask_files(model_num, ptr);
        }
        return ptr;
    }
    let leaked: &'static mut [u8; 16] = Box::leak(Box::new(raw));
    let ptr = leaked.as_ptr() as usize;
    if model_num != NO_MODEL {
        ask_files(model_num, ptr);
    }
    ptr
}

/// Resets apply completion state for `ped` (or all tracked peds when `ped == 0`) in a per-ped map.
fn rearm_status_in(status_mtx: &Mutex<Vec<(usize, ApplyStatus)>>, ped: usize) {
    if let Ok(mut st) = status_mtx.lock() {
        if ped == 0 {
            for (_, s) in st.iter_mut() {
                s.done = false;
                s.attempts = 0;
                s.busy_retries = 0;
            }
        } else if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
            s.done = false;
            s.attempts = 0;
            s.busy_retries = 0;
        }
    }
}

fn rearm_player_status() {
    if let Ok(mut st) = PLAYER_STATUS.lock() {
        if let Some((_, ref mut s)) = *st {
            s.done = false;
            s.attempts = 0;
            s.busy_retries = 0;
            s.last_attempt_ms = 0;
        }
    }
}

fn arm_player_target_from_custom(clothing: ClothingList, reason: &str) {
    if clothing.is_empty() || is_mandy_default_look(&clothing) {
        return;
    }
    let now = log::ms();
    let epoch = GEN_SEQ.fetch_add(1, Ordering::Relaxed);
    let count = clothing.len();
    let target = StoryTarget {
        epoch,
        id: 0,
        filed: 0,
        look_ptr: 0,
        raw_pieces: None,
        clothing: Some(clothing),
        captured_ms: now,
        captured_frame: FRAME_TICKS.load(Ordering::Relaxed),
    };
    if let Ok(mut pt) = PLAYER_TARGET.lock() {
        *pt = Some(target);
    }
    if let Ok(mut ps) = PLAYER_STATUS.lock() {
        *ps = None;
    }
    HAS_STORY.store(true, Ordering::Release);
    HAS_WORK.store(true, Ordering::Release);
    log::line(format_args!("player-custom: armed restore target (epoch={epoch}, {count} pieces, reason={reason})"));
}

fn build_story_target(
    model_num: u32,
    orig_appearance: u64,
    pre_pieces: Option<Pieces>,
    excluded_body: &[u32],
    also_exclude_mandy: bool,
    tag: &str,
) -> (StoryTarget, u32) {
    let id = mem::u32(orig_appearance as usize).unwrap_or(0);
    let filed = mem::u32(orig_appearance as usize + 4).unwrap_or(0);
    let kind = mem::u32(orig_appearance as usize + 8).unwrap_or(0);
    let look_ptr = persist_and_ask_look_for_model(model_num, orig_appearance, id, filed);
    let raw_pieces = pre_pieces
        .filter(|p| !p.is_empty())
        .or_else(|| look_pieces(orig_appearance).filter(|p| !p.is_empty()));
    let now = log::ms();
    let epoch = GEN_SEQ.fetch_add(1, Ordering::Relaxed);
    let mut target = StoryTarget {
        epoch,
        id,
        filed,
        look_ptr,
        raw_pieces,
        clothing: None,
        captured_ms: now,
        captured_frame: FRAME_TICKS.load(Ordering::Relaxed),
    };
    // Lock-free immediate resolution so clothing is ready at T+0ms even while paused/in Map.
    resolve_clothing_from_raw(&mut target, now, excluded_body, also_exclude_mandy, tag);
    (target, kind)
}

/// Captures a Lucia story/mission look applied directly onto the live `player_ped`.
/// Protects against poisoning `PLAYER_TARGET` with Mandy's default crop-top + shorts sync look
/// when a non-default story or custom outfit is already active.
fn capture_player_story_look(ped: usize, orig_appearance: u64, pre_pieces: Option<Pieces>, caller_rva: u64) {
    let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed) as u32;
    let (target, kind) = build_story_target(lucia_num, orig_appearance, pre_pieces, &LUCIA_BODY, true, "story-look");

    // Check for the known kind==3 sync look carrying Lucia body + Mandy's default tank/shorts/necklace.
    if target.clothing.as_deref().is_some_and(is_mandy_default_look) {
        let has_non_default_target = PLAYER_TARGET
            .lock()
            .ok()
            .is_some_and(|pt| pt.as_ref().is_some_and(|t| !t.clothing.as_deref().is_some_and(is_mandy_default_look)));
        if has_non_default_target {
            rearm_player_status();
            HAS_STORY.store(true, Ordering::Release);
            HAS_WORK.store(true, Ordering::Release);
            diag_player(format_args!(
                "player-outfit: ignored Mandy-default sync look (ped={ped:#x} caller=+{caller_rva:#x} id={:#010x} kind={kind:#x}); re-arming existing player target",
                target.id
            ));
            return;
        }
        let saved_custom = PLAYER_CUSTOM_CLOTHING.lock().ok().and_then(|c| c.clone());
        if let Some(custom) = saved_custom.filter(|c| !c.is_empty() && !is_mandy_default_look(c)) {
            arm_player_target_from_custom(custom, "mandy-default-sync-look");
            diag_player(format_args!(
                "player-outfit: ignored Mandy-default sync look (ped={ped:#x} caller=+{caller_rva:#x} id={:#010x} kind={kind:#x}); restoring custom outfit",
                target.id
            ));
            return;
        }
    }

    let raw_len = target.raw_pieces.as_ref().map_or(0, |p| p.len());
    let resolved_len = target.clothing.as_ref().map_or(0, |c| c.len());
    let (epoch, id, filed) = (target.epoch, target.id, target.filed);
    if let Ok(mut pt) = PLAYER_TARGET.lock() {
        *pt = Some(target);
    }
    if let Ok(mut ps) = PLAYER_STATUS.lock() {
        *ps = Some((ped, ApplyStatus::fresh(epoch)));
    }
    log::line(format_args!(
        "story-look captured [player] (epoch={epoch} ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x} filed={filed:#010x} kind={kind:#x} initial_pieces={raw_len} resolved_clothing={resolved_len})"
    ));
    HAS_STORY.store(true, Ordering::Release);
    HAS_WORK.store(true, Ordering::Release);
}

/// Captures a Lucia look on a non-player `LUCIA_MODEL` ped (clone/cutscene/pre-promotion ped)
/// or during `BUILD_PED` (`ped == 0`). NEVER overwrites or re-arms an already-active `player_ped`.
fn capture_clone_or_build_story_look(ped: usize, orig_appearance: u64, pre_pieces: Option<Pieces>, caller_rva: u64) {
    let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed) as u32;
    let (target, kind) = build_story_target(lucia_num, orig_appearance, pre_pieces, &LUCIA_BODY, true, "story-look");
    let raw_len = target.raw_pieces.as_ref().map_or(0, |p| p.len());
    let resolved_len = target.clothing.as_ref().map_or(0, |c| c.len());
    let (epoch, id, filed) = (target.epoch, target.id, target.filed);

    if ped != 0 {
        if let Ok(mut map) = CLONE_TARGETS.lock() {
            if let Some(slot) = map.iter_mut().find(|(p, _)| *p == ped) {
                slot.1 = target;
            } else {
                if map.len() >= 16 {
                    map.remove(0);
                }
                map.push((ped, target));
            }
        }
        rearm_status_in(&CLONE_STATUS, ped);
        log::line(format_args!(
            "story-look captured [clone] (epoch={epoch} ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x} filed={filed:#010x} kind={kind:#x} initial_pieces={raw_len} resolved_clothing={resolved_len})"
        ));
    } else {
        if let Ok(mut init) = INITIAL_BUILD_TARGET.lock() {
            *init = Some(target);
        }
        log::line(format_args!(
            "story-look captured [build] (epoch={epoch} caller=+{caller_rva:#x} id={id:#010x} filed={filed:#010x} kind={kind:#x} initial_pieces={raw_len} resolved_clothing={resolved_len})"
        ));
    }
    HAS_STORY.store(true, Ordering::Release);
    HAS_WORK.store(true, Ordering::Release);
}

/// Reverse NPC Outfit Preserver: captures an NPC Mandy scene/mission look (e.g. Pipeworks)
/// so its wearable clothing pieces are applied onto NPC Lucia's body.
fn capture_npc_story_look(ped: usize, orig_appearance: u64, pre_pieces: Option<Pieces>) {
    let mandy_num = MANDY_NUMBER.load(Ordering::Relaxed) as u32;
    let (target, kind) = build_story_target(mandy_num, orig_appearance, pre_pieces, &MANDY_BODY, false, "npc-story-look");
    let raw_len = target.raw_pieces.as_ref().map_or(0, |p| p.len());
    let resolved_len = target.clothing.as_ref().map_or(0, |c| c.len());
    let (epoch, id, filed) = (target.epoch, target.id, target.filed);

    if ped != 0 {
        if let Ok(mut map) = NPC_PED_TARGETS.lock() {
            if let Some(slot) = map.iter_mut().find(|(p, _)| *p == ped) {
                slot.1 = target.clone();
            } else {
                if map.len() >= 16 {
                    map.remove(0);
                }
                map.push((ped, target.clone()));
            }
        }
    }
    if let Ok(mut latest) = NPC_LATEST_STORY.lock() {
        *latest = Some(target);
    }
    rearm_status_in(&NPC_PED_STATUS, ped);
    log::line(format_args!(
        "npc-story-look captured (epoch={epoch} ped={ped:#x} id={id:#010x} filed={filed:#010x} kind={kind:#x} initial_pieces={raw_len} resolved_clothing={resolved_len})"
    ));
    HAS_NPC_STORY.store(true, Ordering::Release);
    HAS_NPC_WORK.store(true, Ordering::Release);
}

fn note_mandy_ped(ped: usize, caller_rva: u64) {
    if ped < 0x1_0000 {
        return;
    }
    let now = log::ms();
    let mut peds = MANDY_PEDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = peds.iter_mut().find(|(p, _)| *p == ped) {
        slot.1 = now;
    } else {
        if peds.len() >= 12 {
            peds.remove(0);
        }
        peds.push((ped, now));
        log::line(format_args!("saw MANDY_MODEL NPC ped {ped:#x} (from +{caller_rva:#x})"));
    }
}

fn note_lucia_ped(ped: usize, caller_rva: u64) {
    if ped < 0x1_0000 {
        return;
    }
    let now = log::ms();
    let mut peds = LUCIA_PEDS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(slot) = peds.iter_mut().find(|(p, _)| *p == ped) {
        slot.1 = now;
    } else {
        if peds.len() >= 12 {
            peds.remove(0);
        }
        peds.push((ped, now));
        let is_player = player_ped() == Some(ped);
        log::line(format_args!("saw LUCIA_MODEL ped {ped:#x} (is_player={is_player}, from +{caller_rva:#x})"));
    }
}

/// Decides whether `appearance` should be replaced by Mandy's look (`Some(mandy_look)`), or left
/// untouched (`None`, e.g. single overlay pieces kind 1, Mandy's own looks, or composed outfits
/// that already hold Mandy's body without Lucia's core body meshes).
/// Returns `(replacement_look, pre_read_pieces)`. Pure / read-only (safe to call from `dress_called`).
fn should_swap_lucia(appearance: u64) -> (Option<u64>, Option<Pieces>) {
    if appearance < 0x1_0000 || !ensure_ready() {
        return (None, None);
    }
    let Some(filed) = mem::u32(appearance as usize + 4) else {
        return (None, None);
    };
    let kind_byte = mem::u8(appearance as usize + 8).unwrap_or(0) & 0xf;
    if kind_byte == 1 {
        // Single overlay piece (e.g. bag/prop): leave untouched.
        return (None, None);
    }
    if filed as usize == MANDY_FILED.load(Ordering::Relaxed) {
        // Already Mandy's look.
        return (None, None);
    }
    if kind_byte == 3 {
        let pieces = look_pieces(appearance);
        if let Some(ref p) = pieces {
            if has_mandy_body(p) && !has_lucia_core_body(p) {
                // Already Mandy wearing her outfit (even if shared nude/invis-bra hashes are attached).
                return (None, pieces);
            }
        }
        return (Some(MANDY_LOOK.load(Ordering::Relaxed) as u64), pieces);
    }
    (Some(MANDY_LOOK.load(Ordering::Relaxed) as u64), None)
}

fn ensure_mandy_files_this_session() {
    if !MANDY_LOADED.swap(true, Ordering::Relaxed) {
        let look = MANDY_LOOK.load(Ordering::Relaxed);
        let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed) as u32;
        if look != 0 && lucia_num != NO_MODEL {
            ask_files(lucia_num, look);
            log::line(format_args!("new session: re-asked Mandy's look files for Lucia model {lucia_num}"));
        }
    }
}

/// Reverse swap places + Reverse NPC Outfit Preserver:
/// NPC Mandy (`MANDY_KEY`) wears Lucia's body/face (`LUCIA_OWN_LOOK`) while preserving Mandy's
/// scene/mission clothing pieces (e.g. Pipeworks / Billy's House outfits) via `capture_npc_story_look`.
fn swap_npc_mandy(regs: &mut Regs, what: &str, ped: u64) {
    let own = LUCIA_OWN_LOOK.load(Ordering::Relaxed) as u64;
    let appearance = regs.rdx;
    if own == 0 || appearance < 0x1_0000 {
        return;
    }
    let kind = mem::u8(appearance as usize + 8).unwrap_or(0) & 0xf;
    if kind == 1 {
        // Single overlay piece (prop/bag): leave untouched.
        return;
    }
    let filed = mem::u32(appearance as usize + 4).unwrap_or(0);
    let own_filed = mem::u32(own as usize + 4).unwrap_or(0);
    if filed == own_filed {
        // Game directly re-applied Lucia's own look onto NPC Mandy: re-arm active NPC clothing if any.
        if ped != 0 && HAS_NPC_STORY.load(Ordering::Acquire) {
            rearm_status_in(&NPC_PED_STATUS, ped as usize);
            HAS_NPC_WORK.store(true, Ordering::Release);
        }
        return;
    }
    let mut pre_pieces: Option<Pieces> = None;
    if kind == 3 {
        let pieces = look_pieces(appearance);
        if let Some(ref p) = pieces {
            if has_lucia_body(p) && !has_mandy_body(p) {
                // Already NPC Lucia wearing her preserved outfit.
                return;
            }
        }
        pre_pieces = pieces;
    } else if kind != 4 {
        return;
    }
    if !STAND_IN_ASKED.swap(true, Ordering::Relaxed) {
        let mandy_num = MANDY_NUMBER.load(Ordering::Relaxed) as u32;
        if mandy_num != NO_MODEL {
            ask_files(mandy_num, own as usize);
            log::line(format_args!("swap_places: asked Lucia's look files for NPC Mandy model {mandy_num}"));
        }
    }
    capture_npc_story_look(ped as usize, appearance, pre_pieces);
    log::line(format_args!("swap_places: NPC Mandy {what} as Lucia w/ outfit preserver (ped={ped:#x})"));
    regs.rdx = own;
}

// --- Game hooks ---

unsafe extern "C" fn outfit_entered(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    if regs.rcx < 0x1_0000 {
        return;
    }
    let _ = ensure_ready();
    let Some(record) = mem::u64(regs.rcx as usize + 0x20) else {
        return;
    };
    let lucia_rec = LUCIA_RECORD.load(Ordering::Relaxed) as u64;
    let mandy_rec = MANDY_RECORD.load(Ordering::Relaxed) as u64;
    let caller_rva = regs.ret.wrapping_sub(BASE.load(Ordering::Relaxed) as u64);
    if lucia_rec != 0 && record == lucia_rec {
        let ped = regs.rcx as usize;
        note_lucia_ped(ped, caller_rva);
        let is_player = player_ped() == Some(ped);
        let (swap_to, pre_pieces) = should_swap_lucia(regs.rdx);
        if let Some(mandy_look) = swap_to {
            ensure_mandy_files_this_session();
            let orig = regs.rdx;
            if is_player {
                capture_player_story_look(ped, orig, pre_pieces, caller_rva);
            } else {
                capture_clone_or_build_story_look(ped, orig, pre_pieces, caller_rva);
            }
            regs.rdx = mandy_look;
        } else if regs.rdx >= 0x1_0000 {
            let id = mem::u32(regs.rdx as usize).unwrap_or(0);
            let filed = mem::u32(regs.rdx as usize + 4).unwrap_or(0);
            let kind = mem::u32(regs.rdx as usize + 8).unwrap_or(0);
            let kind_byte = (kind & 0xf) as u8;
            let mandy_filed = MANDY_FILED.load(Ordering::Relaxed);
            if mandy_filed != 0 && filed as usize == mandy_filed {
                if is_player {
                    if crate::undress::in_shop_or_wardrobe(log::ms()) {
                        diag_player(format_args!(
                            "player-outfit: mandy-look in shop/wardrobe (ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x}); ignored"
                        ));
                    } else if PLAYER_TARGET.lock().ok().is_some_and(|pt| pt.is_some()) {
                        rearm_player_status();
                        HAS_WORK.store(true, Ordering::Release);
                        log::line(format_args!(
                            "mandy-look re-applied on player ped={ped:#x} (caller=+{caller_rva:#x}); re-arming active story outfit"
                        ));
                    } else {
                        let custom = PLAYER_CUSTOM_CLOTHING.lock().ok().and_then(|c| c.clone());
                        if let Some(custom) = custom.filter(|c| !c.is_empty() && !is_mandy_default_look(c)) {
                            arm_player_target_from_custom(custom, "mandy-look-reapply");
                            diag_player(format_args!(
                                "player-outfit: mandy-look re-applied (ped={ped:#x} caller=+{caller_rva:#x}); restoring custom outfit"
                            ));
                        } else {
                            diag_player(format_args!(
                                "player-outfit: mandy-look applied (ped={ped:#x} caller=+{caller_rva:#x}); no active story/custom outfit"
                            ));
                        }
                    }
                } else if HAS_STORY.load(Ordering::Acquire) {
                    rearm_status_in(&CLONE_STATUS, ped);
                    HAS_WORK.store(true, Ordering::Release);
                    log::line(format_args!(
                        "mandy-look re-applied on clone ped={ped:#x} (caller=+{caller_rva:#x}); re-arming clone"
                    ));
                }
            } else if kind_byte == 3 && is_player {
                if let Some(ref pieces) = pre_pieces {
                    let (clothes, missing, extract_summary) =
                        extract_clothing_from_pieces(pieces, &LUCIA_BODY, true);
                    let in_shop = crate::undress::in_shop_or_wardrobe(log::ms());
                    if !clothes.is_empty() && is_mandy_default_look(&clothes) && !in_shop {
                        let has_non_default_target = PLAYER_TARGET
                            .lock()
                            .ok()
                            .is_some_and(|pt| pt.as_ref().is_some_and(|t| !t.clothing.as_deref().is_some_and(is_mandy_default_look)));
                        if has_non_default_target {
                            rearm_player_status();
                            HAS_WORK.store(true, Ordering::Release);
                            diag_player(format_args!(
                                "player-outfit: Mandy-default kind=3 look (ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x}); re-arming story target"
                            ));
                        } else {
                            let custom = PLAYER_CUSTOM_CLOTHING.lock().ok().and_then(|c| c.clone());
                            if let Some(custom) = custom.filter(|c| !c.is_empty() && !is_mandy_default_look(c)) {
                                arm_player_target_from_custom(custom, "mandy-default-kind3");
                                diag_player(format_args!(
                                    "player-outfit: Mandy-default kind=3 look (ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x}); restoring custom outfit"
                                ));
                            }
                        }
                    } else if !clothes.is_empty() || missing == 0 {
                        // Valid player Mandy outfit passed through: supersedes any older story target.
                        if let Ok(mut pt) = PLAYER_TARGET.lock() {
                            *pt = None;
                        }
                        if let Ok(mut ps) = PLAYER_STATUS.lock() {
                            *ps = None;
                        }
                        CUSTOM_RECOVERIES.store(0, Ordering::Relaxed);
                        let count = clothes.len();
                        if let Ok(mut custom) = PLAYER_CUSTOM_CLOTHING.lock() {
                            // missing > 0: partial list; the 1 s live scan snapshots it instead.
                            if missing > 0 || clothes.is_empty() || is_mandy_default_look(&clothes) {
                                *custom = None;
                            } else {
                                *custom = Some(clothes);
                                CUSTOM_EPOCH.store(GEN_SEQ.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                            }
                        }
                        diag_player(format_args!(
                            "player-outfit: passed Mandy kind=3 (ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x} filed={filed:#010x} pieces={} clothes={count}); cleared stale story target",
                            pieces.len()
                        ));
                        diag_player(format_args!(
                            "player-outfit: kind=3 raw [{}]",
                            extract_summary.join(" ")
                        ));
                    }
                }
            } else if is_player {
                static PASS_LOGS: AtomicU32 = AtomicU32::new(0);
                if PASS_LOGS.fetch_add(1, Ordering::Relaxed) < 40 {
                    log::line(format_args!(
                        "player-outfit: pass-through (ped={ped:#x} caller=+{caller_rva:#x} id={id:#010x} filed={filed:#010x} kind={kind:#x})"
                    ));
                }
            }
        }
    } else if mandy_rec != 0 && record == mandy_rec {
        let ped = regs.rcx;
        note_mandy_ped(ped as usize, caller_rva);
        swap_npc_mandy(regs, "dressed", ped);
    }
}

unsafe extern "C" fn build_entered(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    let _ = ensure_ready();
    let number = (regs.rcx as u32 & NO_MODEL) as usize;
    let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed);
    let mandy_num = MANDY_NUMBER.load(Ordering::Relaxed);
    let caller_rva = regs.ret.wrapping_sub(BASE.load(Ordering::Relaxed) as u64);
    if lucia_num != NO_MODEL as usize && number == lucia_num {
        let (swap_to, pre_pieces) = should_swap_lucia(regs.rdx);
        if let Some(mandy_look) = swap_to {
            ensure_mandy_files_this_session();
            let orig = regs.rdx;
            capture_clone_or_build_story_look(0, orig, pre_pieces, caller_rva);
            regs.rdx = mandy_look;
        }
    } else if mandy_num != NO_MODEL as usize && number == mandy_num {
        swap_npc_mandy(regs, "built", 0);
    }
}

unsafe extern "C" fn dress_called(regs: *mut Regs) {
    let regs = unsafe { &mut *regs };
    regs.rax = 0;
    if regs.rcx < 0x1_0000 {
        return;
    }
    let lucia_rec = LUCIA_RECORD.load(Ordering::Relaxed) as u64;
    if lucia_rec == 0 || mem::u64(regs.rcx as usize + 0x20) != Some(lucia_rec) {
        return;
    }
    if should_swap_lucia(regs.rdx).0.is_none() {
        return;
    }
    let mut look = [0u8; 12];
    if !mem::bytes(regs.rdx as usize, &mut look) {
        return;
    }
    let composed = look[8] & 0xf == 3;
    let asked = (regs.rcx, look, regs.r8 as u8, regs.r9 as u32);
    let now = Instant::now();
    let Ok(mut last) = WEARS_LAST.lock() else {
        return;
    };
    if let Some((before, when)) = last.as_ref() {
        if !composed && *before == asked && now.duration_since(*when) < WEARS_RUN {
            regs.rax = 1;
        }
    }
    *last = Some((asked, now));
}

unsafe extern "C" fn create_entered(_regs: *mut Regs) {
    if IN_FRAME_TICK.load(Ordering::Relaxed) {
        return;
    }
    if ensure_ready() {
        let lucia_num = LUCIA_NUMBER.load(Ordering::Relaxed) as u32;
        let mandy_look = MANDY_LOOK.load(Ordering::Relaxed);
        if mandy_look != 0 {
            ask_files(lucia_num, mandy_look);
            log::line(format_args!("session start: asked Mandy's look files for Lucia model {lucia_num}"));
        }
        MANDY_LOADED.store(false, Ordering::Relaxed);
        MANDY_NUDE_PACK_ASKED.store(false, Ordering::Relaxed);
        STAND_IN_ASKED.store(false, Ordering::Relaxed);
        ensure_mandy_nude_files();
        let mandy_num = MANDY_NUMBER.load(Ordering::Relaxed) as u32;
        let own = LUCIA_OWN_LOOK.load(Ordering::Relaxed);
        if mandy_num != NO_MODEL && own != 0 {
            ask_files(mandy_num, own);
            STAND_IN_ASKED.store(true, Ordering::Relaxed);
        }
    }
    crate::mandy_muscle::reset_session();
    crate::mandy_hair::reset_session();
    crate::undress::reset_session();
    if let Ok(mut last) = WEARS_LAST.lock() {
        *last = None;
    }
    if let Ok(mut seen) = PIECES_SEEN.lock() {
        seen.clear();
    }
    if let Ok(mut peds) = LUCIA_PEDS.lock() {
        peds.clear();
    }
    if let Ok(mut peds) = MANDY_PEDS.lock() {
        peds.clear();
    }
    if let Ok(mut pt) = PLAYER_TARGET.lock() {
        *pt = None;
    }
    if let Ok(mut ps) = PLAYER_STATUS.lock() {
        *ps = None;
    }
    if let Ok(mut custom) = PLAYER_CUSTOM_CLOTHING.lock() {
        *custom = None;
    }
    if let Ok(mut init) = INITIAL_BUILD_TARGET.lock() {
        *init = None;
    }
    if let Ok(mut targets) = CLONE_TARGETS.lock() {
        targets.clear();
    }
    if let Ok(mut status) = CLONE_STATUS.lock() {
        status.clear();
    }
    if let Ok(mut targets) = NPC_PED_TARGETS.lock() {
        targets.clear();
    }
    if let Ok(mut status) = NPC_PED_STATUS.lock() {
        status.clear();
    }
    if let Ok(mut latest) = NPC_LATEST_STORY.lock() {
        *latest = None;
    }
    WAS_IN_SHOP.store(false, Ordering::Relaxed);
    LAST_CUSTOM_SCAN_MS.store(0, Ordering::Relaxed);
    CUSTOM_EPOCH.store(0, Ordering::Relaxed);
    CUSTOM_RECOVERIES.store(0, Ordering::Relaxed);
    PLAYER_DIAG_LOGS.store(0, Ordering::Relaxed);
    HAS_STORY.store(false, Ordering::Release);
    HAS_WORK.store(false, Ordering::Release);
    HAS_NPC_STORY.store(false, Ordering::Release);
    HAS_NPC_WORK.store(false, Ordering::Release);
}

/// Resolves an `Option<StoryTarget>` outside `RVA_NATIVES_LOCK` without holding any mutex across `look_pieces`.
fn resolve_option_target_in(
    mtx: &Mutex<Option<StoryTarget>>,
    now: u64,
    excluded_body: &[u32],
    also_exclude_mandy: bool,
    tag: &str,
) {
    let need_pieces = mtx.lock().ok().and_then(|g| {
        g.as_ref()
            .filter(|t| t.clothing.is_none() && t.raw_pieces.is_none() && t.look_ptr != 0)
            .map(|t| (t.epoch, t.look_ptr))
    });
    if let Some((epoch, look_ptr)) = need_pieces {
        if let Some(p) = look_pieces(look_ptr as u64).filter(|p| !p.is_empty()) {
            if let Ok(mut g) = mtx.lock() {
                if let Some(ref mut t) = *g {
                    if t.epoch == epoch && t.raw_pieces.is_none() {
                        t.raw_pieces = Some(p);
                    }
                }
            }
        }
    }
    if let Ok(mut g) = mtx.lock() {
        if let Some(ref mut t) = *g {
            resolve_clothing_from_raw(t, now, excluded_body, also_exclude_mandy, tag);
        }
    }
}

/// Resolves a `Vec<(usize, StoryTarget)>` outside `RVA_NATIVES_LOCK` without holding any mutex across `look_pieces`.
fn resolve_vec_targets_in(
    mtx: &Mutex<Vec<(usize, StoryTarget)>>,
    now: u64,
    excluded_body: &[u32],
    also_exclude_mandy: bool,
    tag: &str,
) {
    let need_pieces: Vec<(usize, u64, usize)> = mtx
        .lock()
        .ok()
        .map(|g| {
            g.iter()
                .filter(|(_, t)| t.clothing.is_none() && t.raw_pieces.is_none() && t.look_ptr != 0)
                .map(|&(ped, ref t)| (ped, t.epoch, t.look_ptr))
                .collect()
        })
        .unwrap_or_default();
    for (ped, epoch, look_ptr) in need_pieces {
        if let Some(p) = look_pieces(look_ptr as u64).filter(|p| !p.is_empty()) {
            if let Ok(mut g) = mtx.lock() {
                if let Some((_, t)) = g.iter_mut().find(|(k, _)| *k == ped) {
                    if t.epoch == epoch && t.raw_pieces.is_none() {
                        t.raw_pieces = Some(p);
                    }
                }
            }
        }
    }
    if let Ok(mut g) = mtx.lock() {
        for (_, t) in g.iter_mut() {
            resolve_clothing_from_raw(t, now, excluded_body, also_exclude_mandy, tag);
        }
    }
}

/// Every-frame hook (outside `RVA_NATIVES_LOCK`): safely calls `look_pieces` + `item_def_slot`
/// to resolve any captured story looks whose `raw_pieces` were not yet available at capture time.
unsafe extern "C" fn every_frame_tick(_regs: *mut Regs) {
    if FRAME_TICKS.fetch_add(1, Ordering::Relaxed) == 0 {
        log::line(format_args!("every-frame hook running"));
    }
    if IN_FRAME_TICK.swap(true, Ordering::AcqRel) {
        return;
    }
    drain_mandy_nude_pack_request();
    let need_protag = HAS_WORK.load(Ordering::Acquire);
    let need_npc = HAS_NPC_WORK.load(Ordering::Acquire);
    if need_protag || need_npc {
        let now = log::ms();
        if now.saturating_sub(LAST_RESOLVE_MS.load(Ordering::Relaxed)) >= 100 {
            LAST_RESOLVE_MS.store(now, Ordering::Relaxed);
            if need_protag {
                resolve_option_target_in(&PLAYER_TARGET, now, &LUCIA_BODY, true, "story-look");
                resolve_option_target_in(&INITIAL_BUILD_TARGET, now, &LUCIA_BODY, true, "story-look");
                resolve_vec_targets_in(&CLONE_TARGETS, now, &LUCIA_BODY, true, "story-look");
            }
            if need_npc {
                resolve_option_target_in(&NPC_LATEST_STORY, now, &MANDY_BODY, false, "npc-story-look");
                resolve_vec_targets_in(&NPC_PED_TARGETS, now, &MANDY_BODY, false, "npc-story-look");
            }
        }
    }
    IN_FRAME_TICK.store(false, Ordering::Release);
}

// --- Script-thread atomic story-outfit applier ---

pub(crate) fn player_ped() -> Option<usize> {
    mem::read::<usize>(at(RVA_PLAYER_PED)).filter(|&p| p >= 0x1_0000)
}

pub(crate) fn on_lucias_model(ped: usize) -> bool {
    mem::read::<usize>(ped + 0x20).and_then(|a| mem::read::<u64>(a + 0x60)) == Some(LUCIA_KEY)
}

fn on_mandys_model(ped: usize) -> bool {
    mem::read::<usize>(ped + 0x20).and_then(|a| mem::read::<u64>(a + 0x60)) == Some(MANDY_KEY)
}

fn find_live_peds_with_record(expected_record: u64) -> Vec<usize> {
    let mut out = Vec::new();
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 || expected_record < 0x1_0000 {
        return out;
    }
    let Some(pool) = mem::read::<usize>(b + RVA_PED_POOL).filter(|&p| p >= 0x1_0000) else {
        return out;
    };
    let (Some(pool_base), Some(stride), Some(capacity), Some(pool_flags), Some(active_mask)) = (
        mem::read::<usize>(pool),
        mem::read::<u32>(pool + 0x08),
        mem::read::<u32>(pool + 0x0C),
        mem::read::<usize>(pool + 0x28),
        mem::read::<u32>(pool + 0x30),
    ) else {
        return out;
    };
    let stride = stride as usize;
    let cap = (capacity as usize).min(4096);
    if pool_base < 0x1_0000 || stride == 0 || pool_flags < 0x1_0000 || cap == 0 {
        return out;
    }
    let pp = player_ped();
    let get_comp: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(b + RVA_GET_PED_COMP) };
    for idx in 0..cap {
        let Some(slot_word) = mem::read::<u32>(pool_flags + idx * 4) else {
            break;
        };
        if (slot_word & active_mask) != active_mask {
            continue;
        }
        let ped = pool_base + idx * stride;
        if Some(ped) == pp {
            continue;
        }
        if mem::read::<u64>(ped + 0x20) != Some(expected_record) {
            continue;
        }
        let Some(handle) = mem::read::<u32>(ped + 0x9C) else {
            continue;
        };
        if (handle & 0x3E_0000) != 0x6_0000 {
            continue;
        }
        if get_comp(handle) >= 0x1_0000 {
            out.push(ped);
        }
    }
    out
}

fn target_mandy_peds(now: u64) -> Vec<usize> {
    let mut out = Vec::new();
    let get_comp: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(at(RVA_GET_PED_COMP)) };
    let mut peds = MANDY_PEDS.lock().unwrap_or_else(|e| e.into_inner());
    peds.retain(|&(p, t)| {
        if now.saturating_sub(t) > 180_000 {
            return false;
        }
        if !on_mandys_model(p) {
            return false;
        }
        let Some(h) = mem::read::<u32>(p + 0x9C) else { return false };
        if (h & 0x3E_0000) != 0x6_0000 {
            return false;
        }
        if get_comp(h) < 0x1_0000 {
            return false;
        }
        if !out.contains(&p) {
            out.push(p);
        }
        true
    });
    drop(peds);
    // Also scan the live ped pool for MANDY_RECORD so NPCs built via BUILD_PED (ped == 0) are always found.
    let mandy_rec = MANDY_RECORD.load(Ordering::Relaxed) as u64;
    if mandy_rec >= 0x1_0000 {
        for p in find_live_peds_with_record(mandy_rec) {
            if !out.contains(&p) {
                out.push(p);
            }
        }
    }
    out
}

pub(crate) fn item_def_exists_pub(item: u32) -> bool {
    item_def_exists(item)
}

pub(crate) fn apply_pieces_atomic_pub(ped: usize, raw: &[(u32, u32, bool)]) -> Result<(), u8> {
    let steps: Vec<Step> = raw.iter().map(|&(item, variant, add)| Step { item, variant, add }).collect();
    let res = put_pieces_atomic(ped, &steps);
    if let Err(4) = res {
        for s in &steps {
            put_piece(ped, s.item, s.variant, s.add);
        }
        return Ok(());
    }
    res
}

fn target_lucia_peds(now: u64) -> Vec<usize> {
    let mut out = Vec::new();
    if let Some(p) = player_ped() {
        if on_lucias_model(p) {
            out.push(p);
        }
    }
    let get_comp: extern "win64" fn(u32) -> usize = unsafe { std::mem::transmute(at(RVA_GET_PED_COMP)) };
    let mut peds = LUCIA_PEDS.lock().unwrap_or_else(|e| e.into_inner());
    peds.retain(|&(p, t)| {
        if now.saturating_sub(t) > 180_000 {
            return false;
        }
        if !on_lucias_model(p) {
            return false;
        }
        let Some(h) = mem::read::<u32>(p + 0x9C) else { return false };
        if (h & 0x3E_0000) != 0x6_0000 {
            return false;
        }
        if get_comp(h) < 0x1_0000 {
            return false;
        }
        if !out.contains(&p) {
            out.push(p);
        }
        true
    });
    out
}

fn worn(ped: usize) -> Vec<WornPiece> {
    let mut out = Vec::new();
    let Some(handle) = mem::read::<u32>(ped + 0x9C) else { return out };
    if handle & 0x3E_0000 != 0x6_0000 {
        return out;
    }
    let (Some(mul), Some(table), Some(pool)) = (
        mem::read::<u32>(at(RVA_COMP_MUL)),
        mem::read::<usize>(at(RVA_COMP_TABLE)),
        mem::read::<usize>(at(RVA_COMP_POOL)),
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
            out.push(WornPiece { item: w[0], variant: w[1], slot: w[3] });
        }
    }
    out
}

fn put_piece(ped: usize, item: u32, variant: u32, add: bool) {
    unsafe {
        let f: extern "win64" fn(usize, *const u32, *const u32, u8) -> u64 = std::mem::transmute(at(RVA_PUT_PIECE));
        f(ped, &item, &variant, add as u8);
    }
}

fn put_pieces_atomic(ped: usize, steps: &[Step]) -> Result<(), u8> {
    if steps.is_empty() {
        return Ok(());
    }
    let b = BASE.load(Ordering::Relaxed);
    let Some(ped_handle) = mem::read::<u32>(ped + 0x9C) else { return Err(1) };
    unsafe {
        let get_comp: extern "win64" fn(u32) -> usize = std::mem::transmute(b + RVA_GET_PED_COMP);
        let comp = get_comp(ped_handle);
        if comp < 0x1_0000 {
            return Err(2);
        }
        let get_flags: extern "win64" fn(u32) -> usize = std::mem::transmute(b + RVA_GET_PED_FLAGS);
        let fl = get_flags(ped_handle);
        if fl >= 0x1_0000 {
            let b94 = mem::read::<u8>(fl + 0x94).unwrap_or(0);
            let b120 = mem::read::<u8>(fl + 0x120).unwrap_or(0);
            if (b94 & 0x80) != 0 || (b120 & 0x80) != 0 {
                return Err(3);
            }
        }
        let use_req: extern "win64" fn(usize) -> u8 = std::mem::transmute(b + RVA_COMP_USE_REQ);
        if use_req(comp) == 0 {
            return Err(4);
        }
        let get_info: extern "win64" fn(u32) -> usize = std::mem::transmute(b + RVA_GET_REQ_INFO);
        let info = get_info(ped_handle);
        if info < 0x1_0000 {
            return Err(5);
        }
        let req_flags = mem::read::<u8>(info + 0x2A).unwrap_or(0);

        let pool = mem::read::<usize>(b + RVA_PED_POOL).unwrap_or(0);
        if pool < 0x1_0000 {
            return Err(6);
        }
        let (Some(pool_base), Some(pool_stride), Some(pool_flags)) = (
            mem::read::<usize>(pool),
            mem::read::<u32>(pool + 0x08),
            mem::read::<usize>(pool + 0x28),
        ) else {
            return Err(6);
        };
        if pool_stride == 0 || ped < pool_base || pool_flags < 0x1_0000 {
            return Err(6);
        }
        let idx = (ped - pool_base) / (pool_stride as usize);
        let Some(slot_word) = mem::read::<u32>(pool_flags + idx * 4) else { return Err(6) };
        let guid = (slot_word & 0x07FE_0000) | ((idx as u32) & 0x1_FFFF);

        let req_alloc: extern "win64" fn(*mut u32, *mut [u8; 24], u8) = std::mem::transmute(b + RVA_REQ_ALLOC);
        let req_init: extern "win64" fn(u32) = std::mem::transmute(b + RVA_REQ_INIT);
        let req_attach: extern "win64" fn(usize, u32) = std::mem::transmute(b + RVA_REQ_ATTACH);
        let req_remove: extern "win64" fn(u32, u32) = std::mem::transmute(b + RVA_REQ_REMOVE);
        let req_add: extern "win64" fn(*const [u32; 2], u32, u32, u32) = std::mem::transmute(b + RVA_REQ_ADD);
        let req_submit: extern "win64" fn(u32, u8, *const [usize; 4], *const [usize; 4]) =
            std::mem::transmute(b + RVA_REQ_SUBMIT);

        let mut req_id = 0xFFFF_FFFFu32;
        let mut tmp = [0u8; 24];
        req_alloc(&mut req_id, &mut tmp, req_flags);
        if (req_id as u16) == 0xFFFF {
            return Err(7);
        }
        req_init(req_id);
        req_attach(ped, req_id);
        for s in steps.iter().filter(|s| !s.add) {
            req_remove(s.item, req_id);
        }
        for s in steps.iter().filter(|s| s.add) {
            let pair = [s.item, s.variant];
            req_add(&pair, req_id, 0, 0);
        }

        let ctx1: [u32; 2] = [guid, req_id];
        let ctx2: u32 = req_id;
        let cb1: [usize; 4] = [ctx1.as_ptr() as usize, b + RVA_CB1_INVOKE, b + RVA_CB1_COPY, b + RVA_CB_NOOP];
        let cb2: [usize; 4] = [(&ctx2 as *const u32) as usize, b + RVA_CB2_INVOKE, b + RVA_CB2_COPY, b + RVA_CB_NOOP];
        req_submit(req_id, 1, &cb1, &cb2);
        Ok(())
    }
}

/// Content tag the game needs ON to accept the women's lower (vulva) layer (Modmee's
/// BARE_LOWER_TAG): with the tag off the game refuses the piece at insert (Modmee 12-15 notes).
const BARE_LOWER_TAG: u64 = 0xE70F_1EC0_5867_9A99;
const RVA_BN_TAG_SET: usize = 0x078A_94D8;
const RVA_BN_TAG_ENABLE: usize = 0x0277_6A40;
const BN_TAG_ENABLE_PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x83, 0xec, 0x20, 0x48, 0x8b, 0x05, 0x8e, 0x2a, 0x13,
    0x05,
];
static TAG_LOGS: AtomicU32 = AtomicU32::new(0);

fn bare_lower_tag_on() -> bool {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return false;
    }
    let n = mem::u32(b + RVA_BN_TAG_SET + 4).unwrap_or(0);
    if n == 0 || n > 4096 {
        return false;
    }
    let data = mem::u64(b + RVA_BN_TAG_SET + 8).unwrap_or(0) as usize;
    (0..n as usize).any(|i| mem::u64(data + i * 8).map(|v| v == BARE_LOWER_TAG).unwrap_or(false))
}

/// Switches the lower-layer content tag on (kept on for the session, like Modmee holds it while a
/// lower layer is worn) so the game takes the vulva piece.
fn ensure_bare_lower_tag() {
    if bare_lower_tag_on() {
        return;
    }
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return;
    }
    let mut buf = [0u8; 18];
    if !mem::bytes(b + RVA_BN_TAG_ENABLE, &mut buf) || buf != BN_TAG_ENABLE_PROLOGUE[..] {
        if TAG_LOGS.fetch_add(1, Ordering::Relaxed) < 5 {
            log::line(format_args!("anatomy: lower-layer tag site mismatch, vulva may be refused"));
        }
        return;
    }
    let f: extern "win64" fn(u64) = unsafe { std::mem::transmute(b + RVA_BN_TAG_ENABLE) };
    f(BARE_LOWER_TAG);
    if TAG_LOGS.fetch_add(1, Ordering::Relaxed) < 10 {
        log::line(format_args!("anatomy: lower-layer content tag enabled"));
    }
}

static ANATOMY_NEXT_MS: AtomicU64 = AtomicU64::new(0);
static ANATOMY_LOGS: AtomicU32 = AtomicU32::new(0);
static ANATOMY_TRIES: [AtomicU32; 3] = [
    AtomicU32::new(0),
    AtomicU32::new(0),
    AtomicU32::new(0),
];

/// Keeps Evelyn's bare layers (nipples, vulva, pubic hair) worn on the played ped even when the
/// game applies a shop/story outfit that does not carry them (what Modmee's anatomy did for a
/// body-swap look: the body's own layers on every look, dressed or not).
fn anatomy_tick(now: u64) {
    if now < ANATOMY_NEXT_MS.load(Ordering::Relaxed) {
        return;
    }
    ANATOMY_NEXT_MS.store(now + 500, Ordering::Relaxed);
    ensure_bare_lower_tag();
    let Some(ped) = player_ped() else {
        return;
    };
    if !on_lucias_model(ped) {
        return;
    }
    let cur = worn(ped);
    for (k, &(item, _slot)) in EVELYN_ANATOMY.iter().enumerate() {
        if cur.iter().any(|w| w.item == item) {
            ANATOMY_TRIES[k].store(0, Ordering::Relaxed);
            continue;
        }
        if !item_def_exists(item) {
            continue;
        }
        if ANATOMY_TRIES[k].fetch_add(1, Ordering::Relaxed) >= 200 {
            continue;
        }
        put_piece(ped, item, BASE_VARIANT, true);
        if ANATOMY_LOGS.fetch_add(1, Ordering::Relaxed) < 60 {
            log::line(format_args!("anatomy: ped={ped:#x} put {item:08x} (was missing)"));
        }
    }
}

extern "C" fn script_tick() {
    if IN_SCRIPT_TICK.with(|f| f.get()) {
        return;
    }
    let now = log::ms();
    let undress_redraw = crate::undress::redraw_due();
    let tick_due = now.saturating_sub(LAST_SCRIPT_MS.load(Ordering::Relaxed)) >= 30;
    if !undress_redraw && !tick_due {
        return;
    }
    if tick_due {
        LAST_SCRIPT_MS.store(now, Ordering::Relaxed);
    }
    IN_SCRIPT_TICK.with(|f| f.set(true));
    let orig_lock = MANDY_ORIG_LOCK.load(Ordering::Relaxed);
    let b = BASE.load(Ordering::Relaxed);
    if orig_lock != 0 {
        unsafe {
            let lock: extern "win64" fn(usize) = std::mem::transmute(orig_lock);
            let unlock: extern "win64" fn(usize) = std::mem::transmute(b + RVA_UNLOCK);
            lock(b + RVA_NATIVES_LOCK);
            crate::undress::tick_locked(now, undress_redraw, tick_due);
            if tick_due {
                crate::mandy_hair::tick();
                crate::mandy_muscle::tick(now);
                crate::body_preset::tick(now);
                anatomy_tick(now);
                let has_work = HAS_WORK.load(Ordering::Acquire) || HAS_NPC_WORK.load(Ordering::Acquire);
                let has_story = HAS_STORY.load(Ordering::Acquire)
                    || HAS_NPC_STORY.load(Ordering::Acquire)
                    || READY.load(Ordering::Acquire);
                let story_due = if has_work {
                    now.saturating_sub(LAST_STORY_MS.load(Ordering::Relaxed)) >= 80
                } else if has_story {
                    now.saturating_sub(LAST_WATCHDOG_MS.load(Ordering::Relaxed)) >= 400
                } else {
                    false
                };
                if story_due {
                    if has_work {
                        LAST_STORY_MS.store(now, Ordering::Relaxed);
                    } else {
                        LAST_WATCHDOG_MS.store(now, Ordering::Relaxed);
                    }
                    if READY.load(Ordering::Acquire)
                        || HAS_STORY.load(Ordering::Acquire)
                        || HAS_WORK.load(Ordering::Acquire)
                    {
                        apply_pending_story_outfits(now);
                    }
                    if HAS_NPC_STORY.load(Ordering::Acquire) || HAS_NPC_WORK.load(Ordering::Acquire) {
                        apply_pending_npc_story_outfits(now);
                    }
                }
            }
            unlock(b + RVA_NATIVES_LOCK);
        }
    }
    IN_SCRIPT_TICK.with(|f| f.set(false));
}

fn is_transient_busy(res: Result<(), u8>) -> bool {
    matches!(res, Err(2 | 3 | 5 | 7))
}

/// True when `cur_clothes` materially differs from `expected`, ignoring any slots the player
/// intentionally took off via the native `CLOTHES` / Undress wheel.
fn clothing_materially_differs(
    cur_clothes: &[(u32, u32, u32)],
    expected: &[(u32, u32, u32)],
    ignore_undress: bool,
) -> bool {
    let has_new_piece = cur_clothes
        .iter()
        .any(|&(ci, cv, _)| !expected.iter().any(|&(ei, ev, _)| ei == ci && ev == cv));
    if has_new_piece {
        return true;
    }
    expected.iter().any(|&(ei, ev, slot)| {
        !(ignore_undress && crate::undress::is_slot_taken(slot))
            && (BASE.load(Ordering::Relaxed) == 0 || item_def_exists(ei))
            && !cur_clothes.iter().any(|&(ci, cv, _)| ci == ei && cv == ev)
    })
}

fn clone_target_for_ped(ped: usize, now: u64) -> Option<StoryTarget> {
    if let Ok(mut targets) = CLONE_TARGETS.lock() {
        if let Some((_, t)) = targets.iter_mut().find(|(p, _)| *p == ped) {
            if t.clothing.is_none() && t.raw_pieces.is_some() {
                resolve_clothing_from_raw(t, now, &LUCIA_BODY, true, "story-look");
            }
            return Some(t.clone());
        }
    }
    if let Ok(mut pt) = PLAYER_TARGET.lock() {
        if let Some(ref mut t) = *pt {
            if t.clothing.is_none() && t.raw_pieces.is_some() {
                resolve_clothing_from_raw(t, now, &LUCIA_BODY, true, "story-look");
            }
            return Some(t.clone());
        }
    }
    if let Ok(custom) = PLAYER_CUSTOM_CLOTHING.lock() {
        if let Some(ref c) = *custom {
            if !c.is_empty() {
                return Some(StoryTarget {
                    epoch: CLONE_CUSTOM_EPOCH,
                    id: 0,
                    filed: 0,
                    look_ptr: 0,
                    raw_pieces: None,
                    clothing: Some(c.clone()),
                    captured_ms: 0,
                    captured_frame: 0,
                });
            }
        }
    }
    if let Ok(mut init) = INITIAL_BUILD_TARGET.lock() {
        if let Some(ref mut t) = *init {
            if t.clothing.is_none() && t.raw_pieces.is_some() {
                resolve_clothing_from_raw(t, now, &LUCIA_BODY, true, "story-look");
            }
            return Some(t.clone());
        }
    }
    None
}

/// Applies `target` to `ped` (updating `status` in-place). Returns `true` if more work remains.
fn apply_target_to_ped(
    ped: usize,
    is_player: bool,
    target: &StoryTarget,
    status: &mut ApplyStatus,
    now: u64,
    cur_frames: u64,
) -> bool {
    let Some(ref clothing) = target.clothing else {
        // Keep HAS_WORK alive across Map/Pause: time out only after ~600 live gameplay frames (~10s unpaused).
        return cur_frames.saturating_sub(target.captured_frame) < 600;
    };
    if clothing.is_empty() {
        return false;
    }

    if status.epoch != target.epoch {
        *status = ApplyStatus::fresh(target.epoch);
    }

    let cur = worn(ped);
    // Wait until Mandy's body is actually worn on this ped before swapping clothes.
    if !cur.iter().any(|w| w.item == MANDY_BODY_UPPERS) {
        return !status.done && cur_frames.saturating_sub(target.captured_frame) < 600;
    }

    // Watchdog: if an async APPLY_OUTFIT(mandy_look) or cutscene reset reverted this ped back to
    // Mandy's default white crop top + jean shorts + gold necklace (or wiped story pieces within 5s),
    // re-arm and re-apply the target outfit.
    if status.done {
        let target_wants_mandy_default = is_mandy_default_look(clothing);
        let reverted_to_mandy_default = !target_wants_mandy_default && is_mandy_default_worn(&cur);
        let missing_recent = target.captured_ms != 0
            && now.saturating_sub(target.captured_ms) < 5_000
            && clothing.iter().any(|&(ci, cv, slot)| {
                !(is_player && crate::undress::is_slot_taken(slot))
                    && item_def_exists(ci)
                    && !cur.iter().any(|w| w.item == ci && w.variant == cv)
            });
        if (reverted_to_mandy_default || missing_recent) && status.recoveries < 8 {
            status.done = false;
            status.attempts = 0;
            status.busy_retries = 0;
            status.recoveries += 1;
            status.last_attempt_ms = 0;
            log::line(format_args!(
                "story-look revert detected on ped={ped:#x} (is_player={is_player}, epoch={}, default_mandy={reverted_to_mandy_default}, recent={missing_recent}, rec={}); re-applying",
                target.epoch, status.recoveries
            ));
        } else {
            return false;
        }
    }
    if status.attempts >= 16 {
        return false;
    }

    // Build diff: strip conflicting Mandy default clothes across all wearable clothing slots,
    // then add the target's clothing pieces (respecting Undress wheel taken-off slots on player).
    let mut steps = Vec::new();
    for w in &cur {
        let is_cloth = is_wearable_clothing_slot(w.slot) || KNOWN_EXTRA_CLOTHING.contains(&w.item);
        if is_cloth && !clothing.iter().any(|&(ci, _, _)| ci == w.item) {
            steps.push(Step { item: w.item, variant: w.variant, add: false });
        }
    }
    for &(ci, cv, slot) in clothing {
        if is_player && crate::undress::is_slot_taken(slot) {
            continue;
        }
        if !cur.iter().any(|w| w.item == ci && w.variant == cv) && item_def_exists(ci) {
            steps.push(Step { item: ci, variant: cv, add: true });
        }
    }

    if steps.is_empty() {
        status.done = true;
        status.busy_retries = 0;
        log::line(format_args!(
            "story-look active on ped={ped:#x} (is_player={is_player}, epoch={}, {} clothing pieces)",
            target.epoch,
            clothing.len()
        ));
        return false;
    }

    let min_gap = if status.busy_retries > 0 { 400 } else { 250 };
    if now.saturating_sub(status.last_attempt_ms) < min_gap {
        return true;
    }

    let rm = steps.iter().filter(|s| !s.add).count();
    let add = steps.iter().filter(|s| s.add).count();
    let res = put_pieces_atomic(ped, &steps);
    if let Err(4) = res {
        for s in &steps {
            put_piece(ped, s.item, s.variant, s.add);
        }
    }
    status.last_attempt_ms = now;
    if is_transient_busy(res) {
        // Transient ped lock/busy state (e.g. Map/Pause menu open): NEVER burn `status.attempts`.
        status.busy_retries = status.busy_retries.saturating_add(1);
        if status.busy_retries == 1 || status.busy_retries % 10 == 0 {
            log::line(format_args!(
                "story-look busy ped={ped:#x} (is_player={is_player}, epoch={}, busy_retry={}, rm={rm}, add={add}, atomic={res:?})",
                target.epoch, status.busy_retries
            ));
        }
    } else {
        status.attempts += 1;
        status.busy_retries = 0;
        log::line(format_args!(
            "story-look apply ped={ped:#x} (is_player={is_player}, epoch={}, attempt={}, rm={rm}, add={add}, atomic={res:?})",
            target.epoch, status.attempts
        ));
    }
    true
}

fn apply_pending_story_outfits(now: u64) {
    let cur_frames = FRAME_TICKS.load(Ordering::Relaxed);
    let player = player_ped().filter(|&p| on_lucias_model(p));
    let shop_signal = crate::undress::in_shop_or_wardrobe(now);
    if shop_signal {
        LAST_SHOP_MS.store(now, Ordering::Relaxed);
    }
    let in_shop = shop_signal
        || (WAS_IN_SHOP.load(Ordering::Relaxed)
            && now.saturating_sub(LAST_SHOP_MS.load(Ordering::Relaxed)) < SHOP_EXIT_GRACE_MS);
    let mut more_work = false;

    // 1. Track shop/wardrobe sessions on player so we never fight the wardrobe UI and immediately
    //    snapshot the player's newly customized outfit on exit.
    if in_shop {
        WAS_IN_SHOP.store(true, Ordering::Relaxed);
    } else if WAS_IN_SHOP.swap(false, Ordering::Relaxed) {
        if let Ok(mut pt) = PLAYER_TARGET.lock() {
            *pt = None;
        }
        if let Ok(mut ps) = PLAYER_STATUS.lock() {
            *ps = None;
        }
        CUSTOM_RECOVERIES.store(0, Ordering::Relaxed);
        if let Some(pp) = player {
            let cur = worn(pp);
            if cur.iter().any(|w| w.item == MANDY_BODY_UPPERS) {
                let clothes = extract_worn_clothing(&cur);
                let count = clothes.len();
                let is_def = is_mandy_default_look(&clothes);
                let items: Vec<String> = clothes.iter().map(|c| format!("{:08x}", c.0)).collect();
                log::line(format_args!("player-custom: exit items [{}]", items.join(" ")));
                if let Ok(mut custom) = PLAYER_CUSTOM_CLOTHING.lock() {
                    *custom = if clothes.is_empty() || is_def {
                        None
                    } else {
                        CUSTOM_EPOCH.store(GEN_SEQ.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                        Some(clothes)
                    };
                }
                log::line(format_args!(
                    "player-custom: shop/wardrobe exit (ped={pp:#x}, clothes={count}, is_default={is_def}); cleared stale story target"
                ));
            }
        }
    }

    // 2. Promote pre-player target (captured milliseconds before RVA_PLAYER_PED is populated during
    //    save load / character spawn) into the isolated PLAYER_TARGET slot.
    if let Some(pp) = player {
        let promoted = if let Ok(mut clones) = CLONE_TARGETS.lock() {
            if let Some(idx) = clones.iter().position(|(p, _)| *p == pp) {
                Some(clones.remove(idx).1)
            } else {
                None
            }
        } else {
            None
        };
        if let Some(mut t) = promoted {
            if let Ok(mut cs) = CLONE_STATUS.lock() {
                cs.retain(|(p, _)| *p != pp);
            }
            if t.clothing.is_none() && t.raw_pieces.is_some() {
                resolve_clothing_from_raw(&mut t, now, &LUCIA_BODY, true, "story-look");
            }
            let has_custom = PLAYER_CUSTOM_CLOTHING
                .lock()
                .ok()
                .is_some_and(|c| c.as_ref().is_some_and(|v| !v.is_empty() && !is_mandy_default_look(v)));
            if !(has_custom && t.clothing.as_deref().is_some_and(is_mandy_default_look)) {
                let epoch = t.epoch;
                let replaced = if let Ok(mut pt) = PLAYER_TARGET.lock() {
                    if pt.as_ref().is_none_or(|cur_t| epoch > cur_t.epoch) {
                        *pt = Some(t);
                        true
                    } else {
                        false
                    }
                } else {
                    false
                };
                if replaced {
                    if let Ok(mut ps) = PLAYER_STATUS.lock() {
                        *ps = Some((pp, ApplyStatus::fresh(epoch)));
                    }
                    log::line(format_args!("player-outfit: promoted ped={pp:#x} target (epoch={epoch}) to player"));
                }
            }
        } else {
            // Initial save-load BUILD_PED fallback ONLY when player ped is newly spawned and has
            // neither a PLAYER_TARGET nor a PLAYER_CUSTOM_CLOTHING yet.
            let need_init_fallback = {
                let no_target = PLAYER_TARGET.lock().ok().is_some_and(|pt| pt.is_none());
                let no_custom = PLAYER_CUSTOM_CLOTHING.lock().ok().is_some_and(|c| c.is_none());
                let new_ped = PLAYER_STATUS.lock().ok().is_some_and(|ps| ps.is_none_or(|(p, _)| p != pp));
                no_target && no_custom && new_ped
            };
            if need_init_fallback {
                let init_t = INITIAL_BUILD_TARGET.lock().ok().and_then(|mut g| {
                    let t = g.as_mut()?;
                    if cur_frames.saturating_sub(t.captured_frame) < 600 {
                        if t.clothing.is_none() && t.raw_pieces.is_some() {
                            resolve_clothing_from_raw(t, now, &LUCIA_BODY, true, "story-look");
                        }
                        Some(t.clone())
                    } else {
                        None
                    }
                });
                if let Some(t) = init_t {
                    let epoch = t.epoch;
                    if let Ok(mut pt) = PLAYER_TARGET.lock() {
                        *pt = Some(t);
                    }
                    if let Ok(mut ps) = PLAYER_STATUS.lock() {
                        *ps = Some((pp, ApplyStatus::fresh(epoch)));
                    }
                    log::line(format_args!("player-outfit: seeded new player ped={pp:#x} from BUILD_PED target (epoch={epoch})"));
                }
            }
        }
    }

    // 3. Live custom-outfit change detector on player (every ~1s while out of shop/wardrobe):
    //    catches outfits created via apartment wardrobe / mirror / put_piece without SHOP_ROOT.
    if let Some(pp) = player {
        if !in_shop && now.saturating_sub(LAST_CUSTOM_SCAN_MS.load(Ordering::Relaxed)) >= 1000 {
            LAST_CUSTOM_SCAN_MS.store(now, Ordering::Relaxed);
            let cur = worn(pp);
            if cur.iter().any(|w| w.item == MANDY_BODY_UPPERS) {
                let cur_clothes = extract_worn_clothing(&cur);
                if !cur_clothes.is_empty() && !is_mandy_default_look(&cur_clothes) {
                    let target_snap = PLAYER_TARGET.lock().ok().and_then(|pt| pt.clone());
                    let status_snap = PLAYER_STATUS.lock().ok().and_then(|ps| *ps);
                    if let Some(ref t) = target_snap {
                        let settled = status_snap.is_some_and(|(sp, st)| sp == pp && st.epoch == t.epoch && st.done)
                            && now.saturating_sub(t.captured_ms) >= 2000;
                        if settled {
                            if let Some(ref expected) = t.clothing {
                                if clothing_materially_differs(&cur_clothes, expected, true) {
                                    let count = cur_clothes.len();
                                    if let Ok(mut pt) = PLAYER_TARGET.lock() {
                                        *pt = None;
                                    }
                                    if let Ok(mut ps) = PLAYER_STATUS.lock() {
                                        *ps = None;
                                    }
                                    CUSTOM_RECOVERIES.store(0, Ordering::Relaxed);
                                    if let Ok(mut custom) = PLAYER_CUSTOM_CLOTHING.lock() {
                                        *custom = Some(cur_clothes);
                                    }
                                    CUSTOM_EPOCH.store(GEN_SEQ.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                                    log::line(format_args!(
                                        "player-custom: detected live outfit change ({count} pieces); cleared stale story target (epoch={})",
                                        t.epoch
                                    ));
                                }
                            }
                        }
                    } else {
                        let prev = PLAYER_CUSTOM_CLOTHING.lock().ok().and_then(|c| c.clone());
                        let should_update = match prev {
                            None => true,
                            Some(ref prev_clothes) => clothing_materially_differs(&cur_clothes, prev_clothes, true),
                        };
                        if should_update {
                            let count = cur_clothes.len();
                            CUSTOM_RECOVERIES.store(0, Ordering::Relaxed);
                            if let Ok(mut custom) = PLAYER_CUSTOM_CLOTHING.lock() {
                                *custom = Some(cur_clothes);
                            }
                            CUSTOM_EPOCH.store(GEN_SEQ.fetch_add(1, Ordering::Relaxed), Ordering::Relaxed);
                            diag_player(format_args!("player-custom: snapshotted {count} live wearable pieces"));
                        }
                    }
                }
            }
        }
    }

    // 4. Apply / watchdog for the isolated player ped (skipped while inside a shop/wardrobe).
    if let Some(pp) = player {
        if !in_shop {
            // Lock-free resolution inside script_tick so Map/Pause never stalls resolution.
            let target = PLAYER_TARGET.lock().ok().and_then(|mut pt| {
                let t = pt.as_mut()?;
                if t.clothing.is_none() && t.raw_pieces.is_some() {
                    resolve_clothing_from_raw(t, now, &LUCIA_BODY, true, "story-look");
                }
                Some(t.clone())
            });
            if let Some(target) = target {
                let mut status = {
                    let ps = PLAYER_STATUS.lock().ok().and_then(|g| *g);
                    match ps {
                        Some((sp, st)) if sp == pp => st,
                        _ => ApplyStatus::fresh(target.epoch),
                    }
                };
                if apply_target_to_ped(pp, true, &target, &mut status, now, cur_frames) {
                    more_work = true;
                }
                if let Ok(mut ps) = PLAYER_STATUS.lock() {
                    *ps = Some((pp, status));
                }
            } else {
                // No active story target: if the game silently reverted Mandy back to her default
                // crop-top + shorts + necklace while the player has a saved custom outfit, restore it!
                let custom = PLAYER_CUSTOM_CLOTHING.lock().ok().and_then(|c| c.clone());
                if let Some(custom) = custom.filter(|c| !c.is_empty() && !is_mandy_default_look(c)) {
                    let cur = worn(pp);
                    if cur.iter().any(|w| w.item == MANDY_BODY_UPPERS) && is_mandy_default_worn(&cur) {
                        let rec = CUSTOM_RECOVERIES.fetch_add(1, Ordering::Relaxed);
                        if rec < 8 {
                            arm_player_target_from_custom(custom, "watchdog-default-mandy-revert");
                            more_work = true;
                        }
                    }
                }
            }
        }
    } else {
        // Player ped not yet spawned on LUCIA_MODEL: keep HAS_WORK alive briefly after initial BUILD_PED.
        if let Ok(init) = INITIAL_BUILD_TARGET.lock() {
            if init.as_ref().is_some_and(|t| cur_frames.saturating_sub(t.captured_frame) < 600) {
                more_work = true;
            }
        }
    }

    // 5. Apply / watchdog for non-player clone LUCIA_MODEL peds (completely isolated from player).
    // A shop/wardrobe preview may be a clone ped: do not write on clones while the session is open.
    let peds = if in_shop { Vec::new() } else { target_lucia_peds(now) };
    for ped in peds {
        if Some(ped) == player {
            continue;
        }
        let Some(target) = clone_target_for_ped(ped, now) else {
            continue;
        };
        let mut status = {
            let mut st = CLONE_STATUS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                if s.epoch != target.epoch {
                    *s = ApplyStatus::fresh(target.epoch);
                }
                *s
            } else {
                let fresh = ApplyStatus::fresh(target.epoch);
                if st.len() >= 16 {
                    st.remove(0);
                }
                st.push((ped, fresh));
                fresh
            }
        };
        if apply_target_to_ped(ped, false, &target, &mut status, now, cur_frames) {
            more_work = true;
        }
        if let Ok(mut st) = CLONE_STATUS.lock() {
            if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                *s = status;
            }
        }
    }

    if !more_work {
        HAS_WORK.store(false, Ordering::Release);
    }
}

fn npc_target_for_ped(ped: usize, now: u64) -> Option<StoryTarget> {
    if let Ok(mut targets) = NPC_PED_TARGETS.lock() {
        if let Some((_, t)) = targets.iter_mut().find(|(p, _)| *p == ped) {
            if t.clothing.is_none() && t.raw_pieces.is_some() {
                resolve_clothing_from_raw(t, now, &MANDY_BODY, false, "npc-story-look");
            }
            return Some(t.clone());
        }
    }
    NPC_LATEST_STORY.lock().ok().and_then(|mut l| {
        let t = l.as_mut()?;
        if t.clothing.is_none() && t.raw_pieces.is_some() {
            resolve_clothing_from_raw(t, now, &MANDY_BODY, false, "npc-story-look");
        }
        Some(t.clone())
    })
}

/// Reverse NPC Outfit Preserver applier: waits until NPC Lucia's body (`LUCIA_BODY_UPPERS` /
/// `LUCIA_BODY_LOWERS`) is worn on the `MANDY_KEY` ped, strips Lucia's default clothes, and
/// atomically applies Mandy's captured mission/scene clothing pieces (e.g. Pipeworks outfit).
fn apply_pending_npc_story_outfits(now: u64) {
    let cur_frames = FRAME_TICKS.load(Ordering::Relaxed);
    let peds = target_mandy_peds(now);
    let mut more_work = false;

    if peds.is_empty() {
        if let Ok(latest) = NPC_LATEST_STORY.lock() {
            if latest.as_ref().is_some_and(|t| cur_frames.saturating_sub(t.captured_frame) < 600) {
                more_work = true;
            }
        }
        if !more_work {
            HAS_NPC_WORK.store(false, Ordering::Release);
        }
        return;
    }

    for ped in peds {
        let Some(target) = npc_target_for_ped(ped, now) else {
            continue;
        };
        let Some(ref clothing) = target.clothing else {
            if cur_frames.saturating_sub(target.captured_frame) < 600 {
                more_work = true;
            }
            continue;
        };
        if clothing.is_empty() {
            continue;
        }

        let mut status = {
            let mut st = NPC_PED_STATUS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                if s.epoch != target.epoch {
                    *s = ApplyStatus::fresh(target.epoch);
                }
                *s
            } else {
                let fresh = ApplyStatus::fresh(target.epoch);
                if st.len() >= 16 {
                    st.remove(0);
                }
                st.push((ped, fresh));
                fresh
            }
        };

        let cur = worn(ped);
        // Wait until Lucia's body is actually worn on this NPC ped before swapping clothes.
        let has_lucia_shell = cur.iter().any(|w| w.item == LUCIA_BODY_UPPERS || w.item == LUCIA_BODY_LOWERS);
        if !has_lucia_shell {
            if !status.done && cur_frames.saturating_sub(target.captured_frame) < 600 {
                more_work = true;
            }
            continue;
        }

        if status.done {
            // NPC Lucia cannot be undressed by the player, so if a cutscene/script resets her
            // back to Lucia's default clothes at any point, re-apply Mandy's captured outfit.
            let missing_piece = clothing.iter().any(|&(ci, cv, _)| {
                item_def_exists(ci) && !cur.iter().any(|w| w.item == ci && w.variant == cv)
            });
            if missing_piece && status.recoveries < 8 {
                let mut st = NPC_PED_STATUS.lock().unwrap_or_else(|e| e.into_inner());
                if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                    s.done = false;
                    s.attempts = 0;
                    s.busy_retries = 0;
                    s.recoveries += 1;
                    s.last_attempt_ms = 0;
                    status = *s;
                }
                log::line(format_args!(
                    "npc-story-look revert detected on ped={ped:#x} (epoch={}, rec={}); re-applying",
                    target.epoch, status.recoveries
                ));
            } else {
                continue;
            }
        }
        if status.attempts >= 16 {
            continue;
        }

        let mut steps = Vec::new();
        for w in &cur {
            if (is_wearable_clothing_slot(w.slot) || KNOWN_EXTRA_CLOTHING.contains(&w.item))
                && !clothing.iter().any(|&(ci, _, _)| ci == w.item)
            {
                steps.push(Step { item: w.item, variant: w.variant, add: false });
            }
        }
        for &(ci, cv, _) in clothing {
            if !cur.iter().any(|w| w.item == ci && w.variant == cv) && item_def_exists(ci) {
                steps.push(Step { item: ci, variant: cv, add: true });
            }
        }
        // If Mandy's scene outfit leaves the chest uncovered (e.g. X-pasties in Pipeworks),
        // equip Lucia's native nipples so NPC Lucia's chest renders naturally.
        let chest_covered = clothing.iter().any(|&(_, _, slot)| is_npc_chest_covering_slot(slot));
        let has_nipples = cur.iter().any(|w| w.slot == SLOT_BODYNIPPLES);
        if !chest_covered && !has_nipples && item_def_exists(LUCIA_NIPPLES) {
            steps.push(Step { item: LUCIA_NIPPLES, variant: BASE_VARIANT, add: true });
        }

        if steps.is_empty() {
            let mut st = NPC_PED_STATUS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                s.done = true;
                s.busy_retries = 0;
            }
            log::line(format_args!(
                "npc-story-look active on ped={ped:#x} (epoch={}, {} clothing pieces)",
                target.epoch,
                clothing.len()
            ));
            continue;
        }

        more_work = true;
        let min_gap = if status.busy_retries > 0 { 400 } else { 250 };
        if now.saturating_sub(status.last_attempt_ms) < min_gap {
            continue;
        }

        let rm = steps.iter().filter(|s| !s.add).count();
        let add = steps.iter().filter(|s| s.add).count();
        let res = put_pieces_atomic(ped, &steps);
        if let Err(4) = res {
            for s in &steps {
                put_piece(ped, s.item, s.variant, s.add);
            }
        }
        let mut busy_count = 0u32;
        let mut next_attempt = status.attempts;
        {
            let mut st = NPC_PED_STATUS.lock().unwrap_or_else(|e| e.into_inner());
            if let Some((_, s)) = st.iter_mut().find(|(p, _)| *p == ped) {
                s.last_attempt_ms = now;
                if is_transient_busy(res) {
                    s.busy_retries = s.busy_retries.saturating_add(1);
                    busy_count = s.busy_retries;
                } else {
                    s.attempts += 1;
                    s.busy_retries = 0;
                    next_attempt = s.attempts;
                }
            }
        }
        if is_transient_busy(res) {
            if busy_count == 1 || busy_count % 10 == 0 {
                log::line(format_args!(
                    "npc-story-look busy ped={ped:#x} (epoch={}, busy_retry={busy_count}, rm={rm}, add={add}, atomic={res:?})",
                    target.epoch
                ));
            }
        } else {
            log::line(format_args!(
                "npc-story-look apply ped={ped:#x} (epoch={}, attempt={next_attempt}, rm={rm}, add={add}, atomic={res:?})",
                target.epoch
            ));
        }
    }

    if !more_work {
        HAS_NPC_WORK.store(false, Ordering::Release);
    }
}

pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    MANDY_NATIVES_LOCK.store(base + RVA_NATIVES_LOCK, Ordering::Release);

    // Verify put_piece entry bytes as a build-version sanity check.
    let mut put_found = [0u8; 5];
    if !mem::bytes(base + RVA_PUT_PIECE, &mut put_found) || put_found != PUT_PIECE_ENTRY {
        log::line(format_args!("mandy_swap: put_piece mismatch ({put_found:02x?}): hooks NOT placed"));
        crate::tracing::warn!("mandy-overhaul: unsupported game build at put_piece");
        return;
    }

    let patches: Result<Vec<Patch>, String> = (|| {
        Ok(vec![
            hook::hook_entry(base + APPLY_OUTFIT, &APPLY_OUTFIT_PROLOGUE, outfit_entered, "dress hook")?,
            hook::hook_entry(base + BUILD_PED, &BUILD_PED_PROLOGUE, build_entered, "build hook")?,
            hook::redirect_call(base + WRAPPER_DRESS_SITE, base + APPLY_OUTFIT, dress_called, true, "repeat filter")?,
            hook::hook_entry(base + CREATE_PLAYER, &CREATE_PLAYER_PROLOGUE, create_entered, "session hook")?,
            hook::redirect_call(base + EVERY_FRAME_SITE, base + EVERY_FRAME_TARGET, every_frame_tick, false, "every-frame hook")?,
        ])
    })();

    match patches.and_then(|p| hook::write_all(&p)) {
        Ok(()) => {
            log::line(format_args!("mandy_swap: 5 core hooks placed (dress, build, repeat filter, session, every-frame)"));
        }
        Err(e) => {
            log::line(format_args!("mandy_swap: hook install failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: core hooks failed: {e}");
            return;
        }
    }

    // Hook RVA_LOCK so script_tick runs cleanly on game script threads under RVA_NATIVES_LOCK.
    // SAFETY: entry bytes verified by detour; runs before any title thread starts.
    match unsafe {
        crate::larp_loader::detour(
            base + RVA_LOCK,
            LOCK_ENTRY,
            &[],
            mandy_lock_stub as *const () as usize,
            &MANDY_ORIG_LOCK,
        )
    } {
        Ok(()) => {
            log::line(format_args!("mandy_swap: natives_lock hook placed (story outfit preserver active)"));
            crate::tracing::info!("mandy-overhaul: Mandy swap + story outfit preserver installed");
        }
        Err(e) => {
            log::line(format_args!("mandy_swap: natives_lock hook failed: {e}"));
            crate::tracing::warn!("mandy-overhaul: natives_lock hook failed: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_exclusions_and_clothing_allowlist() {
        // Protagonist swap must never copy Lucia body pieces even if a slot collides.
        for &item in &LUCIA_BODY {
            assert!(!is_clothing_piece_for(item, 0x3f50_f104, &LUCIA_BODY));
        }
        // Reverse NPC swap must never copy Mandy body/head/hair/shape/nude pieces onto NPC Lucia.
        for &item in &MANDY_BODY {
            assert!(!is_clothing_piece_for(item, 0x3f50_f104, &MANDY_BODY));
        }
        // Wearable clothing slots (e.g. Tanktops, Shorts, Dresses, Shoes) are preserved.
        assert!(is_clothing_piece_for(MANDY_DEFAULT_TANK, 0x3f50_f104, &MANDY_BODY));
        assert!(is_clothing_piece_for(0x1234_5678, 0xe067_789f, &LUCIA_BODY)); // dress
        assert!(is_clothing_piece_for(0x1234_5678, 0xd7c6_badd, &LUCIA_BODY)); // shoes
        // Unified extra clothing slots (bikinis, swimwear, stockings, leggings, earrings, glasses, pasties)
        // are now preserved for BOTH protagonist AND NPC outfits!
        for &slot in &[0xb448_9362, 0xb6db_b95b, 0x8ac8_0303, 0xb712_aa9f, 0xf408_b0aa, 0x05cb_9f45] {
            assert!(is_clothing_piece_for(0x1234_5678, slot, &LUCIA_BODY));
            assert!(is_clothing_piece_for(0x1234_5678, slot, &MANDY_BODY));
        }
        // Known static-slot-0 work boots are still accepted.
        assert!(is_clothing_piece_for(0x80af_50fc, 0, &LUCIA_BODY));
        assert!(!is_npc_chest_covering_slot(0xb448_9362)); // X-pasties need LUCIA_NIPPLES underneath
        assert!(is_npc_chest_covering_slot(0x3f50_f104)); // Tanktops cover chest
        // Non-clothing slots (e.g. legacy fullbody cutscene mesh 0x8821_ab7c or head/skin/bodyshape) are rejected.
        assert!(!is_clothing_piece_for(0x1234_5678, 0x8821_ab7c, &LUCIA_BODY));
        assert!(!is_clothing_piece_for(0x1234_5678, 0x1e04_7664, &LUCIA_BODY));
        assert!(!is_clothing_piece_for(0x1234_5678, 0xdead_beef, &MANDY_BODY));
    }

    #[test]
    fn lucia_core_body_ignores_shared_nude_and_invis_bra() {
        // Pure Mandy custom outfit that also carries shared genitals / nipples / invis bra must NOT trigger swap.
        let mandy_custom = vec![
            (MANDY_HEAD, BASE_VARIANT),
            (MANDY_BODY_UPPERS, BASE_VARIANT),
            (MANDY_BODY_LOWERS, BASE_VARIANT),
            (0x5ba5_864b, BASE_VARIANT), // genitals
            (0xc4a5_0ff5, BASE_VARIANT), // nipples
            (0x4940_0ca6, BASE_VARIANT), // invis bra
        ];
        assert!(has_mandy_body(&mandy_custom));
        assert!(has_lucia_body(&mandy_custom));
        assert!(!has_lucia_core_body(&mandy_custom));

        // Hybrid look carrying actual Lucia torso/legs MUST still trigger swap.
        let mut hybrid = mandy_custom.clone();
        hybrid.push((LUCIA_BODY_UPPERS, BASE_VARIANT));
        assert!(has_lucia_core_body(&hybrid));
    }

    #[test]
    fn mandy_default_look_detection_requires_all_three() {
        let def = vec![
            (MANDY_DEFAULT_TANK, BASE_VARIANT, 0x3f50_f104),
            (MANDY_DEFAULT_SHORTS, BASE_VARIANT, 0x9173_11a8),
            (MANDY_DEFAULT_NECKLACE, BASE_VARIANT, 0x284f_1925),
        ];
        // Evelyn's default pieces are not identified (hash 0): nothing counts as default.
        assert!(!is_mandy_default_look(&def));

        // Custom outfit keeping Mandy's tank top + custom skirt is NOT treated as default.
        let custom_with_tank = vec![
            (MANDY_DEFAULT_TANK, BASE_VARIANT, 0x3f50_f104),
            (0x1111_2222, BASE_VARIANT, 0xa0e3_ab7f),
            (MANDY_DEFAULT_NECKLACE, BASE_VARIANT, 0x284f_1925),
        ];
        assert!(!is_mandy_default_look(&custom_with_tank));
    }

    #[test]
    fn transient_busy_classification_and_material_diff() {
        assert!(is_transient_busy(Err(2)));
        assert!(is_transient_busy(Err(3)));
        assert!(is_transient_busy(Err(5)));
        assert!(is_transient_busy(Err(7)));
        assert!(!is_transient_busy(Ok(())));
        assert!(!is_transient_busy(Err(1)));
        assert!(!is_transient_busy(Err(4)));
        assert!(!is_transient_busy(Err(6)));

        let a = vec![(0x1111_1111, BASE_VARIANT, 0xb82d_0dba), (0x2222_2222, BASE_VARIANT, 0x1d4c_528a)];
        let b = vec![(0x2222_2222, BASE_VARIANT, 0x1d4c_528a), (0x1111_1111, BASE_VARIANT, 0xb82d_0dba)];
        let c = vec![(0x3333_3333, BASE_VARIANT, 0xe067_789f)];
        assert!(!clothing_materially_differs(&a, &b, false));
        assert!(clothing_materially_differs(&c, &a, false));
    }
}
