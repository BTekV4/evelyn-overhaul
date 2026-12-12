//! Native Hair Stylist `"Standard"` tab + Safehouse Mirror integration for Mandy's default hair
//! (`0x4f8b73eb`) and default hair color (`0x5d788b10`) (game build 1.0.2.1).
//!
//! All addresses and struct layouts verified directly against `game_scarlett_master.exe` +
//! `pack/story000/story000.rpf` (`catalog_shop_sp`, `catalog_sp`, `catalog_unlocks_sp`):
//! - `[base + 0x0ABB_8E50]`: `CShopCatalog*` (`catalog_shop_sp`, `0xCBAF3E8B`):
//!   - `+0x10` / `+0x18`: `atArray<CShopDef>` (stride `0x28`, binary searched by `0x145ebbd30`)
//!     - `Shop[0]` (`0x1546fb62`, `Hair & Makeup`, shared by all 19 Hair Stylists):
//!       - `Hairstyle` (`0x30eb82c6`) -> `Standard` (`0x5df17709`)
//!       - `Hair Color` (`0x692ecc91`) -> `Standard` (`0x99274d80`)
//!     - `Shop[26]` (`0xf5244559`, Safehouse Mirror, shared by all 4 safehouse mirrors):
//!       - `Hairstyle` (`0x30eb82c6`)
//!   - `+0x20` / `+0x28`: `atArray<CShopGlobalStock>` (stride `0x18`, binary searched by `0x143e9b3a0`),
//!     each holding universal base stock `{ u32 item_key, u32 tab_key }` pairs (stride `8`, linearly
//!     scanned by `IsItemInShopStock` `0x143e9b220` for every salon location on the map).
//! - `[base + 0x0ABB_75A0]`: `CItemCatalog*` (`catalog_sp`, `0x00000105`):
//!   - `+0x58` / `+0x60`: sorted `atArray<CItemInfo>` (stride `0x68`, binary searched by `0x140b1ed80`)
//!     - `+0x00` = `u32 key`, `+0x08` = `CItemType*`, `+0x10` = `u32 key`, `+0x14` = category,
//!       `+0x18` = group, `+0x28` = `u64` model hash, `+0x30` = `u32 piece_hash` (`ItemDef`),
//!       `+0x48`/`+0x50` = `atArray<CItemCapacity>` (stride `0x10`: `{ i64 max_qty, u32 slot_hash, u32 pad }`).
//!   - `+0x110` / `+0x118`: sorted `atArray<CItemMeta>` (stride `0x30`, binary searched by `0x143e9af80`)
//!     - `+0x00` = `u32 key`, `+0x08` = `u32 key`, `+0x10`/`+0x18` = `atArray<CItemUiAttr>` (stride `0x18`:
//!       `{ u32 attr_key, u32 pad, u32* values, u16 count, u16 cap }`), `+0x20`/`+0x28` = `blk 23` array.
//! - `[base + 0x0A92_2F90]`: `CUnlocksMap*` (`catalog_unlocks_sp` runtime map), queried by
//!   `0x14093e950` and inserted via `0x142b24f80`.
//! - `[base + 0x0ABB_9B20]`: catalog critical section (locked via `RVA_LOCK` / `RVA_UNLOCK`).
//! - `0x144D9C160`: game heap allocator (`rage::sysMemAllocator::Allocate(size, align)`).

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use super::{log, mem, text_labels};

// --- Verified RVAs (game build 1.0.2.1) ---
const RVA_ITEM_CATALOG_PTR: usize = 0x0ABB_75A0;
const RVA_SHOP_CATALOG_PTR: usize = 0x0ABB_8E50;
const RVA_PRICE_CATALOG_PTR: usize = 0x0ABB_9AA8;
const RVA_CATALOG_LOCK: usize = 0x0ABB_9B20;
const RVA_UNLOCKS_MAP_PTR: usize = 0x0A92_2F90;

const RVA_LOCK: usize = 0x0000_4B40;
const RVA_UNLOCK: usize = 0x04D9_DAB0;
const RVA_GAME_ALLOC: usize = 0x04D9_C160;
const RVA_FIND_UNLOCK: usize = 0x0093_E950;
const RVA_INSERT_UNLOCK: usize = 0x02B2_4F80;

// Exact entry bytes verified from disassembly of `game_scarlett_master.exe` (build 1.0.2.1).
const GAME_ALLOC_ENTRY: &[u8] = &[0xE9, 0x0B, 0x00, 0x00, 0x00]; // jmp +0x10 (0x144d9c170)
const FIND_UNLOCK_ENTRY: &[u8] = &[0x56, 0x57, 0x53, 0x48, 0x83, 0xEC, 0x20, 0x48, 0x8D, 0x71, 0x28];
const INSERT_UNLOCK_ENTRY: &[u8] = &[0x41, 0x57, 0x41, 0x56, 0x41, 0x54, 0x56, 0x57, 0x55, 0x53];

// --- Shop / Category / Item Hashes ---
const SHOP_HAIR_MAKEUP: u32 = 0x1546_FB62; // Shop[0]: all 19 Hair Stylists
const SHOP_SAFEHOUSE_MIRROR: u32 = 0xF524_4559; // Shop[26]: all 4 Safehouse Mirrors

const CAT_HAIRSTYLE: u32 = 0x30EB_82C6;
const TAB_HAIRSTYLE_STD: u32 = 0x5DF1_7709; // Hairstyle -> Standard
const TAB_HAIRCOLOR_STD: u32 = 0x9927_4D80; // Hair Color -> Standard

const SHOP_ITEM_F1_STD: u32 = 0xD3B3_60C4;

/// Mandy's exact default hair `ItemDef` (`hairlob_fr1_008_wavy_l09_non_sm_p_full`, dyeable 0xff).
pub const MANDY_DEFAULT_HAIR: u32 = 0x4F8B_73EB;
/// Mandy's exact default hair color `ItemDef` (`packs.rpf@387e010`).
pub const MANDY_DEFAULT_HAIR_COLOR: u32 = 0x5D78_8B10;

/// Stock templates to clone metadata from:
/// - `0xf37f3a4b` (`Short Straight Ponytail`): present in both `Shop[0] -> Standard` and `Shop[26]`.
/// - `0xafa8b4c2` (`Intense Dark Brown`): `Shop[0] -> Hair Color -> Standard[0]`.
const TEMPLATE_HAIR: u32 = 0xF37F_3A4B;
const TEMPLATE_COLOR: u32 = 0xAFA8_B4C2;

