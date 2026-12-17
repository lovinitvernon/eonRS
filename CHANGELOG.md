# Changelog

All notable user-visible and milestone changes to eonRS are recorded here.
The engineering log and current runtime status are in [docs/history/translator.md](docs/history/translator.md) and [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md).

## Unreleased

### Added
- Added opt-in Launcher performance captures with guest timing, window presentation intervals and renderer counters.
- Added build and applied mod identity to Launcher captures and bulk intake into the existing gameplay evidence registry.
- Added configurable automatic registry intake when an opt-in Launcher performance capture ends.
- Added Atlas CLI lookup of archived AMX callsite witnesses with archive and member provenance.
- Recovered the F11 borderless fullscreen toggle in the native player window.
- Private local-player archives include a checksum-verifying File Explorer installer. Updates can install beside the prior build for rollback.
- Recovered side-by-side and single-screen layouts for native Play, using the existing profile display setting and bottom-screen touch mapping.
- Added a checksum-verified local player installer with a Desktop shortcut and existing-install protection.
- Launcher Play builds an isolated RomFS overlay from enabled mods in the saved order when the local oras-modkit builder is installed.
- Native boot can mount an existing oras-modkit LayeredFS RomFS tree with `--romfs-overlay`.
- Native Play can restore a profile save snapshot and replace it on clean game-window exit. A profile override allows testing with separate saves and settings.
- Launcher Settings can mute host audio while keeping the native game running.
- The native Launcher applies initial window scale and borderless fullscreen. Play reports a missing boot executable before launch, and the release script can package a private player archive from a current local lift.
- **GPU renderer speed-ups (`eonrs-cpu`, `eonrs-pica`, `eonrs-gpu`, `eonrs-runtime`)**:
  - Added per-page write-epoch tracking in `PageMap` / `GpuMem` so `eonrs-gpu` surfaces and `eonrs-pica`'s `TextureCache` skip full-buffer guest reads and byte comparisons when pages haven't been written.
  - Added a GPU `LoadOp::Clear` fast path for uniformly filled color and depth/stencil surfaces (`GX::MemoryFill`), `sync_for_overwrite` target discard on `GX::MemoryFill`/`GX::DMA` (skipping redundant PCIe read-backs before full clears), precomputed Morton-LUT zero-copy strided write-back tiling, and a fast tiled-RGBA8→linear-RGB8 `DisplayTransfer` path — bringing the 3D title screen from 18.16 ms to 13.61 ms/VBlank (under the 16.7 ms 60 Hz budget) and cutting truck-scene surface check + upload from 313 ms to 35 ms (8.9×).
- **HLE DSP audio decoding & live playback (`eonrs-runtime`, `eonrs-boot`)**:
  - Decodes PCM8, PCM16 (mono/stereo), and Nintendo DSP-ADPCM voice buffers with linear interpolation, per-voice single-pole & biquad IIR filters, 3-bus gain matrices, and `DspConfiguration` master/aux volume & output mode (`hle::dsp`, `hle::dsp_codec`).
  - Writes mixed 160-sample stereo frames to DSP shared memory (`FinalMixSamples`) and streams them to the host audio device in `eonrs-boot --window` via `cpal` (`audio.rs`, with 32,728 Hz → device sample-rate resampling and `--mute` opt-out).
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
