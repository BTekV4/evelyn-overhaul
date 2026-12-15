#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Mandy Overhaul Launcher — single-file GUI installer, updater, verifier, and launcher
//! for the GTA 6 Mandy Total Conversion Overhaul (VODKA primary, LARP secondary).

mod ttpf;

use std::collections::{HashMap, HashSet};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tauri::{AppHandle, Emitter, Manager, State};
use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW, TH32CS_SNAPPROCESS,
};

const OWNER: &str = "fxceless";
const REPO: &str = "mandy-overhaul";
const DEFAULT_TAG: &str = "v0.1.0-wip";
const VODKA_URL: &str = "https://github.com/skuza-oss/vodka/releases";
const REPO_URL: &str = "https://github.com/fxceless/mandy-overhaul";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const EXPECTED_CORE_PREFIX: &str = "mandy-overhaul-core-";
const VOICE_PART1_NAME: &str = "mandy-overhaul-voice-pack-part1.zip";
const VOICE_PART2_NAME: &str = "mandy-overhaul-voice-pack-part2.zip";
const SUMS_NAME: &str = "SHA256SUMS.txt";

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Config {
    stock_game_dir: String,
    mirror_game_dir: String,
    launcher_dir: String,
    include_voice: bool,
    allow_full_copy: bool,
    pipeline_workers: u32,
    in_world_workers: u32,
    installed_tag: String,
    installed_voice: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            stock_game_dir: String::new(),
            mirror_game_dir: String::new(),
            launcher_dir: String::new(),
            include_voice: true,
            allow_full_copy: false,
            pipeline_workers: 16,
            in_world_workers: 8,
            installed_tag: String::new(),
            installed_voice: false,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
struct ProgressEvent {
    stage: String,
    detail: String,
    pct: f32,
    indeterminate: bool,
}

#[derive(Debug, Clone, Serialize)]
struct ReleaseAsset {
    name: String,
    url: String,
    size: u64,
}

#[derive(Debug, Clone, Serialize)]
struct ReleaseInfo {
    tag: String,
    title: String,
    prerelease: bool,
    html_url: String,
    core_asset: Option<ReleaseAsset>,
    voice_part1: Option<ReleaseAsset>,
    voice_part2: Option<ReleaseAsset>,
    sums_asset: Option<ReleaseAsset>,
}

#[derive(Debug, Clone, Serialize)]
struct Status {
    app_version: String,
    stock_game_dir: String,
    stock_valid: bool,
    mirror_game_dir: String,
    mirror_exists: bool,
    mirror_same_drive: bool,
    launcher_dir: String,
    launcher_kind: String, // "vodka" | "larp" | "none"
    launcher_exe: String,
    include_voice: bool,
    allow_full_copy: bool,
    pipeline_workers: u32,
    in_world_workers: u32,
    installed_tag: String,
    installed_voice: bool,
    voice_pack_detected: String, // "voice" | "lite" | "stock" | "missing"
    dll_installed: bool,
    loader_installed: bool,
    vodka_config_points_mirror: bool,
    ttpf_present_count: usize,
    rpf_present_count: usize,
    conflicting_dlls: Vec<String>,
    game_running: bool,
    busy: bool,
    latest_release: Option<ReleaseInfo>,
    ready_to_play: bool,
}

#[derive(Debug, Clone, Serialize)]
struct VerifyReport {
    ok: bool,
    summary: String,
    lines: Vec<String>,
}

struct AppState {
    cfg: Mutex<Config>,
    busy: Mutex<bool>,
    latest: Mutex<Option<ReleaseInfo>>,
}

fn app_data_root() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    base.join("MandyOverhaulLauncher")
}

fn config_path() -> PathBuf {
    app_data_root().join("config.json")
}

fn cache_dir_for(tag: &str) -> PathBuf {
    let safe_tag: String = tag
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '_' { c } else { '_' })
        .collect();
    app_data_root().join("cache").join(safe_tag)
}

fn load_config() -> Config {
    let p = config_path();
    if let Ok(text) = fs::read_to_string(&p) {
        if let Ok(mut cfg) = serde_json::from_str::<Config>(&text) {
            if cfg.pipeline_workers == 0 {
                cfg.pipeline_workers = 16;
            }
            if cfg.in_world_workers == 0 {
                cfg.in_world_workers = 8;
            }
            return cfg;
        }
    }
    let mut cfg = Config::default();
    auto_detect_paths(&mut cfg);
    cfg
}

fn save_config(cfg: &Config) -> Result<(), String> {
    let p = config_path();
    if let Some(parent) = p.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create config dir: {e}"))?;
    }
    let json = serde_json::to_string_pretty(cfg).map_err(|e| format!("serialize config: {e}"))?;
    fs::write(&p, json.as_bytes()).map_err(|e| format!("write config: {e}"))
}

fn vodka_appdata_config_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .map(|p| p.join("app.skuza.vodka").join("launcher-config.json"))
}

fn read_vodka_game_dir_from_file(cfg_path: &Path) -> Option<PathBuf> {
    let raw = fs::read_to_string(cfg_path).ok()?;
    let clean = raw.trim_start_matches('\u{feff}');
    let v: serde_json::Value = serde_json::from_str(clean).ok()?;
    let gd = v.get("paths")?.get("gameDir")?.as_str()?;
    let p = PathBuf::from(gd);
    if !gd.is_empty() && p.is_dir() { Some(p) } else { None }
}

fn read_vodka_game_dir(launcher_dir: &Path) -> Option<PathBuf> {
    let local = launcher_dir.join("launcher-config.json");
    if let Some(p) = read_vodka_game_dir_from_file(&local) {
        return Some(p);
    }
    if let Some(appdata) = vodka_appdata_config_path() {
        return read_vodka_game_dir_from_file(&appdata);
    }
    None
}

fn auto_detect_paths(cfg: &mut Config) {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        let mut cur = exe.parent();
        for _ in 0..4 {
            if let Some(d) = cur {
                roots.push(d.to_path_buf());
                cur = d.parent();
            }
        }
    }
    if let Some(la) = std::env::var_os("LOCALAPPDATA") {
        let p = PathBuf::from(la);
        roots.push(p.join("VODKA"));
        roots.push(p.join("Larp"));
    }
    if let Some(up) = std::env::var_os("USERPROFILE") {
        let p = PathBuf::from(up);
        roots.push(p.join("Desktop"));
        roots.push(p.join("Downloads"));
    }
    for drive in ["C:", "D:", "E:", "F:"] {
        let g = PathBuf::from(format!("{drive}\\Games"));
        if g.is_dir() {
            roots.push(g.clone());
            let gta = g.join("gta 6");
            if gta.is_dir() {
                roots.push(gta);
            }
        }
    }

    // Collect candidate directories up to 2 levels under roots (fast, skips huge game dirs)
    let mut dirs: Vec<PathBuf> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut push_dir = |p: PathBuf| {
        let k = p.to_string_lossy().to_ascii_lowercase();
        if seen.insert(k) && p.is_dir() {
            dirs.push(p);
        }
    };

    for r in roots {
        if !r.is_dir() {
            continue;
        }
        push_dir(r.clone());
        if let Ok(rd) = fs::read_dir(&r) {
            for e in rd.flatten() {
                let p = e.path();
                if !p.is_dir() {
                    continue;
                }
                let name = e.file_name().to_string_lossy().to_ascii_lowercase();
                if name.starts_with('.') || name == "cache" || name == "target" || name == "pack" || name == "data" {
                    continue;
                }
                push_dir(p.clone());
                if name.contains("vodka") || name.contains("larp") || name.contains("gta") || name.contains("builds") || name.contains("games") || name.contains("mandy") {
                    if let Ok(rd2) = fs::read_dir(&p) {
                        for e2 in rd2.flatten() {
                            let p2 = e2.path();
                            if p2.is_dir() {
                                push_dir(p2);
                            }
                        }
                    }
                }
            }
        }
    }

    // Prefer a dedicated mandy VODKA folder, then any VODKA folder, then LARP
    if cfg.launcher_dir.is_empty() {
        let mut best: Option<(u8, PathBuf)> = None;
        for d in &dirs {
            let kind = detect_launcher_kind(d);
            if kind == "none" {
                continue;
            }
            let lower = d.to_string_lossy().to_ascii_lowercase();
            let score = match (kind, lower.contains("mandy")) {
                ("vodka", true) => 4,
                ("vodka", false) => 3,
                ("larp", true) => 2,
                _ => 1,
            };
            if best.as_ref().is_none_or(|(s, _)| score > *s) {
                best = Some((score, d.clone()));
            }
        }
        if let Some((_, d)) = best {
            cfg.launcher_dir = d.to_string_lossy().into_owned();
        }
    }

    // If VODKA launcher-config.json already points to an existing mirror/game dir, learn from it!
    if !cfg.launcher_dir.is_empty() && detect_launcher_kind(Path::new(&cfg.launcher_dir)) == "vodka" {
        if let Some(gd) = read_vodka_game_dir(Path::new(&cfg.launcher_dir)) {
            let gl = gd.to_string_lossy().to_ascii_lowercase();
            if gl.contains("mandy") && cfg.mirror_game_dir.is_empty() {
                cfg.mirror_game_dir = gd.to_string_lossy().into_owned();
            } else if !gl.contains("mandy") && cfg.stock_game_dir.is_empty() && gd.join("game_scarlett_master.exe").is_file() {
                cfg.stock_game_dir = gd.to_string_lossy().into_owned();
            }
        }
    }

    // Find unmodified stock GTA 6 folder (prefer paths NOT containing mandy/mirror/test-builds)
    if cfg.stock_game_dir.is_empty() {
        let mut best_stock: Option<(u8, PathBuf)> = None;
        for d in &dirs {
            if !d.join("game_scarlett_master.exe").is_file() {
                continue;
            }
            let lower = d.to_string_lossy().to_ascii_lowercase();
            if lower.contains("mandy") {
                if cfg.mirror_game_dir.is_empty() && lower.contains("overhaul") {
                    cfg.mirror_game_dir = d.to_string_lossy().into_owned();
                }
                continue;
            }
            let score = if lower.ends_with("\\gta 6") || lower.ends_with("\\gta6") { 3 } else { 1 };
            if best_stock.as_ref().is_none_or(|(s, _)| score > *s) {
                best_stock = Some((score, d.clone()));
            }
        }
        if let Some((_, d)) = best_stock {
            cfg.stock_game_dir = d.to_string_lossy().into_owned();
        }
    }

    if cfg.mirror_game_dir.is_empty() && !cfg.stock_game_dir.is_empty() {
        cfg.mirror_game_dir = default_mirror_for(Path::new(&cfg.stock_game_dir))
            .to_string_lossy()
            .into_owned();
    }
}

