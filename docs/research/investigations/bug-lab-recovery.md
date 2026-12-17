# Bug Lab recovery and knowledge views

Bug Lab began as the research half of a planned modding studio and grew into a
standalone record service with its own Studio workspaces. The owner rarely uses
it and does not want to maintain a separate research application. This file
records what the legacy implementation contains, what is worth keeping, where
each part goes and what must happen before the legacy application is retired.
[ROADMAP.md](../../ROADMAP.md) owns the schedule; this file owns the detail.

## Platform surfaces

| Surface | Owns | Does not own |
| --- | --- | --- |
| **Player Launcher** | Everyday play, settings, mods, opt-in captures and local problem reports | Research browsing or case management |
| **Mod Studio** | Content creation, editing, preview and testing | Issue tracking, evidence review or project knowledge |
| **Automated scripts and structured records** | Diagnostics, evidence processing, learning, regression verification, build identity, cases and Game Knowledge records | Human narrative |
| **Obsidian vault** (private docs folder next to the repo) | Browsing research, issues, discoveries and project knowledge through generated notes, plus hand-written research | Authoritative status, schedules, records or documents |

Ownership rules:

- The roadmap, project state and acceptance criteria stay in this repository.
  The vault does not keep a second roadmap or status table.
- Structured records stay in their stores (the Bug Lab registry until a
  replacement is accepted, Game Knowledge records, replay checkpoints).
  Vault notes generated from them are views and carry a "Generated view" banner
  and `generated: true` frontmatter. Regenerate them; do not edit them.
- Hand-written research and discoveries belong in the vault. A finding that
  becomes a decision or a verified fact is copied into the owning repository
  document or record with its evidence, and the vault note links to it.

## Legacy inventory

