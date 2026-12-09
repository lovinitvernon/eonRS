# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-09._

## Milestone

Step 11: a software PICA200 renderer (`crates/eonrs-pica`, feature `pica-sw`). With it
the boot renders Language Select, the title logo and the opening dialogue. See "Software
PICA200 renderer (Step 11)" in [translator.md](translator.md). Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`.
Build with `--features pica-sw` to render.

## Boot frontier

Measured on 2026-12-09, release build with `pica-sw`, A pressed once a second from
VBlank 180:

- **`--interp`, 100M blocks:** block budget at 53.9 s emulated (3234 VBlanks), next block
  `0x0037D098`. 20834 command lists, 41093 draws, 268k triangles.
- **Frames:** Language Select draws correctly on both screens. VBlank 486 shows the
  "ALPHA SAPPHIRE" subtitle on a black top screen; the rest of the title screen is
  missing. The A presses then skip into the opening (`DllTitle` unloaded,
  `DllSequence` and `DllSangoIntro` loaded). From VBlank 1260 the top screen shows the
  intro's dialogue box with its text ("Hi", ...) on black; the bottom screen is black.
- **Not rendered:** 801 draws in geometry primitive mode and 112 that need the geometry
  shader. They are skipped and are the likely cause of the missing title art and the
  empty intro scene.
- **Lifted, 20M blocks:** block budget at 5.37 s (322 VBlanks), during the fade after
  Language Select; no unregistered entry. Frames match the interpreter up to there.
- **`--compare`, 20M blocks:** same stop as the lifted run (5.37 s), no divergence: 1,757,736 calls compared; skipped 6321 that spanned a thread switch, 4 that spanned a CRO unmap and 8 past the journal limit.

## Open problems

| Area | State | Next step |
|---|---|---|
| Geometry shader | Draws with geometry primitive mode or the GS enabled are skipped (counted in the report). | Run the second shader unit as a GS (shared code memory mode, EMIT/SETEMIT); look at the title screen again. |
| Other GPU features | Fragment lighting, fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted yet. | Implement when the report counts one. |
| Renderer speed | ~250M fragments in 54 s emulated; single-threaded. | Profile once the title screen is complete; Vulkan path later. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records from the atlas are now rounded to whole instructions. | Fix when a run reaches one. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
