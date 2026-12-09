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
and renderer diagnostics (Step 11b)". Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`.
Build with `--features pica-sw` to render.

## Boot frontier

Measured on 2026-12-09, release `--interp` build with `pica-sw`, input script: A at
VBlank 180 and 240 (Language Select, then "Begin game"), nothing until VBlank 1400, then
A once a second (`E:\Temp\eonRS\input-gs-title2.txt`).

- **140M blocks:** block budget at 81.7 s emulated (4904 VBlanks), next block
  `0x0037BC98`. 35454 command lists, 46584 draws, 317k triangles, 412M fragments.
  Geometry shader: 112 draws, 407 invocations, 814 triangles. **Not implemented: none.**
- **Frames:** Language Select draws correctly on both screens. From VBlank 264 to the
  first A press at 1400 both screens are black: the game presents a cleared buffer every
  2 VBlanks and submits small command lists (0x20-0x6E0 bytes) with **zero draws**; no
  list is skipped as unmapped. The A press brings up the title (VBlank 1526): the
  "ALPHA SAPPHIRE" subtitle, now with the wave art under it (the GS draws), on black; the
  main logo and the rest of the title art are missing. Further presses go into the new-game
  intro: Birch's dialogue boxes ("Hi", "My name is BIRCH.", ...) render on a black top
  screen; the bottom screen is black.
- **Drop counters (70 s run):** the depth test rejected no fragment and no fragment was
  masked or scissored; the intro draws ~5-10 draws and ~16k fragments per frame (the text
  box). No 3D scene geometry reaches the renderer, so the missing art is not a renderer
  feature gap.
- **Lifted and `--compare` (20M blocks):** not re-run this step; last result 5.37 s, no
  divergence (Step 11).

## Open problems

| Area | State | Next step |
|---|---|---|
| Missing opening/title/intro scenes | After Language Select the game issues no scene draws: black for ~19 s until A, then only the subtitle logo and text boxes. Not a GPU gap (no unsupported feature, no depth-tested geometry). | Find what the scene code waits on before drawing. Candidates: async asset/GARC loads that never complete (fs/thread events), a scene state gated on audio/DSP or a timer, or the opening relying on a service reply we stub. Trace the opening scene's update loop with `--trace-hle` from VBlank 264. |
| Other GPU features | Fragment lighting, fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted in 82 s of boot. | Implement when the report counts one. |
| Renderer speed | 24.9 ms per VBlank on average over the 82 s run (1.5x realtime), 98% in triangle setup + fragments, ~196 ns per fragment. The title burst after the A press (~110M fragments in ~126 VBlanks) runs about 10x realtime; slowest list 226 ms. Not profiled with a sampler. | Profile the fragment loop (attribute interpolation for all 24 semantics, per-fragment register decoding in TEV/`write_fragment`, bilinear sampling); then threading or the Vulkan path. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records from the atlas are now rounded to whole instructions. | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
