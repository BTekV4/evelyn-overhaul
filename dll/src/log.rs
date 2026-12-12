//! Thread-safe file logger writing to `<vodka_or_larp_root>\logs\mandy-overhaul.log`.

use std::fs::{self, File};
use std::io::Write;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

const MAX_LINES: u64 = 50_000;

static START: OnceLock<Instant> = OnceLock::new();
static FILE: OnceLock<Mutex<File>> = OnceLock::new();
static COUNT: AtomicU64 = AtomicU64::new(0);

pub fn ms() -> u64 {
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

fn launcher_root() -> Option<PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let dir = exe.parent()?;
    if dir.file_name().is_some_and(|n| n.eq_ignore_ascii_case("bin")) {
        dir.parent().map(PathBuf::from)
    } else {
        Some(dir.to_path_buf())
    }
}

pub fn init(base: usize, tls_index: u32) {
    let _ = ms();
    let Some(root) = launcher_root() else {
        return;
    };
    let path = root.join("logs").join("mandy-overhaul.log");
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if let Ok(f) = File::create(&path) {
        let _ = FILE.set(Mutex::new(f));
        line(format_args!(
            "mandy-overhaul universal DLL initialized (image base {base:#x}, tls_index={tls_index})"
        ));
    }
}

pub fn line(args: std::fmt::Arguments) {
    if COUNT.fetch_add(1, Relaxed) >= MAX_LINES {
        return;
    }
    let Some(lock) = FILE.get() else {
        return;
    };
    let Ok(mut f) = lock.lock() else {
        return;
    };
    let _ = writeln!(f, "[{:>8} ms] {args}", ms());
    let _ = f.flush();
}
