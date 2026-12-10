<div align="center">

# eonRS

### Pokémon Omega Ruby & Alpha Sapphire, rebuilt as a native PC game.

eonRS translates the 3DS game's code into Rust, ahead of time. Your PC runs it as a normal
program, with no emulator in the way.

[![Discord](https://img.shields.io/badge/Discord-join%20the%20project-5865F2?logo=discord&logoColor=white)](https://discord.gg/ZtCZ435WhP)
![Status](https://img.shields.io/badge/status-early%20development-orange)
![Rust](https://img.shields.io/badge/made%20with-Rust-B7410E?logo=rust)
![License](https://img.shields.io/badge/license-GPL--3.0-blue)

</div>

---

> [!IMPORTANT]
> **Not playable yet, but it's getting there.** The recompiled game boots, gets through
> Language Select, the title screen, naming your character and the move-in cutscene, and
> walks out of Littleroot Town onto **Route 101**. There's no sound yet, and the software
> renderer runs at only a fraction of full speed. See [where it's at](#where-its-at).

> [!NOTE]
> **Bring your own game.** eonRS contains no game files, keys or Nintendo code. It only
> works with a copy you dumped yourself from your own 3DS.

## Why eonRS?

- 🚀 **Native, not emulated.** Each of the game's ~74,000 functions becomes compiled Rust.
  There's no CPU interpreter in the loop, so the CPU side has plenty of headroom.
- 🧪 **Checked function by function.** Translated code is compared against an independent
  ARM interpreter, against [Unicorn](https://www.unicorn-engine.org/), and against matched
  decompiled C++ wherever it exists.
- 🧩 **Built for mods.** Every game function goes through a dispatch table, so mods will be
  able to call, wrap or replace functions by name. The launcher already has a mod manager
  and a community mod browser.
- 🔁 **Gets better with the decomp.** As the companion matching decompilation
  [oras-decomp](https://github.com/lovinitvernon/oras-decomp) matches functions, its
  readable C++ replaces the machine-translated versions.
- 🛡️ **Clean-room and legal by design.** Your files stay on your PC. Encrypted dumps are
  refused with instructions, and eonRS never downloads keys or game data.

## The launcher

A Windows launcher picks up your dump, checks it's the right version and manages your mods.

<p align="center">
  <img src="docs/screenshots/mods-browse.png" alt="The eonRS launcher, browsing community mods" width="820">
</p>

Browse mods from the [oras-modkit hub](https://github.com/lovinitvernon/oras-modkit), turn
them on and off, and set their load order. Each card flags code patches, unknown licences
and brand-new repositories before you install. More in [docs/mods.md](docs/mods.md).

## How it works

```
 your 3DS dump ──► loader ──► function map ──► translator ──► Rust ──► native .exe
 (.3ds/.cci/.cia)  unpack +    74k functions,   ARM, Thumb,             + HLE 3DS OS,
 + v1.4 update     verify      switch tables    VFP → Rust              GPU, input
```

1. **You supply your game.** Point the launcher at your decrypted base game and the v1.4
   update. eonRS unpacks them locally and checks they're the right version.
2. **Recompile.** The translator turns the game's ARM, Thumb and VFP code into Rust, using
   a verified map of every function and switch table.
3. **Run it natively.** A high-level reimplementation of the 3DS kernel and services
   (memory, threads, files, input, DSP, GPU) runs the result. A software PICA200 renderer
   draws both screens.
4. **Swap in real code.** Matched C++ from oras-decomp replaces translated functions one by
   one.

## Where it's at

| Area | Status |
|---|---|
| Loader: `.3ds` / `.cci` / `.cia`, ExeFS, RomFS, CRO modules, v1.4 update | ✅ Byte-identical to reference dumps (AS and OR) |
| Function map (146 modules, ~74k functions) | ✅ 99.86% of code covered |
| Switch / jump tables | ✅ 1,738 / 1,738 recovered |
| CPU translator (ARM, Thumb, VFP) | ✅ Whole game lifted; differential tests agree |
| Boot | ✅ Title → naming → Littleroot → **Route 101**, no lift faults |
| Graphics (software PICA200) | 🚧 3D scenes, lighting and geometry shaders render; too slow for real-time yet |
| Live window + controls | ✅ Keyboard, gamepad and touch (mouse on the bottom screen) |
| Audio | 🚧 Voices are timed correctly but no samples are decoded yet (silent) |
| Mods | 🚧 Launcher manager and browser done; the runtime doesn't apply mods yet |

Up next: open Birch's bag, choose a starter and win the first battle. Then work on renderer
speed and audio. The detailed log lives in [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md).

## Get involved

eonRS is a big, fun reverse-engineering project, and there's room for all kinds of help:

- **Rust / systems:** speed up the renderer, decode DSP audio, fill in 3DS services.
- **Reverse engineering:** chase down what the game expects from the hardware.
- **C++ matching:** match functions in [oras-decomp](https://github.com/lovinitvernon/oras-decomp);
  every match makes eonRS more readable.
- **Testing and mods:** record replays (`dev-play.bat`, see [docs/dev-play.md](docs/dev-play.md)),
  try mod ideas, report what breaks.

Start with [CONTRIBUTING.md](CONTRIBUTING.md), then say hi on
[Discord](https://discord.gg/ZtCZ435WhP).

## Building from source

You need Rust (stable) and, for the launcher, the .NET SDK on Windows.

```
cargo test --workspace
dotnet build launcher/EonRS.Launcher.csproj -c Release
```

To build and boot the game itself from your own dump (`cargo lift`, `eonrs-boot --window`),
see [CONTRIBUTING.md](CONTRIBUTING.md) and [docs/translator.md](docs/translator.md).
Release zips (`eonRS-vX.Y.Z-win-x64.zip`, launcher and `eonrs-cli` only) are built by
GitHub Actions when a `v*` tag is pushed.

<details>
<summary><b>Repository layout</b></summary>

```
crates/
  eonrs-loader    Reads your game files (NCSD/CIA/NCCH, ExeFS, RomFS, CRO, BLZ)
  eonrs-atlas     Function boundaries, jump tables, coverage reports
  eonrs-lift      ARM / Thumb / VFP → Rust translator
  eonrs-gen       Generates the lifted game (`cargo lift`)
  eonrs-game      The lifted game, split into 16 shard crates
  eonrs-cpu       Guest CPU state and memory model
  eonrs-runtime   Dispatch table, HLE kernel and services
  eonrs-pica      Software PICA200 renderer
  eonrs-boot      Boots the recompiled game (headless or in a window)
  eonrs-diff      Reference interpreter and differential tests
  eonrs-mods      Mod discovery, validation and load order
  eonrs-cli       Command-line tool and launcher bridge
launcher/         Windows launcher (WPF, .NET)
replays/          Recorded input that boots the game to known points
docs/             Design notes, project state, code map
scripts/          Release packaging, Unicorn cross-check
```

Full map: [docs/CODEMAP.md](docs/CODEMAP.md).

</details>

## Getting your game files

You need a decrypted dump of your own cartridge or digital copy plus the v1.4 update, made
on your own 3DS with [GodMode9](https://github.com/d0k3/GodMode9).

## Related projects

- [oras-decomp](https://github.com/lovinitvernon/oras-decomp): matching decompilation of ORAS, whose functions replace recompiled code here.
- [oras-modkit](https://github.com/lovinitvernon/oras-modkit): mod tooling and the community mod hub.

## Legal

eonRS is a fan project and is not affiliated with or endorsed by Nintendo, Game Freak or
The Pokémon Company. Pokémon is a trademark of its respective owners. You must own the game
to use eonRS.
