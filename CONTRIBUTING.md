# Contributing to eonRS

Thanks for wanting to help! eonRS is a static recompilation of Pokémon Omega Ruby & Alpha Sapphire (v1.4) to native PC code. This guide covers how to get set up and what we expect from contributions.

## Ground rules

These protect the project. Contributions that break them can't be accepted.

1. **No game files.** Never commit ROMs, CIAs, `code.bin`, CROs, RomFS/ExeFS contents, extracted assets, or anything containing game bytes. This includes generated Rust that embeds game code. Generated output stays in `<work>\gen` or `.cache/`, which are gitignored.
2. **No keys.** Never commit, download, or hard-code console keys. eonRS only accepts decrypted dumps the user made themselves.
3. **No leaked material.** Don't use Nintendo or Game Freak source code, SDKs, leaked symbols, or internal documents, and don't base work on them. Use only your own dump, public documentation, and clean-room research.
4. **No machine-local paths.** Never commit absolute drive or user paths (`cargo test -p eonrs-loader --test no_abs_paths` enforces this).
5. **Respect licenses.** If you reuse code from another project, keep its license headers and credit it in the PR.

## Getting set up

You need:
- Rust (stable)
- .NET 10 SDK (only for the Windows launcher)
- Python 3 with `unicorn` and `capstone` (only for cross-check scripts)
- Your own decrypted AS or OR base game and v1.4 update, dumped with [GodMode9](https://github.com/d0k3/GodMode9)

```powershell
git clone https://github.com/lovinitvernon/eonRS
cd eonRS
cargo test --workspace
```

Some tests need your dump and the decomp. Point them at your files with environment variables:

```powershell
$env:ORAS_ORIG_DIR = "<work>\data\as-v1.4"
$env:ORAS_DECOMP_DIR = "<path-to>\oras-decomp"
```

Without these, tests that need game data are skipped rather than failing.

## Where to help

| Area | Crate / folder | Good for |
|---|---|---|
| Loader and file formats | `crates/eonrs-loader` | 3DS formats, parsing |
| Function map and jump tables | `crates/eonrs-atlas` | Reverse engineering |
| CPU lifter | `crates/eonrs-lift` | ARM / Thumb / VFP, compilers |
| HLE runtime & 3DS services | `crates/eonrs-runtime` | Systems programming, DSP audio, kernel/IPC |
| PICA200 graphics (SW & GPU) | `crates/eonrs-pica`, `crates/eonrs-gpu` | Graphics, shaders, wgpu |
| Boot runner & replays | `crates/eonrs-boot`, `replays/` | Live play, profiling, regression tests |
| Testing | `crates/eonrs-diff`, `scripts/` | Finding edge cases |
| Launcher | `launcher/` | C#, WPF, UI design |

Check the issues for anything tagged `good first issue`. If you want to work on something bigger, open an issue or ask in Discord first so we can avoid duplicate work.

## Making a change

1. Fork the repo and create a branch off `main`.
2. Keep each PR focused on one thing.
3. Before you push:
   ```powershell
   cargo fmt --all
   cargo clippy --workspace
   cargo test --workspace
   ```
   For launcher changes, also run `dotnet build launcher/EonRS.Launcher.csproj -c Release`.
4. Run `git status` and make sure no game files or generated output are staged.
5. Open a PR that explains what changed, why, and how you tested it.

## Translator changes

Correctness matters more than speed here. A bug in the translator breaks the game in ways that are very hard to trace.

- Every new or changed instruction needs to be added to **both** the lifter (`eonrs-lift`) and the reference interpreter (`eonrs-diff/src/arm_ref.rs`).
- Add it to the random-sequence cross-check against Unicorn (`scripts/verify_arm_ref_unicorn.py`).
- The differential tests must still pass, and the PR should say what agreement you got.
- If you approximate behaviour, document it in `docs/history/translator.md`.

## Code style

- Rust: `rustfmt` defaults, no warnings from `clippy`.
- Prefer clear code over clever code. Comment anything that depends on a specific 3DS or ARM quirk, and link the source when you can.
- Name unknown things honestly: `Unk_`, `field_0x10`, `f_00123456`. Don't guess names and present them as facts.

## Related project

Function-level C++ comes from [oras-decomp](https://github.com/lovinitvernon/oras-decomp). If you'd rather match functions than work on the recompiler, contribute there. Every match makes eonRS more accurate.

## Community

Be respectful, follow the Discord rules, and don't ask for or share ROMs. Questions are welcome in [Discord](https://discord.gg/ZtCZ435WhP).

By contributing, you agree that your contributions are licensed under this repository's license.
