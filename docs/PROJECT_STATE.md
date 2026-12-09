# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-08._

## Milestone

Step 10 (HID input, framebuffer dumps, frd/boss offline stubs) is done; see "Thread 6
\"spin\", HID input, framebuffers (Step 10)" in [translator.md](translator.md). The
old thread 6 stop at `main:0x00132FC4` was not a wait: it is the SDK critical-section
Leave, called by the DSP/sound thread every audio frame, where the block budget ran out.
The real state was the main thread idling on Language Select (`DllLangSelect`) with no
input ever delivered.

New `eonrs-boot` flags: `--dump-frames N [--dump-every K] [--frames-dir DIR]` (PNGs to
`E:\Temp\eonRS\frames`), `--input-script FILE` (testing only).

## Boot frontier

Measured on 2026-12-08 with `eonrs-boot --interp --max-blocks 20000000 --input-script
<A held VBlanks 180-185> --dump-frames 200 --dump-every 30` (release build, 88 s):

- **Stop:** block budget; 113.4 s emulated, 6,805 VBlanks, all 5 live threads cycling.
- **Screen:** still Language Select (`DllLangSelect` is the only CRO after `static.crs`;
  no new CRO loads). The game reads the A press (pad reader `main:0x002E1DF8`, held,
  trigger and release in its copy at `0x08C47A24`), but no guest function runs a
  different number of times than without input. The same holds for D-pad, START, B, X
  and bottom-screen taps.
- **Frames:** one PNG, all black: both screens scan out RGB8 from VRAM (`0x1F300000`
  top, `0x1F000000` bottom), which only the initial clear fills (value 0) ever write.
  PICA200 command lists are not rendered, so nothing is drawn.
- **Unimplemented calls:** none reached. `frd:u` and `boss:U` are offline stubs
  (`stubbed`, logged).
- Lifted 200M-block run (before this step): same picture, 542.5 s emulated.

## Open problems

| Area | State | Next step |
|---|---|---|
| Language Select ignores input | Input reaches the game's pad copy; no code path changes. | Find the scene's state machine (main-side process driving `DllLangSelect`) and what it waits for before it reads the trigger: a fade/animation step, a GPU completion, or an async load. Watch its state field with `--watch-mem`. |
| Rendering | Command lists acknowledged, not rendered; frames dump black. | A PICA200 renderer, or at least enough of one to see the layout. Needed to read any screen. |
| Lift gaps | 27 untranslated sites, 26 failed records (`lift_gaps.csv`, `lift_failed_functions.csv` in the boot report). | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
