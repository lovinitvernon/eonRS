<p align="center">
  <img src="launcher/Assets/eonrs_title.png" alt="eonRS" width="500">
</p>

<p align="center">
  <b>Pokémon Alpha Sapphire, rebuilt to run on your PC as a real Windows program. No emulator.</b>
</p>

<p align="center">
  <img src="https://img.shields.io/badge/status-early%20development-f59e0b?labelColor=1b2740" alt="Status: early development">
  <img src="https://img.shields.io/badge/platform-Windows%2010%2F11-0078d6?labelColor=1b2740" alt="Platform: Windows 10 and 11">
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0-34d399?labelColor=1b2740" alt="License: GPL-3.0"></a>
  <a href="https://discord.gg/ZtCZ435WhP"><img src="https://img.shields.io/badge/Discord-join%20us-5865F2?logo=discord&logoColor=white&labelColor=1b2740" alt="Join the Discord"></a>
</p>

<p align="center">
  <a href="#where-its-at">What works</a> ·
  <a href="#try-it">Try it</a> ·
  <a href="#controls">Controls</a> ·
  <a href="#help-out">Help out</a> ·
  <a href="#guides">Guides</a>
</p>

<p align="center">
  <img src="docs/screenshots/launcher-home.png" alt="The eonRS launcher, with a Play button and two birds flying over a sunset sea" width="840">
</p>

## What is this?

eonRS takes the code of a Nintendo 3DS game and translates it, ahead of time, into code your PC runs directly.
This is called **static recompilation**. An emulator pretends to be the console while you play; eonRS turns the game into a PC program first.

It is made for **Pokémon Alpha Sapphire v1.4**. Omega Ruby is planned for later.

> [!IMPORTANT]
> **You need your own copy of the game.** eonRS comes with no game files, no keys and no tools to copy a game.
> You bring Alpha Sapphire and its v1.4 update from your own 3DS. See [LEGAL.md](LEGAL.md).