fn default_mirror_for(stock: &Path) -> PathBuf {
    if let Some(parent) = stock.parent() {
        parent.join("game-mandy-overhaul")
    } else {
        stock.with_file_name("game-mandy-overhaul")
    }
}

fn detect_launcher_kind(dir: &Path) -> &'static str {
    if dir.join("vodka.exe").is_file() || dir.join("vodka-launcher.exe").is_file() {
        "vodka"
    } else if dir.join("bin").join("larp.exe").is_file() || dir.join("larp.exe").is_file() {
        "larp"
    } else {
        "none"
    }
}

fn launcher_layout(dir: &Path) -> (&'static str, PathBuf, PathBuf, PathBuf) {
    let kind = detect_launcher_kind(dir);
    if kind == "vodka" {
        let exe = if dir.join("vodka-launcher.exe").is_file() {
            dir.join("vodka-launcher.exe")
        } else {
            dir.join("vodka.exe")
        };
        let loader_dir = dir.to_path_buf();
        let mods_dir = dir.join("mods");
        (kind, exe, loader_dir, mods_dir)
    } else if kind == "larp" {
        let (exe, loader_dir) = if dir.join("bin").join("larp.exe").is_file() {
            (dir.join("bin").join("larp.exe"), dir.join("bin"))
        } else {
            (dir.join("larp.exe"), dir.to_path_buf())
        };
        let mods_dir = loader_dir.join("mods");
        (kind, exe, loader_dir, mods_dir)
    } else {
        ("none", PathBuf::new(), PathBuf::new(), PathBuf::new())
    }
}

fn same_drive(a: &Path, b: &Path) -> bool {
    let sa = a.to_string_lossy();
    let sb = b.to_string_lossy();
    let da = sa.as_bytes().get(0..2);
    let db = sb.as_bytes().get(0..2);
    match (da, db) {
        (Some([a0, b':']), Some([b0, b':'])) => a0.eq_ignore_ascii_case(b0),
        _ => true,
    }
}

fn is_game_or_emu_running() -> bool {
    let targets = [
        "game_scarlett_master.exe",
        "vodka.exe",
        "vodka-launcher.exe",
        "larp.exe",
    ];
    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return false;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut found = false;
        if Process32FirstW(snap, &mut entry) != 0 {
            loop {
                let len = entry.szExeFile.iter().position(|&c| c == 0).unwrap_or(entry.szExeFile.len());
                let name = String::from_utf16_lossy(&entry.szExeFile[..len]);
                if targets.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                    found = true;
                    break;
                }
                if Process32NextW(snap, &mut entry) == 0 {
                    break;
                }
            }
        }
        CloseHandle(snap);
        found
    }
}

fn try_hardlink(dst: &Path, src: &Path) -> Result<(), u32> {
    fs::hard_link(src, dst).map_err(|e| e.raw_os_error().unwrap_or(0) as u32)
}

/// Safely inspects a PE32+ DLL's export table on disk (without loading it) to verify
/// whether it is our `bbc-loader` `xinput1_4.dll` (exporting `bbc_loader_active`).
fn is_bbc_xinput_loader(path: &Path) -> bool {
    let Ok(meta) = fs::metadata(path) else {
        return false;
    };
    if meta.len() < 0x200 || meta.len() > 8 * 1024 * 1024 {
        return false;
    }
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    let read_u16 = |off: usize| -> Option<u16> {
        bytes.get(off..off + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let read_u32 = |off: usize| -> Option<u32> {
        bytes
            .get(off..off + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    if read_u16(0) != Some(0x5A4D) {
        return false;
    }
    let Some(pe_off) = read_u32(0x3C).map(|v| v as usize) else {
        return false;
    };
    if read_u32(pe_off) != Some(0x0000_4550) {
        return false;
    }
    let Some(num_sections) = read_u16(pe_off + 6).map(|v| v as usize) else {
        return false;
    };
    let Some(opt_size) = read_u16(pe_off + 20).map(|v| v as usize) else {
        return false;
    };
    if read_u16(pe_off + 24) != Some(0x020B) {
        return false;
    }
    let Some(exp_rva) = read_u32(pe_off + 24 + 112) else {
        return false;
    };
    if exp_rva == 0 {
        return false;
    }
    let sec_table = pe_off + 24 + opt_size;
    let rva_to_off = |rva: u32| -> Option<usize> {
        for i in 0..num_sections {
            let s = sec_table + i * 40;
            let vsize = read_u32(s + 8)?;
            let vrva = read_u32(s + 12)?;
            let rsize = read_u32(s + 16)?;
            let rptr = read_u32(s + 20)?;
            let span = vsize.max(rsize);
            if rva >= vrva && rva < vrva.saturating_add(span) {
                let delta = rva - vrva;
                if delta < rsize {
                    return Some((rptr as usize).checked_add(delta as usize)?);
                }
            }
        }
        None
    };
    let Some(exp_off) = rva_to_off(exp_rva) else {
        return false;
    };
    let Some(num_names) = read_u32(exp_off + 24) else {
        return false;
    };
    let Some(names_rva) = read_u32(exp_off + 32) else {
        return false;
    };
    let Some(names_off) = rva_to_off(names_rva) else {
        return false;
    };
    let target = b"bbc_loader_active\0";
    for i in 0..num_names.min(4096) as usize {
        let Some(nrva) = read_u32(names_off + i * 4) else {
            break;
        };
        let Some(noff) = rva_to_off(nrva) else {
            continue;
        };
        if bytes.get(noff..noff + target.len()) == Some(target.as_slice()) {
            return true;
        }
    }
    false
}

fn has_disabled_xinput_loader(loader_dir: &Path) -> bool {
    loader_dir.join("xinput1_4.dll.disabled").is_file()
        || loader_dir.join("xinput1_4.dll.off").is_file()
}

fn list_conflicting_dlls(mods_dir: &Path) -> Vec<String> {
    let mut out = Vec::new();
    if let Ok(rd) = fs::read_dir(mods_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_file() {
                if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                    if ext.eq_ignore_ascii_case("dll") {
                        let name = e.file_name().to_string_lossy().into_owned();
                        if !name.eq_ignore_ascii_case("mandy_overhaul.dll") {
                            out.push(name);
                        }
                    }
                }
            }
        }
    }
    out.sort();
    out
}

fn norm_path_key(p: &Path) -> String {
    p.to_string_lossy()
        .trim_end_matches(['\\', '/'])
        .to_ascii_lowercase()
}

fn larp_root_dir(launcher_dir: &Path) -> PathBuf {
    if launcher_dir.join("bin").join("larp.exe").is_file() {
        return launcher_dir.to_path_buf();
    }
    if launcher_dir
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n.eq_ignore_ascii_case("bin"))
    {
        if let Some(parent) = launcher_dir.parent() {
            if parent.join("game-dir.txt").is_file() || parent.join("series-x.cmd").is_file() {
                return parent.to_path_buf();
            }
        }
    }
    launcher_dir.to_path_buf()
}

fn larp_config_points_to_mirror(launcher_dir: &Path, mirror_dir: &Path) -> bool {
    if mirror_dir.as_os_str().is_empty() {
        return false;
    }
    let cfg_path = larp_root_dir(launcher_dir).join("game-dir.txt");
    let Ok(raw) = fs::read_to_string(&cfg_path) else {
        return false;
    };
    let first = raw
        .trim_start_matches('\u{feff}')
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    let norm_a = first.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let norm_b = norm_path_key(mirror_dir);
    !norm_a.is_empty() && norm_a == norm_b
}

fn update_larp_game_dir(launcher_dir: &Path, target_game_dir: &Path) -> Result<(), String> {
    let root = larp_root_dir(launcher_dir);
    let cfg_path = root.join("game-dir.txt");
    let content = format!("{}\r\n", target_game_dir.to_string_lossy());
    fs::write(&cfg_path, content.as_bytes())
        .map_err(|e| format!("write {}: {e}", cfg_path.display()))
}

fn vodka_config_points_to_mirror(launcher_dir: &Path, mirror_dir: &Path) -> bool {
    if mirror_dir.as_os_str().is_empty() {
        return false;
    }
    let cfg_path = launcher_dir.join("launcher-config.json");
    let Ok(raw) = fs::read_to_string(&cfg_path) else {
        return false;
    };
    let clean = raw.trim_start_matches('\u{feff}');
    let Ok(v) = serde_json::from_str::<serde_json::Value>(clean) else {
        return false;
    };
    let Some(gd) = v.get("paths").and_then(|p| p.get("gameDir")).and_then(|g| g.as_str()) else {
        return false;
    };
    let norm_a = gd.trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let norm_b = norm_path_key(mirror_dir);
    !norm_a.is_empty() && norm_a == norm_b
}

fn update_vodka_launcher_config(launcher_dir: &Path, target_game_dir: &Path) -> Result<(), String> {
    // Ensure portable mode marker exists so VODKA reads/writes <launcher_dir>\launcher-config.json
    // instead of %APPDATA%\app.skuza.vodka\launcher-config.json (which may point to stock GTA 6).
    let portable_marker = launcher_dir.join("vodka-portable.txt");
    if !portable_marker.exists() {
        fs::write(&portable_marker, b"")
            .map_err(|e| format!("create {}: {e}", portable_marker.display()))?;
    }

    let cfg_path = launcher_dir.join("launcher-config.json");
    let mut v: serde_json::Value = if cfg_path.is_file() {
        let raw = fs::read_to_string(&cfg_path)
            .map_err(|e| format!("read {}: {e}", cfg_path.display()))?;
        let clean = raw.trim_start_matches('\u{feff}');
        serde_json::from_str(clean)
            .map_err(|e| format!("parse {}: {e}", cfg_path.display()))?
    } else if let Some(appdata_cfg) = vodka_appdata_config_path().filter(|p| p.is_file()) {
        // Seed from user's existing VODKA settings (resolution, DLSS, RT, etc.) without touching AppData
        match fs::read_to_string(&appdata_cfg)
            .ok()
            .and_then(|raw| serde_json::from_str::<serde_json::Value>(raw.trim_start_matches('\u{feff}')).ok())
        {
            Some(seeded) if seeded.is_object() => seeded,
            _ => serde_json::json!({ "paths": {} }),
        }
    } else {
        serde_json::json!({ "paths": {} })
    };

    let root = v
        .as_object_mut()
        .ok_or_else(|| format!("{} is not a JSON object", cfg_path.display()))?;
    if !root.get("paths").is_some_and(|p| p.is_object()) {
        root.insert("paths".to_string(), serde_json::json!({}));
    }
    let paths = root
        .get_mut("paths")
        .and_then(|p| p.as_object_mut())
        .ok_or_else(|| "launcher-config.json missing paths object".to_string())?;
    paths.insert(
        "gameDir".to_string(),
        serde_json::Value::String(target_game_dir.to_string_lossy().into_owned()),
    );
    let local_vodka_exe = launcher_dir.join("vodka.exe");
    if local_vodka_exe.is_file() {
        paths.insert(
            "larpExe".to_string(),
            serde_json::Value::String(local_vodka_exe.to_string_lossy().into_owned()),
        );
    }

    // Always write UTF-8 WITHOUT BOM (critical for VODKA's JSON parser)
    let out = serde_json::to_string_pretty(&v)
        .map_err(|e| format!("serialize launcher-config.json: {e}"))?;
    fs::write(&cfg_path, out.as_bytes())
        .map_err(|e| format!("write {}: {e}", cfg_path.display()))
}

const STOCK_STORY000_BYTES: u64 = 20_022_508_672;
const VOICE_PACK_MIN_DELTA_BYTES: u64 = 150_000_000;

/// Inspect mirror's pack\story000\story000.rpf against stock to verify whether the AI Voice Pack
/// is actually packed (+241 MB over stock) vs Lite Mode (~stock size) vs untouched stock.
fn detect_story000_mode(stock_dir: Option<&Path>, mirror_dir: &Path) -> &'static str {
    let rel = Path::new("pack").join("story000").join("story000.rpf");
    let mirror_rpf = mirror_dir.join(&rel);
    let Ok(m_meta) = fs::metadata(&mirror_rpf) else {
        return "missing";
    };
    let m_len = m_meta.len();
    let s_len = stock_dir
        .and_then(|s| fs::metadata(s.join(&rel)).ok())
        .map(|m| m.len())
        .unwrap_or(STOCK_STORY000_BYTES);
    if m_len == s_len {
        "stock"
    } else if m_len >= s_len.saturating_add(VOICE_PACK_MIN_DELTA_BYTES) {
        "voice"
    } else {
        "lite"
    }
}