/// UI attribute keys inside `CItemMeta::attrs` (stride `0x18`), verified from `catalog_sp` blk 8/9.
const UI_ATTR_NAME_PRIMARY: u32 = 0x7318_6832;
const UI_ATTR_NAME_SECONDARY: u32 = 0x1E32_A1BB;

/// Custom GXT2 label hashes intercepted via `text_labels::set_label`.
const LABEL_MANDY_HAIR: u32 = 0x7A4D_4831;
const LABEL_MANDY_COLOR: u32 = 0x7A4D_4331;

// Struct strides verified from disassembly (`0x140b1ed80`, `0x143e9af80`, `0x145ebbd30`,
// `0x143e9b3a0`, `0x1433397f0`, `0x143e9d835`, `0x141868ff1`) & `catalog_price_sp` LSCH.
const ITEM_INFO_STRIDE: usize = 0x68;
const ITEM_CAP_STRIDE: usize = 0x10; // CItemCapacity: { i64 max_qty, u32 slot_hash, u32 pad } (verified at 0x142eb6c5f)
const ITEM_META_STRIDE: usize = 0x30;
const UI_ATTR_STRIDE: usize = 0x18;
const BLK23_STRIDE: usize = 0x18;
const SHOP_DEF_STRIDE: usize = 0x28;
const SHOP_STOCK_STRIDE: usize = 0x18;
const SHOP_ITEM_STRIDE: usize = 0x18;
const STOCK_PAIR_STRIDE: usize = 0x08;
const PRICE_B21_STRIDE: usize = 0x40;
const PRICE_B12_STRIDE: usize = 0x30;
const PRICE_B22_STRIDE: usize = 0x28;
const PRICE_B7_STRIDE: usize = 0x30;
const PRICE_B18_STRIDE: usize = 0x08;
const PRICE_B25_STRIDE: usize = 0x20;

static BASE: AtomicUsize = AtomicUsize::new(0);
static ALLOC_VERIFIED: AtomicBool = AtomicBool::new(false);
static UNLOCK_VERIFIED: AtomicBool = AtomicBool::new(false);
static LAST_SHOP_CATALOG: AtomicUsize = AtomicUsize::new(0);
static LAST_ITEM_CATALOG: AtomicUsize = AtomicUsize::new(0);
static LAST_PRICE_CATALOG: AtomicUsize = AtomicUsize::new(0);
static UNLOCKS_SYNCED: AtomicBool = AtomicBool::new(false);

fn game_alloc(size: usize, align: usize) -> Option<usize> {
    if !ALLOC_VERIFIED.load(Ordering::Relaxed) || size == 0 {
        return None;
    }
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return None;
    }
    let alloc: unsafe extern "system" fn(usize, usize) -> usize =
        unsafe { std::mem::transmute(b + RVA_GAME_ALLOC) };
    let ptr = unsafe { alloc(size, align) };
    (ptr >= 0x1_0000).then_some(ptr)
}

#[inline]
unsafe fn write_u16(addr: usize, v: u16) {
    unsafe { std::ptr::write_unaligned(addr as *mut u16, v) };
}

#[inline]
unsafe fn write_u32(addr: usize, v: u32) {
    unsafe { std::ptr::write_unaligned(addr as *mut u32, v) };
}

#[inline]
unsafe fn write_u64(addr: usize, v: u64) {
    unsafe { std::ptr::write_unaligned(addr as *mut u64, v) };
}

/// Inserts one or more `(key, record_bytes)` entries into a sorted `atArray` (`ptr`, `u16 count`,
/// `u16 cap`) keyed by `u32` at record offset `+0x00`. Keeps strict ascending sort order for
/// binary search (`0x140b1ed80` / `0x143e9af80`). Skips any key already present.
fn insert_sorted_at_array<const N: usize>(
    arr_ptr_addr: usize,
    arr_cnt_addr: usize,
    arr_cap_addr: usize,
    mut entries: Vec<(u32, [u8; N])>,
) -> Result<(usize, usize), &'static str> {
    let old_ptr = mem::read::<usize>(arr_ptr_addr).ok_or("bad arr_ptr")?;
    let old_cnt = mem::read::<u16>(arr_cnt_addr).ok_or("bad arr_cnt")? as usize;
    if old_ptr < 0x1_0000 || old_cnt == 0 {
        return Err("empty source array");
    }

    // Filter out any keys already present.
    entries.retain(|&(k, _)| {
        for i in 0..old_cnt {
            if mem::read::<u32>(old_ptr + i * N) == Some(k) {
                return false;
            }
        }
        true
    });
    if entries.is_empty() {
        return Ok((0, old_cnt));
    }
    entries.sort_by_key(|&(k, _)| k);
    entries.dedup_by_key(|e| e.0);

    let new_cnt = old_cnt + entries.len();
    if new_cnt > u16::MAX as usize {
        return Err("u16 count overflow");
    }
    let new_ptr = game_alloc(new_cnt * N, 8).ok_or("game_alloc failed")?;

    // Standard sorted merge of `old[0..old_cnt]` and `entries[0..entries.len()]`.
    let mut oi = 0usize;
    let mut ei = 0usize;
    let mut di = 0usize;
    unsafe {
        while oi < old_cnt && ei < entries.len() {
            let ok = std::ptr::read_unaligned((old_ptr + oi * N) as *const u32);
            let ek = entries[ei].0;
            let dst = (new_ptr + di * N) as *mut u8;
            if ok <= ek {
                std::ptr::copy_nonoverlapping((old_ptr + oi * N) as *const u8, dst, N);
                oi += 1;
            } else {
                std::ptr::copy_nonoverlapping(entries[ei].1.as_ptr(), dst, N);
                ei += 1;
            }
            di += 1;
        }
        while oi < old_cnt {
            let dst = (new_ptr + di * N) as *mut u8;
            std::ptr::copy_nonoverlapping((old_ptr + oi * N) as *const u8, dst, N);
            oi += 1;
            di += 1;
        }
        while ei < entries.len() {
            let dst = (new_ptr + di * N) as *mut u8;
            std::ptr::copy_nonoverlapping(entries[ei].1.as_ptr(), dst, N);
            ei += 1;
            di += 1;
        }
        // Publish new pointer first, then count/cap (under catalog lock + natives lock).
        write_u64(arr_ptr_addr, new_ptr as u64);
        write_u16(arr_cnt_addr, new_cnt as u16);
        write_u16(arr_cap_addr, new_cnt as u16);
    }
    Ok((entries.len(), new_cnt))
}

