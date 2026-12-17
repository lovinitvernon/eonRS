# eonRS roadmap

The Git project owns active development, releases, and acceptance criteria and is the only active eonRS repository. The original eonRS workspace (formerly the sibling `../eonRS`) is being retired; its history, unique files and evidence are preserved in the private research archive, and nothing here may depend on it (see [Legacy workspace retirement](#legacy-workspace-retirement)). [PROJECT_STATE.md](PROJECT_STATE.md) tracks the current runtime frontier. [plan.md](plan.md) preserves the original recompiler design.

## Platform direction

The platform has four surfaces. No separate research or issue application is planned.

- **Player Launcher:** everyday play, settings, mods and problem reporting.
- **Mod Studio:** content creation, editing, previewing and testing.
- **Obsidian vault** (the private docs folder beside the repository): browsing research, issues, discoveries and project knowledge.
- **Automated scripts and structured records:** diagnostics, evidence processing, learning and regression verification.

This roadmap, [PROJECT_STATE.md](PROJECT_STATE.md) and [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md) stay authoritative. Structured records stay in their stores. The vault shows them as regenerated notes and keeps no second roadmap, status table or knowledge document. No new application or database is planned for research or issues. See [Bug Lab recovery](investigations/bug-lab-recovery.md) for the ownership rules, the legacy inventory and the exporter.

The milestones run in this order. Completing native Play comes first. Recovering existing functionality comes before new architecture. Alongside them, **retiring the legacy workspace is a completion objective**: no milestone is complete while a build, runtime, extraction or tooling path still needs that workspace.

| Milestone | Goal | Sections below |
| --- | --- | --- |
| **Play** | A player installs, plays, saves and relaunches through the Launcher | Play and Mod acceptance, integration orders 1 and 3 |
| **Mod** | Data and asset mods work per profile, and the Mod Studio returns to content creation and testing | Play and Mod acceptance, Mod and Studio, integration order 2 |
| **Learn** | Opt-in evidence becomes local reports on the existing Bug Lab record contract, visible in the vault | Learn acceptance, integration order 4 |
| **Improve** | Verified comparisons, regression budgets and retained outcomes feed fixes and releases | Improve, integration order 5 |

## Workspace reconciliation

Evidence comes from the current source and launch paths, a read-only query of the legacy registry, and recorded play and replay results. This review launched neither runtime. “Operational” indicates an integrated path with recorded evidence for the stated scope. The Git working tree includes in-progress runtime changes, so a documented result applies to the build that produced it.

| Capability | Git project | Original workspace |
| --- | --- | --- |
| Player Launcher | **Current but incomplete.** WPF setup calls the Rust JSON bridge. Play checks the selected native executable before starting it. The private packaging lane includes a locally lifted boot executable. The public archive contains the Launcher, CLI and documentation. | **Legacy requiring adaptation.** `launcher/bridge.py` routes registered builds to `tools/build/boot-game.py --supervisor` and provides save import, export and backup operations. The readiness check still depends on a production executable before considering other builds. Recover selection and save lifecycle behavior through a supported launch contract. |
| Studio | **Missing or unverified.** The Launcher has opt-in replay tools. The Git tree has no equivalent Studio shell. Studio's long-term scope is mod creation, editing, preview and testing. | **Legacy requiring adaptation.** `editor/studio/` has WPF views and a Python bridge. Most workspaces (Bug Lab, Evidence, Sessions, Build & Play, Game Knowledge, Progress Atlas) serve research and will not be carried forward as Studio features. World Atlas and Scenario Builder are content tools to carry into the modding Studio. Studio was not launched in this review. |
| Build & Play | **Current but incomplete.** `cargo lift`, Play, Dev Launch and replay verification exist. Player readiness, artifact identity and a clean-install play cycle remain unverified. | **Legacy requiring adaptation.** `editor/studio/ViewModels/BuildPlayViewModel.cs`, `editor/studio/bridge.py`, and `tools/build/` capture the supervisor and build workflows. Legacy launch parameters and artifact layout need a compatibility boundary. |
| Mods and feature configuration | **Current but incomplete.** Launcher Play builds selected data and asset mods with the adjacent oras-modkit builder and mounts the result for that launch. GPU selection, initial window scale and borderless fullscreen reach boot. Profile directories isolate saves and mod state. Layout, filter, widescreen and code mods still need native integration. | **Legacy requiring adaptation.** The boot supervisor and Launcher bridge carry display options and user-folder configuration. The native initial window scale is a presentation setting. Legacy internal render scaling and widescreen hooks require separately verified native implementations. |
| Bug Lab | **Current but incomplete** as a record contract and export: `scripts/export_obsidian_notes.py` renders a registry as read-only vault notes. No standalone Bug Lab application is planned. Launcher report intake is a Learn item. | **Legacy, archived for recovery.** `tools/bug_lab/`, Studio and the build registry share a schema. The registry (8 issues, 6 cases, 29 builds, 41 sessions, 50 runs, 418 evidence records, 5 verifications) was preserved in the private research archive on 2026-12-16 and exported as historical notes. Keep the schema, service, build registry and save validator; archive the Zakuro session runner. See [Bug Lab recovery](investigations/bug-lab-recovery.md). |
| Game Knowledge and Progress Atlas | **Current and operational** for function-boundary consumption by the lifter via `eonrs-atlas` and `eonrs-gen`. `eonrs-cli` reads authored records in the legacy format. [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md) is the authoritative summary, separating static, native, historical and outside evidence. The records themselves are not yet imported. Human browsing uses generated vault notes, not a Studio explorer. | **Legacy and reusable.** `tools/game_knowledge/` has schemas, records, observation and verification code. `editor/studio/progress_atlas.py` exposes a browsing layer. Reconcile semantic records by title, version, module-relative identity and provenance before import. Keep the Git lifter's atlas authoritative for its inputs. |
| World Atlas | **Missing or unverified.** No tracked World Atlas extractor or browser was identified. | **Legacy and reusable.** `tools/world_atlas/` has format readers, an extractor and tests. Studio has summary, map and location routes. Validate a versioned export from configured inputs before consuming it in Git. |
| Game SDK | **Missing or unverified** for a supported gameplay-facing SDK. Git runtime services and per-title data provide implementation foundations. | **Legacy requiring adaptation.** `recomp/alpha_sapphire/sdk/` and `tools/experiments/native_override/` contain typed guest interfaces and probes. Recover evidence-backed layout knowledge. Old native hooks depend on their host, guest interface and build. |
| Runtime instrumentation | **Current and operational** for opt-in replays and checkpoint verification, with recorded results in project state. Frame profiling and bounded HLE, GX and draw tracing have boot CLI entry points. Player consent, retention and report intake are **current but incomplete**. | **Legacy and reusable.** `tools/diagnostics/analyze_timing.py`, the boot supervisor and Bug Lab runners define timing analysis and evidence capture. Reuse algorithms after checking event semantics, units and build identity. |
| Graphics enhancements | **Current and operational** within the documented PICA software and opt-in GPU replay scenes. Broader rendering coverage and everyday presentation, including widescreen, remain **current but incomplete**. | **Legacy requiring adaptation.** The unified display build has recorded field and battle widescreen, high-resolution correction and window behavior. The implementation is tied to its native frontend and SDK. Recover scenes, expected behavior and comparisons before considering runtime-specific changes. |
| Research and learning automation | **Current and operational** for scripted replays, checkpoint verification and differential analysis at their documented scope. Deterministic report triage and observation-to-knowledge review are **missing or unverified**. | **Legacy and reusable.** Timing analysis, Progress Atlas batch workflows and Game Knowledge verification modules have source and tests. Their active scheduling, currency of the data and integration with current instrumentation remain unverified. |
| Playable builds and releases | **Current but incomplete.** Documented owned-runtime play reaches the first battle, with curated replays through that point. The release packaging does not contain the lifted boot binary. Fresh launch, save persistence, relaunch and rollback remain acceptance gates. | **Legacy requiring adaptation.** The historically recommended experimental display build has a registry record and the recorded executable exists. The legacy releases directory also has an alpha archive and checksum. These observations establish artifact presence. Fingerprint, dependency, save safety, archive contents and present-day play remain unverified. |

Legacy references include the old workspace's `docs/PROJECT_STATE.md`, `CODEMAP.md`, `BUG_LAB.md`, `GAME_KNOWLEDGE.md`, `WORLD_ATLAS.md` and `RELEASING.md`, now read from the archived repository bundle. Use their observations as historical evidence. The old project roadmap is **superseded** as a statement of Git project priorities.

### Dependencies and instruction conflicts

- The tracked native code and build paths reviewed contain no direct reference to the original workspace. The local Cargo configuration had no literal reference to that root, and the checked work, data, lift, target and ORAS path variables were unset in the review shell. Generated metadata, installed profiles and an independent cold build remain unverified.
- Native lift input discovery points to user-configured paths or the separate `oras-decomp` checkout. The sibling `../docs/research` path in the Git agent instructions supplies research briefs. Neither path refers to the original eonRS workspace.
- Legacy instructions describe the Zakuro supervisor, Studio workflow and experimental promotion lanes. Use the Git project's `AGENTS.md` and `PROJECT.md` for development. The saved readiness patch targeted the legacy Launcher and should stay with the historical implementation.
- The old design plan's translator status and the README's implied shared-font requirement were stale. The plan is marked historical and the README reflects the optional font. The Step 12 renderer entry in project state describes the state at that step. Step 13 documents the subsequent opt-in GPU integration.

## Completion checklist

Play implementation now resolves the native executable without an implicit Cargo build,
reports a missing build separately from missing prepared data, and applies saved
window scale and borderless fullscreen. The release script offers a private
`-LocalPlayer` lane that requires a non-dev windowed build with current lifted code.
The public release lane continues distributing the Launcher and CLI. Layout, filtering,
widescreen, packaged gameplay, and build recovery still need acceptance.
The WPF Release build and the focused window-feature boot tests passed. CLI checks
rejected an invalid scale and a build without lifted code. These checks do not run
the packaged game or the opt-in gameplay replays.

The workspace test run reached `eonrs-diff/tests/diff_thumb_50.rs` and stopped
because the available atlas exposes 1,178 Thumb entries and the test pins 1,191.
That result predates the current expectation of 1,178. The new workspace run
exhausted memory while building alongside the unrestricted package build.
The single-job workspace retry had reached lifted shard compilation when
desktop verification stopped. Its final result remains pending.
The Launcher changes leave the atlas inputs and test intact. Native Play now has
a separate, locked save snapshot per profile. Snapshot replacement runs on clean
exit. Profiles used for acceptance should have their own `EONRS_PLAYER_PROFILE`
and explicit prepared-data path. A real save and relaunch remain acceptance gates.
The snapshot test passed round-trip, overwrite, concurrent-open and corrupt-file
checks. From outside both repositories, the published Launcher with its adjacent
CLI recognized the prepared title and showed **Native build required** when the
boot executable was omitted. A second isolated install with an older boot
executable rejected Play with an incompatible-build explanation. The CLI also returned specific missing-input
messages. The optimized package build initially exhausted memory during parallel
shard compilation, so validation is continuing with a single Cargo build job.

The single-job build produced the private archive. Its ZIP checksum, four
payload checksums and lifted executable compatibility check passed after
extraction outside both repositories. The packaged boot reached the language
screen in borderless fullscreen with host audio muted. Its report recorded
598 VBlanks and RTX 3060 Vulkan rendering, and normal window close wrote an
isolated save snapshot. The audio-enabled path hit Windows status
`0xC0000008` in both Launcher Play and a direct software-rendered test.
**Mute Audio** exposes the existing runtime mute flag for isolated retries.
The rebuilt package passed the same checksum and build checks. Its Launcher
reached the game in a verified 1× window with Mute Audio enabled. Reopening a
snapshot written after stopping at language selection displayed a game-reported
SD Card corruption warning. The trace shows successful opens and reads of
`SaveData:/main`; this proves the snapshot was loaded and does not establish a
valid in-game save. The snapshot and trace are isolated from the owner's data.
The next comparison is a completed in-game save versus an early setup exit.
Checking archive commit calls can distinguish a partial initialization from a
completed write. Comparing recorded reopen reads to the snapshot can test the
file I/O path. If both match, inspect guest validation and secure-value state.
Audio-enabled Play and fresh extraction of user-supplied game containers also
remain acceptance gates.

The final private package with the mute setting was re-extracted and verified.
A second isolated profile ran the packaged house replay past VBlank 13,600.
The session is positioned for an explicit in-game save and clean close.
The owner acceptance step is to reopen that same profile through packaged Play
and check whether the game offers Continue with the saved trainer and location.
Keep the early-exit snapshot separate from that comparison. The everyday install
and mod milestone remain gated on the Play acceptance results.

The explicit in-game save produced successful `/main` writes followed by a
successful `ControlArchive` response, then a clean window exit. Relaunching a
copy through packaged Play still displayed the SD Card corruption warning.
The original and relaunched snapshot hashes matched after closing. This rules
out a snapshot rewrite during the reload and keeps guest save validation open.

The legacy Bug Lab validator accepted the isolated `/main` structure and
checksums and rejected a deliberately altered scratch copy. The reload trace
identified a short reply to `GetThisSaveDataSecureValue` after successful file
reads. The native runtime now returns the documented five-word response and
persists values set by the guest in the existing snapshot. IPC and snapshot
regressions passed. The secure-value correction alone left the warning in place.
The next trace showed that the runtime discarded ExtData directory creation
and returned an empty listing on reload. With directory persistence and
enumeration implemented, the owner confirmed the copied save loaded. The
successful diagnostic copy used directory entries recovered from the legacy
implementation. A fresh save, clean exit and reload using only guest-created
directories remains the end-to-end acceptance check. See [translator.md](translator.md).

The owner subsequently confirmed the isolated save, clean exit and relaunch.
The original snapshot's recorded checksum still matches. The save-capable player
was staged outside the source trees and passed the adjacent boot compatibility
and prepared-title checks. The install uses the existing profile locations.
The environment denied writes to the proposed permanent install root and the
Desktop. Audio-enabled managed launch and extraction from the owner's
original containers remain unverified.

Native boot now accepts prebuilt LayeredFS RomFS overlays with
`--romfs-overlay`. The existing oras-modkit examples for Ember text and
Torchic data produced three RomFS files and zero code patches. The locally
available older builder required scratch copies of the manifests with the newer
`type` key omitted. Launcher-managed enabling and legacy native graphics hooks
remain separate acceptance items.

Mod acceptance evidence: unmodified, mounted, and disabled runs stopped at
VBlank 560. The mounted run logged 145 successful overlay-backed reads across
all three built files. Omitting the flag restored the baseline HLE trace
byte-for-byte, and the original RomFS hashes matched before and after. Retain
the baseline, overlay and disabled boot reports under the separate mod
acceptance work directory. Reproduce with the same prepared title and
oras-modkit examples, `--stop-at-vblank 560 --render-from-vblank 561`, and a
separate `--out` directory per run. The runtime library test also checks
replacement, new files, base fallback and original-file preservation.

The Launcher now sends enabled mods from the current profile to the bridge,
which stages the selected folders or ZIPs in saved precedence and invokes the
adjacent oras-modkit builder. Play mounts the returned overlay for that session.
An isolated profile regression selected first one conflict winner and then the
other, disabled both, and verified the resulting bytes and null overlay.
The rebuilt player candidate read all three files from the Launcher-built
Ember/Torchic overlay (145 guest reads). A read-only text check decoded move
52 as Ember in the prepared original and Cinder in the mounted replacement.
The staging regression checks that manifest and content in the installed
mods stay intact.

The Thumb atlas differential now follows the verified oras-decomp inventory.
Comparing `152fa68` with `1296a3e` shows 17 Thumb starts removed, all listed in
`excluded_starts.txt`, and four added, all listed in `discovered_starts.txt`
or `extra_starts.txt`. The current CSV matches those keys. The 1,178 rows
account for 542 lifted Thumb entries, 634 ARM corrections and two data
corrections. The 50-case differential passed with this inventory.

The current working player remains separate from the mod candidate. The
candidate has an isolated test launcher and the permanent-install procedure
is in the README. Desktop access remains blocked in the managed session.
Original base and update container paths were absent from the player settings.
The visual regression used a one-line language-screen test mod for English
game text file 103, line 4. The same bridge used by Launcher Play produced
the overlay. Two release-candidate boots with the mod enabled and disabled
rendered 13 paired frames. The first matched, and the remaining 12 differed in
the language-prompt strip, with the original text archive hash unchanged.
The owner confirmed the packaged Launcher test worked after reopening it
with the isolated visual-mod profile and an explicit mods folder. The everyday
Launcher continues to default to `%LOCALAPPDATA%\eonRS\mods`. Fresh extraction
and audio-enabled gameplay were still unverified at that point.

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
- [x] Reconcile the legacy and vault Game Knowledge copies into [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md) and show it, the roadmap, project state and Game Knowledge records in the vault with `export_obsidian_notes.py knowledge`.
- [x] Export Launcher performance captures as gameplay-report notes with `export_obsidian_notes.py captures`. Verified on a synthetic capture only.
- [ ] Complete controlled live first and repeat runs through overworld gameplay with audio enabled and muted.
- [ ] Automate performance evidence intake and matching on the Bug Lab record contract and establish machine-specific regression budgets. See [scene performance](investigations/scene-performance.md).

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
- [ ] Add build identity and the ordered mod list to the capture header, so
  gameplay reports can be compared and attached as evidence.
- [ ] Re-run the `captures` export on a real Launcher capture and check the
  report against the investigation's own interval analysis.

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
- [ ] Port the AMX bytecode analysis onto `eonrs-atlas` once the renderer
  branch's uncommitted work is committed. See
  [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md#amx-script-bytecode).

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
- [x] **Bug Lab evidence archived independently.** Registry, history, schemas and all 418 evidence items, checksummed (see [Bug Lab recovery](investigations/bug-lab-recovery.md)).
- [x] **Game Knowledge reconciled.** [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md) is authoritative, and the 854 authored records are in `config/as-v1.4/knowledge/`, read by the native loader (`cargo test -p eonrs-atlas --test imported_records`). The record audit stays an Improve item.
- [x] **AMX pipeline preserved.** The bytecode archive's `recover.sh` rebuilds it from the archived bundle (39/39 files identical, 104 tests, 1 skipped). The port onto `eonrs-atlas` stays an Improve item.
- [x] **Dependencies removed.** No tracked code, build script, generated metadata, build output, installed binary, player setting or save refers to the workspace. oras-modkit's Atlas generator now reads this repository's records (its branch `chore/atlas-from-eonrs-git`); the bytecode recovery script reads the bundle.
- [x] **Independence check.** With the workspace renamed away: see the validation record below.
- [ ] **Owner approval to delete.** The workspace stays renamed, not deleted, until the owner approves.

**Validation record (2026-12-16).** The workspace and its worktree folder were renamed to `eonRS.retired-2026-12-16` and `eonRS.worktrees.retired-2026-12-16`; nothing recreated the old paths. With them gone:

| Check | Result |
| --- | --- |
| Lift (`cargo lift`) | Completed in under a minute from the prepared data and `oras-decomp`'s function table. |
| Build | `cargo build --release -p eonrs-boot -p eonrs-cli` recompiled the lifted shards and boot (about 7.5 min); the WPF Launcher Release build passed with 0 warnings. |
| Tests | `eonrs-atlas`, `eonrs-loader` (including `no_abs_paths`), `eonrs-mods` and `eonrs-cli`: 34 passed, 0 failed. |
| Install | `scripts/install-local-player.ps1` installed a checksum-verified player into a scratch folder. |
| Run | The scratch-installed `eonrs-boot` (player build, rendering) and a fresh lean build each played `replays/01-house.txt` to its VBlank 12700 stop: lifted, 0 lift failures, no unimplemented service call. The scratch-installed Launcher opened its window and closed cleanly. |
| Player data | The installed players, Launcher settings, saves and Save Sanctuary backups (29 files) were byte-identical before and after. No player mods were installed; the legacy `mods/` held only its README. |
| Recovery | The bundle restores the legacy tree with an identical index (477 files); the AMX recovery passes from the bundle; oras-modkit regenerates byte-identical output from this repository's records. |

Found during validation, not caused by the retirement: a lift from `oras-decomp`'s current function table (67,061 rows since its 14 December reclassification) builds, but boot stops at an unregistered call target (`main:0x0016C418`) before VBlank 12700. The working lift uses the 7 December table (`ea1a791`, 105,846 lifted functions). Until the lifter handles the reclassified table, lift with `ORAS_DECOMP_DIR` pointing at a copy of that table.

## Recovery and retirement checklist

- [x] **Identify superseded architecture.** The Git lifter, boot runner, HLE, PICA renderers and live window own native execution. The legacy Zakuro host build chain and historical owned-runtime prototypes have no production role in the Git roadmap. The existing Rust bridge and WPF Launcher own the player entry point.
- [x] **Identify archive-only experiments.** Preserve Zakuro snapshot/restore patches (`runtime/common/checkpoints/`), pinned frontend patches (`runtime/common/frontend/`), Azahar debugger adapters, early display candidates and host-specific native overrides in place. Retain their provenance, failure cases and acceptance scenes. The Git checkpoint path uses input replay and frame hashes. Emulator-only tools can remain optional research references.
- [ ] **Recover verified research and portable tools.** Audit `tools/game_knowledge/records/` and World Atlas outputs for source, version, evidence and licensing. Prioritize battle, overworld, rendering and UI records that resolve current questions. Treat legacy record labels as claims until their evidence is reviewed. Reuse World Atlas readers, deterministic batch state, registry and evidence schemas, and timing comparison logic behind small versioned inputs. The legacy timing parser is Zakuro-specific at ingestion. Port typed SDK layouts only where native code or replay evidence verifies the same guest structure.
- [ ] **Account for player features and mods.** Inventory owner-approved installed manifests and translate compatible data and asset mods to the Git format. The original `mods/` directory listed only its README and placeholder during this review, so installed mod parity is unverified. Track save import/export and backups, display scale/layout/filter, field and battle widescreen, fullscreen/window behavior and per-profile configuration as explicit acceptance items. Recover save validation, conflict handling and expected behavior before writing replacements.
- [ ] **Prove independence from the original workspace.** The reviewed tracked native paths show no required Zakuro, emulator or original eonRS checkout dependency. A fresh native lift does require configured game inputs and `oras-decomp`'s `functions.csv`. The differential harness has its own optional reference inputs. Audit local path values and generated metadata without recording private paths, then exercise prepare, lift, build, package, play, mod, replay and report from a clean location using explicit authorized inputs. Verify that no step loads an executable, schema, registry, cache or save from the historical tree.
- [ ] **Recover Bug Lab without the application.** The registry, schemas, history and all evidence are archived independently of the legacy workspace, checksummed and exported (2026-12-16). Remaining: adapt the build registry to Git release artifacts, route Launcher reports into schema v1 records, carry World Atlas and Scenario Builder into the modding Studio or have the owner decline them, then ask the owner to approve retiring the Studio research workspaces and the Zakuro session runner. See the retirement gates in [Bug Lab recovery](investigations/bug-lab-recovery.md).
- [x] **Resolve duplicate knowledge documents.** [GAME_KNOWLEDGE.md](GAME_KNOWLEDGE.md) replaces the legacy and vault copies. The vault copy moved to its superseded folder; script-level traces stay in the private evidence note it cites.
- [ ] **Preserve diagnostics and archive the remainder.** Bug Lab evidence is already archived with checksums outside both workspaces (see [Bug Lab recovery](investigations/bug-lab-recovery.md)). After migration of selected records, document archive location, contents, provenance, access restrictions, and known omissions. Preserve evidence identifiers or a reversible mapping. Keep private saves, proprietary data and generated artifacts out of Git and external packets.
- [ ] **Obtain explicit owner approval for retirement.** Tracked under [Legacy workspace retirement](#legacy-workspace-retirement).
