//! Universal VODKA + LARP drop-in DLL for the Mandy Total Conversion Overhaul.
//!
//! Drop `mandy_overhaul.dll` into `<vodka_root>\mods\` (or `<larp_root>\mods\`) alongside
//! `xinput1_4.dll`. Loaded automatically right before `game_scarlett_master.exe` executes its
//! first instruction via `bbc_mod_init(base: usize, tls_index: u32)`.

pub(crate) mod larp_loader;

mod body_preset;
mod hook;
mod log;
mod mandy_hair;
mod mandy_muscle;
mod mandy_swap;
mod mem;
mod rpf_sig;
mod self_bootstrap;
mod text_labels;
mod undress;

use std::sync::Once;

static INIT_ONCE: Once = Once::new();

/// Minimal `tracing` shim forwarding warnings/info straight to `logs/mandy-overhaul.log`
/// without pulling in the full `tracing` crate into the standalone DLL.
pub(crate) mod tracing {
    macro_rules! info_impl {
        ($($arg:tt)*) => {
            crate::log::line(format_args!("[INFO] {}", format_args!($($arg)*)));
        };
    }
    macro_rules! warn_impl {
        ($($arg:tt)*) => {
            crate::log::line(format_args!("[WARN] {}", format_args!($($arg)*)));
        };
    }
    pub(crate) use info_impl as info;
    pub(crate) use warn_impl as warn;
}

/// Entry point invoked by `xinput1_4.dll` on both VODKA and LARP right before the Xbox title starts.
#[unsafe(no_mangle)]
pub extern "C" fn bbc_mod_init(base: usize, tls_index: u32) {
    INIT_ONCE.call_once(|| {
        larp_loader::set_title_tls_index(tls_index);
        log::init(base, tls_index);
        rpf_sig::install(base);
        text_labels::install(base);
        mandy_swap::install(base);
        body_preset::install(base);
        mandy_muscle::install(base);
        // EVELYN v0.2: these modules are still built around Mandy's own data (hair / hair-color
        // catalog ids and tone-matched nude items) and are disabled until their Evelyn values
        // are known.
        // mandy_hair::install(base);
        // undress::install(base);
        log::line(format_args!("mandy-overhaul universal DLL init complete"));
    });
}
