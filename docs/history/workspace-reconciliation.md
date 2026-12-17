# Workspace and acceptance history

These records describe the builds and workspace state observed at the time. See [ROADMAP.md](../ROADMAP.md) for current acceptance gates.

## Workspace reconciliation

Evidence comes from the current source and launch paths, a read-only query of the legacy registry, and recorded play and replay results. This review launched neither runtime. “Operational” indicates an integrated path with recorded evidence for the stated scope. The Git working tree includes in-progress runtime changes, so a documented result applies to the build that produced it.

| Capability | Git project | Original workspace |
| --- | --- | --- |
| Player Launcher | **Current but incomplete.** WPF setup calls the Rust JSON bridge. Play checks the selected native executable before starting it. The private packaging lane includes a locally lifted boot executable. The public archive contains the Launcher, CLI and documentation. | **Legacy requiring adaptation.** `launcher/bridge.py` routes registered builds to `tools/build/boot-game.py --supervisor` and provides save import, export and backup operations. The readiness check still depends on a production executable before considering other builds. Recover selection and save lifecycle behavior through a supported launch contract. |
| Studio | **Missing or unverified.** The Launcher has opt-in replay tools. The Git tree has no equivalent Studio shell. Studio's long-term scope is mod creation, editing, preview and testing. | **Legacy requiring adaptation.** `editor/studio/` has WPF views and a Python bridge. Most workspaces (Bug Lab, Evidence, Sessions, Build & Play, Game Knowledge, Progress Atlas) serve research and will not be carried forward as Studio features. World Atlas and Scenario Builder are content tools to carry into the modding Studio. Studio was not launched in this review. |
| Build & Play | **Current but incomplete.** `cargo lift`, Play, Dev Launch and replay verification exist. Player readiness, artifact identity and a clean-install play cycle remain unverified. | **Legacy requiring adaptation.** `editor/studio/ViewModels/BuildPlayViewModel.cs`, `editor/studio/bridge.py`, and `tools/build/` capture the supervisor and build workflows. Legacy launch parameters and artifact layout need a compatibility boundary. |
| Mods and feature configuration | **Current but incomplete.** Launcher Play builds selected data and asset mods with the adjacent oras-modkit builder and mounts the result for that launch. GPU selection, initial window scale and borderless fullscreen reach boot. Profile directories isolate saves and mod state. Layout, filter, widescreen and code mods still need native integration. | **Legacy requiring adaptation.** The boot supervisor and Launcher bridge carry display options and user-folder configuration. The native initial window scale is a presentation setting. Legacy internal render scaling and widescreen hooks require separately verified native implementations. |
| Bug Lab | **Current but incomplete** as a record contract and export: `scripts/export_obsidian_notes.py` renders a registry as read-only vault notes. No standalone Bug Lab application is planned. Launcher report intake is a Learn item. | **Legacy, archived for recovery.** `tools/bug_lab/`, Studio and the build registry share a schema. The registry (8 issues, 6 cases, 29 builds, 41 sessions, 50 runs, 418 evidence records, 5 verifications) was preserved in the private research archive on 2026-12-16 and exported as historical notes. Keep the schema, service, build registry and save validator; archive the Zakuro session runner. See [Bug Lab recovery](../research/investigations/bug-lab-recovery.md). |
| Game Knowledge and Progress Atlas | **Current and operational** for function-boundary consumption by the lifter via `eonrs-atlas` and `eonrs-gen`. `eonrs-cli` reads authored records in the legacy format. [GAME_KNOWLEDGE.md](../research/GAME_KNOWLEDGE.md) is the authoritative summary, separating static, native, historical and outside evidence. The native Atlas loader verifies the 854 imported authored records. Human browsing uses generated vault notes, not a Studio explorer. | **Legacy and reusable.** `tools/game_knowledge/` has schemas, records, observation and verification code. `editor/studio/progress_atlas.py` exposes a browsing layer. Reconcile semantic records by title, version, module-relative identity and provenance before import. Keep the Git lifter's atlas authoritative for its inputs. |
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

## Early Launcher and mod acceptance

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

## Legacy workspace independence validation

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

Function-table follow-up: ORAS Decomp commit `dec6dec` split the old ARM row at `0x0016C410`. Its replacement row at `0x0016C414` has a four-byte body ending in a return, though the CSV range extends to `0x0016CCF4`. The missing target `0x0016C418` begins with an ARM stack-frame prologue and has no row. The lifter plans from body sizes and derives entries within lifted regions, which leaves the target outside the old coverage. A scratch table split at `0x0016C418` generated a 2,268-byte ARM function and a lifted call to that target. That extent uses the next known row as a provisional upper bound. The scratch release built and started the house replay but stopped at VBlank 1 on another unregistered target (`0x0012F098`). The VBlank 12700 player acceptance gate remains open. See [function table compatibility](../research/investigations/function-table-compatibility.md) for the branch witness and candidate executable-body extent.

