# eonRS

Static recompilation of Pokémon Omega Ruby / Alpha Sapphire (`code.bin` + 145 CRO0 modules) to native PC code, designed to progressively replace statically recompiled functions with matching decompiled C++ from [`oras-decomp`](https://github.com/lovinitvernon/oras-decomp).

> **Legal notice:** No ROMs, decrypted game binaries, CROs, assets, or Nintendo/Game Freak proprietary material are included in this repository. You must supply your own legally dumped copy of the game.

## Current Scope (Step 1)

Step 1 implements the binary loader, Progress Atlas importer, coverage analyzer, and decomp-replacement architecture plan—**no CPU translator yet**:

- **`crates/eonrs-loader`** — Parses user-supplied `exheader.bin`, `exefs/code.bin`, `romfs/static.crs`, and all `romfs/*.cro` (`CRO0`) modules (segments, exported/imported symbols, module import tables, and internal/external/static relocations).
- **`crates/eonrs-atlas`** — Imports Progress Atlas static-verified function records (`records.json` + `records/*.json`), optional `atlas.sqlite3` symbol boundaries, and structured jump-table definitions (`jump_tables.json`), then compares them against the loaded `.text` segments (including a lightweight ARM/Thumb switch-table idiom scan to quantify unmapped jump tables).
- **`crates/eonrs-cli`** — Command-line tool for inspecting a user dump and generating Atlas coverage reports.
- **`docs/plan.md`** — Architecture plan for replacing statically recompiled functions with decomp-matched C++ functions from `oras-decomp`.

## Quickstart

```powershell
# Run unit tests (synthetic fixtures; no game files required)
cargo test

# Inspect a user-supplied ORAS dump (e.g. Alpha Sapphire v1.4)
cargo run --release -p eonrs-cli -- inspect-binaries --orig-dir <path-to-your-dump>

# Import Progress Atlas + report coverage against your dump
cargo run --release -p eonrs-cli -- coverage-report `
  --orig-dir <path-to-your-dump> `
  --records-path <path-to-records.json> `
  --atlas-db <path-to-atlas.sqlite3>
```
