# Changelog

All notable user-visible and milestone changes to eonRS are recorded here.
Detailed engineering history lives in [docs/translator.md](docs/translator.md) and [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md).

## Unreleased

### Added
- **Optional 3DS system font (RomFS `CFNT` fallback)**:
  - `eonrs-loader` / `eonrs-boot` now automatically extract and use the game's own RomFS `CFNT` font (`romfs/a/1/6/7`) when no 3DS `shared_font.bin` is installed, so players no longer need to dump the console's system font to boot and play. Supplying a 3DS system font remains an optional override in **Settings → System font (optional)** or `--font`.
- **Launcher — Developer Tools & direct `eonrs-boot` launch**:
  - **Play** now launches `eonrs-boot` directly (`--window` + optional `--gpu`) and auto-detects `<work>\data\as-v1.4` on startup when no dump folder is configured yet.
  - Added a **GPU Renderer (`--gpu`)** toggle (on by default) and an opt-in **Developer Tools** toggle (off by default) in **Settings**.
  - Added the **Dev Tools** tab and quick **Dev Launch (REC)** button for replay recording (`--dev-record`, F5 checkpoints), replay selection/playback (`--input-script`), checkpoint verification (`--verify-checkpoints`), optional auto-building (`cargo build --release -p eonrs-boot --features dev`), and live build/runtime output.
- **Step 13 — GPU PICA200 renderer (`crates/eonrs-gpu`, `--gpu`)**:
  - Shades PICA200 fragments (TEV stages 0–5, textures 0–2, stencil, fragment lighting) on the GPU via `wgpu` into GPU-resident render targets synced back to guest memory.
  - Bulk GX memory fills (`hle::gsp`) and `--profile-frames` timing breakdown.
  - Parallel per-draw vertex shading across all CPU cores (`eonrs-pica`), bringing live play to **30 fps (100%)** in the moving truck and **~28 fps (94%)** in Littleroot Town.
- **Step 12 — Threaded software renderer, texture cache & dev replay recording**:
  - Multi-threaded 8-pixel tile-band fragment shading (`rayon`, byte-identical to single-threaded) and cross-command-list decoded texture caching.
  - Developer recording (`--features dev`: `--dev-record`, F5 frame-hash checkpoints, `--verify-checkpoints`) and `dev-play.bat`.
- **Playthrough frontier — First wild battle won**:
  - Replays `01-house` through `08-battle-won` (VBlank 36850): Language Select → Title → Naming → Truck → Littleroot Town → House & clock → Birch's house → Route 101 → Starter choice (Mudkip) → Wild Poochyena battle won.
  - Fixed vtable call targets hidden behind padding and fall-through inside atlas records (`eonrs-gen`).
  - Implemented HLE DSP voice timing and buffer queue progression (`hle::dsp::Voice`) so cutscenes waiting on sound completion proceed cleanly.
  - Fixed zero-timeout wait polling in the HLE scheduler (`Os::block`) so field resource loads no longer race on house entry.
- **Documentation & repository polish**:
  - Redesigned `README.md` with a launcher showcase, updated status, controls, and quick-start guide.
  - Added `CHANGELOG.md`, `PROJECT.md`, `GEMINI.md`, `LEGAL.md`, `PRIVACY.md`, `SECURITY.md`, and `CREDITS.md`.

### Changed
- **Legacy workspace retirement**:
  - The 854 authored Game Knowledge records moved from the original eonRS workspace into `config/as-v1.4/knowledge/`, read by `eonrs-atlas` and checked by a new `imported_records` test.
  - `docs/ROADMAP.md` makes retiring the original workspace a completion objective with recorded gates; its history and unique files are preserved in the private research archive.
