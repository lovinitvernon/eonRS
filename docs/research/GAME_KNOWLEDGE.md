# Game Knowledge

What eonRS knows about Pokémon Alpha Sapphire v1.4 internals: functions, structures,
formats, resources and scripts, with the status and evidence behind each claim.
This file is the authoritative human-readable summary. Structured records are
authoritative for individual identities. The Obsidian vault shows a generated copy
of this file; edit it here.

It replaces two earlier copies, both now superseded (see
[Reconciliation record](#reconciliation-record)). Much of the evidence below was
gathered with the legacy runtimes. Each section says which kind it is:

- **Static**: checked against the game's own files or code. Valid for any runtime,
  including the native one, as long as the title and version match.
- **Native**: implemented or observed in this repository's runtime.
- **Historical**: observed with a legacy runtime (the Zakuro emulator host, the
  original-game emulator, or the earlier standalone owned runtime). Treat these
  as leads for the native runtime, not as native behaviour.
- **External**: a claim from an outside source, pending local verification.

"Legacy" below means the retired original eonRS workspace. Its full git history is
preserved as a bundle, and its unique untracked files as a checksummed copy, in the
private research archive beside the repository
(`research/legacy-eonrs-archive-2026-12-16/`). A "legacy `path`" is read from that
archive; its README explains how.

## Capabilities

| Capability | Status | Where |
| --- | --- | --- |
| Function boundaries and jump tables for the lifter | **Native, operational.** `eonrs-atlas` imports the atlas SQLite, authored records and jump tables; `eonrs-gen` lifts from them. The boundary inventory follows `oras-decomp`'s `functions.csv`. | `crates/eonrs-atlas`, `crates/eonrs-gen`, [ROADMAP](../ROADMAP.md) |
| Authored knowledge records | **Native store, audit pending.** The 854 authored records are in this repository at `config/as-v1.4/knowledge/`, unchanged from the legacy store. `eonrs-cli` coverage and jump-table commands read them with `--records-path`. The generated clone and thunk records stay in the private archive. | `config/as-v1.4/knowledge/`, [Records](#records) |
| Coverage analysis | **Native.** `eonrs-cli coverage-report` compares the atlas with the loaded game image. | `crates/eonrs-atlas/src/coverage.rs` |
| Replay checkpoints and differential tests | **Native.** Input replays with frame-hash checkpoints and `eonrs-diff` lift-versus-interpreter tests. | [dev-play.md](../player/dev-play.md), `crates/eonrs-diff` |
| Python knowledge service (index, search, assess, Progress Atlas classifier, battle-session view) | **Historical.** Reads the legacy recompiler's COFF archive and Bug Lab sessions. Not ported, and it will not be restored as a second store. | legacy `tools/game_knowledge/` |
| World Atlas map catalog | **Historical, reusable.** Bounded GARC/LZ readers and a generated local catalog. Recovery candidate for the modding Studio. | legacy `tools/world_atlas/` |
| Studio knowledge browsers | **Historical.** Replaced by generated vault notes. | legacy `editor/studio/` |
| AMX script bytecode analysis | **Archive-backed Atlas queries and native handler records.** Corpus summaries and Cycle 11 witnesses are available through the Atlas CLI. All 558 Cycle 10 native handlers are Game Knowledge records reconciled with oras-decomp's DllField table. Broader evidence migration remains open. | [AMX script bytecode](#amx-script-bytecode) |
| Live field observation | **Not implemented.** A version-1 evidence contract exists; no producer. | [Observation contract](#observation-contract) |

## Statuses

Records use one status each. The native `VerificationStatus` enum reads the same names.

- `EXTERNAL_REFERENCE`: a sourced outside assertion.
- `MAPPED`: an exact address or identity match in a fingerprinted local artifact. It
  does not verify the outside name or signature.
- `STATIC_VERIFIED`: independently checked local static evidence.
- `RUNTIME_VERIFIED`: a recorded runtime observation. **In the legacy records this
  always means a legacy runtime**, usually the Zakuro host or the original-game
  emulator. Re-observe natively before relying on it.
- `CONFLICTING`: inconsistent evidence, kept unresolved on purpose.
- `UNRESOLVED`: insufficient evidence or missing prerequisites.

Static and runtime verification need fingerprinted local evidence. A fingerprint
preserves what was checked; it does not prove the interpretation.

Guest virtual addresses, module-relative offsets, relocated guest addresses and host
addresses are different spaces. Module code is identified by module and relative
offset; a relocated address needs a known load base. Host addresses are never knowledge.

## Records

The legacy record set (schema version 1) holds 18,672 records:

| File | Records | Content |
| --- | ---: | --- |
| `records.json` | 26 | Hand-authored functions, structures, formats and subsystems |
| `records/auto_clones.json` | 17,406 | Clone propagation from verified functions (17,392 static, 14 legacy runtime) |
| `records/auto_thunks.json` | 412 | Trivial thunks |
| `records/{core,ui,renderer,overworld,pokemon,battle,system,dev_test_cros,small_cros}.json` | 828 | Per-area function records, mostly `STATIC_VERIFIED`, 70 `MAPPED`, 7 legacy runtime |

Each record carries a stable id, game and version, address space and owner,
provenance (repository, revision, file, location, licence), status, uncertainty and
verification evidence. `MAPPED` records also name a symbol from the legacy
generator (`f_<address>` for main code, `mNNN_f_<offset>` for modules) and that
archive's SHA-256. The native lifter names functions differently, so **the guest
address, not the legacy symbol, is the identity to carry forward.**

**Imported 2026-12-16.** `records.json`, `records.schema.json` and the nine area files
(854 records) were copied from legacy commit `cd234cf` into
`config/as-v1.4/knowledge/`, which is now the only maintained copy. The one change: 41
evidence descriptions named files by the legacy workspace's absolute path, and that prefix
was removed, leaving the workspace-relative path the `reference` fields already use.
`cargo test -p eonrs-atlas --test imported_records` checks that the native loader reads it.
The two generated files (`auto_clones.json`, `auto_thunks.json`, 17,818 records, 40 MB)
are not tracked here. They were produced by the legacy clone propagation and stay with
the full record set in the private archive's `game-knowledge-records/` folder.

The import keeps each record's legacy status and evidence. Evidence paths such as
`.cache/game-knowledge/research/evidence/…` point into the legacy workspace; read them
from the archive's `workspace/eonRS/` copy. Auditing each record against
`oras-decomp`'s function inventory and its evidence, by title, version and
module-relative identity, is still open ([ROADMAP](../ROADMAP.md), Improve). Until then,
treat every record as a claim with its recorded status.

## Static knowledge

### Main-module mappings

Five outside main-module claims match legacy generated symbols exactly and are
`MAPPED`, not semantically verified: change map `0x003D6258`, load map data
`0x003D9BD4`, get map tile `0x00403DAC`, set default position `0x004040E4`, load
world layout `0x004072A4`. The legacy module table matched `DllField.cro` to module
29. Player movement, player commands and zone updates remain `UNRESOLVED`: their
outside addresses fall in a shared module region whose owner and load base are not
established. Player, map-manager and warp structure fields remain `EXTERNAL_REFERENCE`.

### Field manager candidate

Local code reads and writes a candidate singleton slot at guest `0x0062F7C4`, reads a
halfword at `+0xF0` through the getter's `+0x48` pointer, and registers the root slot
before later initialization. This is partial access evidence. It does not establish a
safe map-manager pointer, field lifetime, map-id validity or the full field width.
`structure.field.game-manager` stays `UNRESOLVED`.

### Camera and projection

- `function.camera.frustum-matrix-builder` at `0x002DB6F4` builds a 64-byte
  perspective-form matrix from six float inputs (`r0` output, `s0`–`s5` inputs at the
  observed sites). Static evidence covers the builder operations only, not which
  camera it serves. Its `RUNTIME_VERIFIED` status is legacy.
- An outside report gives the shared stereo path `0x00377C10` → `0x002DC0E0` →
  `0x002DB6F4`, with the base update through `0x00315FBC` and `0x0030A8E8`. The direct
  stereo calls were checked locally. Further static evidence in the same record:
  perspective parameter reads at `0x0030A8E8`, display-index selection at
  `0x0046CD68`, a camera-upload cache at `0x002F4348`. None of this shows which camera
  reaches a presented frame.
- `structure.field.process-vtable-candidate`: `DllField` relocation evidence at
  module-relative `0x1072DC`. Static status covers the relocations, not the class.
- `structure.battle.process-vtable-candidate`: `DllBattle` at relative `0xE55D0`.
- Camera resources: an outside report found 483 camera-animation resources with FOV
  and transform tracks and no aspect-ratio tracks; authored aspects include 1.5,
  1.666667 and 1.67. Different scenes use different cameras and passes. Camera
  movement, FOV animation, switching and address reuse must not be collapsed into one
  permanently active camera.

### Encounter transition resources

Archive `a/2/3/3` (id 233, labelled encounter effects by two outside sources) has ten
entries in the Alpha Sapphire base and no update override. Entry 3 holds
`poke_01.bclyt` and `poke_01_kusa02.bclan`: a 400×240 root and two centred 400×240
picture panes with animated opacity, identity texture SRT, full UVs, authored clamp
and linear filtering, and vertex-colour tracks for panes `0` and `2` (no texture-SRT
track). Its BCLIM is an 8×8 L4 image of zero bytes, decoded by Sango as uniform black.
`DllField` setup at relative `0x29B64` passes archive id 233 and a table-derived
value (table at relative `0xF3F88`). This does not identify the leaf artwork, the
grey-background producer or the effective blending.

### Texture and material formats

CLYT materials describe texture maps, SRT matrices and coordinate generators
separately, and the CLYT clamp encoding is not a GPU wrap register value
([CLYT](https://3dbrew.org/wiki/CLYT_format), [CLAN](https://3dbrew.org/wiki/CLAN_format)).
The [GPU texture registers](https://docs.mikage.app/GPU/Internal_Registers/#gpureg_texuniti_param)
distinguish edge clamp, border clamp, repeat and mirror, nearest and linear filters
and projected textures. CGFX texture information is a separate format
([CGFX](https://www.3dbrew.org/wiki/CGFX)). Do not treat an editor preview as the
game's material implementation. The native PICA renderers should be checked against
these registers directly; see [PROJECT_STATE.md](../PROJECT_STATE.md).

### Item records and the Bag

- `a/1/9/7` in the base holds 776 item records of 36 bytes (no update override).
  English names are in `a/0/7/3` file 116 (776 lines) and are identical in base and update.
- Code at `0x004D3C84` (v1.4 update) reads a 16-bit value at record `+8`, takes bits
  7–10 as the pocket and bit 5 as a flag. Outside sources name them
  `overworld_pocket` and `is_key_item`. 148 records have pocket 4, 79 of them with bit 5.
- The Bag's English category labels are `a/0/7/3` file 163; line 4 is `KEY ITEMS`.
  `DllBag+0xCC90` selects the label line from a five-entry table (pocket 4 → line 4).
  The Bag layouts are in base `a/0/6/1` file 0 (`bag_item_lower`, `bag_lower`,
  `bag_upper`). What loads them is not established.
- Static script traces find 41 distinct pocket-4 item ids requested by authored
  `ItemAdd` calls across map-local and shared scripts, including the Lilycove
  Meteorite path through `GlobalCall(9820)` and shared script 11. These are authored
  conditional requests, not proof of normal-play availability. The per-site trace,
  operand recovery and the full list stay in the private evidence note
  `research/game-knowledge-evidence/amx-and-item-traces.md` beside the repository.
- The trigger matcher at `0x004D8B84` compares a work value against the trigger
  record; `DllField+0x8A344` passes the selector to the script scheduler. The script
  descriptor at `0x00587A74` maps ids 9820–9829 to shared script 11. Game Sync
  deliveries are read through `0x004EA798` and written by `0x00464848`, which accepts
  ids 1–775 without checking the pocket.
- An outside address `0x004A3D3C` for this logic is from Pokémon X/Y, not Alpha Sapphire.

### AMX script bytecode

The base `a/0/2/9` archive holds 85 compact-AMX shared scripts; all 536 map packs in
`a/0/1/3` hold AMX event tails and map-local scripts. Offline analysis of the 87
expected AS v1.4 units decoded all of them (139,171 instructions), round-tripped
them, and reproduced byte-identical results across runs. Script and native names come
from pinned Sango Studio metadata (`EXTERNAL_REFERENCE`); arguments, branches and
record fields were checked against local bytes. 29 sites share one unresolved
control-register write (`sctrl 4`), the next verification target.

Status: the tooling (13 analysis modules and their tests) is recovered in the private
`research/bytecode-archive/` beside the repository and rebuilds with its `recover.sh`.
It was never landed in either eonRS repository. The owner approved porting it onto
`crates/eonrs-atlas` with one research queue and reviewed-definition store, no restored
Python knowledge store, and Sango Studio kept as an external pinned checkout (GPL).
The Atlas reader can query Cycle 11 key witnesses by script unit and decimal
instruction offset.

**Native handlers (2026-12-17).** `scripts/import_amx_natives.py` writes Cycle 10's
558 registrar bindings as `config/as-v1.4/knowledge/records/amx_natives.json`: 556
`MAPPED` (verified registrar path, conditional install) and 2 `CONFLICTING` (two
`GetKeyCont` handlers for one hash, kept apart). Every handler offset is a DllField
function start in oras-decomp's table, an independent check of the registration
research; 117 of the handlers are already matched there. Rerun the script after a
table change. The script also joins Cycle 11's 6,849 per-call-site witnesses (script
unit and offset, 11 natives such as `MdlSetDirDisp` and `TalkMdlSetEye`): every
witness's wrapper is the handler its hash names, and the one engine function they all
call, code.bin `0x004E3870`, is a table start (unmatched, 144 bytes). Those 11 records
carry the counts; the witnesses' key meaning is still unverified.

```text
eonrs-cli amx-coverage-report --evidence-dir <archive>/evidence --unit shared:0 --offset 516
```

The result includes the manifest's archive fingerprint and member identity,
alongside the DllField wrapper file offsets and main-image guest addresses, operand classification,
and conditional wrapper-selection flag. For this callsite the witness is
parameter-dependent and the semantic key meaning is unverified. The query reads
the preserved evidence directly. Native symbol reconciliation and migration of
other evidence streams remain open.

### Map catalog

The legacy World Atlas indexed 536 settings rows and map packs, 228 area records, 356
place names, 832 signs, 2,904 character placements, 911 warps and 361 triggers. GARC
tables, ranges and supported layouts were checked against the input bytes. Archive
roles, the place-name to map-id crosswalk and warp destinations remain
`EXTERNAL_REFERENCE`. Coordinate frames are kept separate; no map/zone equivalence or
safe-spawn rule is established.

## Historical observations

Kept because they narrow later native work. None is a native observation.

- **Widescreen prototype (Zakuro host).** Projection override gated by the field and
  battle process candidates. One native-host battle observer matched the guarded
  process and chain, but its computed camera differed from the builder's sampled
  camera pointers; the battle camera's eye-pointer words read zero in eight samples.
  Later draw and builder samples shared two camera values in both aspect modes.
  Ownership, lifetimes and pass classification stay unresolved. Details: legacy
  `docs/investigations/WIDESCREEN_PROTOTYPE.md`, `WIDESCREEN_PROJECTION_PHASE2.md`,
  `WIDESCREEN_NATIVE_PHASE3.md`.
- **Encounter transition observer.** In copied-save replays in both aspect modes, an
  observer saw object index 0 and table value 3 at the `DllField` setup, and a
  400×240 root with children `0`, `2`, `6`, `4` at pane matrix update `0x0032224C`,
  matching entry 3. The transparent gradient's cause (BUG-0003) remains a hypothesis.
- **Original-game emulator.** An execution stop and single step at guest `0x0014E380`
  (legacy `docs/investigations/ORIGINAL_GAME_DEBUGGING.md`). The field-context
  candidate keeps this separately from its static evidence.
- **Zakuro renderer.** At Zakuro `14e5786904727f8438600741e6b74b65be5e9f42` the
  software border sampler and the Vulkan shader treat border clamp with linear
  filtering differently, and an outside report says single-level textures force
  minification to the magnification filter, ignoring bit 2 of register `0x83`. These
  are Zakuro leads, not native renderer facts; check the native samplers separately.
- **Legacy recompiler artifacts.** The Python index read the legacy production
  archive (SHA-256 `cd2c55ff632f146a4607daedef45a4571e8c0d9f6954e5f9bbb4bd2ce4f6b30e`):
  146 manifest modules, 74,085 function symbols, 48,816 internal relocations and
  23,939 import records with zero unresolved structural references. `static.crs` and
  `DllFieldEventSecretBaseOthersBasePc.cro` did not resolve through its parser.
- **Legacy bugs.** BUG-0001 to BUG-0005 and the owned-runtime intro stall are in the
  archived Bug Lab registry and its generated vault notes. See
  [Bug Lab recovery](investigations/bug-lab-recovery.md).

## Outside research leads

Pending local verification. Reports supplied by the owner are kept in the owner's
private Drive and are not linked here.

- **Resource-driven camera architecture report** and **battle projection dataflow
  report**: camera resource counts above, NintendoWare camera and updater structures
  and a separate top-display draw path. Broader structure and module claims are unchecked.
- **Environmental shadows and material report** (2026-12-03, for BUG-0002): proposes
  that `a/1/3/6` entry 94 mesh 7 is a baked shadow ribbon (64×64 ETC1A4, repeat wrap,
  alpha edge at 170/255) and that two tree meshes are binary-alpha cut-outs with
  colour bleed; reports no UV1/UV2 in 1,311 battle-background meshes versus UV1 in 40
  of 717 sampled overworld meshes; describes depth-writing vegetation followed by
  priority-sorted translucent terrain. Preserve authored assets and default rendering;
  any smoothing is a separate opt-in enhancement after verification.
- **ORAS community resource index** (Omega Ruby, author and licence unknown; private
  copy SHA-256 `e8a4cebc7159bc43e8736fd5df661df69f6620ed0e49e1acf8744d95d955c5cc`, not
  for redistribution) and a community GARC spreadsheet. Names are Omega Ruby leads;
  matching Alpha Sapphire counts or signatures do not verify names or roles. Local
  checks: `a/0/0/3` 139 files (entries 3, 7, 8 CGFX; 0, 1 BCH); `a/0/6/2` 8 files;
  `a/0/3/9` 857 and `a/0/4/0` 431 files; `a/0/2/1` 544 files where the spreadsheet
  says 545; `a/0/3/2`, `a/0/3/4`, `a/0/5/9`, `a/0/6/0` 1,030, 976, 6 and 8 files;
  `a/0/0/5` 51 files.

## Recovered ORAS UI converter

A privately preserved archive of historical Omega Ruby UI conversion experiments
(outside both repositories) records partial BCLYT and XML CLYT parsers, PSD export,
an HTML UV and animation experiment, and quarantined BCLIM/LZ11 decoders of GPL or
uncertain provenance. Known defects include a wrong `lyt1` dimension offset (`+8`
instead of `+12`) in the binary path, partial `wnd1` nine-slice support, missing
material state and global texture-name matching. Nothing from it is reusable code.
For the modding Studio, keep a loss-aware native layout representation as the
editable source, treat PSD only as optional interchange, and implement any BCLIM
decoder clean-room after a licence review.

## Sources and licensing

Outside sources are evidence of claims, not dependencies. Nothing was copied.

- Sango Plugin [`fef1e11`](https://github.com/David-Darras/sango-plugin/tree/fef1e1132f6b06b4bf4a40d1ca0948d2fb748bf4)
  (GPL-3.0-or-later): 855 files, 485 headers, 512 address macros, 177 enum classes and
  353 native struct or class declarations. Address and structure leads only.
- Sango Studio [`aacd2c4`](https://github.com/David-Darras/sango-studio/tree/aacd2c4c1968a36de91bc06fbbb2347a9fac4b84)
  (no licence file found): 412 files; 919 script native descriptors (918 unique
  names), 50 value lists, 211 opcode rows; 399 layouts in 111 archives; 721 species,
  191 abilities, 775 items, 621 moves. Its opcode and native-table generators are not
  in the snapshot. Do not copy or redistribute its code.
- PKHeX.Core 26.10.18: optional local save validation (used during native save
  acceptance). Its `SAV6AO` is a save-format reference, not a live structure.
- SPICA `82acbd6` is named by an outside report as an Unlicense BCH/material
  reference; verify the revision and licence before any reuse.

What is not yet captured from those sources: camera and projection catalogues,
model, texture and animation formats, native UI layouts, and species, move and
trainer catalogues. No conversion between save, map, event, runtime and viewport
coordinates is established anywhere.

## Observation contract

The legacy version-1 observation schema (`tools/game_knowledge/observation.schema.json`)
defines evidence for a future read-only, version-gated field-presence and map-id
observation: game and version, executable and archive fingerprints, dependency
revision, monotonic sequence, availability, nullable field and map state, loaded
module and guest base, knowledge references, validation outcome and unavailability
reason. No host addresses. It is a structural contract only; no producer exists.
A native producer belongs behind an opt-in flag (AGENTS.md, probe discipline) and
would attach its output as evidence on the Bug Lab record contract.

## Reconciliation record

2026-12-16. Two copies existed and both are superseded:

- legacy eonRS `docs/GAME_KNOWLEDGE.md` (1,001 lines), the Python-era document;
- the Obsidian vault copy, which was the legacy text plus one section on offline
  bytecode analysis that existed nowhere else.

Changes made here: capabilities split into static, native, historical and outside;
legacy symbol names replaced by guest addresses as the identity; links to legacy-only
files given as plain paths; private machine paths and private Drive links removed;
legacy `RUNTIME_VERIFIED` qualified; the bytecode section summarised with its landing
status. Verbatim script traces and the bytecode section are kept privately in
`research/game-knowledge-evidence/amx-and-item-traces.md` beside the repository. The
vault copy moved to `research/superseded/`. Legacy text not carried over (CLI usage
of the Python service, Studio browsing, the battle-session command) describes tools
that are historical; read it from the archived legacy repository (see the archive README).
