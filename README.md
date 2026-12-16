# Mandy Total Conversion Overhaul (WIP)

**Status:** Work in Progress (v0.1.0-wip) — Target Game Build: **Xbox Series X/S `1.0.2.1`** (English)
**Supported Emulators:** **VODKA (Primary / Recommended)** and **LARP (Secondary)** via a single universal drop-in DLL (`mandy_overhaul.dll`).

> [!WARNING]
> **Standalone Total Conversion — Mod Compatibility Warning:**
> **Mandy Total Conversion Overhaul is distributed strictly as a standalone mod in its own repository and is NOT compatible with BBC Mods (`bbc_mods.dll`) or most other mods** — especially wardrobe/swap mods, hair catalog mods, body-scaling mods, or any mod that patches `data.rpf`, `textures.rpf`, `story000.rpf`, or `data\ttdb\*.ttpf`.
>
> This overhaul installs runtime hooks across ped creation/swap, the native radial weapon/item/clothes wheel, hair salon & safehouse mirror catalogs, skeletal/shape muscle scaling, text labels, and RPF8 signature verification. Running it alongside `bbc_mods.dll` or other gameplay/wardrobe DLLs in the same `mods\` folder can cause hook collisions, missing outfits/hair, broken menus, or crashes.
>
> **Recommended setup:** Always install Mandy Overhaul into a **dedicated, standalone VODKA (or LARP) folder** pointed at its own isolated hard-linked game mirror (`game-mandy-overhaul\`). Never mix it into an existing modded install or patch your stock `the Xbox title\` folder in place.

> [!IMPORTANT]
> **No Support for Third-Party Mods or Other Frameworks:** We do **not** provide support or compatibility for other mods or other people's frameworks/loaders. Do **not** ask or open issues requesting support for external mods or frameworks — it will not happen.

---

## What This Overhaul Does

Mandy Total Conversion Overhaul swaps protagonist **Lucia** and NPC **Mandy** across gameplay, cutscenes, menus, phone media, interior wall photos, UI text, and (with the optional Voice Pack) dialogue & cutscene audio — natively inside the game's own engine systems so everything works across **keyboard, mouse, and controller**.

### Feature & Verification Matrix

| System | Description | Verification Status |
| :--- | :--- | :--- |
| **Protagonist & NPC Swap (`mandy_swap.rs`)** | Swaps every player, cutscene, and salon preview Lucia ped to Mandy, and swaps NPC Mandy peds to Lucia. Preserves Lucia's story/mission outfits (prison jumpsuit, ankle monitor, hi-vis vest, heist outfits) natively onto Mandy. | **Live-verified** (VODKA & LARP) |
| **Reverse NPC Outfit Preserver (`mandy_swap.rs`)** | Captures NPC Mandy's scene/mission clothing (including Pipeworks accessories/pasties/bikinis + `LUCIA_NIPPLES` chest fallback) and transfers it onto NPC Lucia so NPC Lucia wears Mandy's scene outfit rather than staying in default clothes. | **Live-verified** (VODKA 0.7.0, Pipeworks) |
| **Native Undress Wheel (`undress.rs`)** | 3-tab radial wheel (`WEAPONS \| ITEMS \| CLOTHES`) with skintone-matched anatomical detail and patched areolas (`ttdb_peds_1_3.ttpf`). Works on KB+M and controller. | **Live-verified** (VODKA & LARP) |
| **Live Workout Muscle & Weight Scaling (`mandy_muscle.rs`)** | Reads `CPedAttributeComponent` muscle and weight attributes directly, driving the 12 female skeletal/shape muscle channels plus Lucia's native abs normal map while keeping Mandy's baseline proportions. | **Live-verified** (VODKA & LARP) |
| **Native Hair Salon & Safehouse Mirror (`mandy_hair.rs`)** | Injects `"Mandy's Default"` hairstyle and hair color natively into `CItemCatalog`, `CPriceCatalog`, and `CUnlocksMap` at the top of Hair Stylists (`Shop[0]`) and Safehouse Mirrors (`Shop[26]`). | **Live-verified** (VODKA & LARP) |
| **WhatUp! Phone Photos (`ttdb_ui.ttpf`)** | Replaces all 10 Lucia WhatUp! chat photos with Mandy photos + swaps contact avatars. | **Live-verified** (VODKA) |
| **Phone Wallpapers, Gallery & Cutscene Screens (`ttdb_ui.ttpf`)** | Replaces 15 Lucia phone wallpapers (Jason's & Lucia's phones), pre-loaded gallery photos, incoming/active call screens, newspaper mugshot, RydeMe screen, and story phone screens. | **Live-verified** (VODKA) |
| **Pipeworks House 3D Wall Photos & Portraits (`ttdb_interiors_*`, `ttdb_props_0_3`)** | Replaces all 5 texture sheets (11 framed wall photos & glamour portraits) inside Mandy's Key Lento / Pipeworks house from Mandy to Lucia. | **Live-verified** (VODKA) |
| **Text, Subtitles, UI Blips & Character Switch Portrait (`data.rpf`, `textures.rpf`, `story000.rpf`)** | Minimal diff-only English JSON overrides (104 `data.rpf` tables + 328 `story000.rpf` mission/dialogue tables) plus 4 swapped HUD blips / character switch portrait PNGs. | **Live-verified** (VODKA & LARP) |
| **AI Voice & Cutscene Audio Pack (`story000.rpf`, Optional ~3.3 GB Download)** | Replaces Lucia's dialogue banks (16,868 `.awc` banks) and 47 cutscene audio banks with Mandy AI voice audio, plus `"Lu"` / Pipeworks / `"appreciate it"` dialogue fixes. Distributed separately due to GitHub file size limits. | **Live-verified** (VODKA & LARP) |

---

## Repository Layout

Zero copyrighted Rockstar game archives are stored in this repository. All asset changes are shipped either as compact, self-verifying **MTP1 binary chunk-delta patches** (`.ttpfpatch`, ~4.45 MB total across 6 archives) or minimal changed-keys-only `vicerpf` overlays (~350 KB total):

```text
mandy-overhaul/
├── launcher/                     # Tauri v2 + Rust GUI Launcher (Mandy-Overhaul-Launcher.exe)
├── Install-MandyOverhaul.ps1     # Advanced PowerShell CLI installer
├── release/
│   └── mandy_overhaul.dll        # Prebuilt universal VODKA + LARP DLL
├── dll/                          # Full Rust source for mandy_overhaul.dll
│   ├── Cargo.toml
│   ├── Cargo.lock
│   └── src/
├── patches/
│   ├── ttpf/                     # 6 compact MTP1 .ttpfpatch binary deltas (~4.45 MB total)
│   └── rpf_lite/                 # Minimal changed-key JSONs + 4 UI PNGs (~350 KB total)
├── tools/
│   └── Build-TtpfPatches.ps1     # Maintainer script to regenerate .ttpfpatch files
├── THIRD_PARTY_LICENSES.txt      # MIT / OFL / GPL notices for bundled tools & fonts
└── README.md
```

---

## Installation (VODKA Recommended, LARP Supported)

### Easy Way (Recommended): Mandy Overhaul Launcher GUI
No PowerShell, no manual zip extraction, and no hunting for `vicerpf.exe` or `xinput1_4.dll`:

1. Download **`Mandy-Overhaul-Launcher.exe`** from the [GitHub Releases](https://github.com/fxceless/mandy-overhaul/releases) page and run it.
2. **Step 1:** Click **Browse** and pick your unmodified the Xbox title (`1.0.2.1`) folder (never modified — a separate zero-space mirror is created beside it automatically).
3. **Step 2:** Click **Browse** and pick a **dedicated standalone VODKA** (recommended) or LARP folder.
4. **Step 3:** Leave **Include Full AI Voice Pack** checked (or uncheck for Lite Mode) and click **Install**.
   - Automatically downloads & SHA-256-verifies the official release zips, builds the isolated mirror, patches all 6 `.ttpf` texture stores natively, runs bundled `vicerpf.exe` to rebuild `data.rpf` / `textures.rpf` / `story000.rpf`, installs `xinput1_4.dll` + `mods\mandy_overhaul.dll`, and points VODKA's `launcher-config.json` at your mirror.
5. Click **PLAY**!

---

### Advanced / CLI Install (`Install-MandyOverhaul.ps1`)

#### Prerequisites
1. An unmodified Xbox Series X/S the Xbox title **`1.0.2.1`** folder (read-only source; never modified).
2. A **standalone VODKA** (recommended) or **LARP** copy with the `xinput1_4.dll` mod loader (bundled in `mandy-overhaul-core-*.zip` under `tools\`).
3. `vicerpf.exe` (bundled in `mandy-overhaul-core-*.zip` under `tools\`, MIT licensed).
4. *(Optional)* The separately hosted **Mandy AI Voice Pack** (~3.3 GB) if you want full Mandy voice & cutscene audio in addition to text/textures/gameplay.

### Quick Install (Lite Mode — Textures, Text/Subtitles, UI & Gameplay DLL)

Run PowerShell from the repository root (make sure VODKA/LARP and the game are closed):

```powershell
.\Install-MandyOverhaul.ps1 `
    -StockGameDir  "C:\Games\XboxTitle\Game" `
    -MirrorGameDir "C:\Games\XboxTitle\game-mandy-overhaul" `
    -LauncherDir   "C:\Games\XboxTitle\vodka-mandy-overhaul" `
    -ViceRpfExe    "C:\Tools\vicerpf.exe"