/// Finds a record by `u32` key at `+0x00` in an `atArray` of fixed stride `N`.
fn find_record<const N: usize>(ptr: usize, cnt: usize, key: u32) -> Option<[u8; N]> {
    for i in 0..cnt {
        let addr = ptr + i * N;
        if mem::read::<u32>(addr) == Some(key) {
            let mut buf = [0u8; N];
            if mem::bytes(addr, &mut buf) {
                return Some(buf);
            }
        }
    }
    None
}

/// Clones a `CItemInfo` (`0x68` bytes) from `tmpl`, retargets its item/piece hash to `new_key`,
/// and allocates fresh heap storage for its tags array (`+0x48`) so shutdown destruction is safe.
fn build_item_info(tmpl: &[u8; ITEM_INFO_STRIDE], new_key: u32) -> Result<[u8; ITEM_INFO_STRIDE], &'static str> {
    let mut rec = *tmpl;
    rec[0x00..0x04].copy_from_slice(&new_key.to_le_bytes());
    rec[0x10..0x14].copy_from_slice(&new_key.to_le_bytes());
    // Preserve template's +0x28..+0x30 64-bit CModelInfo hash (do NOT invent a bogus XOR hash).
    rec[0x30..0x34].copy_from_slice(&new_key.to_le_bytes());
    // Clear optional p1 array (+0x38..+0x44) 窶・both templates have count=0, ensure zeroed.
    rec[0x38..0x44].fill(0);

    // Clone `atArray<CItemCapacity>` (+0x48 ptr, +0x50 u16 count, +0x52 u16 cap; stride 0x10:
    // `{ i64 max_qty, u32 slot_hash, u32 pad }`, read by `0x142eb6c5f` & `0x142eb94bd`) into fresh
    // game heap memory so inventory capacity checks (`GetMaxStackSize`) return `max_qty = 1` for
    // `slot_hash = 0xd7e2d44a` instead of failing `BuyItem` with `TxError 0x59cd03f1`.
    let old_cap_ptr = u64::from_le_bytes(rec[0x48..0x50].try_into().unwrap()) as usize;
    let cap_cnt = u16::from_le_bytes(rec[0x50..0x52].try_into().unwrap()) as usize;
    if old_cap_ptr >= 0x1_0000 && cap_cnt > 0 && cap_cnt <= 32 {
        let new_cap = game_alloc(cap_cnt * ITEM_CAP_STRIDE, 8).ok_or("alloc item capacity failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(
                old_cap_ptr as *const u8,
                new_cap as *mut u8,
                cap_cnt * ITEM_CAP_STRIDE,
            );
        }
        rec[0x48..0x50].copy_from_slice(&(new_cap as u64).to_le_bytes());
        rec[0x50..0x52].copy_from_slice(&(cap_cnt as u16).to_le_bytes());
        rec[0x52..0x54].copy_from_slice(&(cap_cnt as u16).to_le_bytes());
    } else {
        rec[0x48..0x54].fill(0);
    }
    // Clear trailing optional array (+0x58..+0x64).
    rec[0x58..0x64].fill(0);
    Ok(rec)
}

/// Builds a fresh `CItemMeta` (`0x30` bytes) with freshly game-allocated UI label attributes
/// pointing to `label_hash` (`0x73186832` & `0x1e32a1bb`) and a freshly cloned `blk 23` entry
/// when `copy_blk23` is true.
fn build_item_meta(
    tmpl: &[u8; ITEM_META_STRIDE],
    new_key: u32,
    label_hash: u32,
    copy_blk23: bool,
) -> Result<[u8; ITEM_META_STRIDE], &'static str> {
    let mut rec = [0u8; ITEM_META_STRIDE];
    rec[0x00..0x04].copy_from_slice(&new_key.to_le_bytes());
    rec[0x08..0x0C].copy_from_slice(&new_key.to_le_bytes());

    // Allocate 2 `CItemUiAttr` entries (stride 0x18), each with its own 4-byte label hash buffer.
    let attrs_ptr = game_alloc(2 * UI_ATTR_STRIDE, 8).ok_or("alloc ui_attrs failed")?;
    let lbl0_ptr = game_alloc(4, 4).ok_or("alloc lbl0 failed")?;
    let lbl1_ptr = game_alloc(4, 4).ok_or("alloc lbl1 failed")?;
    unsafe {
        std::ptr::write_bytes(attrs_ptr as *mut u8, 0, 2 * UI_ATTR_STRIDE);
        write_u32(lbl0_ptr, label_hash);
        write_u32(lbl1_ptr, label_hash);

        // Attr[0]: primary display name (`0x73186832`)
        write_u32(attrs_ptr, UI_ATTR_NAME_PRIMARY);
        write_u64(attrs_ptr + 0x08, lbl0_ptr as u64);
        write_u16(attrs_ptr + 0x10, 1);
        write_u16(attrs_ptr + 0x12, 1);

        // Attr[1]: secondary display name (`0x1e32a1bb`)
        let a1 = attrs_ptr + UI_ATTR_STRIDE;
        write_u32(a1, UI_ATTR_NAME_SECONDARY);
        write_u64(a1 + 0x08, lbl1_ptr as u64);
        write_u16(a1 + 0x10, 1);
        write_u16(a1 + 0x12, 1);
    }
    rec[0x10..0x18].copy_from_slice(&(attrs_ptr as u64).to_le_bytes());
    rec[0x18..0x1A].copy_from_slice(&2u16.to_le_bytes());
    rec[0x1A..0x1C].copy_from_slice(&2u16.to_le_bytes());

    if copy_blk23 {
        let old_b23 = u64::from_le_bytes(tmpl[0x20..0x28].try_into().unwrap()) as usize;
        let b23_cnt = u16::from_le_bytes(tmpl[0x28..0x2A].try_into().unwrap()) as usize;
        if old_b23 >= 0x1_0000 && b23_cnt > 0 && b23_cnt <= 8 {
            let new_b23 = game_alloc(b23_cnt * BLK23_STRIDE, 8).ok_or("alloc blk23 failed")?;
            unsafe {
                std::ptr::copy_nonoverlapping(
                    old_b23 as *const u8,
                    new_b23 as *mut u8,
                    b23_cnt * BLK23_STRIDE,
                );
            }
            rec[0x20..0x28].copy_from_slice(&(new_b23 as u64).to_le_bytes());
            rec[0x28..0x2A].copy_from_slice(&(b23_cnt as u16).to_le_bytes());
            rec[0x2A..0x2C].copy_from_slice(&(b23_cnt as u16).to_le_bytes());
        }
    }
    Ok(rec)
}