const TTPF_TARGETS: [&str; 6] = [
    "data\\ttdb\\ui\\ttdb_ui.ttpf",
    "data\\ttdb\\peds\\ttdb_peds_1_3.ttpf",
    "data\\ttdb\\interiors\\ttdb_interiors_0_3.ttpf",
    "data\\ttdb\\interiors\\ttdb_interiors_1_3.ttpf",
    "data\\ttdb\\interiors\\ttdb_interiors_2_3.ttpf",
    "data\\ttdb\\props\\ttdb_props_0_3.ttpf",
];

const RPF_TARGETS: [&str; 3] = [
    "data.rpf",
    "textures.rpf",
    "pack\\story000\\story000.rpf",
];

fn build_status(state: &AppState) -> Status {
    let cfg = state.cfg.lock().unwrap().clone();
    let busy = *state.busy.lock().unwrap();
    let latest_release = state.latest.lock().unwrap().clone();

    let stock_path = PathBuf::from(&cfg.stock_game_dir);
    let mirror_path = PathBuf::from(&cfg.mirror_game_dir);
    let launcher_path = PathBuf::from(&cfg.launcher_dir);

    let stock_valid = !cfg.stock_game_dir.is_empty() && stock_path.join("game_scarlett_master.exe").is_file();
    let mirror_exists = !cfg.mirror_game_dir.is_empty() && mirror_path.join("game_scarlett_master.exe").is_file();
    let mirror_same_drive = if cfg.stock_game_dir.is_empty() || cfg.mirror_game_dir.is_empty() {
        true
    } else {
        same_drive(&stock_path, &mirror_path)
    };

    let (kind, exe_path, loader_dir, mods_dir) = launcher_layout(&launcher_path);
    let dll_installed = kind != "none" && mods_dir.join("mandy_overhaul.dll").is_file();
    let loader_path = loader_dir.join("xinput1_4.dll");
    let loader_installed = kind != "none" && loader_path.is_file() && is_bbc_xinput_loader(&loader_path);
    let conflicting_dlls = if kind != "none" {
        list_conflicting_dlls(&mods_dir)
    } else {
        Vec::new()
    };
    let vodka_config_points_mirror = match kind {
        "vodka" => vodka_config_points_to_mirror(&launcher_path, &mirror_path),
        "larp" => larp_config_points_to_mirror(&launcher_path, &mirror_path),
        _ => false,
    };

    let ttpf_present_count = if mirror_exists {
        TTPF_TARGETS.iter().filter(|r| mirror_path.join(r).is_file()).count()
    } else {
        0
    };
    let rpf_present_count = if mirror_exists {
        RPF_TARGETS.iter().filter(|r| mirror_path.join(r).is_file()).count()
    } else {
        0
    };
    let stock_opt = if stock_valid { Some(stock_path.as_path()) } else { None };
    let voice_pack_detected = if mirror_exists {
        detect_story000_mode(stock_opt, &mirror_path).to_string()
    } else {
        "missing".to_string()
    };
    let installed_voice = if mirror_exists {
        voice_pack_detected == "voice"
    } else {
        cfg.installed_voice
    };

    let ready_to_play = mirror_exists
        && kind != "none"
        && dll_installed
        && loader_installed
        && ttpf_present_count == 6
        && rpf_present_count == 3;

    Status {
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        stock_game_dir: cfg.stock_game_dir,
        stock_valid,
        mirror_game_dir: cfg.mirror_game_dir,
        mirror_exists,
        mirror_same_drive,
        launcher_dir: cfg.launcher_dir,
        launcher_kind: kind.to_string(),
        launcher_exe: exe_path.to_string_lossy().into_owned(),
        include_voice: cfg.include_voice,
        allow_full_copy: cfg.allow_full_copy,
        pipeline_workers: cfg.pipeline_workers,
        in_world_workers: cfg.in_world_workers,
        installed_tag: cfg.installed_tag,
        installed_voice,
        voice_pack_detected,
        dll_installed,
        loader_installed,
        vodka_config_points_mirror,
        ttpf_present_count,
        rpf_present_count,
        conflicting_dlls,
        game_running: is_game_or_emu_running(),
        busy,
        latest_release,
        ready_to_play,
    }
}

fn emit_progress(app: &AppHandle, stage: &str, detail: &str, pct: f32, indeterminate: bool) {
    let _ = app.emit(
        "progress",
        ProgressEvent {
            stage: stage.to_string(),
            detail: detail.to_string(),
            pct,
            indeterminate,
        },
    );
}

fn is_allowed_release_url(url: &str) -> bool {
    url.starts_with(&format!("https://github.com/{OWNER}/{REPO}/releases/download/"))
        || url.starts_with(&format!("https://github.com/{OWNER}/{REPO}/releases/latest/download/"))
}