```

### Full Install (Including the Optional 3.3 GB AI Voice Pack)

Download both Voice Pack release zips (`mandy-overhaul-voice-pack-part1.zip` and `mandy-overhaul-voice-pack-part2.zip`) from the GitHub Releases page, extract **both** zips into the **same folder** (e.g. `C:\Downloads\mandy-voice-pack` so `pack\story000\story000.rpf\audio\sfx\...` merges cleanly), and pass `-VoicePackDir`:

```powershell
.\Install-MandyOverhaul.ps1 `
    -StockGameDir  "C:\Games\XboxTitle\Game" `
    -MirrorGameDir "C:\Games\XboxTitle\game-mandy-overhaul" `
    -LauncherDir   "C:\Games\XboxTitle\vodka-mandy-overhaul" `
    -VoicePackDir  "C:\Downloads\mandy-voice-pack" `
    -ViceRpfExe    "C:\Tools\vicerpf.exe"
```

### Pointing VODKA / LARP at Your Isolated Mirror
- **VODKA (Primary):** Set `"gameDir"` in `launcher-config.json` (UTF-8 without BOM) to your `-MirrorGameDir` path. Keep `mods\mandy_overhaul.dll` as the only gameplay DLL in `mods\`.
- **LARP (Secondary):** Point your standalone LARP launcher at `-MirrorGameDir` and ensure `mods\mandy_overhaul.dll` is present next to the `xinput1_4.dll` loader.

### Verifying an Existing Install
```powershell
.\Install-MandyOverhaul.ps1 `
    -StockGameDir  "C:\Games\XboxTitle\Game" `
    -MirrorGameDir "C:\Games\XboxTitle\game-mandy-overhaul" `
    -VerifyOnly
```