fn inject_item_catalog(cat: usize) -> Result<(usize, usize), &'static str> {
    let info_ptr = mem::read::<usize>(cat + 0x58).ok_or("info_ptr")?;
    let info_cnt = mem::read::<u16>(cat + 0x60).ok_or("info_cnt")? as usize;
    let meta_ptr = mem::read::<usize>(cat + 0x110).ok_or("meta_ptr")?;
    let meta_cnt = mem::read::<u16>(cat + 0x118).ok_or("meta_cnt")? as usize;
    if info_ptr < 0x1_0000 || info_cnt < 1000 || meta_ptr < 0x1_0000 || meta_cnt < 1000 {
        return Err("CItemCatalog not populated");
    }

    let tmpl_hair_info = find_record::<ITEM_INFO_STRIDE>(info_ptr, info_cnt, TEMPLATE_HAIR)
        .ok_or("template hair not in CItemInfo")?;
    let tmpl_col_info = find_record::<ITEM_INFO_STRIDE>(info_ptr, info_cnt, TEMPLATE_COLOR)
        .ok_or("template color not in CItemInfo")?;
    let tmpl_hair_meta = find_record::<ITEM_META_STRIDE>(meta_ptr, meta_cnt, TEMPLATE_HAIR)
        .ok_or("template hair not in CItemMeta")?;
    let tmpl_col_meta = find_record::<ITEM_META_STRIDE>(meta_ptr, meta_cnt, TEMPLATE_COLOR)
        .ok_or("template color not in CItemMeta")?;

    let new_hair_info = build_item_info(&tmpl_hair_info, MANDY_DEFAULT_HAIR)?;
    let new_col_info = build_item_info(&tmpl_col_info, MANDY_DEFAULT_HAIR_COLOR)?;
    let new_hair_meta = build_item_meta(&tmpl_hair_meta, MANDY_DEFAULT_HAIR, LABEL_MANDY_HAIR, true)?;
    let new_col_meta = build_item_meta(&tmpl_col_meta, MANDY_DEFAULT_HAIR_COLOR, LABEL_MANDY_COLOR, false)?;

    let (add_info, tot_info) = insert_sorted_at_array::<ITEM_INFO_STRIDE>(
        cat + 0x58,
        cat + 0x60,
        cat + 0x62,
        vec![
            (MANDY_DEFAULT_HAIR, new_hair_info),
            (MANDY_DEFAULT_HAIR_COLOR, new_col_info),
        ],
    )?;
    let (add_meta, tot_meta) = insert_sorted_at_array::<ITEM_META_STRIDE>(
        cat + 0x110,
        cat + 0x118,
        cat + 0x11A,
        vec![
            (MANDY_DEFAULT_HAIR, new_hair_meta),
            (MANDY_DEFAULT_HAIR_COLOR, new_col_meta),
        ],
    )?;
    log::line(format_args!(
        "mandy_hair: CItemCatalog injected info=+{add_info} (total={tot_info}) meta=+{add_meta} (total={tot_meta})"
    ));
    Ok((add_info, add_meta))
}

/// Recursively locates a `CShopCat` node by `u32 key` at `+0x00` (matches `0x14333a7e0`).
fn find_shop_cat(cat_node: usize, target_key: u32, depth: u32) -> Option<usize> {
    if cat_node < 0x1_0000 || depth > 8 {
        return None;
    }
    if mem::read::<u32>(cat_node) == Some(target_key) {
        return Some(cat_node);
    }
    let sub_ptr = mem::read::<usize>(cat_node + 0x18)?;
    let sub_cnt = mem::read::<u16>(cat_node + 0x20)? as usize;
    if sub_ptr < 0x1_0000 || sub_cnt == 0 || sub_cnt > 1024 {
        return None;
    }
    for i in 0..sub_cnt {
        let child = mem::read::<usize>(sub_ptr + i * 8)?;
        if let Some(found) = find_shop_cat(child, target_key, depth + 1) {
            return Some(found);
        }
    }
    None
}

fn find_shop_def(shop_cat: usize, shop_id: u32) -> Option<usize> {
    let arr = mem::read::<usize>(shop_cat + 0x10)?;
    let cnt = mem::read::<u16>(shop_cat + 0x18)? as usize;
    if arr < 0x1_0000 || cnt == 0 || cnt > 256 {
        return None;
    }
    for i in 0..cnt {
        let def = arr + i * SHOP_DEF_STRIDE;
        if mem::read::<u32>(def) == Some(shop_id) {
            return Some(def);
        }
    }
    None
}

fn find_cat_in_shop(shop_def: usize, target_key: u32) -> Option<usize> {
    let sub_ptr = mem::read::<usize>(shop_def + 0x08)?;
    let sub_cnt = mem::read::<u16>(shop_def + 0x10)? as usize;
    if sub_ptr < 0x1_0000 || sub_cnt == 0 || sub_cnt > 256 {
        return None;
    }
    for i in 0..sub_cnt {
        let root = mem::read::<usize>(sub_ptr + i * 8)?;
        if let Some(found) = find_shop_cat(root, target_key, 0) {
            return Some(found);
        }
    }
    None
}

/// Prepends `item_key` into `CShopCat::items` (`+0x28` ptr, `+0x30` u16 count, `+0x32` u16 cap,
/// stride `0x18`) so `"Mandy's Default"` appears right at the top of the tab.
fn prepend_shop_item(cat_node: usize, item_key: u32) -> Result<(bool, usize), &'static str> {
    let old_ptr = mem::read::<usize>(cat_node + 0x28).ok_or("cat items ptr")?;
    let old_cnt = mem::read::<u16>(cat_node + 0x30).ok_or("cat items cnt")? as usize;
    if old_cnt > 4096 {
        return Err("unexpected shop cat item count");
    }
    if old_ptr >= 0x1_0000 {
        for i in 0..old_cnt {
            if mem::read::<u32>(old_ptr + i * SHOP_ITEM_STRIDE) == Some(item_key) {
                return Ok((false, old_cnt));
            }
        }
    }
    let new_cnt = old_cnt + 1;
    let new_ptr = game_alloc(new_cnt * SHOP_ITEM_STRIDE, 8).ok_or("alloc shop items failed")?;
    let mut entry = [0u8; SHOP_ITEM_STRIDE];
    entry[0x00..0x04].copy_from_slice(&item_key.to_le_bytes());
    entry[0x04..0x08].copy_from_slice(&SHOP_ITEM_F1_STD.to_le_bytes());
    unsafe {
        std::ptr::copy_nonoverlapping(entry.as_ptr(), new_ptr as *mut u8, SHOP_ITEM_STRIDE);
        if old_ptr >= 0x1_0000 && old_cnt > 0 {
            std::ptr::copy_nonoverlapping(
                old_ptr as *const u8,
                (new_ptr + SHOP_ITEM_STRIDE) as *mut u8,
                old_cnt * SHOP_ITEM_STRIDE,
            );
        }
        write_u64(cat_node + 0x28, new_ptr as u64);
        write_u16(cat_node + 0x30, new_cnt as u16);
        write_u16(cat_node + 0x32, new_cnt as u16);
    }
    Ok((true, new_cnt))
}

