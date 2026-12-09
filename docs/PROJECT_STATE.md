# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-08._

## Milestone

Step 9 (real system shared font, full RomFS, linear heap base) is done, along with the
GSP command queue and DSP bring-up work. The boot debugging loop is now fast enough for
HLE work:
- `eonrs-boot --interp` runs the game without shards;
- `eonrs-boot --compare` checks the lifter against the reference interpreter;
- `cargo lift` makes the shard build incremental.
See "Build workflow and fast boot debugging" in [translator.md](translator.md).

## Boot frontier

Measured on 2026-12-08 with `eonrs-boot` (lifted, default budget of 200,000,000 blocks,
42 minutes wall time in a dev build):

- **Stop:** block budget exhausted in guest thread 6. The next block is `main:0x00132FC4`,
  which the runner flags as a probable spin loop. Why the thread loops there is not
  investigated yet.
- **Progress:**
  - 42,235,929 guest calls (2,581 distinct functions) and 752,947 HLE calls;
  - 7 guest threads and 2 CROs mapped by `ldr:ro`;
  - 542.5 s of emulated time (32,552 VBlanks);
  - GX command lists, fills and display transfers run every frame; the DSP component
    is loaded with firmware on.
- **First unimplemented service call:** `frd:u` command `0x0032`, from `main:0x0011BBC8`.
  The run continues past it.
- **Lift coverage:** 78,382 entries attempted (74,085 atlas records plus derived entries),
  78,356 lifted, 26 failed; 27 untranslated instruction sites, none inside a function
  that ran.

The same boot with `--max-blocks 2000000`:
- lifted: same stop as `--compare`, next block `0x0015F8DC`;
- `--compare`: 202,866 calls compared, no divergence; 27 skipped because a thread switch
  happened inside the call;
- `--interp`: reaches the same first unimplemented call. It stops elsewhere
  (`0x003016F8`) because the interpreter counts blocks differently.

## Open problems

| Area | State | Next step |
|---|---|---|
| Spin loop at `main:0x00132FC4` (thread 6) | Observed at the 200M-block budget; cause unknown. | Find what the loop waits on (`--watch-mem`, `--trace-hle` around it). |
| `frd:u` `0x0032` | Not implemented; logged and skipped. | Check the command against the research brief / Azahar, then implement. |
| Rendering | GX command lists and transfers are acknowledged without rendering. | Out of scope until boot reaches gameplay. |
| Lift gaps | 27 untranslated sites, 26 failed records (`lift_gaps.csv`, `lift_failed_functions.csv` in the boot report). | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The end of "System font and full RomFS (Step 9)" in `translator.md` gives the boot
  frontier as of that step (stop after the first DSP calls). The frontier above
  replaces it.