fn fetch_latest_release() -> Result<ReleaseInfo, String> {
    let url = format!("https://api.github.com/repos/{OWNER}/{REPO}/releases?per_page=10");
    let resp = ureq::get(&url)
        .set("User-Agent", "Mandy-Overhaul-Launcher/0.1")
        .set("Accept", "application/vnd.github+json")
        .call();

    match resp {
        Ok(r) => {
            let list: Vec<serde_json::Value> = r
                .into_json()
                .map_err(|e| format!("parse GitHub releases JSON: {e}"))?;
            let rel = list
                .into_iter()
                .find(|v| !v.get("draft").and_then(|d| d.as_bool()).unwrap_or(false))
                .ok_or_else(|| "No published releases found on GitHub.".to_string())?;
            let tag = rel["tag_name"].as_str().unwrap_or(DEFAULT_TAG).to_string();
            let title = rel["name"].as_str().unwrap_or(&tag).to_string();
            let prerelease = rel["prerelease"].as_bool().unwrap_or(true);
            let html_url = rel["html_url"]
                .as_str()
                .map(|s| s.to_string())
                .unwrap_or_else(|| format!("{REPO_URL}/releases/tag/{tag}"));

            let mut core_asset = None;
            let mut voice_part1 = None;
            let mut voice_part2 = None;
            let mut sums_asset = None;
            if let Some(arr) = rel["assets"].as_array() {
                for a in arr {
                    let name = a["name"].as_str().unwrap_or("").to_string();
                    let dl = a["browser_download_url"].as_str().unwrap_or("").to_string();
                    let size = a["size"].as_u64().unwrap_or(0);
                    if !is_allowed_release_url(&dl) {
                        continue;
                    }
                    let ra = ReleaseAsset { name: name.clone(), url: dl, size };
                    if name.starts_with(EXPECTED_CORE_PREFIX) && name.ends_with(".zip") {
                        core_asset = Some(ra);
                    } else if name == VOICE_PART1_NAME {
                        voice_part1 = Some(ra);
                    } else if name == VOICE_PART2_NAME {
                        voice_part2 = Some(ra);
                    } else if name == SUMS_NAME {
                        sums_asset = Some(ra);
                    }
                }
            }
            Ok(ReleaseInfo {
                tag,
                title,
                prerelease,
                html_url,
                core_asset,
                voice_part1,
                voice_part2,
                sums_asset,
            })
        }
        Err(_) => {
            // Fallback direct URLs if GitHub API rate-limits anonymous requests
            let base = format!("https://github.com/{OWNER}/{REPO}/releases/download/{DEFAULT_TAG}");
            Ok(ReleaseInfo {
                tag: DEFAULT_TAG.to_string(),
                title: format!("Mandy Total Conversion Overhaul {DEFAULT_TAG}"),
                prerelease: true,
                html_url: format!("{REPO_URL}/releases/tag/{DEFAULT_TAG}"),
                core_asset: Some(ReleaseAsset {
                    name: format!("{EXPECTED_CORE_PREFIX}{DEFAULT_TAG}.zip"),
                    url: format!("{base}/{EXPECTED_CORE_PREFIX}{DEFAULT_TAG}.zip"),
                    size: 0,
                }),
                voice_part1: Some(ReleaseAsset {
                    name: VOICE_PART1_NAME.to_string(),
                    url: format!("{base}/{VOICE_PART1_NAME}"),
                    size: 0,
                }),
                voice_part2: Some(ReleaseAsset {
                    name: VOICE_PART2_NAME.to_string(),
                    url: format!("{base}/{VOICE_PART2_NAME}"),
                    size: 0,
                }),
                sums_asset: Some(ReleaseAsset {
                    name: SUMS_NAME.to_string(),
                    url: format!("{base}/{SUMS_NAME}"),
                    size: 0,
                }),
            })
        }
    }
}

fn parse_sha256sums(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let mut parts = trimmed.split_whitespace();
        if let (Some(hash), Some(name)) = (parts.next(), parts.next()) {
            if hash.len() == 64 {
                map.insert(name.trim_start_matches('*').to_string(), hash.to_ascii_uppercase());
            }
        }
    }
    map
}