> [!NOTE]
> **There is no download yet**, and building a playable game yourself is still a job for developers. See [Try it](#try-it) for what you can do today.

## Where it's at

The game has been played from power-on through the first battle: choosing a language, naming your character, the moving truck, Littleroot Town, picking a starter on Route 101 and beating the wild Poochyena.

| | Part | What to expect |
|---|---|---|
| ✅ | **The game's code** | All of it is translated, about 74,000 functions |
| ✅ | **Story** | Played up to the end of the first battle |
| ✅ | **Graphics** | Drawn by your graphics card. On the developer's PC: 30 fps in the truck, about 28 in Littleroot Town |
| ✅ | **Controls** | Keyboard, mouse and most gamepads |
| ✅ | **Launcher** | Prepares your game files, starts the game, lists and installs mods |
| 🚧 | **Building it yourself** | The launcher builds; a playable game still needs extra steps |
| 🚧 | **Sound** | Silent for now |
| 🚧 | **Mods in the game** | You can manage them, but they do not change the game yet |

**Up next:** sound, mods that work in the game, the story past the first battle, and a build guide anyone can follow.
The detailed list, with the known problems, is in [Project state](docs/PROJECT_STATE.md).

## Try it

You can build the launcher today, prepare your game with it and look through the community mods.

**You need:**

- Windows 10 or 11
- [Git](https://git-scm.com), [Rust](https://rustup.rs) (stable) and the [.NET 10 SDK](https://dotnet.microsoft.com/download)
- to prepare a game: your own decrypted copy of Alpha Sapphire (`.3ds`, `.cci` or `.cia`) and its v1.4 update (`.cia`), made with [GodMode9](https://github.com/d0k3/GodMode9) on your 3DS

**1. Get the code and open the launcher**

```powershell
git clone https://github.com/lovinitvernon/eonRS
cd eonRS
dotnet run --project launcher/EonRS.Launcher.csproj -c Release
```

**2. Prepare your game.** In the launcher, open **Setup**, choose your game and the update, and click **Prepare Game**. Your files are checked and unpacked on your own PC. This takes a few minutes and about 2 GB.

> [!WARNING]
> **Playing the game from a fresh copy of this repository is not a simple step yet.** Translating the game (`cargo lift`) also needs a copy of [oras-decomp](https://github.com/lovinitvernon/oras-decomp) next to this folder and a table of the game's jumps, and there is no tested guide for that part. If you want to try it, ask on [Discord](https://discord.gg/ZtCZ435WhP) first.

<details>
<summary><b>Where eonRS keeps your files</b></summary>

Nothing from your game is written into this repository. `<work>` is the folder in `EONRS_WORK_DIR`, or `%TEMP%\eonRS` if you did not set one.

| What | Where |
|---|---|
| Your prepared game | `<work>\data` (change it with `EONRS_DATA_DIR`) |
| The translated game code | `<work>\gen` (change it with `EONRS_GEN_DIR`) |
| Reports for finding problems | `<work>\boot-report` |
| Launcher settings | `%LOCALAPPDATA%\eonRS\Launcher\settings.json` |
| Mods | `%LOCALAPPDATA%\eonRS\mods` (change it in **Settings**) |

</details>

## Controls

| 3DS | Keyboard | Gamepad or mouse |
|---|---|---|
| **A / B / X / Y** | `A` / `S` / `Z` / `X` | The four face buttons, by position |
| **L / R** | `Q` / `W` | Left and right shoulder |
| **Start / Select** | `M` or `Enter` / `N` or `Backspace` | Start / Select |
| **D-Pad** | `T` up, `F` left, `G` down, `H` right | D-Pad |
| **Circle Pad** | Arrow keys | Left stick |
| **Touch screen** | | Left-click on the bottom screen |

## Help out

You do not have to be a programmer.

- **Try the launcher and report.** Tell us what is broken or unclear, in the [issues](https://github.com/lovinitvernon/eonRS/issues). Please never attach game files.
- **Write code.** Sound, graphics and the 3DS system parts are in Rust; the launcher is in C#. Start with [CONTRIBUTING.md](CONTRIBUTING.md).
- **Rebuild the original source.** [oras-decomp](https://github.com/lovinitvernon/oras-decomp) recreates the game's code function by function, and eonRS checks its own work against it.
- **Ask or say hi** on [Discord](https://discord.gg/ZtCZ435WhP).

## Guides

| If you want to... | Read |
|---|---|
| see what changed | [Changelog](CHANGELOG.md) |
| know exactly what works and what does not | [Project state](docs/PROJECT_STATE.md) |
| use mods | [Mods](docs/mods.md) |
| record your play for testing | [Dev play](docs/dev-play.md) |
| find your way in the code | [Project guide](PROJECT.md) and [Code map](docs/CODEMAP.md) |
| learn how the translation works | [Translator](docs/translator.md) |
| know what goes online, and what does not | [Privacy](PRIVACY.md) |
| report a security problem | [Security](SECURITY.md) |

<details>
<summary><b>How it works, for developers</b></summary>

```text
 your game ──► loader ──► function map ──► lifter ──► Rust code ──► Windows program
 + update      unpack,    74k functions,   ARM, Thumb,  16 crates    with the 3DS system
               verify     jump tables      VFP → Rust                and graphics rebuilt
```

- **Checked against references.** The translated code is compared with a separate ARM interpreter and with matched C++ from oras-decomp. The interpreter is itself checked with [Unicorn](https://www.unicorn-engine.org/).
- **The 3DS system is rewritten in Rust:** memory, threads, files, input, graphics commands and loadable modules.
- **Two renderers.** One uses your graphics card through `wgpu`. The other runs on the processor and is the exact reference for tests.

```text
crates/
  eonrs-loader    Reads your game files
  eonrs-atlas     Finds functions and jump tables
  eonrs-lift      Translates ARM code to Rust
  eonrs-gen       Plans and writes the whole translation (cargo lift)
  eonrs-game      The translated game, in 16 parts
  eonrs-cpu       Registers, memory and number helpers
  eonrs-runtime   The 3DS system: threads, files, input, sound timing
  eonrs-pica      Graphics on the processor
  eonrs-gpu       Graphics on the graphics card
  eonrs-boot      Starts and shows the game
  eonrs-diff      Reference interpreter and comparison tests
  eonrs-mods      Finds, checks and orders mods
  eonrs-cli       Command-line tool the launcher uses
launcher/         The Windows launcher (.NET 10)
replays/          Recorded button presses for tests
docs/             Guides and design notes
scripts/          Packaging and checking scripts
```

Run the tests with `cargo test --workspace`. Tests that need a game are skipped when there is none.

</details>

## Related projects

- [oras-decomp](https://github.com/lovinitvernon/oras-decomp): the game's code, recreated as C++ that compiles to the same bytes.
- [oras-modkit](https://github.com/lovinitvernon/oras-modkit): tools to make mods, and the community mod list.

## Legal

eonRS is a fan project. It is not affiliated with or endorsed by Nintendo, Creatures Inc., GAME FREAK inc. or The Pokémon Company, and Pokémon is a trademark of its owners. You must own the game to use eonRS. See [LEGAL.md](LEGAL.md) and [PRIVACY.md](PRIVACY.md).

Licensed under **GPL-3.0**, see [LICENSE](LICENSE). Libraries by others keep their own licences, see [CREDITS.md](CREDITS.md).