/// Appends `(item_key, tab_key)` pairs to `CShopGlobalStock` (`+0x08` ptr, `+0x10` u16 count,
/// `+0x12` u16 cap, stride `8`) for `shop_id`.
fn append_global_stock(shop_cat: usize, shop_id: u32, pairs: &[(u32, u32)]) -> Result<(usize, usize), &'static str> {
    let arr = mem::read::<usize>(shop_cat + 0x20).ok_or("global_stock arr")?;
    let cnt = mem::read::<u16>(shop_cat + 0x28).ok_or("global_stock cnt")? as usize;
    if arr < 0x1_0000 || cnt == 0 || cnt > 256 {
        return Err("global_stock empty");
    }
    let mut target = None;
    for i in 0..cnt {
        let entry = arr + i * SHOP_STOCK_STRIDE;
        if mem::read::<u32>(entry) == Some(shop_id) {
            target = Some(entry);
            break;
        }
    }
    let Some(stock) = target else {
        return Ok((0, 0));
    };
    let old_ptr = mem::read::<usize>(stock + 0x08).ok_or("stock pairs ptr")?;
    let old_cnt = mem::read::<u16>(stock + 0x10).ok_or("stock pairs cnt")? as usize;
    if old_cnt > 4096 {
        return Err("unexpected stock count");
    }

    let mut to_add = Vec::new();
    for &(ik, tk) in pairs {
        let mut exists = false;
        if old_ptr >= 0x1_0000 {
            for i in 0..old_cnt {
                let p = old_ptr + i * STOCK_PAIR_STRIDE;
                if mem::read::<u32>(p) == Some(ik) && mem::read::<u32>(p + 4) == Some(tk) {
                    exists = true;
                    break;
                }
            }
        }
        if !exists {
            to_add.push((ik, tk));
        }
    }
    if to_add.is_empty() {
        return Ok((0, old_cnt));
    }

    let new_cnt = old_cnt + to_add.len();
    let new_ptr = game_alloc(new_cnt * STOCK_PAIR_STRIDE, 8).ok_or("alloc stock pairs failed")?;
    unsafe {
        if old_ptr >= 0x1_0000 && old_cnt > 0 {
            std::ptr::copy_nonoverlapping(
                old_ptr as *const u8,
                new_ptr as *mut u8,
                old_cnt * STOCK_PAIR_STRIDE,
            );
        }
        for (idx, &(ik, tk)) in to_add.iter().enumerate() {
            let dst = new_ptr + (old_cnt + idx) * STOCK_PAIR_STRIDE;
            write_u32(dst, ik);
            write_u32(dst + 4, tk);
        }
        write_u64(stock + 0x08, new_ptr as u64);
        write_u16(stock + 0x10, new_cnt as u16);
        write_u16(stock + 0x12, new_cnt as u16);
    }
    Ok((to_add.len(), new_cnt))
}

fn inject_shop_catalog(shop_cat: usize) -> Result<(), &'static str> {
    let shop0 = find_shop_def(shop_cat, SHOP_HAIR_MAKEUP).ok_or("Shop[0] Hair & Makeup not found")?;
    let hair_std = find_cat_in_shop(shop0, TAB_HAIRSTYLE_STD).ok_or("Hairstyle -> Standard not found")?;
    let col_std = find_cat_in_shop(shop0, TAB_HAIRCOLOR_STD).ok_or("Hair Color -> Standard not found")?;

    let (h_added, h_cnt) = prepend_shop_item(hair_std, MANDY_DEFAULT_HAIR)?;
    let (c_added, c_cnt) = prepend_shop_item(col_std, MANDY_DEFAULT_HAIR_COLOR)?;
    let (s_added, s_cnt) = append_global_stock(
        shop_cat,
        SHOP_HAIR_MAKEUP,
        &[
            (MANDY_DEFAULT_HAIR, TAB_HAIRSTYLE_STD),
            (MANDY_DEFAULT_HAIR_COLOR, TAB_HAIRCOLOR_STD),
        ],
    )?;

    let mut mir_info = (false, 0usize, 0usize);
    if let Some(shop26) = find_shop_def(shop_cat, SHOP_SAFEHOUSE_MIRROR) {
        if let Some(mir_hair) = find_cat_in_shop(shop26, CAT_HAIRSTYLE) {
            if let Ok((ma, mc)) = prepend_shop_item(mir_hair, MANDY_DEFAULT_HAIR) {
                let (msa, _) = append_global_stock(
                    shop_cat,
                    SHOP_SAFEHOUSE_MIRROR,
                    &[(MANDY_DEFAULT_HAIR, CAT_HAIRSTYLE)],
                )
                .unwrap_or((0, 0));
                mir_info = (ma, mc, msa);
            }
        }
    }

    log::line(format_args!(
        "mandy_hair: CShopCatalog injected Shop[0] HairStd(added={h_added}, cnt={h_cnt}) ColStd(added={c_added}, cnt={c_cnt}) GlobalStock(+{s_added}, cnt={s_cnt}) Mirror(added={}, cnt={}, stock=+{})",
        mir_info.0, mir_info.1, mir_info.2
    ));
    Ok(())
}