fn download_with_progress(
    app: &AppHandle,
    url: &str,
    dst: &Path,
    expected_sha: Option<&str>,
    stage_label: &str,
    pct_start: f32,
    pct_span: f32,
) -> Result<(), String> {
    if !is_allowed_release_url(url) {
        return Err(format!("Refusing non-official download URL: {url}"));
    }
    if dst.is_file() {
        if let Some(exp) = expected_sha {
            emit_progress(app, stage_label, &format!("Checking cached {}...", dst.file_name().unwrap().to_string_lossy()), pct_start, true);
            let got = ttpf::hex_sha(&ttpf::sha256_file(dst)?);
            if got.eq_ignore_ascii_case(exp) {
                return Ok(());
            }
            let _ = fs::remove_file(dst);
        }
    }
    if let Some(parent) = dst.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create cache dir: {e}"))?;
    }
    let tmp = dst.with_extension("download.tmp");
    if tmp.exists() {
        let _ = fs::remove_file(&tmp);
    }

    let resp = ureq::get(url)
        .set("User-Agent", "Mandy-Overhaul-Launcher/0.1")
        .call()
        .map_err(|e| format!("download {url}: {e}"))?;
    let total = resp
        .header("Content-Length")
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let mut reader = resp.into_reader();
    let mut file = File::create(&tmp).map_err(|e| format!("create {}: {e}", tmp.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut downloaded: u64 = 0;
    let mut last_emit = std::time::Instant::now();
    let fname = dst.file_name().unwrap_or_default().to_string_lossy().into_owned();

    loop {
        let n = reader.read(&mut buf).map_err(|e| format!("read {fname}: {e}"))?;
        if n == 0 {
            break;
        }
        file.write_all(&buf[..n]).map_err(|e| format!("write {fname}: {e}"))?;
        hasher.update(&buf[..n]);
        downloaded += n as u64;
        if last_emit.elapsed().as_millis() >= 150 {
            last_emit = std::time::Instant::now();
            if total > 0 {
                let frac = (downloaded as f32) / (total as f32);
                let detail = format!(
                    "{fname} — {:.1} / {:.1} MB",
                    downloaded as f64 / 1_048_576.0,
                    total as f64 / 1_048_576.0
                );
                emit_progress(app, stage_label, &detail, pct_start + frac * pct_span, false);
            } else {
                let detail = format!("{fname} — {:.1} MB", downloaded as f64 / 1_048_576.0);
                emit_progress(app, stage_label, &detail, pct_start, true);
            }
        }
    }
    file.flush().map_err(|e| format!("flush {fname}: {e}"))?;
    drop(file);

    let actual_sha = ttpf::hex_sha(&hasher.finalize().into());
    if let Some(exp) = expected_sha {
        if !actual_sha.eq_ignore_ascii_case(exp) {
            let _ = fs::remove_file(&tmp);
            return Err(format!(
                "SHA-256 checksum failed for {fname}! Expected {}, got {}.",
                &exp[..16],
                &actual_sha[..16]
            ));
        }
    }
    if dst.exists() {
        let _ = fs::remove_file(dst);
    }
    fs::rename(&tmp, dst).map_err(|e| format!("move downloaded {fname}: {e}"))
}

fn extract_zip_safe(
    app: &AppHandle,
    zip_path: &Path,
    dst_dir: &Path,
    stage_label: &str,
    pct_start: f32,
    pct_span: f32,
) -> Result<usize, String> {
    let f = File::open(zip_path).map_err(|e| format!("open zip {}: {e}", zip_path.display()))?;
    let mut archive = zip::ZipArchive::new(f).map_err(|e| format!("read zip {}: {e}", zip_path.display()))?;
    let total = archive.len();
    fs::create_dir_all(dst_dir).map_err(|e| format!("create extract dir: {e}"))?;

    let mut last_emit = std::time::Instant::now();
    let mut extracted = 0usize;
    for i in 0..total {
        let mut entry = archive.by_index(i).map_err(|e| format!("zip entry {i}: {e}"))?;
        let Some(rel) = entry.enclosed_name() else {
            return Err("Refused unsafe zip path traversal entry.".into());
        };
        let out_path = dst_dir.join(rel);
        if entry.is_dir() {
            fs::create_dir_all(&out_path).map_err(|e| format!("mkdir {}: {e}", out_path.display()))?;
        } else {
            if let Some(parent) = out_path.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            let mut out = File::create(&out_path).map_err(|e| format!("create {}: {e}", out_path.display()))?;
            io::copy(&mut entry, &mut out).map_err(|e| format!("extract {}: {e}", out_path.display()))?;
            extracted += 1;
        }
        if last_emit.elapsed().as_millis() >= 150 || i + 1 == total {
            last_emit = std::time::Instant::now();
            let frac = if total > 0 { (i + 1) as f32 / total as f32 } else { 1.0 };
            emit_progress(
                app,
                stage_label,
                &format!("Extracting {}/{} files...", i + 1, total),
                pct_start + frac * pct_span,
                false,
            );
        }
    }
    Ok(extracted)
}

fn collect_files(root: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let rd = fs::read_dir(root).map_err(|e| format!("read dir {}: {e}", root.display()))?;
    for entry in rd {
        let entry = entry.map_err(|e| format!("dir entry: {e}"))?;
        let path = entry.path();
        if path.is_dir() {
            collect_files(&path, out)?;
        } else if path.is_file() {
            out.push(path);
        }
    }
    Ok(())
}

fn sync_isolated_mirror(
    app: &AppHandle,
    stock_dir: &Path,
    mirror_dir: &Path,
    allow_full_copy: bool,
    pct_start: f32,
    pct_span: f32,
) -> Result<(), String> {
    let norm_stock = fs::canonicalize(stock_dir).unwrap_or_else(|_| stock_dir.to_path_buf());
    if mirror_dir.exists() {
        let norm_mirror = fs::canonicalize(mirror_dir).unwrap_or_else(|_| mirror_dir.to_path_buf());
        if norm_stock == norm_mirror {
            return Err("Mirror folder MUST be separate from your stock GTA 6 folder!".into());
        }
    }
    fs::create_dir_all(mirror_dir).map_err(|e| format!("create mirror dir: {e}"))?;

    let mut skip_set: HashSet<String> = HashSet::new();
    for p in TTPF_TARGETS {
        skip_set.insert(p.to_ascii_lowercase());
    }
    for p in RPF_TARGETS {
        skip_set.insert(p.to_ascii_lowercase());
    }

    let mut stock_files = Vec::new();
    collect_files(stock_dir, &mut stock_files)?;
    let total = stock_files.len().max(1);
    let mut last_emit = std::time::Instant::now();

    for (idx, sf) in stock_files.iter().enumerate() {
        let rel = sf
            .strip_prefix(stock_dir)
            .map_err(|e| format!("strip prefix: {e}"))?;
        let rel_key = rel.to_string_lossy().replace('/', "\\").to_ascii_lowercase();
        if skip_set.contains(&rel_key) {
            continue;
        }
        let dst = mirror_dir.join(rel);
        if dst.exists() {
            continue;
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        match try_hardlink(&dst, sf) {
            Ok(()) => {}
            Err(err_code) => {
                if !allow_full_copy {
                    let hint = match err_code {
                        17 => "Your mirror folder is on a different drive than stock GTA 6. Put the mirror on the SAME drive for instant zero-space hardlinks.",
                        5 => "Windows denied creating an NTFS hardlink (error 5: stock files are read-only or need elevated permissions).",
                        _ => "NTFS hardlinking failed.",
                    };
                    return Err(format!(
                        "Could not hardlink stock files (Win32 error {err_code}): {hint} Turn on 'Allow Full Copy (~140 GB)' in Settings only if you intentionally want a full disk copy."
                    ));
                }
                fs::copy(sf, &dst).map_err(|e| format!("copy {}: {e}", rel.display()))?;
            }
        }
        if last_emit.elapsed().as_millis() >= 120 || idx + 1 == total {
            last_emit = std::time::Instant::now();
            let frac = (idx + 1) as f32 / total as f32;
            emit_progress(
                app,
                "Preparing isolated mirror",
                &format!("Linking game files ({}/{})", idx + 1, total),
                pct_start + frac * pct_span,
                false,
            );
        }
    }
    Ok(())
}

fn stage_overlay_tree(src_root: &Path, dst_root: &Path, skip_existing: bool) -> Result<usize, String> {
    let mut files = Vec::new();
    collect_files(src_root, &mut files)?;
    let mut count = 0usize;
    for sf in files {
        let rel = sf.strip_prefix(src_root).map_err(|e| format!("strip prefix: {e}"))?;
        let dst = dst_root.join(rel);
        if skip_existing && dst.exists() {
            continue;
        }
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
        }
        if try_hardlink(&dst, &sf).is_err() {
            fs::copy(&sf, &dst).map_err(|e| format!("stage {}: {e}", rel.display()))?;
        }
        count += 1;
    }
    Ok(count)
}

fn run_install_pipeline(
    app: &AppHandle,
    cfg: &Config,
    core_dir: &Path,
    voice_dir: Option<&Path>,
    installed_tag: &str,
) -> Result<(), String> {
    if is_game_or_emu_running() {
        return Err("GTA 6, VODKA, or LARP is currently running. Close it before installing.".into());
    }
    let stock_dir = PathBuf::from(&cfg.stock_game_dir);
    let mirror_dir = PathBuf::from(&cfg.mirror_game_dir);
    let launcher_dir = PathBuf::from(&cfg.launcher_dir);

    let stock_exe = stock_dir.join("game_scarlett_master.exe");
    if !stock_exe.is_file() {
        return Err("Stock GTA 6 folder is missing game_scarlett_master.exe.".into());
    }
    let (kind, _, loader_dir, mods_dir) = launcher_layout(&launcher_dir);
    if kind == "none" {
        return Err("Selected launcher folder does not contain VODKA (vodka.exe) or LARP (larp.exe).".into());
    }

    // 1. Isolated hard-linked mirror (45%..55%)
    sync_isolated_mirror(app, &stock_dir, &mirror_dir, cfg.allow_full_copy, 45.0, 10.0)?;

    // 2. Apply all 6 MTP1 .ttpfpatch files natively in Rust (55%..72%)
    let ttpf_dir = core_dir.join("patches").join("ttpf");
    let mut patch_files: Vec<PathBuf> = fs::read_dir(&ttpf_dir)
        .map_err(|e| format!("read {}: {e}", ttpf_dir.display()))?
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("ttpfpatch"))
        .collect();
    patch_files.sort();
    if patch_files.len() != 6 {
        return Err(format!("Expected 6 .ttpfpatch files in core package, found {}.", patch_files.len()));
    }
    for (idx, pf) in patch_files.iter().enumerate() {
        let name = pf.file_name().unwrap_or_default().to_string_lossy();
        let pct = 55.0 + (idx as f32 / patch_files.len() as f32) * 17.0;
        emit_progress(app, "Patching texture stores", &format!("Applying {name} ({}/6)...", idx + 1), pct, false);
        ttpf::apply_patch(pf, &stock_dir, &mirror_dir)?;
    }

    // 3. Pack RPF overlays via bundled vicerpf.exe (72%..93%)
    let vicerpf = [
        core_dir.join("tools").join("vicerpf.exe"),
        app_data_root().join("tools").join("vicerpf.exe"),
    ]
    .into_iter()
    .find(|p| p.is_file())
    .ok_or_else(|| "Bundled vicerpf.exe not found in core package.".to_string())?;

    let rpf_lite = core_dir.join("patches").join("rpf_lite");
    if !rpf_lite.is_dir() {
        return Err(format!("Missing patches\\rpf_lite in {}", core_dir.display()));
    }

    let tmp_work = mirror_dir.join(".mandy_rpf_work");
    let tmp_stage = tmp_work.join("stage");
    let tmp_out = tmp_work.join("out");
    if tmp_work.exists() {
        let _ = fs::remove_dir_all(&tmp_work);
    }
    fs::create_dir_all(&tmp_stage).map_err(|e| format!("create rpf stage: {e}"))?;
    fs::create_dir_all(&tmp_out).map_err(|e| format!("create rpf out: {e}"))?;

    let rpf_result = (|| -> Result<(), String> {
        emit_progress(app, "Preparing RPF overlays", "Staging text & UI overlays...", 73.0, true);
        stage_overlay_tree(&rpf_lite, &tmp_stage, false)?;

        if let Some(vp) = voice_dir {
            emit_progress(app, "Preparing RPF overlays", "Staging 16,915 Mandy AI voice banks...", 75.0, true);
            stage_overlay_tree(vp, &tmp_stage, true)?;
        }

        emit_progress(
            app,
            "Building RPF archives",
            if voice_dir.is_some() {
                "Packing data.rpf, textures.rpf, and story000.rpf with AI Voice Pack (this takes 1-3 minutes)..."
            } else {
                "Packing data.rpf, textures.rpf, and story000.rpf (Lite Mode)..."
            },
            80.0,
            true,
        );

        let check_out = Command::new(&vicerpf)
            .arg("mod")
            .arg("check")
            .arg("--exe")
            .arg(&stock_exe)
            .arg(&stock_dir)
            .arg(&tmp_stage)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("run vicerpf mod check: {e}"))?;
        if !check_out.status.success() {
            let err = String::from_utf8_lossy(&check_out.stderr);
            let out = String::from_utf8_lossy(&check_out.stdout);
            return Err(format!("vicerpf mod check failed:\n{out}\n{err}"));
        }

        let pack_out = Command::new(&vicerpf)
            .arg("mod")
            .arg("pack")
            .arg("--exe")
            .arg(&stock_exe)
            .arg("-o")
            .arg(&tmp_out)
            .arg(&stock_dir)
            .arg(&tmp_stage)
            .creation_flags(CREATE_NO_WINDOW)
            .output()
            .map_err(|e| format!("run vicerpf mod pack: {e}"))?;
        if !pack_out.status.success() {
            let err = String::from_utf8_lossy(&pack_out.stderr);
            let out = String::from_utf8_lossy(&pack_out.stdout);
            return Err(format!("vicerpf mod pack failed:\n{out}\n{err}"));
        }

        let mut built = Vec::new();
        collect_files(&tmp_out, &mut built)?;
        let mut installed_rpfs = 0usize;
        for rf in built {
            if rf.extension().and_then(|s| s.to_str()) != Some("rpf") {
                continue;
            }
            let rel = rf.strip_prefix(&tmp_out).map_err(|e| format!("strip out prefix: {e}"))?;
            let dst = mirror_dir.join(rel);
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent).map_err(|e| format!("mkdir {}: {e}", parent.display()))?;
            }
            if dst.exists() {
                fs::remove_file(&dst).map_err(|e| format!("remove old {}: {e}", dst.display()))?;
            }
            fs::rename(&rf, &dst).map_err(|e| format!("install {}: {e}", rel.display()))?;
            installed_rpfs += 1;
        }
        if installed_rpfs < RPF_TARGETS.len() {
            return Err(format!(
                "vicerpf mod pack only produced {installed_rpfs}/{} expected RPF archives.",
                RPF_TARGETS.len()
            ));
        }
        if voice_dir.is_some() {
            let mode = detect_story000_mode(Some(&stock_dir), &mirror_dir);
            if mode != "voice" {
                return Err(format!(
                    "AI Voice Pack verification failed after packing: pack\\story000\\story000.rpf looks like '{mode}' instead of Full AI Voice. Check free disk space and retry."
                ));
            }
        }
        Ok(())
    })();

    let _ = fs::remove_dir_all(&tmp_work);
    rpf_result?;

    // 4. Deploy mandy_overhaul.dll + xinput1_4.dll + point VODKA/LARP at mirror (93%..100%)
    emit_progress(app, "Installing universal mod DLL", "Placing mandy_overhaul.dll and xinput1_4.dll...", 94.0, false);
    let dll_src = core_dir.join("release").join("mandy_overhaul.dll");
    let loader_src = core_dir.join("tools").join("xinput1_4.dll");
    if !dll_src.is_file() {
        return Err("Missing release\\mandy_overhaul.dll in core package.".into());
    }
    fs::create_dir_all(&mods_dir).map_err(|e| format!("create mods dir: {e}"))?;
    fs::copy(&dll_src, mods_dir.join("mandy_overhaul.dll"))
        .map_err(|e| format!("copy mandy_overhaul.dll: {e}"))?;
    if loader_src.is_file() {
        let loader_dst = loader_dir.join("xinput1_4.dll");
        // Clear any disabled proxy rename left by VODKA's Mods tab so the active loader is used.
        for disabled_name in ["xinput1_4.dll.disabled", "xinput1_4.dll.off"] {
            let p = loader_dir.join(disabled_name);
            if p.is_file() {
                let _ = fs::remove_file(&p);
            }
        }
        // Back up a foreign proxy (e.g. VISE/ViceHook) once before installing our verified loader.
        if loader_dst.is_file() && !is_bbc_xinput_loader(&loader_dst) {
            let bak = loader_dir.join("xinput1_4.dll.pre-mandy.bak");
            if !bak.exists() {
                let _ = fs::copy(&loader_dst, &bak);
            }
        }
        // Always refresh xinput1_4.dll to the verified release build so stale/foreign proxies
        // never silently skip mandy_overhaul.dll (and its RPF9 signature bypass).
        fs::copy(&loader_src, &loader_dst)
            .map_err(|e| format!("copy xinput1_4.dll: {e}"))?;
    }

    if kind == "vodka" {
        emit_progress(app, "Configuring VODKA", "Creating portable marker & pointing launcher-config.json at isolated mirror...", 98.0, false);
        update_vodka_launcher_config(&launcher_dir, &mirror_dir)?;
    } else if kind == "larp" {
        emit_progress(app, "Configuring LARP", "Pointing game-dir.txt at isolated mirror...", 98.0, false);
        update_larp_game_dir(&launcher_dir, &mirror_dir)?;
    }

    // Save patch metadata into app_data for future offline verify
    let patch_store = app_data_root().join("installed_patches");
    if patch_store.exists() {
        let _ = fs::remove_dir_all(&patch_store);
    }
    fs::create_dir_all(&patch_store).map_err(|e| format!("create installed_patches: {e}"))?;
    for pf in &patch_files {
        if let Some(name) = pf.file_name() {
            let _ = fs::copy(pf, patch_store.join(name));
        }
    }

    let _ = installed_tag;
    emit_progress(app, "Complete", "Mandy Total Conversion Overhaul installed!", 100.0, false);
    Ok(())
}

