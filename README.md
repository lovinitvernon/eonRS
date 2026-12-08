# eonRS

[discord](https://discord.gg/ZtCZ435WhP)

Static recompilation of **Pokémon Omega Ruby / Alpha Sapphire (v1.4)** to native PC code, written in Rust.

> **No game files are included.** eonRS only works with a copy of the game you dumped yourself from your own console. The repository and releases contain only eonRS's own code.

> **Status: early development. Not playable yet.** The loader, function map and the first parts of the CPU translator work and are tested. The game does not boot yet.

---

## How it works

1. **You supply your game.** Point the launcher at your decrypted base game (`.3ds` / `.cci` / `.cia`) and the v1.4 update (`.cia`). eonRS unpacks them on your PC and checks they're the right version.
2. **Recompile.** eonRS translates the game's ARM code into Rust, function by function, using a verified map of every function and switch table.
3. **Swap in real code.** As the companion matching decompilation ([oras-decomp](https://github.com/lovinitvernon/oras-decomp)) matches functions, those C++ versions replace the recompiled ones.
4. **Mods.** Every game function goes through a dispatch table, so mods will be able to call, wrap or replace game functions by name.

## Progress

| Area | Status |
|---|---|
| Loader: `.3ds` / `.cci` / `.cia`, ExeFS, RomFS, CRO modules, v1.4 update | ✅ Byte-identical to reference dumps (AS and OR) |
| Function map (146 modules, ~74k functions) | ✅ 99.86% of code covered, overlaps resolved |
| Switch / jump tables | ✅ 1,738 / 1,738 recovered |
| ARM translator | ✅ 200 / 200 functions agree with reference + decomp C++ |
| VFP (floating point) | ✅ Agrees with Unicorn on random tests |
| Thumb | 🚧 In progress |
| Whole-game build / boot | ⏳ Not started |
| Graphics, audio, input (3DS services) | ⏳ Not started |
| Mod loader | 🚧 Launcher UI planned, hook API after boot |

Every translated function is checked three ways: against an independent ARM interpreter, against [Unicorn](https://www.unicorn-engine.org/), and against matched decompiled C++ where it exists.

## Repository layout

```
crates/
  eonrs-loader    Reads your game files (NCSD/CIA/NCCH, ExeFS, RomFS, CRO, BLZ)
  eonrs-atlas     Function boundaries, jump tables, coverage reports
  eonrs-lift      ARM / VFP / Thumb → Rust translator
  eonrs-runtime   CPU state, guest memory, function dispatch table
  eonrs-diff      Reference interpreter and differential tests
  eonrs-cli       Command-line tool and launcher bridge
launcher/         Windows launcher (WPF, .NET)
docs/             plan.md, translator.md
scripts/          Release packaging, Unicorn cross-check
```

## Building

Requirements: Rust (stable), .NET SDK (for the launcher, Windows only).

```
cargo test --workspace
dotnet build launcher/EonRS.Launcher.csproj -c Release
```

Release zips (`eonRS-vX.Y.Z-win-x64.zip`) are built by GitHub Actions when a `v*` tag is pushed. They contain only the launcher and `eonrs-cli`.

## Getting your game files

You need a decrypted dump from your own 3DS, made with [GodMode9](https://github.com/d0k3/GodMode9). Encrypted files are refused with instructions. eonRS never downloads or includes keys or game data.

## Related projects

- [oras-decomp](https://github.com/lovinitvernon/oras-decomp): matching decompilation of ORAS, whose functions replace recompiled code here.

## Legal

eonRS is a fan project and is not affiliated with or endorsed by Nintendo, Game Freak or The Pokémon Company. Pokémon is a trademark of its respective owners. You must own the game to use eonRS.
