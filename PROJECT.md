# PROJECT.md

The guide to working on **eonRS**: what the project is, how the crates and launcher are laid out, the core rules, and how to keep code and public docs in sync. Read this alongside [AGENTS.md](AGENTS.md) before making changes.

This Git repository owns native runtime development. Follow [docs/ROADMAP.md](docs/ROADMAP.md) for platform priorities and migration gates. The private research archive supplies historical evidence from the retired workspace. Use [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md) for the current runtime frontier.

## 1. What eonRS is

eonRS is a clean-room Rust static recompiler + HLE 3DS runtime + Windows WPF launcher for **Pokémon Alpha Sapphire v1.4** (and Omega Ruby later). No third-party emulator runtime is used.

| Layer | Location | Responsibility |
|---|---|---|
| Loader & paths | `crates/eonrs-loader` | User dump parsing (NCSD/CIA/NCCH, ExeFS, RomFS, CRO0, BLZ, v1.4 overlay, shared font) and `<work>` paths |
| Atlas & lifter | `crates/eonrs-atlas`, `crates/eonrs-lift`, `crates/eonrs-gen` | Function boundaries, switch tables, ARM/Thumb/VFP → Rust codegen, 16-shard lift planner (`cargo lift`) |
| Lifted game | `crates/eonrs-game`, `crates/eonrs-game/shards/s00..s15` | Generated Rust shards (`feature = "lifted"`) and module/symbol tables |
| CPU & memory | `crates/eonrs-cpu` | `CpuState`, paged `GuestMemory`, VFP/media helpers, `Rt` trait (zero dependencies) |
| HLE runtime | `crates/eonrs-runtime` | Call dispatch, CRO loader (`ldr:ro`), HLE kernel/SVCs, scheduler, GSP/GX, HID, DSP, RomFS |
| Graphics | `crates/eonrs-pica`, `crates/eonrs-gpu` | Software PICA200 renderer (`pica-sw`) and wgpu fragment shading backend (`--gpu`) |
| Runner & verification | `crates/eonrs-boot`, `crates/eonrs-diff` | Live `--window` runner, dev recording/verification (`--features dev`), `arm_ref` interpreter & diff tests |
| Mods & CLI bridge | `crates/eonrs-mods`, `crates/eonrs-cli` | Mod discovery/validation/conflict checks and JSON-lines stdio bridge |
| Windows launcher | `launcher/` | .NET 10 WPF app: Setup, Mods (installed + hub), Settings, direct Play, opt-in Developer Tools |

Full file-level ownership: [docs/development/CODEMAP.md](docs/development/CODEMAP.md).

## 2. Core engineering rules

1. **Clean-room & legal by design.** Never commit ROMs, CIAs, dumps, keys, saves, extracted RomFS/ExeFS, proprietary assets, or GPL emulator code. Record provenance links for documented behaviour instead.
2. **No machine-local paths in tracked files.** Always use `<repo>`, `<work>`, `%TEMP%`, or relative paths. Enforced by `cargo test -p eonrs-loader --test no_abs_paths` and `.githooks/pre-commit`.
3. **One module, one clear job.** Keep shared runtime code free of game-specific addresses (title/version tables live separately), keep reusable math apart from game policy, and never hand-edit generated shard files.
4. **Runtime & probe discipline.** Debug probes, trace flags, stub shortcuts, and `--features dev` tools stay behind explicit opt-in flags (off by default) and never leak into player builds. Stubs that fake success must log that they were hit.
5. **Measure before fixing.** Follow the root-cause debugging protocol in [development workflow](docs/development/development-workflow.md) (separate observation from hypothesis, list 3 mechanisms, measure first, two-strike rule).

## 3. Keeping public docs in sync (README, CHANGELOG, PROJECT_STATE)

Whenever a task completes an item from the roadmap / "Where it's at" / "Up next" list, advances the boot frontier, or adds/changes a user-facing feature (controls, graphics, audio, launcher, mods):

1. **Update [README.md](README.md):**
   - Update the top `> [!NOTE]` status summary if the boot frontier, live fps, or headline capabilities changed.
   - Update the **Where it's at** table (flip `🚧` → `✅` or update the status text) and the **Up next** line.
   - Update **Features**, **Controls**, or **Where your files live** if a user-facing capability changed.
2. **Update [CHANGELOG.md](CHANGELOG.md):**
   - Add a short, plain-English bullet under `## Unreleased` (`Added` / `Changed` / `Fixed` / `Removed`).
3. **Update [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md):**
   - Update the **Milestone**, **Boot frontier**, or **Open problems** table when status changes.
4. **Update [docs/development/CODEMAP.md](docs/development/CODEMAP.md)** if a new crate, launcher service, or folder changed ownership.

Do not leave `README.md` describing a milestone that has already been passed.

## 4. Build & verify

```powershell
# Narrowest Rust check for the crate you touched
cargo test -p <crate>

# Tracked-file absolute path check
cargo test -p eonrs-loader --test no_abs_paths

# Full Rust workspace check (before handoff)
cargo test --workspace

# Windows launcher (Debug & Release)
dotnet build launcher/EonRS.Launcher.csproj --no-restore
dotnet build launcher/EonRS.Launcher.csproj -c Release --no-restore
```

## 5. Document map

| File | Purpose |
|---|---|
| [README.md](README.md) | Public front page, quick start, features, controls, and current progress |
| [CHANGELOG.md](CHANGELOG.md) | User-visible and milestone changes per release |
| [AGENTS.md](AGENTS.md) | AI assistant workflow, debugging protocol, and owner code words |
| [PROJECT.md](PROJECT.md) | Architecture, core rules, and doc-sync policy (this file) |
| [GEMINI.md](GEMINI.md) | Entry point importing `AGENTS.md` and `PROJECT.md` |
| [CONTRIBUTING.md](CONTRIBUTING.md) | Contributor setup, PR checklist, and style guide |
| [LEGAL.md](LEGAL.md) / [PRIVACY.md](PRIVACY.md) / [SECURITY.md](SECURITY.md) / [CREDITS.md](CREDITS.md) | Legal boundaries, network/privacy transparency, vulnerability reporting, attributions |
| [docs/PROJECT_STATE.md](docs/PROJECT_STATE.md) | Detailed milestone, boot frontier, and open bugs table |
| [docs/development/CODEMAP.md](docs/development/CODEMAP.md) | Crate and folder ownership |
| [docs/history/translator.md](docs/history/translator.md) | Deep design log and step-by-step engineering history |
| [docs/research/GAME_KNOWLEDGE.md](docs/research/GAME_KNOWLEDGE.md) | Authoritative summary of game internals knowledge, with static, native, historical and outside evidence separated |
| [docs/player/dev-play.md](docs/player/dev-play.md) / [docs/modding/mods.md](docs/modding/mods.md) | Replay recording & verification guide; mod format and hub guide |