// --- Tauri commands ---

#[tauri::command]
async fn get_status(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    Ok(build_status(&state))
}

#[tauri::command]
async fn check_update(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || {
        if let Ok(rel) = fetch_latest_release() {
            *st.latest.lock().unwrap() = Some(rel);
        }
        build_status(&st)
    })
    .await
    .map_err(|e| format!("check_update task failed: {e}"))
}

#[tauri::command]
async fn pick_stock_dir(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Select your unmodified GTA 6 (1.0.2.1) folder")
            .pick_folder()
    })
    .await
    .map_err(|e| format!("dialog failed: {e}"))?;

    if let Some(dir) = picked {
        let mut cfg = state.cfg.lock().unwrap();
        cfg.stock_game_dir = dir.to_string_lossy().into_owned();
        if cfg.mirror_game_dir.is_empty()
            || !same_drive(Path::new(&cfg.stock_game_dir), Path::new(&cfg.mirror_game_dir))
        {
            cfg.mirror_game_dir = default_mirror_for(&dir).to_string_lossy().into_owned();
        }
        save_config(&cfg)?;
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn pick_mirror_dir(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Choose isolated patched mirror folder (same drive as GTA 6 recommended)")
            .pick_folder()
    })
    .await
    .map_err(|e| format!("dialog failed: {e}"))?;

    if let Some(dir) = picked {
        let mut cfg = state.cfg.lock().unwrap();
        cfg.mirror_game_dir = dir.to_string_lossy().into_owned();
        save_config(&cfg)?;
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn pick_launcher_dir(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Select your standalone VODKA (recommended) or LARP folder")
            .pick_folder()
    })
    .await
    .map_err(|e| format!("dialog failed: {e}"))?;

    if let Some(dir) = picked {
        let mut cfg = state.cfg.lock().unwrap();
        cfg.launcher_dir = dir.to_string_lossy().into_owned();
        if detect_launcher_kind(&dir) == "vodka" {
            if let Some(gd) = read_vodka_game_dir(&dir) {
                let gl = gd.to_string_lossy().to_ascii_lowercase();
                if gl.contains("mandy") {
                    cfg.mirror_game_dir = gd.to_string_lossy().into_owned();
                } else if cfg.stock_game_dir.is_empty() && gd.join("game_scarlett_master.exe").is_file() {
                    cfg.stock_game_dir = gd.to_string_lossy().into_owned();
                }
            }
        }
        save_config(&cfg)?;
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn auto_detect_now(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let st = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || -> Result<Status, String> {
        {
            let mut cfg = st.cfg.lock().unwrap();
            cfg.stock_game_dir.clear();
            cfg.mirror_game_dir.clear();
            cfg.launcher_dir.clear();
            auto_detect_paths(&mut cfg);
            save_config(&cfg)?;
        }
        Ok(build_status(&st))
    })
    .await
    .map_err(|e| format!("auto_detect failed: {e}"))?
}

#[tauri::command]
async fn set_option(
    state: State<'_, Arc<AppState>>,
    key: String,
    value: serde_json::Value,
) -> Result<Status, String> {
    {
        let mut cfg = state.cfg.lock().unwrap();
        match key.as_str() {
            "include_voice" => {
                if let Some(b) = value.as_bool() {
                    cfg.include_voice = b;
                }
            }
            "allow_full_copy" => {
                if let Some(b) = value.as_bool() {
                    cfg.allow_full_copy = b;
                }
            }
            "pipeline_workers" => {
                if let Some(n) = value.as_u64() {
                    cfg.pipeline_workers = (n as u32).clamp(4, 32);
                }
            }
            "in_world_workers" => {
                if let Some(n) = value.as_u64() {
                    cfg.in_world_workers = (n as u32).clamp(2, 24);
                }
            }
            _ => return Err(format!("Unknown option: {key}")),
        }
        save_config(&cfg)?;
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn install_online(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    {
        let mut busy = state.busy.lock().unwrap();
        if *busy {
            return Err("Another install or verify operation is already running.".into());
        }
        *busy = true;
    }

    let st = state.inner().clone();
    let app_h = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let cfg = st.cfg.lock().unwrap().clone();
        emit_progress(&app_h, "Checking GitHub Releases", "Fetching latest Mandy Overhaul release...", 2.0, true);
        let rel = fetch_latest_release()?;
        *st.latest.lock().unwrap() = Some(rel.clone());

        let core_asset = rel
            .core_asset
            .clone()
            .ok_or_else(|| "Release is missing mandy-overhaul-core zip asset.".to_string())?;

        let cache = cache_dir_for(&rel.tag);
        fs::create_dir_all(&cache).map_err(|e| format!("create cache dir: {e}"))?;

        // Download SHA256SUMS.txt if present
        let mut sums = HashMap::new();
        if let Some(ref sa) = rel.sums_asset {
            let sums_path = cache.join(&sa.name);
            let _ = download_with_progress(&app_h, &sa.url, &sums_path, None, "Downloading checksums", 3.0, 2.0);
            if let Ok(txt) = fs::read_to_string(&sums_path) {
                sums = parse_sha256sums(&txt);
            }
        }

        // Download core zip
        let core_zip = cache.join(&core_asset.name);
        let core_sha = sums.get(&core_asset.name).map(|s| s.as_str());
        download_with_progress(&app_h, &core_asset.url, &core_zip, core_sha, "Downloading Core Package", 5.0, 8.0)?;

        // Download voice pack zips if enabled
        let mut vp_paths = Vec::new();
        if cfg.include_voice {
            let p1 = rel
                .voice_part1
                .clone()
                .ok_or_else(|| "Release is missing Voice Pack Part 1 zip.".to_string())?;
            let p2 = rel
                .voice_part2
                .clone()
                .ok_or_else(|| "Release is missing Voice Pack Part 2 zip.".to_string())?;
            let z1 = cache.join(&p1.name);
            let z2 = cache.join(&p2.name);
            download_with_progress(
                &app_h,
                &p1.url,
                &z1,
                sums.get(&p1.name).map(|s| s.as_str()),
                "Downloading AI Voice Pack (1/2)",
                13.0,
                14.0,
            )?;
            download_with_progress(
                &app_h,
                &p2.url,
                &z2,
                sums.get(&p2.name).map(|s| s.as_str()),
                "Downloading AI Voice Pack (2/2)",
                27.0,
                12.0,
            )?;
            vp_paths.push(z1);
            vp_paths.push(z2);
        }

        // Extract zips into temp staging folder
        let work = app_data_root().join("extract_tmp");
        let core_dir = work.join("core");
        let voice_dir = work.join("voice");
        if work.exists() {
            let _ = fs::remove_dir_all(&work);
        }
        extract_zip_safe(&app_h, &core_zip, &core_dir, "Extracting Core Package", 39.0, 2.0)?;
        let voice_opt = if !vp_paths.is_empty() {
            extract_zip_safe(&app_h, &vp_paths[0], &voice_dir, "Extracting Voice Pack (1/2)", 41.0, 2.0)?;
            extract_zip_safe(&app_h, &vp_paths[1], &voice_dir, "Extracting Voice Pack (2/2)", 43.0, 2.0)?;
            Some(voice_dir.as_path())
        } else {
            None
        };

        let pipe_res = run_install_pipeline(&app_h, &cfg, &core_dir, voice_opt, &rel.tag);
        let _ = fs::remove_dir_all(&work);
        pipe_res?;

        {
            let mut c = st.cfg.lock().unwrap();
            c.installed_tag = rel.tag.clone();
            c.installed_voice = cfg.include_voice;
            save_config(&c)?;
        }
        Ok(())
    })
    .await;

    *state.busy.lock().unwrap() = false;
    match res {
        Ok(Ok(())) => Ok(build_status(&state)),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("Install worker panicked: {e}")),
    }
}

fn find_offline_voice_zip(folder: &Path, exact_name: &str, stem_prefix: &str) -> Option<PathBuf> {
    let exact = folder.join(exact_name);
    if exact.is_file() {
        return Some(exact);
    }
    let mut candidates: Vec<PathBuf> = fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            if !p.is_file() {
                return false;
            }
            let lower = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .to_ascii_lowercase();
            lower.starts_with(stem_prefix) && lower.ends_with(".zip")
        })
        .collect();
    candidates.sort();
    candidates.into_iter().next()
}

