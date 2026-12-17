<p align="center">
  <img src="launcher/Assets/eon-icon.png" alt="eonRS" width="128">
</p>

<h1 align="center">eonRS</h1>

<p align="center">
  <b>Pokémon Omega Ruby &amp; Alpha Sapphire (v1.4), statically recompiled to run natively on PC in Rust — no emulator in the way.</b>
</p>

<p align="center">
  <a href="https://github.com/lovinitvernon/eonRS/releases/latest"><img src="https://img.shields.io/github/v/release/lovinitvernon/eonRS?label=latest&color=5b9bff&labelColor=1b2740" alt="Latest release"></a>
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11-0078d6?logo=windows&logoColor=white&labelColor=1b2740" alt="Platform: Windows 10/11">
  <img src="https://img.shields.io/badge/made%20with-Rust-e95420?logo=rust&logoColor=white&labelColor=1b2740" alt="Made with Rust">
  <a href="https://github.com/lovinitvernon/eonRS/commits/main"><img src="https://img.shields.io/github/last-commit/lovinitvernon/eonRS/main?label=last%20commit&color=58a6ff&labelColor=1b2740" alt="Last commit on main"></a>
  <a href="https://github.com/lovinitvernon/eonRS/issues"><img src="https://img.shields.io/github/issues/lovinitvernon/eonRS?label=open%20issues&color=fb6f84&labelColor=1b2740" alt="Open issues"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-34d399?labelColor=1b2740" alt="License: GPL-3.0"></a>
</p>

<p align="center">
  <a href="https://github.com/lovinitvernon/eonRS/releases/latest"><img src="https://img.shields.io/badge/%E2%AC%87_Download-latest_for_Windows-5b9bff?style=for-the-badge&labelColor=1b2740" alt="Download the latest release for Windows"></a>
  <a href="https://discord.gg/ZtCZ435WhP"><img src="https://img.shields.io/badge/Discord-Join_the_Community-5865F2?style=for-the-badge&logo=discord&logoColor=white&labelColor=1b2740" alt="Join Discord"></a>
</p>

<p align="center">
  <b><a href="https://github.com/lovinitvernon/eonRS/releases">Releases</a></b> ·
  <a href="CHANGELOG.md">Changelog</a> ·
  <a href="CONTRIBUTING.md">Contributing</a> ·
  <a href="CREDITS.md">Credits</a> ·
  <a href="SECURITY.md">Security</a> ·
  <a href="LEGAL.md">Legal</a> ·
  <a href="PRIVACY.md">Privacy</a> ·
  <a href="docs/PROJECT_STATE.md">Project State</a> ·
  <a href="https://github.com/lovinitvernon/eonRS/issues">Issues</a> ·
  <a href="https://discord.gg/ZtCZ435WhP">Discord</a>
</p>