/// Clones a `CPriceCatalog +0x18` (`blk 21`, stride `0x40`) record with a freshly allocated
/// `blk 12` (`0x30` B) child array, retargeting keys to `new_key`.
fn build_price_b21(tmpl: &[u8; PRICE_B21_STRIDE], new_key: u32) -> Result<[u8; PRICE_B21_STRIDE], &'static str> {
    let mut rec = *tmpl;
    rec[0x00..0x04].copy_from_slice(&new_key.to_le_bytes());
    rec[0x08..0x0C].copy_from_slice(&new_key.to_le_bytes());
    let old_ptr = u64::from_le_bytes(rec[0x20..0x28].try_into().unwrap()) as usize;
    let cnt = u16::from_le_bytes(rec[0x28..0x2A].try_into().unwrap()) as usize;
    if old_ptr >= 0x1_0000 && cnt > 0 && cnt <= 32 {
        let new_ptr = game_alloc(cnt * PRICE_B12_STRIDE, 8).ok_or("alloc price b12 failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(old_ptr as *const u8, new_ptr as *mut u8, cnt * PRICE_B12_STRIDE);
            // Update `blk 12[0] + 0x00` key to match `new_key` when it matched the template key.
            let old_key = u32::from_le_bytes(tmpl[0x00..0x04].try_into().unwrap());
            for i in 0..cnt {
                let elem = new_ptr + i * PRICE_B12_STRIDE;
                if std::ptr::read_unaligned(elem as *const u32) == old_key {
                    write_u32(elem, new_key);
                }
            }
        }
        rec[0x20..0x28].copy_from_slice(&(new_ptr as u64).to_le_bytes());
        rec[0x28..0x2A].copy_from_slice(&(cnt as u16).to_le_bytes());
        rec[0x2A..0x2C].copy_from_slice(&(cnt as u16).to_le_bytes());
    } else {
        rec[0x20..0x2C].fill(0);
    }
    // Clone secondary u32 array at +0x30 (ptr, +0x38 u16 count, +0x3A u16 cap) to avoid shared frees.
    let old_u32_ptr = u64::from_le_bytes(rec[0x30..0x38].try_into().unwrap()) as usize;
    let u32_cnt = u16::from_le_bytes(rec[0x38..0x3A].try_into().unwrap()) as usize;
    if old_u32_ptr >= 0x1_0000 && u32_cnt > 0 && u32_cnt <= 32 {
        let new_u32 = game_alloc(u32_cnt * 4, 4).ok_or("alloc price b21 u32 failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(old_u32_ptr as *const u8, new_u32 as *mut u8, u32_cnt * 4);
        }
        rec[0x30..0x38].copy_from_slice(&(new_u32 as u64).to_le_bytes());
        rec[0x38..0x3A].copy_from_slice(&(u32_cnt as u16).to_le_bytes());
        rec[0x3A..0x3C].copy_from_slice(&(u32_cnt as u16).to_le_bytes());
    } else {
        rec[0x30..0x3C].fill(0);
    }
    Ok(rec)
}

/// Clones a `CPriceCatalog +0x30` (`blk 22`, stride `0x28`) record with freshly allocated
/// `blk 7` (`0x30` B) and nested `blk 18` (`0x08` B currency/cost) child arrays.
fn build_price_b22(tmpl: &[u8; PRICE_B22_STRIDE], new_key: u32) -> Result<[u8; PRICE_B22_STRIDE], &'static str> {
    let mut rec = *tmpl;
    rec[0x00..0x04].copy_from_slice(&new_key.to_le_bytes());
    rec[0x10..0x14].copy_from_slice(&new_key.to_le_bytes());
    let old_ptr = u64::from_le_bytes(rec[0x18..0x20].try_into().unwrap()) as usize;
    let cnt = u16::from_le_bytes(rec[0x20..0x22].try_into().unwrap()) as usize;
    if old_ptr >= 0x1_0000 && cnt > 0 && cnt <= 32 {
        let new_ptr = game_alloc(cnt * PRICE_B7_STRIDE, 8).ok_or("alloc price b7 failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(old_ptr as *const u8, new_ptr as *mut u8, cnt * PRICE_B7_STRIDE);
            for i in 0..cnt {
                let elem = new_ptr + i * PRICE_B7_STRIDE;
                let sub_ptr = std::ptr::read_unaligned((elem + 0x10) as *const u64) as usize;
                let sub_cnt = std::ptr::read_unaligned((elem + 0x18) as *const u16) as usize;
                if sub_ptr >= 0x1_0000 && sub_cnt > 0 && sub_cnt <= 16 {
                    let new_sub = game_alloc(sub_cnt * PRICE_B18_STRIDE, 8).ok_or("alloc price b18 failed")?;
                    std::ptr::copy_nonoverlapping(sub_ptr as *const u8, new_sub as *mut u8, sub_cnt * PRICE_B18_STRIDE);
                    write_u64(elem + 0x10, new_sub as u64);
                    write_u16(elem + 0x18, sub_cnt as u16);
                    write_u16(elem + 0x1A, sub_cnt as u16);
                } else {
                    write_u64(elem + 0x10, 0);
                    write_u16(elem + 0x18, 0);
                    write_u16(elem + 0x1A, 0);
                }
                // Also clone `blk 7` required-unlocks `atArray<u32>` at +0x20/+0x28 (verified at 0x142ed2a1c).
                let req_ptr = std::ptr::read_unaligned((elem + 0x20) as *const u64) as usize;
                let req_cnt = std::ptr::read_unaligned((elem + 0x28) as *const u16) as usize;
                if req_ptr >= 0x1_0000 && req_cnt > 0 && req_cnt <= 16 {
                    let new_req = game_alloc(req_cnt * 4, 4).ok_or("alloc price b7 req failed")?;
                    std::ptr::copy_nonoverlapping(req_ptr as *const u8, new_req as *mut u8, req_cnt * 4);
                    write_u64(elem + 0x20, new_req as u64);
                    write_u16(elem + 0x28, req_cnt as u16);
                    write_u16(elem + 0x2A, req_cnt as u16);
                } else {
                    write_u64(elem + 0x20, 0);
                    write_u16(elem + 0x28, 0);
                    write_u16(elem + 0x2A, 0);
                }
            }
        }
        rec[0x18..0x20].copy_from_slice(&(new_ptr as u64).to_le_bytes());
        rec[0x20..0x22].copy_from_slice(&(cnt as u16).to_le_bytes());
        rec[0x22..0x24].copy_from_slice(&(cnt as u16).to_le_bytes());
    } else {
        rec[0x18..0x24].fill(0);
    }
    Ok(rec)
}

