# ORAS Decomp function table compatibility

The first reported fault on the updated Alpha Sapphire v1.4 table is an
unregistered native call to `main:0x0016C418` during the house replay.

## Boundary evidence

ORAS Decomp revision `dec6dec` shortened the old row at `0x0016C410`
and added a four-byte return at `0x0016C414`. The latter row retains a
range end of `0x0016CCF4` while its body ends at `0x0016C418`.
The lifter works from body lengths, leaving the target uncovered.

- The ARM branch at `0x00153B58` targets `0x0016C418`.
- The target begins with an ARM stack-frame prologue. A Capstone walk
  following direct control flow within the range reached 512 instructions,
  ending at `0x0016CC14`, with no unresolved indirect exits in the walk.
- The candidate executable-body end is `0x0016CC18` (2,048 bytes).
  The next table entry starts at `0x0016CCF4`. The range after the
  executable body needs the normal literal-pool and ownership checks
  before authoritative table regeneration.

The second target, `0x0012F098`, is called from `0x00123254` and begins
with an ARM stack-frame prologue. It fell inside the old 3,088-byte body
starting at `0x0012EDBC`. It lies beyond the current 712-byte body at
`0x0012EDC8` even though the row range still reaches `0x0012F9CC`.
A read-only scan of this lift found 11 absent destinations with ARM
stack-saving prologues among literal main-module calls, including 14
references to `0x0012F098`. The 11 are leads for boundary review.

## Isolated consumer validation

The first scratch lift uses `0x0016CCF4` as a provisional upper bound.
It produced 95,855 functions across 146 modules and emitted both the
target and its caller. The scratch release
built successfully with all 95,855 attempted functions lifted. The
`replays/01-house.txt` run requested VBlank 12700 and stopped at VBlank 1
on unregistered target `0x0012F098`, with `0x00123240` the last function
entered. The runner returned exit code 0 despite the stop reason. Check
the report's stop reason and VBlank count when evaluating this gate.
The candidate restores the original entry in the generated table, but
the refreshed table remains unsuitable for the player.

Use this address-level evidence with the ORAS Decomp
[function-boundary workflow](../../../../oras-decomp/docs/findings/function-boundaries.md).
Keep the provisional table, generated lift and local image outside Git.

## Batch inventory review

The reusable preflight runs from ORAS Decomp before lifting.

```text
python -I scripts/lift_compat.py ea1a791
```

Use `--candidate` to check an isolated CSV and `--gaps` to list lost body
intervals. The current comparison against ORAS Decomp `3f6dfa9` found 16
formerly covered ARM branch destinations. The earlier generated lift scan
found 11 unregistered main-module destinations with stack-saving prologues.
The preflight recovered all 11 plus `0x0016C418` and four additional starts.
The preflight scans declared ARM bodies and is a screening check. Data can
resemble branches, and indirect calls, Thumb callers, and derived entries
need separate coverage.

The ORAS Decomp inventory reviewed the combined batch in one pass. It
verified 15 starts and held `0x0012F348` because the linear walk failed on an
inline pool. A targeted walk reached `0x0012F9B8` and found 407 instructions.
The inline pool still needs an inventory and lift check. The address-level witnesses and
independent Ghidra corroboration are in the linked ORAS Decomp finding. The
private `verified_extra_starts.txt` is in the ignored `build/as-v1.4/`
inventory output for the batch. The working lift stays on `ea1a791` until the
candidate extents, both version tables and isolated house replay pass.

## Corrected Alpha Sapphire consumer replay

Both ORAS Decomp version inventories were regenerated. The isolated Alpha
Sapphire snapshot includes the 1,652-byte body at `0x0012F348` and has
SHA-256 `fcd5ca0f014043d143b0297c19637452601fe52b83d74cc70422b6a5d59d5290`.
The preflight against `ea1a791` found zero formerly covered ARM destinations
needing review.

The release built with `pica-sw` lifted all 96,168 attempted functions
across 146 modules. With rendering enabled for the last 30 VBlanks,
`01-house.txt` reached VBlank 12700 with no first unimplemented service
call and 4,096 colours on the top screen (hash `4005D7CCDA697DFA`).
Windowed release compilation remains blocked by the uncached
`getrandom 0.4.4` dependency and crates.io DNS failure.

The Launcher bridge built the isolated Torchic and Ember fixture overlay
in saved order with zero conflicts. The corrected release mounted it,
reached VBlank 560 and logged 145 overlay-backed HLE reads. This verifies
the bridge-to-runtime mod path. Windowed Launcher acceptance remains open.
