# Code map

Which crate or folder owns what. Keep this short: one entry per owner, and update it
when ownership moves. Design detail lives in [translator.md](../history/translator.md).

## Rust workspace (`crates/`)

Dependency direction, lowest first:
`eonrs-cpu` ← `eonrs-game-sNN` ← `eonrs-game`; `eonrs-cpu` ← `eonrs-runtime` ← `eonrs-boot`.
The shards never depend on `eonrs-runtime`. `eonrs-pica` depends only on `rayon` (its
shading thread pool); the runtime uses it only with feature `pica-sw`. `eonrs-gpu` builds on
`eonrs-pica` and pulls in wgpu only with its feature `wgpu`; the runtime uses it with
feature `gpu` (which implies `pica-sw`), selected at run time by `eonrs-boot --gpu`.

| Crate | Owns |
|---|---|
| `eonrs-loader` | Reading the player's files: NCSD/CIA/NCCH, ExeFS, RomFS, CRO, BLZ, the v1.4 update. Work and data paths (`paths.rs`: `EONRS_DATA_DIR`, `EONRS_GEN_DIR`, defaults under `<work>` = `$EONRS_WORK_DIR`, else `%TEMP%\eonRS`). |
| `eonrs-atlas` | Progress Atlas import (function boundaries, SQLite symbol index, jump tables), ISA relabelling, native coverage analysis and archived AMX coverage reports. |
| `eonrs-lift` | The ARMv6K → Rust lifter (ARM, Thumb-1, VFPv2, media). `codegen.rs` emits code against `eonrs_cpu`. |
| `eonrs-cpu` | Guest CPU and memory model: `CpuState`, `GuestMemory`/`PageMap` (paging, write journal), VFP and media helpers, `Halt`, and the `Rt` trait lifted code calls the runtime through. No dependencies. |
| `eonrs-gen` | `cargo lift`: plans the whole-game lift, lifts dirty shards, writes `sNN.rs`/`sNN.key`/`meta.rs`/`functions.bin` to the gen dir. `build_support.rs` is shared by the shard and `eonrs-game` build scripts. |
| `eonrs-game` | The lifted game: includes the generated `meta.rs`, links the 16 shards (feature `lifted`), exposes module tables, `functions()`, gaps, failed records and `lift_is_stale()`. |
| `eonrs-game/shards/sNN` | 16 shard crates that `include!` the generated `sNN.rs`. Hand-written part is only the build script stub. |
| `eonrs-runtime` | `RuntimeCtx` (call dispatch, block budget, `impl Rt`), the `ldr:ro` CRO loader (`ro.rs`), and the HLE kernel and services (`hle/`: `mod.rs` kernel/SVCs, `services.rs` IPC services, `sched.rs` threads, `gsp.rs` GSP/GX, `gpu.rs` command lists to `eonrs-pica` (feature `pica-sw`) and the `--gpu` sink (feature `gpu`), `display.rs` scan-out buffers, frame dumps and per-frame GPU counters (`frames.tsv`), `hid.rs` HID shared memory and input scripts, `dsp.rs` & `dsp_codec.rs` DSP audio firmware/codecs/mixing, `romfs.rs`), and a dependency-free PNG writer (`png.rs`). |
| `eonrs-pica` | Software PICA200 renderer: command lists and registers (`lib.rs`, `regs.rs`), float24, the shader unit and interpreter for vertex and geometry shaders incl. EMIT/SETEMIT (`shader.rs`), the geometry shader input stage (`geometry.rs`), attribute loaders (`vertex.rs`), primitive assembly/clipping/rasterization (`raster.rs`), texture formats, Morton tiling and ETC1 (`texture.rs`), TEV (`tev.rs`), fragment lighting (`lighting.rs`), per-fragment operations and render targets incl. write-back before texture reads and row bands for threads (`fragment.rs`). A draw's triangles are set up into a batch and shaded together, split into bands of 8-pixel tile rows on a thread pool (`lib.rs` `flush_batch`, `raster.rs` `begin_batch`/`setup_triangle`/`rasterize`); decoded textures are kept across command lists and checked against memory (`texture.rs` `TextureCache`). `raster::BatchSink` hands batches to another renderer. Reaches guest memory through the `GpuMem` trait. |
| `eonrs-gpu` | GPU renderer for `eonrs-pica` batches (`--gpu`): register-to-WGSL/pipeline translation with the generated TEV combiner, texture sampling and lighting (`convert.rs`), PICA tiling and pixel formats for upload/write-back (`formats.rs`), both always built; the wgpu device, GPU-resident surfaces synced with guest memory, deferred encoding and the pipeline cache (`device.rs`, feature `wgpu`). |
| `eonrs-diff` | Differential verification: lifted vs decomp C++ shims vs the `arm_ref` reference interpreter. `interp.rs` runs whole guest functions for `eonrs-boot --interp`/`--compare`. Its heavy build script sits behind the default `harness` feature. Pinned case lists: `cases/vfp50.csv`, `cases/arm200.csv` (regenerate with `EONRS_REGEN_VFP_CASES` / `EONRS_REGEN_ARM200_CASES`). |
| `eonrs-boot` | First-boot runner and report. `exec.rs` owns the lifted / interpreted / compare execution modes; `live.rs` (feature `window`) is the live window: winit + softbuffer, gilrs gamepads, 60 Hz pacing through the `hle::Live` hook; `audio.rs` (feature `window`) is the `cpal` audio sink & 32,728 Hz resampler; `dev.rs` (feature `dev`, developer builds only) is `--dev-record` auto replays with F5 checkpoints and `--verify-checkpoints`; `main.rs` owns the CLI flags (all probes are opt-in flags). |
| `eonrs-cli` | Loader/atlas/coverage CLI and the JSON-lines bridge the launcher talks to; mod operations. |
| `eonrs-mods` | Mod discovery, validation, load order, conflicts, applying mods. |

## Other folders

`crates/eonrs-boot/src/player_save.rs` owns the locked native player save snapshot
and its clean-exit replacement. HLE owns the guest archive state during execution.

| Path | Owns |
|---|---|
| `launcher/` | .NET WPF player launcher (`Services/BridgeClient.cs` talks to `eonrs-cli`, `Services/BootLauncher.cs` builds and launches `eonrs-boot` for Play and opt-in Developer Tools, `WorkPaths.cs` mirrors the loader's paths). |
| `dev-play.bat` | Builds the developer binary (release, lifted, feature `dev`) and plays `--window --dev-record`; asks once for the game folder (`dev-play.local.ini`, gitignored). See `docs/player/dev-play.md`. |
| `scripts/` | Verification probes, release packaging, scene performance measurement, local gameplay capture intake and generated Obsidian views. |
| `config/` | Checked-in configuration. |
| `docs/` | `translator.md` (lifter, runtime and boot design, step history), `plan.md`, `mods.md`, this map and `PROJECT_STATE.md`. |
| `.cargo/config.toml` | Includes the gitignored `config.local.toml` (target dir, env vars), `rust-lld` linker, the `cargo lift` alias. |

## Generated, never committed

| Path | Produced by |
|---|---|
| `<gen dir>` (`$EONRS_GEN_DIR`, default `<work>\gen`) | `cargo lift` |
| cargo target dir (`<repo>\target`, or `target-dir` in `.cargo/config.local.toml`) | cargo |
| `<work>\boot-report` | `eonrs-boot` |