/// Clones a `CPriceCatalog +0x90` (`blk 25`, stride `0x20`) record with a freshly allocated
/// `u32` child array at `+0x10`.
fn build_price_b25(tmpl: &[u8; PRICE_B25_STRIDE], new_key: u32) -> Result<[u8; PRICE_B25_STRIDE], &'static str> {
    let mut rec = *tmpl;
    rec[0x00..0x04].copy_from_slice(&new_key.to_le_bytes());
    rec[0x08..0x0C].copy_from_slice(&new_key.to_le_bytes());
    let old_ptr = u64::from_le_bytes(rec[0x10..0x18].try_into().unwrap()) as usize;
    let cnt = u16::from_le_bytes(rec[0x18..0x1A].try_into().unwrap()) as usize;
    if old_ptr >= 0x1_0000 && cnt > 0 && cnt <= 32 {
        let new_ptr = game_alloc(cnt * 4, 4).ok_or("alloc price b16 failed")?;
        unsafe {
            std::ptr::copy_nonoverlapping(old_ptr as *const u8, new_ptr as *mut u8, cnt * 4);
        }
        rec[0x10..0x18].copy_from_slice(&(new_ptr as u64).to_le_bytes());
        rec[0x18..0x1A].copy_from_slice(&(cnt as u16).to_le_bytes());
        rec[0x1A..0x1C].copy_from_slice(&(cnt as u16).to_le_bytes());
    } else {
        rec[0x10..0x1C].fill(0);
    }
    Ok(rec)
}

fn inject_price_catalog(pcat: usize) -> Result<(), &'static str> {
    let b21_ptr = mem::read::<usize>(pcat + 0x18).ok_or("b21_ptr")?;
    let b21_cnt = mem::read::<u16>(pcat + 0x20).ok_or("b21_cnt")? as usize;
    let b22_ptr = mem::read::<usize>(pcat + 0x30).ok_or("b22_ptr")?;
    let b22_cnt = mem::read::<u16>(pcat + 0x38).ok_or("b22_cnt")? as usize;
    let b25_ptr = mem::read::<usize>(pcat + 0x90).ok_or("b25_ptr")?;
    let b25_cnt = mem::read::<u16>(pcat + 0x98).ok_or("b25_cnt")? as usize;
    if b21_ptr < 0x1_0000 || b21_cnt < 1000 || b22_ptr < 0x1_0000 || b22_cnt < 1000 || b25_ptr < 0x1_0000 || b25_cnt < 1000 {
        return Err("CPriceCatalog not populated");
    }

    let th21 = find_record::<PRICE_B21_STRIDE>(b21_ptr, b21_cnt, TEMPLATE_HAIR).ok_or("hair tmpl not in price b21")?;
    let tc21 = find_record::<PRICE_B21_STRIDE>(b21_ptr, b21_cnt, TEMPLATE_COLOR).ok_or("col tmpl not in price b21")?;
    let th22 = find_record::<PRICE_B22_STRIDE>(b22_ptr, b22_cnt, TEMPLATE_HAIR).ok_or("hair tmpl not in price b22")?;
    let tc22 = find_record::<PRICE_B22_STRIDE>(b22_ptr, b22_cnt, TEMPLATE_COLOR).ok_or("col tmpl not in price b22")?;
    let th25 = find_record::<PRICE_B25_STRIDE>(b25_ptr, b25_cnt, TEMPLATE_HAIR).ok_or("hair tmpl not in price b25")?;
    let tc25 = find_record::<PRICE_B25_STRIDE>(b25_ptr, b25_cnt, TEMPLATE_COLOR).ok_or("col tmpl not in price b25")?;

    let (a21, t21) = insert_sorted_at_array::<PRICE_B21_STRIDE>(
        pcat + 0x18,
        pcat + 0x20,
        pcat + 0x22,
        vec![
            (MANDY_DEFAULT_HAIR, build_price_b21(&th21, MANDY_DEFAULT_HAIR)?),
            (MANDY_DEFAULT_HAIR_COLOR, build_price_b21(&tc21, MANDY_DEFAULT_HAIR_COLOR)?),
        ],
    )?;
    let (a22, t22) = insert_sorted_at_array::<PRICE_B22_STRIDE>(
        pcat + 0x30,
        pcat + 0x38,
        pcat + 0x3A,
        vec![
            (MANDY_DEFAULT_HAIR, build_price_b22(&th22, MANDY_DEFAULT_HAIR)?),
            (MANDY_DEFAULT_HAIR_COLOR, build_price_b22(&tc22, MANDY_DEFAULT_HAIR_COLOR)?),
        ],
    )?;
    let (a25, t25) = insert_sorted_at_array::<PRICE_B25_STRIDE>(
        pcat + 0x90,
        pcat + 0x98,
        pcat + 0x9A,
        vec![
            (MANDY_DEFAULT_HAIR, build_price_b25(&th25, MANDY_DEFAULT_HAIR)?),
            (MANDY_DEFAULT_HAIR_COLOR, build_price_b25(&tc25, MANDY_DEFAULT_HAIR_COLOR)?),
        ],
    )?;
    log::line(format_args!(
        "mandy_hair: CPriceCatalog injected b21=+{a21}({t21}) b22=+{a22}({t22}) b25=+{a25}({t25})"
    ));
    Ok(())
}

/// Registers Mandy's default hair & hair color in the runtime `CUnlocksMap` (`[base + 0x0A92_2F90]`)
/// with the exact unlock flags copied from stock `Standard` templates (`0xf37f3a4b` / `0xafa8b4c2`).
fn sync_unlocks_map() {
    if UNLOCKS_SYNCED.load(Ordering::Relaxed) || !UNLOCK_VERIFIED.load(Ordering::Relaxed) {
        return;
    }
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return;
    }
    let Some(map) = mem::read::<usize>(b + RVA_UNLOCKS_MAP_PTR).filter(|&p| p >= 0x1_0000) else {
        return;
    };
    type FindFn = unsafe extern "system" fn(usize, u32) -> *mut u8;
    type InsertFn = unsafe extern "system" fn(usize, u32) -> *mut u8;
    let find: FindFn = unsafe { std::mem::transmute(b + RVA_FIND_UNLOCK) };
    let insert: InsertFn = unsafe { std::mem::transmute(b + RVA_INSERT_UNLOCK) };

    // Wait until stock templates are populated in the unlocks map before copying their flags.
    let tmpl_h = unsafe { find(map, TEMPLATE_HAIR) };
    let tmpl_c = unsafe { find(map, TEMPLATE_COLOR) };
    if tmpl_h.is_null() || tmpl_c.is_null() {
        return;
    }
    let flags_h = unsafe { *tmpl_h };
    let flags_c = unsafe { *tmpl_c };

    let apply_one = |key: u32, flags: u8| -> Option<u8> {
        let mut slot = unsafe { find(map, key) };
        if slot.is_null() {
            slot = unsafe { insert(map, key) };
        }
        if !slot.is_null() {
            unsafe { *slot = flags };
            Some(flags)
        } else {
            None
        }
    };
    let res_h = apply_one(MANDY_DEFAULT_HAIR, flags_h);
    let res_c = apply_one(MANDY_DEFAULT_HAIR_COLOR, flags_c);
    UNLOCKS_SYNCED.store(true, Ordering::Release);
    log::line(format_args!(
        "mandy_hair: CUnlocksMap synced map={map:#x} hair_flags={res_h:?} color_flags={res_c:?}"
    ));
}