#[tauri::command]
async fn install_offline(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    let picked = tauri::async_runtime::spawn_blocking(|| {
        rfd::FileDialog::new()
            .set_title("Select folder containing downloaded Mandy Overhaul release .zip files")
            .pick_folder()
    })
    .await
    .map_err(|e| format!("dialog failed: {e}"))?;

    let Some(folder) = picked else {
        return Ok(build_status(&state));
    };

    {
        let mut busy = state.busy.lock().unwrap();
        if *busy {
            return Err("Another install or verify operation is already running.".into());
        }
        *busy = true;
    }

    let st = state.inner().clone();
    let app_h = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || -> Result<(), String> {
        let cfg = st.cfg.lock().unwrap().clone();
        let mut core_zip = None;
        for e in fs::read_dir(&folder).map_err(|e| format!("read {}: {e}", folder.display()))?.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if name.starts_with(EXPECTED_CORE_PREFIX) && name.ends_with(".zip") {
                core_zip = Some(e.path());
                break;
            }
        }
        let core_zip = core_zip.ok_or_else(|| {
            format!("No mandy-overhaul-core-*.zip found in {}", folder.display())
        })?;
        let z1 = find_offline_voice_zip(&folder, VOICE_PART1_NAME, "mandy-overhaul-voice-pack-part1");
        let z2 = find_offline_voice_zip(&folder, VOICE_PART2_NAME, "mandy-overhaul-voice-pack-part2");
        if cfg.include_voice {
            let mut missing = Vec::new();
            if z1.is_none() {
                missing.push(VOICE_PART1_NAME);
            }
            if z2.is_none() {
                missing.push(VOICE_PART2_NAME);
            }
            if !missing.is_empty() {
                return Err(format!(
                    "'Include Full AI Voice Pack' is checked, but {} was not found in {}.\n\nPlace both voice pack .zip files in that folder and try again, or uncheck 'Include Full AI Voice Pack' for Lite Mode.",
                    missing.join(" and "),
                    folder.display()
                ));
            }
        }

        let work = app_data_root().join("extract_tmp");
        let core_dir = work.join("core");
        let voice_dir = work.join("voice");
        if work.exists() {
            let _ = fs::remove_dir_all(&work);
        }
        extract_zip_safe(&app_h, &core_zip, &core_dir, "Extracting Local Core Package", 5.0, 15.0)?;
        let voice_opt = if cfg.include_voice {
            let p1 = z1.as_ref().unwrap();
            let p2 = z2.as_ref().unwrap();
            extract_zip_safe(&app_h, p1, &voice_dir, "Extracting Local Voice Pack (1/2)", 20.0, 12.0)?;
            extract_zip_safe(&app_h, p2, &voice_dir, "Extracting Local Voice Pack (2/2)", 32.0, 12.0)?;
            Some(voice_dir.as_path())
        } else {
            None
        };

        let pipe_res = run_install_pipeline(&app_h, &cfg, &core_dir, voice_opt, "offline");
        let _ = fs::remove_dir_all(&work);
        pipe_res?;

        {
            let mut c = st.cfg.lock().unwrap();
            c.installed_tag = "offline".to_string();
            c.installed_voice = voice_opt.is_some();
            save_config(&c)?;
        }
        Ok(())
    })
    .await;

    *state.busy.lock().unwrap() = false;
    match res {
        Ok(Ok(())) => Ok(build_status(&state)),
        Ok(Err(e)) => Err(e),
        Err(e) => Err(format!("Offline install worker panicked: {e}")),
    }
}

#[tauri::command]
async fn verify_install(app: AppHandle, state: State<'_, Arc<AppState>>) -> Result<VerifyReport, String> {
    {
        let mut busy = state.busy.lock().unwrap();
        if *busy {
            return Err("Another operation is currently running.".into());
        }
        *busy = true;
    }

    let st = state.inner().clone();
    let app_h = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || -> Result<VerifyReport, String> {
        let cfg = st.cfg.lock().unwrap().clone();
        let mirror = PathBuf::from(&cfg.mirror_game_dir);
        let stock = PathBuf::from(&cfg.stock_game_dir);
        let launcher = PathBuf::from(&cfg.launcher_dir);
        let stock_opt = if stock.is_dir() { Some(stock.as_path()) } else { None };

        let mut lines = Vec::new();
        let mut ok = true;

        let patch_store = app_data_root().join("installed_patches");
        let mut pfs: Vec<PathBuf> = fs::read_dir(&patch_store)
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|s| s.to_str()) == Some("ttpfpatch"))
            .collect();
        pfs.sort();

        if pfs.is_empty() {
            ok = false;
            lines.push("No stored .ttpfpatch manifests found yet — run Install first.".into());
        } else {
            for (i, pf) in pfs.iter().enumerate() {
                emit_progress(
                    &app_h,
                    "Verifying archives",
                    &format!("Hashing texture store {}/{}...", i + 1, pfs.len()),
                    ((i as f32) / (pfs.len() as f32)) * 90.0,
                    false,
                );
                let vr = ttpf::verify_patch(pf, stock_opt, &mirror)?;
                if !vr.mirror_ok || vr.stock_ok == Some(false) {
                    ok = false;
                }
                let st_tag = match vr.stock_ok {
                    Some(true) => "stock=UNTOUCHED",
                    Some(false) => "stock=MISMATCH",
                    None => "stock=skipped",
                };
                lines.push(format!(
                    "[{}] {} ({})",
                    if vr.mirror_ok { "PASS" } else { "FAIL" },
                    vr.message,
                    st_tag
                ));
            }
        }

        for r in RPF_TARGETS {
            let mp = mirror.join(r);
            let exists = mp.is_file();
            if !exists {
                ok = false;
                lines.push(format!("[FAIL] {r} (missing)"));
                continue;
            }
            if r.ends_with("story000.rpf") {
                let mode = detect_story000_mode(stock_opt, &mirror);
                match mode {
                    "voice" => lines.push(format!("[PASS] {r} (Full AI Voice Pack verified)")),
                    "lite" => {
                        if cfg.include_voice {
                            ok = false;
                            lines.push(format!("[FAIL] {r} (Lite Mode only — AI Voice Pack is NOT packed; click Update / Repair!)"));
                        } else {
                            lines.push(format!("[PASS] {r} (Lite Mode — stock voice)"));
                        }
                    }
                    "stock" => {
                        ok = false;
                        lines.push(format!("[FAIL] {r} (unpatched stock archive!)"));
                    }
                    _ => {
                        ok = false;
                        lines.push(format!("[FAIL] {r} (missing)"));
                    }
                }
            } else {
                let m_len = fs::metadata(&mp).map(|m| m.len()).unwrap_or(0);
                let s_len = stock_opt.and_then(|s| fs::metadata(s.join(r)).ok()).map(|m| m.len());
                if s_len.is_some_and(|sl| sl == m_len) {
                    ok = false;
                    lines.push(format!("[FAIL] {r} (matches stock size — not patched!)"));
                } else {
                    lines.push(format!("[PASS] {r}"));
                }
            }
        }

        let (kind, _, loader_dir, mods_dir) = launcher_layout(&launcher);
        let has_dll = kind != "none" && mods_dir.join("mandy_overhaul.dll").is_file();
        let loader_path = loader_dir.join("xinput1_4.dll");
        let loader_exists = kind != "none" && loader_path.is_file();
        let has_loader = loader_exists && is_bbc_xinput_loader(&loader_path);
        let loader_disabled = kind != "none" && has_disabled_xinput_loader(&loader_dir);
        if !has_dll || !has_loader {
            ok = false;
        }
        lines.push(format!("[{}] mods\\mandy_overhaul.dll", if has_dll { "PASS" } else { "FAIL" }));
        if has_loader {
            lines.push("[PASS] xinput1_4.dll loader (verified)".into());
        } else if loader_exists {
            lines.push("[FAIL] xinput1_4.dll loader (foreign proxy detected — click Update / Repair!)".into());
        } else if loader_disabled {
            lines.push("[FAIL] xinput1_4.dll loader (disabled in VODKA Mods tab — click Update / Repair!)".into());
        } else {
            lines.push("[FAIL] xinput1_4.dll loader (missing)".into());
        }
        if kind == "vodka" {
            let cfg_ok = vodka_config_points_to_mirror(&launcher, &mirror);
            let portable_ok = launcher.join("vodka-portable.txt").is_file()
                || launcher.join("launcher-config.json").is_file();
            if !cfg_ok || !portable_ok {
                ok = false;
            }
            lines.push(format!(
                "[{}] VODKA launcher-config.json gameDir{}",
                if cfg_ok && portable_ok { "PASS" } else { "FAIL" },
                if !cfg_ok { " (NOT pointing to mirror — click Update / Repair or Play!)" } else { "" }
            ));
        } else if kind == "larp" {
            let cfg_ok = larp_config_points_to_mirror(&launcher, &mirror);
            if !cfg_ok {
                ok = false;
            }
            lines.push(format!(
                "[{}] LARP game-dir.txt{}",
                if cfg_ok { "PASS" } else { "FAIL" },
                if !cfg_ok { " (NOT pointing to mirror — click Update / Repair or Play!)" } else { "" }
            ));
        }

        emit_progress(&app_h, "Verification complete", if ok { "All checks passed" } else { "Issues found" }, 100.0, false);
        Ok(VerifyReport {
            ok,
            summary: if ok {
                "All 6 texture stores, 3 RPF archives, mod DLL, and launcher config passed verification!".into()
            } else {
                "One or more files failed verification. Click Install / Repair to fix.".into()
            },
            lines,
        })
    })
    .await;

    *state.busy.lock().unwrap() = false;
    match res {
        Ok(r) => r,
        Err(e) => Err(format!("Verify worker panicked: {e}")),
    }
}

