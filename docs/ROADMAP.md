# eonRS roadmap

The Git project owns active development, releases, and acceptance criteria and is the only active eonRS repository. The original eonRS workspace (formerly the sibling `../eonRS`) is retired. Its history, unique files and evidence are preserved in the private research archive, and nothing here may depend on it (see [Legacy workspace retirement](#legacy-workspace-retirement)). [PROJECT_STATE.md](PROJECT_STATE.md) tracks the current runtime frontier. [plan.md](history/plan.md) preserves the original recompiler design.

## Platform direction

The platform has five surfaces.

- **Player Launcher:** everyday play, settings, mods and problem reporting.
- **ModKit:** mod creation tools, formats, APIs and packaging.
- **Mod Studio:** content creation, editing, previewing and testing.
- **Obsidian vault** (the private docs folder beside the repository): browsing research, issues, discoveries and project knowledge.
- **Automated scripts and structured records:** diagnostics, evidence processing, learning and regression verification.

This roadmap owns acceptance and priorities. [PROJECT_STATE.md](PROJECT_STATE.md) summarizes runtime status, and [GAME_KNOWLEDGE.md](research/GAME_KNOWLEDGE.md) summarizes verified game knowledge. Structured records stay in their stores. The vault shows them as regenerated notes and keeps no second roadmap, status table or knowledge document. No new application or database is planned for research or issues. See [Bug Lab recovery](research/investigations/bug-lab-recovery.md) for the ownership rules, the legacy inventory and the exporter.

The milestones run in this order. Completing native Play comes first. Recovering existing functionality comes before new architecture. Alongside them, **retiring the legacy workspace is a completion objective**: no milestone is complete while a build, runtime, extraction or tooling path still needs that workspace.

| Milestone | Goal | Sections below |
| --- | --- | --- |
| **Play** | A player installs, plays, saves and relaunches through the Launcher | Play and Mod acceptance, integration orders 1 and 3 |
| **Mod** | Data and asset mods work per profile, and the Mod Studio returns to content creation and testing | Play and Mod acceptance, Mod and Studio, integration order 2 |
| **Learn** | Opt-in evidence becomes local reports on the existing Bug Lab record contract, visible in the vault | Learn acceptance, integration order 4 |
| **Improve** | Verified comparisons, regression budgets and retained outcomes feed fixes and releases | Improve, integration order 5 |

## Completion checklist

### Acceptance handoff

| Area | Recorded evidence | Open gate |
| --- | --- | --- |
| Play | The corrected Alpha Sapphire table passed the isolated software-rendered VBlank 12700 replay. Earlier packages passed isolated save/relaunch and fresh extraction. The corrected windowed release built on 2026-12-17 and ran at full speed with audio to VBlank 961. Packaged Launcher Play then ran on an isolated copy of the owner's profile and stopped at VBlank 2731, idle at the title, when the attract movie started; see the Play and Mod acceptance list. | Find where lifted and `--interp` runs of the attract movie's first frame diverge (they fault at different reads since the codec's subroutine returns are handled). Validate packaged Launcher Play, audible music and effects, and audio/video cadence. Complete permanent installation and update/rollback acceptance separately from the working player. |
| Mod | Earlier packaged play and isolated profile reload validated the RomFS overlay and saved mod order. | Repeat enabled/disabled overlay and profile persistence checks on the corrected windowed build. Legacy display and code-mod gates remain open. |
| Renderer | Corrected-lift scenes (2026-12-17): overworld 12.9, warm opening 20.8, battle 22.0 ms/VBlank; battle's render time is mostly CPU vertex shading (7.3) and triangle setup (5.8). The shader interpreter is 14% faster with identical outputs (2026-12-18): battle 20.7 ms/VBlank, vertex 6.4; triangle setup is now the larger target, and half of it (2.9 of 5.7 ms) is opening batches (2026-12-18), mostly (1.2 ms) reading render targets back from the GPU when a later draw samples them; sampling those surfaces on the GPU is the next target. The known-good package completed an overworld and battle baseline. Opening worker comparisons and the remaining-list spike are recorded in the scene investigation. | Compare worker counts in overworld and battle with isolated outputs. Confirm rendering correctness and live pacing before changing defaults. |
| Learn | Two opt-in packaged sessions (2026-12-17) were ingested automatically after exit with build, profile and mod identity, grouped under the known slowdown, and a session stop is now filed as its own known issue. The Launcher now files a capture without setup (the local-player package ships the intake under `learn\`), and `scripts/owner.ps1 automate|review|learn|update` runs the automation, shows what it found, refreshes the vault and installs a new build beside the current one. | Regression budgets; Launcher-side problem reports. |
| Improve | Archived AMX coverage and Cycle 11 callsite witness lookup are available. | Reconcile native symbols and remaining evidence streams into the existing Atlas and Game Knowledge. Establish regression budgets. The workspace test gate passed on 2026-12-17 (150 tests). |

Manual entry points are in the [README](../README.md), [scene replay and capture
guide](research/investigations/scene-performance.md#replay-and-player-captures), and
[evidence export guide](research/investigations/bug-lab-recovery.md).

Earlier implementation and validation are recorded in the [workspace and acceptance history](history/workspace-reconciliation.md).

### Play and Mod acceptance

- [x] **Fresh extraction.** The packaged Launcher bridge prepared the configured
  base and update containers in a fresh directory. It verified Alpha Sapphire
  v1.4, extracted 145 CRO modules and 655 RomFS files (1,872,204,164 bytes),
  and indexed 782 originals. The packaged runtime booted that extraction to
  the requested VBlank 560.
- [x] **Persistent profile settings and mods.** An isolated two-process check
  used the Launcher settings store and packaged bridge to write and reload
  window scale, screen layout, mute, mods folder, enabled mod and mod order.
  The owner's earlier packaged visual mod test covers the in-game result.
- [ ] **Permanent installation.** A private archive built with the prior
  validated Rust binaries included the installer and passed its archive
  checksum and installed build check. Refusal to overwrite an existing
  destination passed in a writable isolated install. The managed
  process was denied directory promotion in redirected Local AppData.
  Final installation and shortcut verification require the owner's Windows
  session.
  The rebuilt private lifted archive passed its external SHA-256 check,
  payload verification and the installed `--check-player-build` check.
  The managed installer reached staging and Windows denied the directory
  move at promotion, so the permanent install and shortcut still require
  the owner's session.
  Private packages now include `Install-eonRS.cmd` for File Explorer. Run it
  from an extracted archive with PowerShell 7 installed. If the default
  installation exists, the installer selects a sibling identified by the
  package manifest. The earlier executable and shortcut are available for
  rollback. Use the new folder's `Play-eonRS.cmd` to try the candidate.
- [x] **Installer and update data preservation, isolated.** Two installs
  passed the native build check. SHA-256 comparisons before and after the
  second install matched for the original installation, save, Launcher
  settings, mod file and recovery fixture. An explicit attempt to reuse the
  original destination was refused. A corrupt boot payload was rejected by
  the checksum check before promotion. Permanent shortcut verification
  remains part of the installation gate.
- [ ] **Packaged Launcher Play, isolated (2026-12-17).** The private local-player
  archive built from the corrected lift (with the owner's installed mod builder)
  installed into an isolated folder and passed `--check-player-build`. The packaged
  Launcher ran on a copy of the owner's profile (`EONRS_PLAYER_PROFILE`, separate work
  folder); the owner's 14 profile files and both installations were byte-identical
  afterwards. Left idle at the title, the game starts its attract movie at VBlank
  ~2700. Its decoder thread called `0x001BB000`, a function the table missed (fixed in
  oras-decomp `3b486ff`), then `0x001BDA48`, reached by a computed jump (the boot
  runner now interprets such targets instead of stopping). It then faults in DllTitle
  after three unimplemented `y2r:u` requests (`0x002B`, `0x000D`, `0x000F`); the
  interpreter reaches the same fault, and the owner's installed build stops at the
  same frame. The `y2r:u` service is now implemented (`hle::y2r`: all 45 commands from
  3dbrew, conversion into guest memory, transfer end event), and those requests no
  longer appear as unimplemented. The fault is unchanged and is not a y2r one. The movie
  codec at `0x001BC6E4` calls each macroblock routine with `add lr, pc, #0; bx r4`. The
  lifter (`codegen.rs`, non-link `Bx`) and the interpreter (`interp.rs`) both treat that
  `bx` as a tail call. When the routine returns to `0x001BC88C`, the host leaves
  `0x001BC6E4` without running its loop or its `pop {r4-fp, ip, lr}`. Its caller
  `0x001D69CC` then reads `[r4 + 0x18]` with the codec's `r4 = 1` (the read at `0x19`).
  That idiom (also `add lr, pc, #K` before a computed `add pc` or a conditional branch,
  returning past the jump) is now a call in the lifter and the interpreter
  (`eonrs_cpu::idiom`, `b9b5f47`). Lifted code that reaches an unresolved in-range jump
  resumes in the interpreter, and the fallback takes the caller's mode. The codec now runs
  through its first frame's macroblocks and faults reading `0x00000080`. The pure
  interpreter stops at the same read with the same registers and screen hash, so the
  lifted path agrees with it; strict-target mode still stops at the first unregistered
  target. That read is an instruction fetch: the decoder thread (96) returns through
  `lr = 0x80` (2026-12-18; the stop report now names the faulting thread and its
  registers, `7c42734`, `6ddde73`). An instruction trail shows the decoder's call of its
  macroblock routine at `0x001BB1F8` from the loop at `0x001BC7E0` coming back early,
  with `sp` 16 bytes low and a subroutine's registers: the codec calls its own
  subroutines by setting LR and jumping, and a `pop {pc}` / `bx lr` to such a return
  point is taken for the whole function's return. The interpreter now follows those out
  of a fallback span in the same frame (`5ba06b7`). The lifter and the interpreter now take
  a `pop {.., pc}` / `ldr pc, [sp]` to an address in the function other than the caller's
  return address as a local jump, and `--interp` follows out-of-span returns as well
  (2026-12-18, with regression tests; rustc needs `RUST_MIN_STACK`, set in
  `.cargo/config.toml`, for the larger lifted functions). The decoder now calls its
  macroblock routine 969 times (386 before) and the read of `0x80` is gone, but the first
  frame still faults, and the two modes now disagree: lifted reads `0x209C4820` (lr
  `0x001BCFEC`), `--interp` reads `0x40` (lr `0x00132100`). Remaining: that divergence,
  then the attract movie, normal Play and an audible check.
- [ ] **Audio-enabled gameplay.** The existing release executable opened the
  default 48 kHz stereo stream and exited with Windows status `0xC0000008`
  during a windowed check. Three candidate mechanisms have distinct checks.
  Endpoint setup would fail before the stream-open line. An invalid WASAPI
  worker handle can fail with host silence alone, so test endpoint open,
  playback and teardown independently of the game. A guest audio or live
  window interaction would require the full run, so compare muted and
  unmuted sessions from the same build and verify non-silent callback output.
  A standalone silence probe reproduced `0xC0000008` with upstream CPAL
  0.15.3 and exited successfully with the vendored thread-handle correction.
  This isolates the Windows failure from guest audio decoding. A rebuilt
  interpreter-mode GPU window with the correction opened the 48 kHz stream,
  reached VBlank 961, reported 3,270 DSP audio frames and closed with exit
  code 0. The opt-in interpreter audio regression independently counted
  3,022,953 non-silent host frames and shut down cleanly.
  The fresh lifted archive uses the vendored correction, as verified by the
  release dependency record. The Launcher process started from an isolated
  installation with audio enabled and a copy of the test save. Desktop
  control stopped before normal Play could be exercised. Audible music and
  effects through packaged Play remain open.

Compatible legacy enhancements are tracked individually and do not gate Learn.

- [x] Window scale and borderless startup applied in isolated Launcher Play.
- [x] Side-by-side layout reached VBlank 583 in a muted GPU window on the fresh
  extraction and closed normally. Its report recorded 1,981 DSP audio frames.
- [x] F11 toggled borderless fullscreen and restored the original bounds on
  the second press.
- [x] Data overlays passed the owner's packaged visual mod test.
- [ ] Top-only and bottom-only layout and touch acceptance. Both layouts
  reached the deliberate VBlank 580 stop on the previous lifted build.
  Visual framing and touch interaction still need an acceptance check.
- [ ] Display filtering and high-resolution correction.
- [ ] Field and battle widescreen scene acceptance. The original workspace
  retains the reference captures and timing evidence.

### Mod and Studio

Studio returns to its original purpose: creating, editing, previewing and
testing mods. Research browsing, issue tracking and evidence review are not
Studio features. They use generated vault notes and scripts. Studio work starts
after the Play gates above. It reuses the Git mod manager, the oras-modkit
builder and the native `--romfs-overlay` path rather than a new pipeline.

- [ ] Inventory the legacy Studio content tools (World Atlas, Scenario Builder)
  and `tools/world_atlas/`. Decide with the owner which to carry forward.
- [ ] Define the minimal Studio loop: open a mod, edit data or text, build the
  overlay, and launch an isolated preview profile with that mod enabled.
- [ ] Reuse the enabled/disabled frame comparison from mod acceptance as
  Studio's mod test.

### Learn acceptance

- [x] Add opt-in native performance evidence collection and reusable replay timing windows for the title and opening.
- [x] Verify the packaged Launcher capture end to end with an isolated profile and verify that the existing Bug Lab evidence gate accepts the resulting capture.
- [x] Preserve the legacy Bug Lab registry, schemas and all 418 evidence items in the private research archive, independent of the legacy workspace and checksummed, and render issues, cases, verified findings and packets as vault notes linked to the archived evidence with `scripts/export_obsidian_notes.py bug-lab`.
- [x] Reconcile the legacy and vault Game Knowledge copies into [GAME_KNOWLEDGE.md](research/GAME_KNOWLEDGE.md) and show it, the roadmap, project state and Game Knowledge records in the vault with `export_obsidian_notes.py knowledge`.
- [x] Export Launcher performance captures as gameplay-report notes with `export_obsidian_notes.py captures`. Verified on synthetic evidence and a real packaged Launcher capture.
- [x] Re-run the live opening and title with audio enabled on a fresh pipeline cache and both audio modes on a warm cache.
- [x] Measure warm opening command traversal, draw encoding, GPU submission and texture read-back. Compare existing renderer worker counts on the known-good lifted package.
- [ ] Reproduce the lifted remaining-list spike with the new counters and validate any renderer default change across opening, title and overworld.
- [ ] Extend controlled live replay through overworld gameplay and measure audio-to-video offset.
- [x] Add bulk intake on the existing Bug Lab record contract. The capture export command ingests identified sessions, deduplicates by evidence SHA-256 and groups repeated sustained guest slowdown under a single issue. Verified with distinct, duplicate, incomplete and re-ingested synthetic captures.
- [x] Validate automatic v2 intake after opt-in play with the packaged Launcher. Two isolated packaged sessions (2026-12-17) were ingested by the post-exit hook into the work-folder registry with boot SHA-256, profile pseudonym and ordered mods, and both matched the known slowdown case. A session that ends in a runtime stop is now filed as a stability bug and case keyed by stop kind and location; repeating an ingest adds nothing. The configurable post-exit hook and single-capture registry command are implemented. A synthetic v2 capture imported twice produced one evidence record and one known slowdown case. The scratch win-x64 Launcher opened, but desktop control was denied before starting the capture. Establish machine-specific regression budgets. See [scene performance](research/investigations/scene-performance.md).

Start player-facing Learn integration after Play stability is verified.
Reuse the legacy Bug Lab build, case, evidence and verification contracts
through scripts, the native replay checkpoint verifier, and Game Knowledge
review records. Do not rebuild a Bug Lab application or Studio workspace.

- [ ] Capture bounded native session evidence with explicit opt-in.
- [ ] File or detect a local issue from the Launcher as a schema v1 record.
  Deduplicate equivalent observations while retaining distinct evidence and
  link matches to existing cases.
- [ ] Run supported checkpoint regressions using isolated profiles and retain
  the build, settings and mod identity alongside each result.
- [ ] Produce a sanitized packet for unresolved cases using allowlisted
  fields. Exclude local paths, raw inputs, saves and game assets. The exporter
  already writes packets for registry issues; Launcher reports still need to
  reach the registry.
- [ ] Record reviewed findings and verified solutions with stable case and
  evidence references so later sessions can recognize them locally. Export
  them to the vault as generated notes.
- [x] Add the boot executable SHA-256, profile pseudonym and applied mod order to the v2 capture header. The Launcher builds successfully. Live validation remains in the package gate above.
- [x] Export a real Launcher capture into the private vault. The smoke capture
  contains 311 presentation and 15 profiler records and ends at VBlank 312.
  Opening and title use the separate scene replay evidence.

Initial known-problem records can cite the ExtData directory fix and the
WASAPI startup failure described above. ExtData matching should distinguish
the load warning from the secure-value response using
`extdata_root_lists_guest_created_directory_once` and
`this_save_secure_value_replies_with_full_ipc_shape`. The audio startup
record can cite `host_audio_stream_starts_and_closes` for endpoint lifecycle
and `game_audio_reaches_the_host_stream` for non-silent callback frames.
Use native replay verification where checkpoint input is available.

### Improve

Improve turns retained evidence into fixes and release decisions. It starts
once Learn produces comparable records.

- [ ] Compare matched scenes and build configurations deterministically,
  beginning with timing and rendering, and keep the comparison with the case.
- [ ] Port the legacy timing analysis algorithm to the native capture format.
- [ ] Gate releases on the regression budgets and checkpoint replays above.
- [ ] Keep the vault views current by re-running the exporter after record
  or document changes. A finding becomes authoritative only in the owning
  record or repository document.
- [ ] Audit and import the legacy Game Knowledge records against
  `oras-decomp`'s function inventory, keyed by guest address, then point the
  `knowledge` export at the imported copy and drop its legacy origin label.
- [x] Recover the AMX pipeline from the independently preserved archive and import its corpus and Cycle 11 key-coverage summaries into `eonrs-atlas`. Verified 39 source files against the archive and ran 104 tests (103 passed, one skipped). `eonrs-cli amx-coverage-report --evidence-dir <archive>/evidence` reads the archived reports.
- [ ] Continue AMX migration. The Atlas CLI can query archived Cycle 11 witnesses by unit and instruction offset with archive/member identity, native addresses, and original confidence fields. Native symbol reconciliation is done (2026-12-17): `scripts/import_amx_natives.py` records all 558 Cycle 10 native handlers, each a DllField function start in oras-decomp's table. All 6,849 Cycle 11 call-site witnesses agree with those records (11 natives through the engine function code.bin `0x004E3870`). The remaining evidence streams (Cycle 10 semantics and structures, Cycle 11 recovered structures) are open. See [GAME_KNOWLEDGE.md](research/GAME_KNOWLEDGE.md#amx-script-bytecode).

| Order | Integration | Acceptance evidence | Dependency or blocker |
| --- | --- | --- | --- |
| 1 | **Establish one native Player Launcher acceptance path.** Wire readiness to the selected native artifact and prepared title, with a clear setup path when either is missing. Make native save persistence and release installation part of the same milestone. | Isolated save, clean exit, relaunch and fresh extraction passed. The packaged boot reached VBlank 560 on the fresh extraction. | Permanent installation and Desktop shortcut require the owner's Windows session. Audio-enabled windowed gameplay is open. |
| 2 | Make settings and mod selections effective per build. Reuse the Git mod manager and implement a reversible data or asset overlay for a supported runtime. Persist player settings and ordered mods in the profile. | Bridge precedence, native overlay reads, enabled/disabled frame comparison and unchanged originals verified. Packaged mod play and isolated profile reload passed. | Legacy graphics adaptation remains pending. Code mods need a separate supported dispatch mechanism. |
| 3 | Verify safe updates and recovery using the Git release workflow, with legacy manifests and fingerprint verification as references. | A failed update leaves the last known-good build launchable. Rollback preserves saves and restores compatible settings. | Needs the supported build identity and profile boundaries from steps 1 and 2. |
| 4 | Connect opt-in Launcher evidence to one intake on the existing Bug Lab record contract. Adapt the case and evidence schema where it fits. Scripts handle investigation and the vault shows generated notes. Studio is not an investigation surface. | A consenting player can file a local report with build identity and bounded diagnostic summaries. Repeated equivalent observations match a known issue while retaining distinct evidence. Default play records no report payload. | Needs comparable build, settings and mod identity. Decide which legacy evidence records can be referenced under the current schema. |
| 5 | Automate comparison and retain verified outcomes. Reuse replay checkpoints, timing analysis and relevant atlas schemas. | Compare matched scenes and build configurations deterministically, beginning with timing and rendering. Retain provenance, comparison results and review decisions. Export sanitized packets without paths, saves, game assets, disassembly or raw input. | Needs validated instrumentation and stable identifiers. Observations stay provisional until reviewed. Fixes require tests and explicit release acceptance. |

## Legacy workspace retirement

**Objective.** `eonRS-Git` is the only active eonRS repository, and the original workspace can be deleted without losing history, evidence, research, saves or a working path. Retirement does not require every historical feature to be reimplemented: a useful but unfinished capability may instead be archived independently with recovery instructions. The private archive is `research/legacy-eonrs-archive-2026-12-16/` in the docs folder beside the repository; its README lists the contents, what was left out and why, restore steps and where each legacy capability now lives.

Retirement gates (2026-12-16):

- [x] **History preserved.** The legacy repository had no remote. A `git bundle --all` (399 refs, 835 commits, including agent checkpoint refs) restores every ref identically.
- [x] **Unique files preserved.** Every untracked or ignored file of the workspace and its worktree folder is in the archive manifest: 6,132 unique files (6.0 GB) copied and checksummed, plus duplicates, rebuildable output and unmodified downloads recorded with their reason. Legacy build executables and `librecomp.a`, which need the retired toolchain to rebuild, were kept. Nested clones with local edits or commits are kept as patches or bundles.
- [x] **Bug Lab evidence archived independently.** Registry, history, schemas and all 418 evidence items, checksummed (see [Bug Lab recovery](research/investigations/bug-lab-recovery.md)).
- [x] **Game Knowledge reconciled.** [GAME_KNOWLEDGE.md](research/GAME_KNOWLEDGE.md) is authoritative, and the 854 authored records are in `config/as-v1.4/knowledge/`, read by the native loader (`cargo test -p eonrs-atlas --test imported_records`). The record audit stays an Improve item.
- [x] **AMX pipeline preserved.** The bytecode archive's `recover.sh` rebuilds it from the archived bundle (39/39 files identical, 104 tests, 1 skipped). The port onto `eonrs-atlas` stays an Improve item.
- [x] **Dependencies removed.** No tracked code, build script, generated metadata, build output, installed binary, player setting or save refers to the workspace. oras-modkit's Atlas generator now reads this repository's records (ModKit local `main`, commit `15dc4a3`); the bytecode recovery script reads the bundle.
- [x] **Independence check.** With the workspace renamed away: see the linked validation record.
- [ ] **Owner approval to delete.** The workspace stays renamed, not deleted, until the owner approves.

See the [independence validation record](history/workspace-reconciliation.md#legacy-workspace-independence-validation).

- [x] Compare the December 7 and current tables, batch-review all 11 missing dispatch destinations, and add the ORAS Decomp `lift_compat.py` preflight. The inventory review verified 15 of 16 starts. A targeted walk resolved the exit at `0x0012F9B8` for the held start at `0x0012F348`.
- [x] Accept the regenerated Alpha Sapphire table in the isolated native house replay. The compatibility preflight reported zero formerly covered ARM destinations needing review. The software-rendered release lifted all 96,168 attempted functions and reached VBlank 12700 with a multicolour top screen.
- [ ] Validate the corrected lift in the windowed Launcher before promoting it. On 2026-12-17 crates.io resolved and the Thumb atlas corrections were regenerated against oras-decomp's F6 table (637 rows; `0x00310030` is now a 12-byte ARM correction), which cleared the `eonrs-diff` stale-correction stop. `cargo test --workspace` passed 150 tests. A fresh lift (95,282 functions, 16 shards) and `cargo build --release -p eonrs-boot --features window` succeeded. A windowed `--gpu` run with audio enabled lifted all 95,282 attempted functions with 0 failures. It opened the 48 kHz stereo stream and held 59.6–59.7 fps at 99–100% speed to the deliberate stop at VBlank 961, with 3,270 DSP audio frames. Remaining: packaged Launcher Play and an audible check in the owner's session.

The packaged GPU replay reconfirmed opening slowdown on a repeat launch.
See [scene performance](research/investigations/scene-performance.md) for the measured
intervals. Live presentation and audio synchronization remain separate acceptance checks.

## Recovery and retirement checklist

- [x] **Identify superseded architecture.** The Git lifter, boot runner, HLE, PICA renderers and live window own native execution. The legacy Zakuro host build chain and historical owned-runtime prototypes have no production role in the Git roadmap. The existing Rust bridge and WPF Launcher own the player entry point.
- [x] **Identify archive-only experiments.** Preserve Zakuro snapshot/restore patches (`runtime/common/checkpoints/`), pinned frontend patches (`runtime/common/frontend/`), Azahar debugger adapters, early display candidates and host-specific native overrides in place. Retain their provenance, failure cases and acceptance scenes. The Git checkpoint path uses input replay and frame hashes. Emulator-only tools can remain optional research references.
- [ ] **Recover verified research and portable tools.** Audit `tools/game_knowledge/records/` and World Atlas outputs for source, version, evidence and licensing. Prioritize battle, overworld, rendering and UI records that resolve current questions. Treat legacy record labels as claims until their evidence is reviewed. Reuse World Atlas readers, deterministic batch state, registry and evidence schemas, and timing comparison logic behind small versioned inputs. The legacy timing parser is Zakuro-specific at ingestion. Port typed SDK layouts only where native code or replay evidence verifies the same guest structure.
- [ ] **Account for player features and mods.** Inventory owner-approved installed manifests and translate compatible data and asset mods to the Git format. The original `mods/` directory listed only its README and placeholder during this review, so installed mod parity is unverified. Track save import/export and backups, display scale/layout/filter, field and battle widescreen, fullscreen/window behavior and per-profile configuration as explicit acceptance items. Recover save validation, conflict handling and expected behavior before writing replacements.
- [ ] **Repeat end-to-end independence checks for the next release candidate.** The reviewed tracked native paths show no required Zakuro, emulator or original eonRS checkout dependency. A fresh native lift does require configured game inputs and `oras-decomp`'s `functions.csv`. The differential harness has its own optional reference inputs. Audit local path values and generated metadata without recording private paths, then exercise prepare, lift, build, package, play, mod, replay and report from a clean location using explicit authorized inputs. Verify that no step loads an executable, schema, registry, cache or save from the historical tree.
- [ ] **Recover Bug Lab without the application.** The registry, schemas, history and all evidence are archived independently of the legacy workspace, checksummed and exported (2026-12-16). Remaining: adapt the build registry to Git release artifacts, route Launcher reports into schema v1 records, carry World Atlas and Scenario Builder into the modding Studio or have the owner decline them, then ask the owner to approve retiring the Studio research workspaces and the Zakuro session runner. See the retirement gates in [Bug Lab recovery](research/investigations/bug-lab-recovery.md).
- [x] **Resolve duplicate knowledge documents.** [GAME_KNOWLEDGE.md](research/GAME_KNOWLEDGE.md) replaces the legacy and vault copies. The vault copy moved to its superseded folder; script-level traces stay in the private evidence note it cites.
- [ ] **Preserve diagnostics and archive the remainder.** Bug Lab evidence is already archived with checksums outside both workspaces (see [Bug Lab recovery](research/investigations/bug-lab-recovery.md)). After migration of selected records, document archive location, contents, provenance, access restrictions, and known omissions. Preserve evidence identifiers or a reversible mapping. Keep private saves, proprietary data and generated artifacts out of Git and external packets.
- [ ] **Obtain explicit owner approval for retirement.** Tracked under [Legacy workspace retirement](#legacy-workspace-retirement).
