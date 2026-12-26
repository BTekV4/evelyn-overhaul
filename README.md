# Evelyn Overhaul (WIP)

A personal fork of [Mandy Total Conversion Overhaul](https://github.com/fxceless/mandy-overhaul) (GPL-3.0-or-later)
that swaps protagonist **Lucia** with **Evelyn Andrews** — the whole look: head, body, hair — instead of Mandy.
It keeps our own Italian voice pack (Giorgia voice) and leaves the game texts with **"Lucia"**.

- **Target game build:** Xbox Series X/S `1.0.2.1`
- **Emulator:** VODKA, via an isolated hard-linked game mirror (same scheme as upstream)
- Upstream files (`README-upstream.md`, `launcher/`, `patches/`, `Install-MandyOverhaul.ps1`, `tools/`) are kept
  for reference only: they describe and install Mandy, not this fork.

## What changed from upstream

| Upstream (Mandy) | This fork (Evelyn) |
| :--- | :--- |
| swap target `MANDY_KEY = 0x95460bfdb3907738` (`murmur3_64("cs_mandy")`) | `0x0f449c920c32c876` = `murmur3_64("cs_evelyn_andrews")` |
| head `0xda41b1ae`, body uppers `0x806b7d17`, body lowers `0x2d338191` | head `0xae75d3a9`, body uppers `0x2e983408`, body lowers `0x26ed03a6` |
| default hair `0x4f8b73eb`, hair color `0x5d788b10` | hair `0xbf1795af` (hair color not identified yet) |
| `mandy_muscle` baselines from Mandy's shape (`0xd915aece`) | baselines from Evelyn's own body controls |
| `mandy_hair` (Mandy hairstyle in hair salons) | disabled (still uses Mandy ids) |
| `undress` wheel (tone-matched nude items) | re-enabled: nipples `0xc4a50ff5` (Lucia's bare layer, slot `0x560bfb65` — the same layer Modmee put on Evelyn's body; the tone piece `0x768f20fb` is no longer used), genitals `0x1ee1efb2` (tone within 1 RGB unit), pubic `0x1058a252`; the tone model `0x60c2ed33168ca0ab` is requested again |
| text patches `Lucia -> Mandy` in `patches/rpf_lite` | not used: the texts keep "Lucia" |
| 3.3 GB Mandy voice pack | our `story000.rpf` (Giorgia voice, Italian) |

Model keys are the low 64 bits of `murmur3_x64_128(<model name>)`: `mmh3_64("cs_mandy") = 0x95460bfdb3907738`
matches upstream's `MANDY_KEY`, `mmh3_64("cs_evelyn_andrews") = 0x0f449c920c32c876`.

### Body
- **`body_preset.rs`** (new): applies 14 body controls of our previous Modmee profile (hips, butt, thighs, calves,
  breasts, chest) to the played ped through the game's body-controls API (`store_of` / `dofs_of` / `set_param`;
  RVAs and layout from the Modmee Character Editor source, credited there to KLVS and Z-ROX). The face is not touched.
- **`mandy_muscle.rs`**: re-enabled with Evelyn's 12 muscle + 12 weight baselines; as the muscle / body-weight
  attributes grow, those 24 channels scale from those baselines. The 7 preset ids the module owns are skipped by the preset.
- **Outfit changes in shops/wardrobe (v0.8)**: the shop session now lasts 8 s after the last UI signal, clone peds are not written while a shop session is open, a clone dressed from the player's custom outfit is dressed once (fixed `CLONE_CUSTOM_EPOCH`), partial worn lists (`missing > 0`) are not saved as custom outfits, and `is_mandy_default_*` ignores hash 0 (Evelyn has no default outfit id: nothing counts as default).
- **Nipples (v0.8)**: `EVELYN_ANATOMY` / `EVELYN_NUDE` / the CLOTHES wheel use `0xc4a50ff5` (Lucia's bare layer) instead of `0x768f20fb`; the `c4a50ff5 -> 768f20fb` swap is removed.

## Install (single package, hard-linked mirror — as upstream)

1. Build `evelyn_overhaul.dll` (Rust, edition 2024):
   - Linux: `cd dll && cargo xwin build --release --target x86_64-pc-windows-msvc`
   - Windows: `cd dll && cargo build --release`
   - Copy the DLL to `<vodka>\mods\evelyn_overhaul.dll` (one DLL only in `mods\`).
2. Build the isolated mirror beside the stock game folder (NTFS hardlinks, stock untouched): every stock file
   hardlinked except `data.rpf` and `pack\story000\story000.rpf`, which are replaced by ours
   (text tables "Giorgia" in `data.rpf`; voice pack in `story000.rpf`).
3. Point VODKA's `launcher-config.json` at the mirror: `paths.gameDir` (and `paths.bindings`) = the mirror folder.
4. Launch: every `LUCIA_MODEL` ped (player and cutscene clones) is dressed with Evelyn's look (`look 0`);
   story/mission clothing is preserved by the swap logic (same as upstream).

## Logs
`<vodka>\logs\mandy-overhaul.log` — module names are unchanged from upstream (`mandy_swap`, `mandy_muscle`,
`body_preset`, ...).

## Credits & license
- Fork of [fxceless/mandy-overhaul](https://github.com/fxceless/mandy-overhaul) — **GPL-3.0-or-later**
  (see `LICENSE`, `THIRD_PARTY_LICENSES.txt`). All the reverse engineering (RVAs, hooks, outfit preserver, muscle
  scaling, ...) is upstream's work.
- Body-controls API and layout: Modmee Character Editor (GPL-3.0-or-later, Modmee/modmee-character-editor),
  credited there to KLVS and Z-ROX (`zrox-layout` bodyshape.rs); slider names from SixNG / OpenVI.
