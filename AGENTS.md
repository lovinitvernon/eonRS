# eonRS AI Instructions

eonRS is a Rust static recompiler + HLE runtime for Pokémon Alpha Sapphire v1.4
(Omega Ruby later). Components: lifter, eonrs-runtime (HLE kernel/services),
eonrs-boot, eonrs-diff, launcher. No third-party emulator runtime is used.

## Research briefs
- Research briefs are in `../docs/research` next to the repo (DSP, PICA200, CRO/RO, save data, input/applets, recomp techniques). 
- Before working on one of those areas, read the matching brief. 
- Treat anything it marks as inferred as unverified and check it against the game's code or Azahar. 
- Don't copy these files into the repo.

## Read first
- PROJECT.md: architecture overview, core rules, and doc-sync policy
- docs/PROJECT_STATE.md: current milestone, boot frontier, open bugs
- docs/CODEMAP.md: which crate owns what
- the relevant docs/specs/ or docs/investigations/ file, if one exists
If two docs conflict, follow the more specific one and report the conflict.

## Game data and legality
- Never commit ROMs, CIAs, dumps, keys, saves, extracted RomFS/ExeFS,
  proprietary assets or credentials. Game inputs come from user-configured
  paths outside the repo; generated output stays in ignored dirs.
- Ask the owner before searching drives or folders for game files. Use only
  paths the owner gave or the config already holds.
- Never paste game code, disassembly or assets into issues, PRs or external tools.
- Never copy GPL code into the repo; record a provenance link instead.

## Disk locations
- `<work>` is the work root: `$EONRS_WORK_DIR`, else `%TEMP%\eonRS`. Keep caches, builds
  and temp files off the system drive (point `%TEMP%` or `EONRS_WORK_DIR` elsewhere).
  - Cargo target dir: `target-dir` in the gitignored `.cargo/config.local.toml` (copy
    `.cargo/config.local.toml.example`), or `CARGO_TARGET_DIR`; else `<repo>\target`.
  - Prepared game data: `<work>\data` (`as-v1.4`, `system\shared_font.bin`);
    override with `EONRS_DATA_DIR`. Boot reports: `<work>\boot-report`.
  - Scratch/test dirs go under `%TEMP%` or `<work>`.
  - Generated lift (`cargo lift`): `<work>\gen`; override with `EONRS_GEN_DIR`.
- Never write absolute drive or user paths into tracked files; use `<repo>`, `<work>`,
  `%TEMP%` or relative paths. `cargo test -p eonrs-loader --test no_abs_paths` and the
  `.githooks/pre-commit` hook check this.
- Moving the dump changes `eonrs_game::ORIG_DIR` (in the generated `meta.rs`), so run
  `cargo lift` again; shards re-lift only if their code or the lifter changed. Don't
  move the dump, the gen dir or `target/` during a build.

## Evidence rules
- Do not invent offsets, addresses, SVC/IPC semantics, formats, build
  commands or toolchain versions. Investigate and record evidence first.
- Separate observation from hypothesis. Put unverified meaning under
  "uncertainty".
- Game-content facts (maps, warps, names, events) come from the local game
  files first. Ask for a play-test only for behaviour the files can't show,
  and say why.
- Unknown code is not disposable: investigate and document before deleting.

## Root-cause debugging
1. Split what the owner saw from what they guessed (a guess is one lead).
2. Before fixing, list at least 3 mechanisms that could explain it, each with
   confirming/falsifying evidence and the cheapest measurement.
3. Measure first: reproduce and localize (boot trace, fault PC, memory watch,
   eonrs-diff output) before writing a fix.
4. Two-strike rule: if a fix fails, gather fresh evidence on the other
   hypotheses before patching the same subsystem again.
5. Keep each bug's full history in one place; PROJECT_STATE.md holds only
   a short table.

## Runtime and probe discipline
- Probe shortcuts, forced paths, stub returns, skipped waits and trace hooks
  stay behind explicit opt-in flags or env vars, off by default, and are
  never baked into the normal boot path.
- A stub that fakes success must log that it was hit.
- Keep HLE behaviour faithful to the 3DS kernel/service contract. Don't fix
  timing or sync bugs by adding sleeps, extra signals or scheduler hacks
  without evidence.
- Keep shared runtime code free of game-specific addresses; title/version
  data lives in per-title tables.
- Keep shader replacement separate from post-processing.

## Code shape
- One module, one clear job; no catch-all files.
- Keep reusable math apart from game-specific policy.
- Generated files carry a header (source, generator, DO NOT EDIT) and live
  in obvious generated dirs; change the generator, never the output.
- No broad rewrites unless asked.

## Checks
- Run the narrowest check that covers the change (`cargo test -p <crate>`),
  and the full workspace before handoff.
- Never claim CI or a boot passed without the actual result. Unit tests are
  not a boot.

## Keeping README and docs in sync
- Whenever a task completes or changes an item in `README.md`'s **Where it's at**
  table or **Up next** list, advances the boot frontier, or adds/changes a
  user-facing feature (controls, graphics, audio, launcher, mods):
  1. Update `README.md` (top status note, **Where it's at** row, **Up next**,
     and any affected Features/Controls/Quick start text).
  2. Add a concise bullet under `## Unreleased` in `CHANGELOG.md`.
  3. Update `docs/PROJECT_STATE.md` (and `docs/CODEMAP.md` if ownership changed).
- Do not leave `README.md` describing a milestone or limitation that has been resolved.

## Owner code words
`status` (state + last 3 commits, no edits) · `check` (narrowest checks) ·
`commit` (related files only, `area(scope): summary`, never push) ·
`push` (show what will be pushed first) · `bug <what you saw>` (debugging
protocol above) · `explain` (plain language, no edits) · `next` (one
suggested step, then wait) · `handoff` (check + Change Report + update
PROJECT_STATE if status changed). Treat a code word as the full request.

## Change Report (end every coding task)
CHANGE REPORT
Task / Result / Files created / changed / deleted / Generated files /
Architecture affected / Commands executed / Results / Warnings /
Known limitations / Documentation updated / Suggested next step