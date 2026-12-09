# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-08._

## Milestone

Step 10b: the boot passes Language Select and reaches the title scene. The real blocker
was a kernel bug: thread handles were never signalled on exit. Extdata, CRO unload and
two lifter-range fixes followed. See "Language Select to the title screen (Step 10b)"
in [translator.md](translator.md). Step 10 (HID input, framebuffer dumps, frd/boss
stubs) is described in the section before it.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`.

## Boot frontier

Measured on 2026-12-08 with `eonrs-boot --interp --max-blocks 20000000` (release),
with A pressed once a second from VBlank 180 (no input, or a single press, stays in
Language Select):

- **Stop:** block budget at 6.7 s emulated (402 VBlanks), in the title scene.
- **CROs:** `DllLangSelect` loaded, then unloaded after the second A press; then `DllSequence`, `DllBackGround`,
  `DllFieldDemo` and `DllTitle`. 114 threads created.
- **Unimplemented calls:** none reached.
- **Frames:** still black. PICA200 command lists are acknowledged, not rendered.
- The lifted (non-interp) build has not been re-measured since the lifter changes.

## Open problems

| Area | State | Next step |
|---|---|---|
| Title scene | Runs to the block budget, no failing call. Far fewer VBlanks per block than Language Select. | Raise the budget or profile hot functions; find what the title scene waits on before input matters. |
| Rendering | Command lists acknowledged, not rendered; frames dump black. | A PICA200 renderer, or at least enough of one to see the layout. Needed to read any screen. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `diff_vfp_50` | Fails with and without this step's changes: a reference-interpreter case (`DllBattle:0x0008C024`, trial 19) leaves its code range. The candidate set comes from `../oras-decomp`, which changed on 2026-12-08. | Find which new match added the case and whether the harness or the case is wrong. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
