# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-09._

## Milestone

Step 11: a software PICA200 renderer (`crates/eonrs-pica`, feature `pica-sw`). With it
the boot renders Language Select, the title logo and the opening dialogue. See "Software
PICA200 renderer (Step 11)" in [translator.md](translator.md). Step 11b adds geometry
shaders (point, fixed and variable input modes, EMIT/SETEMIT) and geometry primitive mode,
plus renderer stage timings and drop counters in the boot report; see "Geometry shaders
and renderer diagnostics (Step 11b)". Step 11c follows command buffer jumps (0x238-0x23D) and fills CFG block 0x00050005 (stereo camera settings), which brought the 3D title and intro scenes; see "Command buffer jumps and the stereo camera block (Step 11c)". Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`,
`--trace-from-vblank N`/`--trace-until-vblank N` (bound `--trace-hle`/`--trace-calls`), `--probe-clipped N`.
Build with `--features pica-sw` to render.

## Boot frontier

Measured on 2026-12-09, release `--interp` build with `pica-sw`, input script: A at
VBlank 180 and 240 (Language Select, then "Begin game"), nothing until VBlank 1400, then
A once a second (`E:\Temp\eonRS\input-gs-title2.txt`).

- **140M blocks (`--interp`):** block budget at 81.7 s emulated (4904 VBlanks). 35454
  command lists, 1.51M command buffer jumps, 167594 draws, 23.7M triangles, 1.41G
  fragments. Geometry shader: 1560 draws, 128k triangles. **Not implemented: fragment
  lighting x4.48M.**
- **Frames:** Language Select correct. The title (VBlank 1516) shows the POKéMON logo;
  Primal Kyogre's model renders (unlit, dark). The new-game intro shows Birch on his
  stage, Azurill, the dialogue and the forest scene. Lit models render black (no
  fragment lighting). The intro stage draws as an inset rectangle over a pink/blue
  patterned area on the top screen. The opening before the title still presents black
  frames although it now draws (8M triangles, 339M fragments in the first frame after
  loading).
- **Drop counters:** 11.3M triangles clipped, 4.5M culled; 387M fragments depth-rejected,
  212M alpha-rejected.
- **Renderer time:** 194 ms per VBlank (11.7x realtime) now that 3D scenes draw.
- **Lifted (1.5G blocks):** host panic `unexpected pc 0x000015A4 in f88_00000EF8` at
  VBlank 6250 (104 s). Its 108 frames up to VBlank 4890 match `--interp` byte for byte.
- **`--compare`:** pending; a 150M-block run past the title is in progress.

## Open problems

| Area | State | Next step |
|---|---|---|
| Fragment lighting | Not implemented; counted on 4.5M triangles. Lit models render black. | Implement registers 0x140-0x1D9. |
| Opening scene black | Before the title the game draws 3D (since the command buffer jump fix) but presented frames stay black. | Check after lighting; then compare framebuffer addresses and display transfers. |
| Intro inset viewport | Birch's stage draws as an inset rectangle; a pink/blue pattern fills the rest of the top screen. | Check viewport/scissor/framebuffer dimensions and display transfer scaling. |
| Lifted fault | `unexpected pc 0x000015A4 in f88_00000EF8` at VBlank 6250. | Find the CRO/function and the missing lift record. |
| `OpenFileDirectly` 0x2345678A | Returns not-found for title 0004009B:00010402 (shared archive); the game continues. | Check what the title expects when it is absent. |
| CFG stubs | Blocks 0x00030001, 0x000B0001-3, 0x000C0000/1 still answer zeros. | Fill from documented defaults when a title reads a value it uses. |
| Other GPU features | Fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted in 82 s of boot. | Implement when the report counts one. |
| Renderer speed | 194 ms per VBlank over the 82 s run (11.7x realtime) now that 3D scenes draw; 93% in triangle setup + fragments; slowest list 375 ms. Not profiled with a sampler. | Profile the fragment loop (attribute interpolation for all 24 semantics, per-fragment register decoding in TEV/`write_fragment`, bilinear sampling); then threading or the Vulkan path. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records from the atlas are now rounded to whole instructions. | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
