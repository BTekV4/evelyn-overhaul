//! Safe memory reads of the mapped game image via ReadProcessMemory.

#[link(name = "kernel32")]
unsafe extern "system" {
    fn ReadProcessMemory(process: isize, address: *const u8, buffer: *mut u8, size: usize, read: *mut usize) -> i32;
    fn GetCurrentProcess() -> isize;
}

pub fn bytes(address: usize, out: &mut [u8]) -> bool {
    if address < 0x1_0000 {
        return false;
    }
    let mut read = 0;
    // SAFETY: our own process and our own buffer; invalid addresses fail cleanly instead of faulting.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const u8, out.as_mut_ptr(), out.len(), &mut read)
    };
    ok != 0 && read == out.len()
}

pub fn read<T: Copy>(address: usize) -> Option<T> {
    if address < 0x1_0000 {
        return None;
    }
    let mut val = std::mem::MaybeUninit::<T>::uninit();
    let size = std::mem::size_of::<T>();
    let mut got = 0usize;
    // SAFETY: our own process and stack buffer of `size` bytes.
    let ok = unsafe {
        ReadProcessMemory(GetCurrentProcess(), address as *const u8, val.as_mut_ptr().cast(), size, &mut got)
    };
    if ok != 0 && got == size {
        // SAFETY: ReadProcessMemory initialized all `size` bytes.
        Some(unsafe { val.assume_init() })
    } else {
        None
    }
}

pub fn u8(address: usize) -> Option<u8> {
    read::<u8>(address)
}

pub fn u32(address: usize) -> Option<u32> {
    read::<u32>(address)
}

pub fn u64(address: usize) -> Option<u64> {
    read::<u64>(address)
}
