//! Minimal x86-64 call/entry hooks and raw byte patches, written before any title thread runs.

use std::ffi::c_void;
use std::sync::Mutex;

const THUNK_PAGE: usize = 0x1000;
const THUNK_REACH: usize = 0x7000_0000;
static THUNK_PAGES: Mutex<Vec<(usize, usize)>> = Mutex::new(Vec::new());

#[repr(C)]
#[allow(non_snake_case)]
struct MEMORY_BASIC_INFORMATION {
    BaseAddress: *mut c_void,
    AllocationBase: *mut c_void,
    AllocationProtect: u32,
    PartitionId: u16,
    RegionSize: usize,
    State: u32,
    Protect: u32,
    Type: u32,
}

const MEM_COMMIT: u32 = 0x1000;
const MEM_RESERVE: u32 = 0x2000;
const MEM_FREE: u32 = 0x1_0000;
const PAGE_READWRITE: u32 = 0x04;
const PAGE_EXECUTE_READ: u32 = 0x20;
const PAGE_EXECUTE_READWRITE: u32 = 0x40;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn VirtualQuery(address: *const c_void, info: *mut MEMORY_BASIC_INFORMATION, size: usize) -> usize;
    fn VirtualAlloc(address: *const c_void, size: usize, kind: u32, protect: u32) -> *mut c_void;
    fn VirtualProtect(address: *const c_void, size: usize, protect: u32, old: *mut u32) -> i32;
    fn FlushInstructionCache(process: isize, address: *const c_void, size: usize) -> i32;
    fn GetCurrentProcess() -> isize;
}

#[repr(C)]
#[derive(Debug, Clone, Copy)]
pub struct Regs {
    pub r11: u64,
    pub r10: u64,
    pub r9: u64,
    pub r8: u64,
    pub rdx: u64,
    pub rcx: u64,
    pub rax: u64,
    pub flags: u64,
    pub ret: u64,
}

pub type Before = unsafe extern "C" fn(*mut Regs);

pub fn is_call_to(code: &[u8], site: usize, target: usize) -> bool {
    code.len() >= 5
        && code[0] == 0xE8
        && (site as i64 + 5 + i64::from(i32::from_le_bytes([code[1], code[2], code[3], code[4]]))) as usize == target
}

fn before_thunk(before: usize, replaced: &[u8], resume: usize) -> Vec<u8> {
    let mut c = vec![0x9C, 0x50, 0x51, 0x52, 0x41, 0x50, 0x41, 0x51, 0x41, 0x52, 0x41, 0x53];
    c.extend([0x48, 0x81, 0xEC, 0x88, 0, 0, 0]);
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x7F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]);
    }
    c.extend([0x48, 0x8D, 0x8C, 0x24, 0x88, 0, 0, 0]);
    c.extend([0x48, 0xB8]);
    c.extend((before as u64).to_le_bytes());
    c.extend([0xFF, 0xD0]);
    for x in 0..6u8 {
        c.extend([0xF3, 0x0F, 0x6F, 0x44 | x << 3, 0x24, 0x20 + 0x10 * x]);
    }
    c.extend([0x48, 0x81, 0xC4, 0x88, 0, 0, 0]);
    c.extend([0x41, 0x5B, 0x41, 0x5A, 0x41, 0x59, 0x41, 0x58, 0x5A, 0x59, 0x58, 0x9D]);
    c.extend(replaced);
    c.extend([0xFF, 0x25, 0, 0, 0, 0]);
    c.extend((resume as u64).to_le_bytes());
    c
}

fn alloc_near(near_to: usize) -> Result<*mut u8, String> {
    const GRANULE: usize = 0x1_0000;
    const REACH: usize = 0x7000_0000;
    let low = near_to.saturating_sub(REACH).max(0x1_0000);
    let high = near_to.saturating_add(REACH);
    for upward in [false, true] {
        let mut at = (near_to & !(GRANULE - 1)).wrapping_sub(if upward { 0 } else { GRANULE });
        loop {
            if (!upward && at < low) || (upward && at > high) {
                break;
            }
            let mut info: MEMORY_BASIC_INFORMATION = unsafe { std::mem::zeroed() };
            if unsafe { VirtualQuery(at as *const c_void, &mut info, std::mem::size_of::<MEMORY_BASIC_INFORMATION>()) } == 0 {
                break;
            }
            if info.State == MEM_FREE {
                let start = (info.BaseAddress as usize + GRANULE - 1) & !(GRANULE - 1);
                let end = info.BaseAddress as usize + info.RegionSize;
                let try_at = if upward { start } else { (end - GRANULE) & !(GRANULE - 1) };
                if try_at >= start && try_at + THUNK_PAGE <= end {
                    let p = unsafe { VirtualAlloc(try_at as *const c_void, THUNK_PAGE, MEM_RESERVE | MEM_COMMIT, PAGE_READWRITE) };
                    if !p.is_null() {
                        return Ok(p.cast());
                    }
                }
            }
            at = if upward {
                info.BaseAddress as usize + info.RegionSize
            } else {
                let start = if info.State == MEM_FREE || info.AllocationBase.is_null() {
                    info.BaseAddress as usize
                } else {
                    info.AllocationBase as usize
                };
                if start < low + GRANULE {
                    break;
                }
                (start - GRANULE) & !(GRANULE - 1)
            };
        }
    }
    Err(format!("no free memory within reach of {near_to:#x}"))
}