### Building `mandy_overhaul.dll` From Source
Requires Rust (`edition = "2024"`, `x86_64-pc-windows-msvc` target):

```powershell
cd dll
cargo test
cargo build --release
# Output: target\release\mandy_overhaul.dll
```

---

## Honest Limitations & Known Issues (WIP)

Because this is an early **Work in Progress** release, please be aware of what is still unfinished or untested:

1. **Game Build & Language Lock:**
   - All DLL RVAs and `.ttpfpatch` stock SHA-256 checks are locked strictly to Xbox Series X/S build **`1.0.2.1`**. Other builds will safely abort during install/init rather than patching wrong offsets.
   - Text/subtitle rewrites and the AI voice pack cover **English (`american`) only**; other languages remain stock.
2. **Not Full-Campaign Playtested Yet:**
   - Intro/prison, freeroam, workout gym, Hair Stylist, Safehouse Mirror, phone (WhatUp!, gallery, wallpapers), and Pipeworks interior have been live-tested, **but a full start-to-finish campaign playthrough has not been completed yet**. Some late-game cutscenes, side activities, or scripted outfits may still show edge cases.
3. **3 Unswapped Cutscene Group-Chat Header Textures:**
   - Three small cutscene phone chat textures in `ttdb_ui.ttpf` (`16c8442a7fc86a87`, `e10f8ec449ef2b7d`, `894aa204540f5557`) still display a `"Brian, Jason, Lucia"` group chat header/thumbnail and have not been edited yet.
4. **Other 3D Interiors Beyond Pipeworks Not Audited Yet:**
   - All 11 wall photos and glamour portraits inside Mandy's Key Lento / Pipeworks house have been swapped, but other safehouses, apartments, or mission interiors that may contain framed Lucia/Mandy props have not been exhaustively audited yet.
5. **AI Voice Pack Imperfections & Hosting Split:**
   - Some AI-cloned voice lines can still exhibit occasional cadence/prosody artifacts or timing differences compared to stock recordings, and a handful of minor ambient/background lines may still need tuning.
   - At ~3.3 GB uncompressed (~2.73 GiB zipped), the optional Voice Pack cannot live inside the main Git repo and is distributed as two separate GitHub Release zips (`part1` + `part2`).
6. **Female Body Weight Cap:**
   - `mandy_muscle.rs` scales muscle and fat cleanly within the engine's stock female weight limits, but the game's built-in female upper weight cap is still active (planned as a separate standalone mod later).
7. **Multi-Mod Incompatibility:**
   - Mandy Overhaul is a standalone total conversion and is not designed to run alongside `bbc_mods.dll` or other gameplay/wardrobe/asset mods. Keep it isolated in its own VODKA/LARP copy.

---

## Remaining WIP Roadmap

- [x] Live-test the new **Reverse NPC Outfit Preserver** in Pipeworks on VODKA 0.7.0.
- [ ] Swap the 3 remaining `"Brian, Jason, Lucia"` cutscene phone chat textures in `ttdb_ui.ttpf`.
- [ ] Audit remaining story safehouses/interiors for any leftover Lucia/Mandy framed photos or props.
- [ ] Complete a full start-to-finish campaign playthrough on VODKA to catch any missed cutscene outfits, dialogue references, or script edge cases.
- [ ] Package and attach the split **Mandy AI Voice Pack** release archives once the core repo is published.
- [ ] Add a clean `-Uninstall` switch and optional automatic VODKA `launcher-config.json` helper.

---

## License

`mandy_overhaul.dll` and the tooling/scripts in this repository are licensed under **GPL-3.0-or-later** (see `LICENSE`). All the Xbox title game assets remain the property of their respective copyright holders; no original game archives are distributed here.