> [!NOTE]
> **Active development - playable through the first battle.** Alpha Sapphire v1.4 boots from power-on through Language Select, the title screen, naming your character, the moving truck, Littleroot Town, Route 101, choosing a starter, and winning the first wild Poochyena battle - running at **28-30 fps** in live scenes with the GPU renderer (`--gpu`). Title and opening performance are under investigation. Packaged audio playback is under validation. See [Where it's at](#where-its-at).

> [!IMPORTANT]
> **No game files are included.** You need your own decrypted copy of Pokémon Alpha Sapphire (or Omega Ruby later) plus the official **v1.4 update**, dumped from your own 3DS. This project provides no ROMs, keys, or dumping tools. See [LEGAL.md](LEGAL.md).

<p align="center">
  <img src="docs/player/screenshots/launcher-home.png" alt="The eonRS Windows launcher" width="840">
</p>

## Features

### Native static recompilation
- **No CPU interpreter in the loop:** each of the game's ~74,000 ARM, Thumb, and VFP functions is translated ahead of time into compiled Rust across 16 shard crates.
- **Verified function by function:** lifted code is differentially tested against an independent ARM interpreter (`arm_ref`), against [Unicorn](https://www.unicorn-engine.org/), and against matched C++ from [oras-decomp](https://github.com/lovinitvernon/oras-decomp).
- **High-level 3DS OS:** memory management, threads, files, HID input, GSP/GX, CRO dynamic modules, and DSP timing are reimplemented natively in Rust.

### GPU-accelerated graphics
- **wgpu PICA200 renderer (`--gpu`):** shades TEV stages 0–5, textures 0–2, stencil, and fragment lighting on your GPU, paired with multi-core vertex shading.
- **Software fallback (`pica-sw`):** deterministic CPU PICA200 renderer with geometry shaders, lighting, and threaded tile-band shading used for pixel-exact verification.
- **Near full speed in live play:** 30 fps (100%) in the moving truck and ~28 fps (94%) in Littleroot Town on desktop GPUs.

### Windows launcher & Developer Tools
- **One-stop setup:** point the launcher at your decrypted `.3ds`/`.cci`/`.cia` base game and v1.4 update `.cia`. You can also provide a 3DS shared font. eonRS verifies SHA-256 hashes and unpacks everything locally into your work folder.
- **Direct launch:** press **Play** to launch `eonrs-boot` with GPU rendering enabled by default.
- **Built-in Developer Tools** *(opt-in under **Settings → Developer Tools**)*: record replay sessions (`--dev-record` with **F5** frame-hash checkpoints), resume from any saved replay, verify checkpoints headless, auto-build `eonrs-boot`, and view live build/runtime output right inside the launcher.

### Controls
- **Gamepads:** Xbox, PlayStation, Switch, and other controllers work out of the box (positional buttons + left stick as Circle Pad).
- **Keyboard & mouse:** full keyboard bindings plus left-click on the bottom screen for 3DS touch input.

### Built for mods & decomp
- **Dispatch-table architecture:** every game function routes through a central table so mods and matched C++ from [oras-decomp](https://github.com/lovinitvernon/oras-decomp) can replace or wrap functions cleanly.
- **Community mod browser:** browse mods from the [oras-modkit hub](https://github.com/lovinitvernon/oras-modkit), toggle them on/off, drag to set load order, and drop `.zip` mods straight into the launcher. See [docs/modding/mods.md](docs/modding/mods.md).

<p align="center">
  <img src="docs/player/screenshots/mods-browse.png" alt="Browsing community mods in the eonRS launcher" width="840">
</p>

## Quick start

1. **Get your game files:** dump your own decrypted base game (`.3ds`, `.cci`, or `.cia`) and the v1.4 update (`.cia`) from your 3DS using [GodMode9](https://github.com/d0k3/GodMode9). A 3DS system font dump (`cbf_std.bcfnt.lz` or `shared_font.bin`) is optional — if omitted, eonRS automatically uses the `CFNT` font from the game's own RomFS.
2. **Prepare the game:** open `EonRS.Launcher.exe` (from the [latest release](https://github.com/lovinitvernon/eonRS/releases/latest) or built from source), go to **Setup**, pick your base game and v1.4 update, and click **Prepare Game**.
3. **Play:** install the native boot executable built from your local lift, then press **Play**. The Launcher uses `eonrs-boot.exe` next to it or the configured Cargo release output in a source checkout. **Settings** controls the initial window scale, borderless fullscreen, GPU renderer and host audio mute.
   - Save in-game, then close the game window normally to write the native save snapshot. Close a borderless window with Alt+F4. The Launcher keeps the snapshot under `%LOCALAPPDATA%\eonRS\saves`.
   - Want to record replays or test builds from source? Turn on **Settings → Developer Tools** to unlock the **Dev Tools** tab and quick **Dev Launch (REC)** button (see [docs/player/dev-play.md](docs/player/dev-play.md)).

## Controls

| Action | Keyboard | Gamepad / Mouse |
|---|---|---|
| **A / B / X / Y** | `A` / `S` / `Z` / `X` | Face buttons (positional) |
| **L / R** | `Q` / `W` | Left / Right shoulder |
| **Start / Select** | `M` or `Enter` / `N` or `Backspace` | Start / Select |
| **D-Pad** | `T` / `F` / `G` / `H` (Up / Left / Down / Right) | D-Pad |
| **Circle Pad** | Arrow keys | Left stick |
| **Touch screen** | — | Left-click on bottom screen |
| **Toggle borderless fullscreen** | `F11` | - |
| **Mark checkpoint** *(Dev Record)* | `F5` | — |

## Where it's at

| Area | Status |
|---|---|
| **Loader** (`.3ds`/`.cci`/`.cia`, ExeFS, RomFS, CROs, v1.4 update) | ✅ Byte-identical to reference dumps (AS & OR) |
| **Function map & switch tables** (146 modules, ~74k functions) | ✅ 99.86% code coverage; 1,738 / 1,738 switch tables recovered |
| **CPU lifter** (ARM, Thumb, VFPv2, media) | ✅ Whole game lifted; differential tests agree |
| **Boot frontier** | ✅ Boot → Title → Naming → Truck → Littleroot → Route 101 → **First battle won** |
| **Graphics** (PICA200 software + wgpu `--gpu`) | ✅ 3D scenes, lighting, geometry shaders; 28–30 fps live with `--gpu` |
| **Live window & controls** | ✅ 60 Hz window, keyboard, gamepad, mouse touch |
| **Launcher & Dev Tools** | ✅ Setup, mod manager/browser, direct Play, opt-in performance capture, Dev Launch and replay tools |
| **Audio (DSP)** | PCM8/PCM16/ADPCM decoding, IIR filters and gain mixing. Host playback passed an interpreter-mode window check. Lifted packaged Play is undergoing acceptance testing. |
| **Runtime mod loading** | 🚧 Launcher builds and mounts selected data and asset mods with the local oras-modkit builder |

Choose **Capture performance** beside **Play** to collect local timing evidence during normal gameplay. Close the game window to finish the capture. The Launcher shows the file location under the work directory. With automatic intake configured, the existing local registry receives the capture after exit. See the [performance investigation](docs/research/investigations/scene-performance.md) and [gameplay report workflow](docs/research/investigations/bug-lab-recovery.md).

Packaged Launcher mods, fresh extraction and profile persistence passed isolated checks. Up next are packaged audio acceptance, permanent installation and live performance capture validation. See the [roadmap](docs/ROADMAP.md) for the acceptance checklist and [project state](docs/PROJECT_STATE.md) for the runtime frontier.

## How it works

```text
 your 3DS dump ──► loader ──► function map ──► lifter ──► Rust shards ──► native .exe
 (.3ds/.cci/.cia)  unpack +   74k functions,   ARM/Thumb/  (16 crates)     + HLE 3DS OS,
 + v1.4 update     verify     switch tables    VFP → Rust                  wgpu PICA200, HID
```

## Where your files live

Nothing proprietary is ever written into the repository. Working data defaults to `<work>` (`$EONRS_WORK_DIR`, or `%TEMP%\eonRS` if unset):

| What | Where |
|---|---|
| Prepared game data & optional shared font | `<work>\data` (`as-v1.4`, optional `system\shared_font.bin`; override with `EONRS_DATA_DIR`) |
| Generated lifted Rust shards | `<work>\gen` (override with `EONRS_GEN_DIR`) |
| Boot reports & diagnostics | `<work>\boot-report` |
| Launcher settings | `%LOCALAPPDATA%\eonRS\Launcher\settings.json` |
| Installed mods | `%LOCALAPPDATA%\eonRS\mods` (configurable in Settings) |
| Auto-recorded dev replays | `replays\auto\` (gitignored) |

## Building from source

You need **Rust (stable)** and, for the Windows launcher, the **.NET 10 SDK**.

```powershell
# Run workspace tests
cargo test --workspace

# Lift your prepared game once (requires prepared dump in <work>\data\as-v1.4)
cargo lift

# Build the Windows launcher
dotnet build launcher/EonRS.Launcher.csproj -c Release

# Or launch eonrs-boot directly with GPU rendering
cargo run --release -p eonrs-boot --features window -- --window --gpu
```

Release archives (`eonRS-vX.Y.Z-win-x64.zip`, containing only the launcher and `eonrs-cli`) are built automatically by GitHub Actions when a `v*` tag is pushed.

After preparing your game and running `cargo lift` with the configured inputs, run
`./scripts/package-release.ps1 -LocalPlayer` to build a private local-player archive.
It includes the locally lifted boot executable and a SHA-256 manifest. Keep this
archive private and extract it to a fresh folder for install validation.

For everyday use, extract the private archive and double-click `Install-eonRS.cmd`
in File Explorer. It uses PowerShell 7, verifies package checksums and creates a
Desktop shortcut when Windows permits it. If the default install already exists,
the candidate goes into a separate versioned folder and the old shortcut still
launches the prior build. Open `Play-eonRS.cmd` in the new folder to try the update.
You can also copy the validated player folder to an unused permanent
location under `%LOCALAPPDATA%\Programs`. Set the prepared-data folder in Launcher
Settings if needed. If the folder includes `Play-eonRS.cmd`, right-click it in
File Explorer and choose **Show more options → Send to → Desktop (create shortcut)**.
For a package without that script, create the shortcut from `EonRS.Launcher.exe`.
The Launcher continues using the current profile's save and settings locations.
The native display supports stacked, side-by-side, top-only and bottom-only
screen layouts.
For isolated validation, set `EONRS_PLAYER_PROFILE` to a fresh writable directory
before launching. It holds the test settings, mods and native save snapshot.
Set `EONRS_DATA_DIR` explicitly to select the prepared inputs for that run.

<details>
<summary><b>Repository layout</b></summary>

```text
crates/
  eonrs-loader    Reads user game files (NCSD/CIA/NCCH, ExeFS, RomFS, CRO, BLZ)
  eonrs-atlas     Function boundaries, jump tables, coverage reports
  eonrs-lift      ARMv6K / Thumb / VFPv2 → Rust static lifter
  eonrs-gen       Whole-game lift planner and shard generator (`cargo lift`)
  eonrs-game      Lifted game split into 16 shard crates
  eonrs-cpu       Guest CPU state, paged memory model, VFP/media helpers
  eonrs-runtime   Dispatch table, HLE 3DS kernel and services (GSP, HID, DSP, FS, RO)
  eonrs-pica      Software PICA200 renderer (shaders, rasterizer, TEV, lighting)
  eonrs-gpu       wgpu GPU backend for PICA200 fragment shading (`--gpu`)
  eonrs-boot      First-boot runner, live window, replay recording & verification
  eonrs-diff      Reference ARM interpreter (`arm_ref`) and differential tests
  eonrs-mods      Mod discovery, validation, conflict detection and load order
  eonrs-cli       CLI tool and JSON-lines bridge for the launcher
launcher/         Windows WPF launcher (.NET 10)
replays/          Curated regression replays (boot through first battle won)
docs/             Design notes, project state, code map, guides
scripts/          Release packaging and Unicorn verification scripts
```

Full ownership map: [docs/development/CODEMAP.md](docs/development/CODEMAP.md).

</details>

## Get involved

- **Rust & systems:** DSP audio decoding, GPU renderer speed-ups, 3DS HLE services.
- **Reverse engineering:** trace hardware/service behaviour and close lift gaps.
- **C++ matching:** match functions in [oras-decomp](https://github.com/lovinitvernon/oras-decomp) — every match makes eonRS cleaner and more accurate.
- **Testing & mods:** record replays via **Dev Tools** (or `dev-play.bat`), test scenes, and report bugs on [GitHub Issues](https://github.com/lovinitvernon/eonRS/issues).

Read [CONTRIBUTING.md](CONTRIBUTING.md) and drop by [Discord](https://discord.gg/ZtCZ435WhP).

## Related projects

- **[oras-decomp](https://github.com/lovinitvernon/oras-decomp)** — matching decompilation of Pokémon Omega Ruby & Alpha Sapphire.
- **[oras-modkit](https://github.com/lovinitvernon/oras-modkit)** — mod tooling and the community mod hub.

## Legal & License

eonRS is an independent fan project and is not affiliated with or endorsed by Nintendo, Creatures Inc., GAME FREAK inc., or The Pokémon Company. Pokémon is a trademark of its respective owners. You must own a legitimate copy of the game to use eonRS. See [LEGAL.md](LEGAL.md) and [PRIVACY.md](PRIVACY.md).

Licensed under **GPL-3.0**. Third-party libraries keep their own licences — see [LICENSE](LICENSE) and [CREDITS.md](CREDITS.md).