Source: the legacy workspace (formerly `../eonRS`, now retired; its code is in the
archived repository bundle, see the roadmap's legacy workspace retirement). On 2026-12-16 the registry
and all of its evidence were copied into the private research archive
(`research/buglab-archive-2026-12-16/` in the docs folder): an unmodified SQLite
copy, JSONL dumps of 611 records and 951 revisions, the schemas, 660 evidence files
(169 MB, including the session, save, checkpoint and BUG-0001 regression folders),
an id-to-path index and checksums. All 418 copies were byte-identical to their
sources; 400 match the hash the registry recorded, 18 never had one, none
mismatch. The archive no longer depends on the legacy workspace. It stays local:
it holds game screenshots, saves and derived traces.

| Component | Legacy location | Value | Decision |
| --- | --- | --- | --- |
| Record schema v1 (bug, status event, case, build, run, attempt, evidence, session, verification) | `tools/bug_lab/schemas.json` | Clean separation of report, case, build, attempt, evidence and verification; revision history | **Keep as the contract.** Reuse it for Launcher reports and Learn intake. Do not design a new schema. |
| Registry service | `tools/bug_lab/service.py` | Validation, revision history, status notes, evidence fingerprinting, required-evidence and verification gates | **Keep as a library.** Already accepted a native performance capture. Use it from scripts; no UI. |
| Build registry | `tools/bug_lab/build_registry.py` | Fingerprinted build identity and capabilities | **Adapt** to Git release artifacts (packaged boot hash, lift revision, settings, ordered mods). |
| Issue history and evidence | `.eonrs-buglab/` | 8 issues, 6 cases, 5 verifications with full status history; 418 evidence items | **Preserved** with all evidence in the private archive. Exported as historical notes linked to the archived files. All predate the native runtime. |
| Save validation | `tools/bug_lab/pkhex_provider.py` and helper | Checked the native `/main` save structure and checksums during save acceptance | **Keep.** Optional local tool for save-related reports. |
| Supervised runner, sessions, checkpoints, boot adapter | `runner.py`, `session.py`, `checkpoints.py`, `boot_adapter.py` | Drive the Zakuro boot supervisor | **Archive.** Superseded by native Play, replays and checkpoint verification. Keep the session and marker ideas. |
| Coverage and surface providers | `coverage_provider.py`, `surface_provider.py` | Scene coverage and surface trace capture for the old host | **Archive**; the scene-coverage queries live on in Game Knowledge. |
| Timing analysis | `tools/diagnostics/analyze_timing.py` | Underrun and modal-loop analysis | **Port the algorithm** to the native capture format when Learn needs it; its parser is Zakuro-specific. |
| Game Knowledge verification | `tools/game_knowledge/auto_verify.py`, `observation.py`, `scene_coverage.py` | Deterministic verification and review records | **Keep** under the existing Game Knowledge recovery item. |
| Studio research workspaces | `editor/studio/` Bug Lab, Evidence, Sessions, Build & Play, Game Knowledge, Progress Atlas views | Browsing for the above | **Retire after export.** Obsidian notes replace reading; scripts replace editing. |
| Studio content workspaces | `editor/studio/` World Atlas and Scenario Builder views, `tools/world_atlas/` | Map catalog and scenario authoring | **Carry forward** into the modding Studio. |

## Obsidian views

`scripts/export_obsidian_notes.py` writes read-only views into the vault's
`generated/` folder. Each subcommand writes through a staging folder and replaces
only a folder holding its own marker file of the same kind, so hand-written notes
are never removed.

```text
python scripts/export_obsidian_notes.py bug-lab <registry.sqlite3> <vault>/generated/bug-lab --evidence-index <archive>/evidence-index.csv --origin "<label>"
python scripts/export_obsidian_notes.py knowledge <vault>/generated/project-knowledge --doc docs/research/GAME_KNOWLEDGE.md --doc docs/ROADMAP.md --doc docs/PROJECT_STATE.md --records <records.json>
python scripts/export_obsidian_notes.py captures <work>/performance <vault>/generated/gameplay-reports
python scripts/export_obsidian_notes.py captures <work>/performance <vault>/generated/gameplay-reports --registry <work>/native-registry.sqlite3
```

| Input | Status | Output |
| --- | --- | --- |
| Bug Lab registry | **Operational.** Run on the archived legacy registry. | Known issues, verified findings, issue and case notes with links to archived evidence, packets for unresolved issues |
| Repository documents | **Operational.** | Copies with links between exported documents turned into vault links and other links named as repository paths |
| Game Knowledge records | **Operational** for the legacy record format that `eonrs-cli --records-path` reads. Run on the legacy records with an origin label, pending the import audit. | One note per authored record, one table per area file, counts for the 17,818 generated clone and thunk records |
| Native gameplay reports | **Operational** for existing capture exports and synthetic v2 intake. | One report per evidence digest with timing and settings. With `--registry`, completed identified captures produce build, run, attempt and evidence records. |
| Launcher problem reports | **Pending packaged v2 and automatic launch-to-intake validation.** | The bulk intake groups sustained slowdown under one case and retains separately captured evidence. Other problem reports remain open. |

Packets hold allowlisted fields only. Text that looks like a local path is replaced
with `<path>` and evidence is referenced by id and hash. Review a packet before
sharing it; free-text notes can still mention game details. Capture v2 records
the executable digest, a pseudonym derived from the profile's save path, and
the bridge's applied mod IDs in order. Capture v1 can still be rendered. It
lacks the identity required for automated intake. Mods are identified by ID,
so a mod edited in place needs an explicit content identity for comparison.

The writer uses the registry service and schema from archived legacy revision
`81c4739`. It creates a separate local native registry under the work root.
Every distinct completed capture keeps its own evidence record. Copies with
the same SHA-256 and repeated scans add no records. A slowdown lasting at
least two consecutive 60-VBlank blocks at 20 ms/VBlank or more after startup
matches an existing symptom from the opening investigation. The case records
the observation without inferring the scene or root cause. The `bug-lab`
export can render the resulting native case and sanitized packet.

For a Launcher build with automatic intake, set `EONRS_CAPTURE_INTAKE_SCRIPT`
to the local path of `scripts/export_obsidian_notes.py` before starting the
Launcher. This configuration uses Python on PATH and the adjacent
`scripts/bug_lab/` service. After an opt-in **Capture performance** session,
the Launcher closes the capture and invokes `ingest-capture` against
`<work>/native-registry.sqlite3`. Intake errors appear in the Launcher log,
and the original capture is available for retry and Obsidian export.

## Duplicate knowledge

- **Resolved 2026-12-16.** The legacy `docs/GAME_KNOWLEDGE.md` and the vault copy
  were reconciled into [GAME_KNOWLEDGE.md](../GAME_KNOWLEDGE.md), now the only
  authoritative version. The vault shows it as a generated note; the vault copy
  moved to `research/superseded/`. Script-level traces stay in the private
  `research/game-knowledge-evidence/` note it cites.
- The legacy `docs/ROADMAP.md` is superseded by this repository's roadmap. The
  vault shows this roadmap as a generated note only.

## Retirement gates for the Bug Lab application

1. Registry and all evidence archived independently of the legacy workspace,
   checksummed and exported (**done** 2026-12-16).
2. The Launcher can file a local report as a schema v1 record, and the
   exporter shows it (Learn).
3. Build registry adapted to Git release artifacts, and the performance
   evidence gate runs without Studio (Learn).
4. World Atlas and Scenario Builder carried into the modding Studio, or the
   owner declines them (Mod).
5. Owner approves retiring the Studio research workspaces and the supervised
   runner. Their code is preserved in the archived legacy repository bundle
   (`research/legacy-eonrs-archive-2026-12-16/` in the docs folder), so these gates
   no longer hold up retiring the legacy workspace itself.