#[tauri::command]
async fn uninstall_mod(state: State<'_, Arc<AppState>>, delete_mirror: bool) -> Result<Status, String> {
    if is_game_or_emu_running() {
        return Err("Close GTA 6 / VODKA / LARP before uninstalling.".into());
    }
    let cfg = state.cfg.lock().unwrap().clone();
    let launcher = PathBuf::from(&cfg.launcher_dir);
    let mirror = PathBuf::from(&cfg.mirror_game_dir);
    let stock = PathBuf::from(&cfg.stock_game_dir);

    let (kind, _, loader_dir, mods_dir) = launcher_layout(&launcher);
    if kind != "none" {
        let dll = mods_dir.join("mandy_overhaul.dll");
        if dll.is_file() {
            fs::remove_file(&dll).map_err(|e| format!("remove mandy_overhaul.dll: {e}"))?;
        }
        if list_conflicting_dlls(&mods_dir).is_empty() {
            let loader = loader_dir.join("xinput1_4.dll");
            if loader.is_file() {
                let _ = fs::remove_file(&loader);
            }
        }
        if kind == "vodka" && stock.is_dir() && vodka_config_points_to_mirror(&launcher, &mirror) {
            let _ = update_vodka_launcher_config(&launcher, &stock);
        } else if kind == "larp" && stock.is_dir() && larp_config_points_to_mirror(&launcher, &mirror) {
            let _ = update_larp_game_dir(&launcher, &stock);
        }
    }

    if delete_mirror && mirror.is_dir() {
        let norm_s = fs::canonicalize(&stock).ok();
        let norm_m = fs::canonicalize(&mirror).ok();
        if norm_s.is_some() && norm_s == norm_m {
            return Err("Refused to delete stock GTA 6 folder!".into());
        }
        fs::remove_dir_all(&mirror).map_err(|e| format!("remove mirror: {e}"))?;
    }

    {
        let mut c = state.cfg.lock().unwrap();
        c.installed_tag.clear();
        c.installed_voice = false;
        save_config(&c)?;
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn launch_game(state: State<'_, Arc<AppState>>) -> Result<Status, String> {
    if is_game_or_emu_running() {
        return Err("VODKA / LARP / GTA 6 is already running. Close it first so the Mandy Overhaul mirror path is loaded cleanly.".into());
    }
    let cfg = state.cfg.lock().unwrap().clone();
    let launcher = PathBuf::from(&cfg.launcher_dir);
    let mirror = PathBuf::from(&cfg.mirror_game_dir);
    let (kind, exe, _, _) = launcher_layout(&launcher);
    if kind == "none" || !exe.is_file() {
        return Err("Pick your VODKA or LARP folder first.".into());
    }
    if !mirror.join("game_scarlett_master.exe").is_file() {
        return Err("Patched mirror is missing game_scarlett_master.exe. Run Install first.".into());
    }

    if kind == "vodka" {
        update_vodka_launcher_config(&launcher, &mirror)?;
        let mut cmd = Command::new(&exe);
        cmd.current_dir(&launcher)
            .env("LARP_GAME_DIR", &mirror)
            .env("LARP_STRETCH", "1")
            .env("LARP_BG_ECORES", "0")
            .env("LARP_PIPELINE_WORKERS", cfg.pipeline_workers.to_string())
            .env("LARP_IN_WORLD_PIPELINE_WORKERS", cfg.in_world_workers.to_string());
        if exe
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n.eq_ignore_ascii_case("vodka.exe"))
        {
            cmd.arg("run")
                .arg(mirror.join("game_scarlett_master.exe"))
                .arg("--execute");
        }
        cmd.spawn().map_err(|e| format!("launch {}: {e}", exe.display()))?;
    } else if kind == "larp" {
        update_larp_game_dir(&launcher, &mirror)?;
        let larp_root = larp_root_dir(&launcher);
        let series_x = larp_root.join("series-x.cmd");
        if series_x.is_file() {
            let mut cmd = Command::new("cmd.exe");
            cmd.current_dir(&larp_root)
                .args(["/C", "series-x.cmd"])
                .env("LARP_STRETCH", "1")
                .env("LARP_BG_ECORES", "0")
                .env("LARP_PIPELINE_WORKERS", cfg.pipeline_workers.to_string())
                .env("LARP_IN_WORLD_PIPELINE_WORKERS", cfg.in_world_workers.to_string());
            cmd.spawn().map_err(|e| format!("launch {}: {e}", series_x.display()))?;
        } else {
            let mirror_exe = mirror.join("game_scarlett_master.exe");
            let mut cmd = Command::new(&exe);
            cmd.current_dir(&larp_root)
                .arg("run")
                .arg(&mirror_exe)
                .arg("--execute")
                .env("LARP_STRETCH", "1")
                .env("LARP_BG_ECORES", "0")
                .env("LARP_PIPELINE_WORKERS", cfg.pipeline_workers.to_string())
                .env("LARP_IN_WORLD_PIPELINE_WORKERS", cfg.in_world_workers.to_string());
            cmd.spawn().map_err(|e| format!("launch {}: {e}", exe.display()))?;
        }
    }
    Ok(build_status(&state))
}

#[tauri::command]
async fn open_folder(path: String) -> Result<(), String> {
    if path.is_empty() || !Path::new(&path).exists() {
        return Err("Folder does not exist yet.".into());
    }
    Command::new("explorer.exe")
        .arg(&path)
        .spawn()
        .map_err(|e| format!("open explorer: {e}"))?;
    Ok(())
}

#[tauri::command]
async fn open_url(which: String) -> Result<(), String> {
    let url = match which.as_str() {
        "vodka" => VODKA_URL,
        "repo" => REPO_URL,
        "releases" => "https://github.com/fxceless/mandy-overhaul/releases",
        _ => return Err("Unknown URL key".into()),
    };
    Command::new("cmd")
        .args(["/C", "start", "", url])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|e| format!("open browser: {e}"))?;
    Ok(())
}

fn main() {
    let state = Arc::new(AppState {
        cfg: Mutex::new(load_config()),
        busy: Mutex::new(false),
        latest: Mutex::new(None),
    });

    tauri::Builder::default()
        .manage(state)
        .invoke_handler(tauri::generate_handler![
            get_status,
            check_update,
            pick_stock_dir,
            pick_mirror_dir,
            pick_launcher_dir,
            auto_detect_now,
            set_option,
            install_online,
            install_offline,
            verify_install,
            uninstall_mod,
            launch_game,
            open_folder,
            open_url,
        ])
        .setup(|app| {
            let st: State<'_, Arc<AppState>> = app.state();
            let st_clone = st.inner().clone();
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                if let Ok(rel) = fetch_latest_release() {
                    *st_clone.latest.lock().unwrap() = Some(rel);
                    let _ = handle.emit("status-refresh", ());
                }
            });
            Ok(())
        })
        .run(tauri::generate_context!())
        .expect("error running Mandy Overhaul Launcher");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_sums_and_url_guard() {
        let sample = "9928C9F73485784D2186D115433D3FEDE94722673BDA3FFAA509D0E2D158FE8E  mandy-overhaul-core-v0.1.0-wip.zip\n";
        let map = parse_sha256sums(sample);
        assert_eq!(
            map.get("mandy-overhaul-core-v0.1.0-wip.zip").map(|s| s.as_str()),
            Some("9928C9F73485784D2186D115433D3FEDE94722673BDA3FFAA509D0E2D158FE8E")
        );
        assert!(is_allowed_release_url(
            "https://github.com/fxceless/mandy-overhaul/releases/download/v0.1.0-wip/mandy-overhaul-core-v0.1.0-wip.zip"
        ));
        assert!(!is_allowed_release_url("https://evil.example.com/payload.zip"));
    }

    #[test]
    fn vodka_config_creates_portable_files_when_missing() {
        let dir = std::env::temp_dir().join(format!("mandy-launcher-vodka-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("vodka.exe"), b"stub").unwrap();
        let mirror = dir.join("game-mandy-overhaul");

        update_vodka_launcher_config(&dir, &mirror).unwrap();
        assert!(dir.join("vodka-portable.txt").is_file());
        assert!(dir.join("launcher-config.json").is_file());
        assert!(vodka_config_points_to_mirror(&dir, &mirror));

        let raw = fs::read_to_string(dir.join("launcher-config.json")).unwrap();
        assert!(!raw.starts_with('\u{feff}'));
        let v: serde_json::Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(v["paths"]["larpExe"].as_str().unwrap(), dir.join("vodka.exe").to_string_lossy());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn larp_game_dir_roundtrip() {
        let dir = std::env::temp_dir().join(format!("mandy-launcher-larp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin").join("larp.exe"), b"stub").unwrap();
        let mirror = dir.join("game-mandy-overhaul");

        update_larp_game_dir(&dir, &mirror).unwrap();
        assert!(larp_config_points_to_mirror(&dir, &mirror));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn offline_voice_zip_matcher_handles_duplicates() {
        let dir = std::env::temp_dir().join(format!("mandy-launcher-offline-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("mandy-overhaul-voice-pack-part1 (1).zip"), b"zip").unwrap();
        let found = find_offline_voice_zip(&dir, VOICE_PART1_NAME, "mandy-overhaul-voice-pack-part1");
        assert!(found.is_some());
        let missing = find_offline_voice_zip(&dir, VOICE_PART2_NAME, "mandy-overhaul-voice-pack-part2");
        assert!(missing.is_none());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn detect_story000_mode_real_mirror_if_present() {
        let stock = Path::new(r"C:\Games\gta 6\GTA 6");
        let mirror = Path::new(r"C:\Games\gta 6\test-builds\game-mandy-overhaul");
        if stock.join("pack").join("story000").join("story000.rpf").is_file()
            && mirror.join("pack").join("story000").join("story000.rpf").is_file()
        {
            assert_eq!(detect_story000_mode(Some(stock), mirror), "voice");
            assert_eq!(detect_story000_mode(Some(stock), stock), "stock");
        }
    }

    #[test]
    fn xinput_loader_export_check() {
        let dir = std::env::temp_dir().join(format!("mandy-launcher-pe-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let fake = dir.join("xinput1_4.dll");
        fs::write(&fake, vec![0u8; 1024]).unwrap();
        assert!(!is_bbc_xinput_loader(&fake));
        let real = Path::new(r"C:\Games\gta 6\test-builds\vodka-mandy-overhaul\xinput1_4.dll");
        if real.is_file() {
            assert!(is_bbc_xinput_loader(real));
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