fn place(near_to: usize, code: &[u8]) -> Result<usize, String> {
    let aligned_len = code.len().next_multiple_of(16);
    if aligned_len > THUNK_PAGE {
        return Err("thunk exceeds 4 KiB page".into());
    }
    let mut pages = THUNK_PAGES.lock().unwrap_or_else(|e| e.into_inner());
    let idx = match pages
        .iter()
        .position(|&(page, used)| page.abs_diff(near_to) <= THUNK_REACH && used + aligned_len <= THUNK_PAGE)
    {
        Some(i) => i,
        None => {
            let page = alloc_near(near_to)? as usize;
            pages.push((page, 0));
            pages.len() - 1
        }
    };
    let (page, used) = pages[idx];
    let dst = page + used;
    let mut old = 0;
    if unsafe { VirtualProtect(page as *const c_void, THUNK_PAGE, PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err("VirtualProtect(thunk RWX) failed".into());
    }
    unsafe {
        std::ptr::copy_nonoverlapping(code.as_ptr(), dst as *mut u8, code.len());
        VirtualProtect(page as *const c_void, THUNK_PAGE, PAGE_EXECUTE_READ, &mut old);
        FlushInstructionCache(GetCurrentProcess(), dst as *const c_void, code.len());
    }
    pages[idx].1 = used + aligned_len;
    Ok(dst)
}

fn rel32(from_end: usize, to: usize) -> Result<[u8; 4], String> {
    i32::try_from(to as i64 - from_end as i64).map(i32::to_le_bytes).map_err(|_| "thunk out of rel32 reach".to_string())
}

pub struct Patch {
    pub at: usize,
    pub expected: Vec<u8>,
    pub new: Vec<u8>,
    pub what: &'static str,
}

pub fn redirect_call(site: usize, target: usize, before: Before, skippable: bool, what: &'static str) -> Result<Patch, String> {
    let mut found = [0u8; 5];
    if !super::mem::bytes(site, &mut found) || !is_call_to(&found, site, target) {
        return Err(format!("{what}: bytes at {site:#x} are {found:02x?}, not a call to {target:#x}"));
    }
    let mut code = before_thunk(before as usize, &[], target);
    if skippable {
        let at = code.len() - 14;
        code.splice(at..at, [0x48, 0x85, 0xC0, 0x74, 0x01, 0xC3]);
    }
    let thunk = place(site, &code)?;
    let mut call = vec![0xE8];
    call.extend(rel32(site + 5, thunk)?);
    Ok(Patch { at: site, expected: found.to_vec(), new: call, what })
}

pub fn hook_entry(entry: usize, prologue: &[u8], before: Before, what: &'static str) -> Result<Patch, String> {
    let mut found = vec![0u8; prologue.len()];
    if !super::mem::bytes(entry, &mut found) || found != prologue {
        return Err(format!("{what}: bytes at {entry:#x} are {found:02x?}, expected {prologue:02x?}"));
    }
    let thunk = place(entry, &before_thunk(before as usize, prologue, entry + prologue.len()))?;
    let mut jump = vec![0xE9];
    jump.extend(rel32(entry + 5, thunk)?);
    jump.resize(prologue.len(), 0x90);
    Ok(Patch { at: entry, expected: prologue.to_vec(), new: jump, what })
}

pub fn write_all(patches: &[Patch]) -> Result<(), String> {
    for p in patches {
        // SAFETY: title code mapped and no title thread has started yet.
        unsafe { write_code(p) }?;
    }
    Ok(())
}

unsafe fn write_code(p: &Patch) -> Result<(), String> {
    let here = unsafe { std::slice::from_raw_parts(p.at as *const u8, p.expected.len()) };
    if here != p.expected.as_slice() {
        return Err(format!("{}: bytes at {:#x} changed before write", p.what, p.at));
    }
    let mut old = 0;
    if unsafe { VirtualProtect(p.at as _, p.new.len(), PAGE_EXECUTE_READWRITE, &mut old) } == 0 {
        return Err(format!("{}: VirtualProtect failed", p.what));
    }
    unsafe {
        std::ptr::copy_nonoverlapping(p.new.as_ptr(), p.at as *mut u8, p.new.len());
        VirtualProtect(p.at as _, p.new.len(), old, &mut old);
        FlushInstructionCache(GetCurrentProcess(), p.at as _, p.new.len());
    }
    Ok(())
}