/// Called from `mandy_swap`'s script-thread tick (already holding `RVA_NATIVES_LOCK`).
/// Injects Mandy's default hairstyle & hair color once both `CItemCatalog` and `CShopCatalog`
/// are loaded and populated, and re-applies cleanly if the engine ever reloads them.
pub fn tick() {
    let b = BASE.load(Ordering::Relaxed);
    if b == 0 {
        return;
    }

    let Some(item_cat) = mem::read::<usize>(b + RVA_ITEM_CATALOG_PTR).filter(|&p| p >= 0x1_0000) else {
        return;
    };
    let Some(shop_cat) = mem::read::<usize>(b + RVA_SHOP_CATALOG_PTR).filter(|&p| p >= 0x1_0000) else {
        return;
    };
    let price_cat = mem::read::<usize>(b + RVA_PRICE_CATALOG_PTR).filter(|&p| p >= 0x1_0000);

    let need_item = LAST_ITEM_CATALOG.load(Ordering::Relaxed) != item_cat;
    let need_shop = LAST_SHOP_CATALOG.load(Ordering::Relaxed) != shop_cat;
    let need_price = price_cat.is_some_and(|p| LAST_PRICE_CATALOG.load(Ordering::Relaxed) != p);
    if need_item || need_shop || need_price {
        // Check that catalogs are actually populated before taking the catalog lock.
        let info_cnt = mem::read::<u16>(item_cat + 0x60).unwrap_or(0);
        let meta_cnt = mem::read::<u16>(item_cat + 0x118).unwrap_or(0);
        let shop_cnt = mem::read::<u16>(shop_cat + 0x18).unwrap_or(0);
        if info_cnt >= 1000 && meta_cnt >= 1000 && shop_cnt >= 20 {
            type LockFn = unsafe extern "win64" fn(usize);
            let lock: LockFn = unsafe { std::mem::transmute(b + RVA_LOCK) };
            let unlock: LockFn = unsafe { std::mem::transmute(b + RVA_UNLOCK) };
            let cat_lock = b + RVA_CATALOG_LOCK;

            unsafe { lock(cat_lock) };
            if need_item {
                match inject_item_catalog(item_cat) {
                    Ok(_) => LAST_ITEM_CATALOG.store(item_cat, Ordering::Release),
                    Err(e) => {
                        log::line(format_args!("mandy_hair: CItemCatalog inject failed: {e}"));
                        LAST_ITEM_CATALOG.store(item_cat, Ordering::Release);
                    }
                }
            }
            if let Some(pcat) = price_cat.filter(|_| need_price) {
                let b21_cnt = mem::read::<u16>(pcat + 0x20).unwrap_or(0);
                if b21_cnt >= 1000 {
                    match inject_price_catalog(pcat) {
                        Ok(()) => LAST_PRICE_CATALOG.store(pcat, Ordering::Release),
                        Err(e) => {
                            log::line(format_args!("mandy_hair: CPriceCatalog inject failed: {e}"));
                            LAST_PRICE_CATALOG.store(pcat, Ordering::Release);
                        }
                    }
                }
            }
            if need_shop {
                match inject_shop_catalog(shop_cat) {
                    Ok(()) => LAST_SHOP_CATALOG.store(shop_cat, Ordering::Release),
                    Err(e) => {
                        log::line(format_args!("mandy_hair: CShopCatalog inject failed: {e}"));
                        LAST_SHOP_CATALOG.store(shop_cat, Ordering::Release);
                    }
                }
            }
            unsafe { unlock(cat_lock) };
        }
    }

    sync_unlocks_map();
}

/// Re-arms `CUnlocksMap` sync when loading another save in the same session.
pub fn reset_session() {
    UNLOCKS_SYNCED.store(false, Ordering::Release);
}

pub fn install(base: usize) {
    BASE.store(base, Ordering::Release);
    text_labels::set_label(LABEL_MANDY_HAIR, Some(c"Mandy's Default"));
    text_labels::set_label(LABEL_MANDY_COLOR, Some(c"Mandy's Default"));

    let mut alloc_bytes = [0u8; 5];
    if mem::bytes(base + RVA_GAME_ALLOC, &mut alloc_bytes) && alloc_bytes == GAME_ALLOC_ENTRY {
        ALLOC_VERIFIED.store(true, Ordering::Release);
    } else {
        log::line(format_args!(
            "mandy_hair: WARNING game allocator prologue mismatch ({alloc_bytes:02x?}) at +{RVA_GAME_ALLOC:#x}"
        ));
    }

    let mut find_bytes = [0u8; 11];
    let mut ins_bytes = [0u8; 10];
    if mem::bytes(base + RVA_FIND_UNLOCK, &mut find_bytes)
        && find_bytes == FIND_UNLOCK_ENTRY
        && mem::bytes(base + RVA_INSERT_UNLOCK, &mut ins_bytes)
        && ins_bytes == INSERT_UNLOCK_ENTRY
    {
        UNLOCK_VERIFIED.store(true, Ordering::Release);
    } else {
        log::line(format_args!(
            "mandy_hair: WARNING unlock prologue mismatch (find={find_bytes:02x?} ins={ins_bytes:02x?})"
        ));
    }

    log::line(format_args!(
        "mandy_hair: installed (hair={MANDY_DEFAULT_HAIR:#010x} color={MANDY_DEFAULT_HAIR_COLOR:#010x} alloc={} unlock={})",
        ALLOC_VERIFIED.load(Ordering::Relaxed),
        UNLOCK_VERIFIED.load(Ordering::Relaxed),
    ));
}
