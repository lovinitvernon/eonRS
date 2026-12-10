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
and renderer diagnostics (Step 11b)". Step 11c follows command buffer jumps (0x238-0x23D) and fills CFG block 0x00050005 (stereo camera settings), which brought the 3D title and intro scenes; see "Command buffer jumps and the stereo camera block (Step 11c)". Step 11d adds fragment lighting, render-target/texture coherency, `--trace-draws`, fixes switch cases the atlas split off (lifted fault at VBlank 6250) and pins the `diff_arm_200` case set; see "Fragment lighting, render target coherency, switch case extension (Step 11d)". Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Live mode: `cargo build --release -p eonrs-boot --features window`, then
`eonrs-boot --window` shows both screens in a window (top over bottom, scaled and
centred), paced to 60 Hz, with fps, emulated speed and VBlank in the title. Keyboard
(A=A, S=B, Z=X, X=Y, Q/W=L/R, M or Enter=Start, N or Backspace=Select, T/F/G/H=D-pad,
arrows=circle pad), gamepads (positional, left stick=circle pad) and the mouse on the
bottom screen (touch). `--input-record FILE` saves the merged input in the input-script
format (`<vblank> <buttons> [touch x y] [circle x y]`), so a session replays with
`--input-script FILE`. `--render-from-vblank N` also works live, to skip to a scene.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`,
`--trace-from-vblank N`/`--trace-until-vblank N` (bound `--trace-hle`/`--trace-calls`), `--probe-clipped N`, `--trace-draws`.
Build with `--features pica-sw` to render.

## Boot frontier

Measured on 2026-12-09, release builds with `pica-sw`, input script: A at VBlank 180 and
240 (Language Select, then "Begin game"), nothing until VBlank 1400, then A once a
second (`E:\Temp\eonRS\input-gs-title2.txt`).

- **`--interp`, 140M blocks:** block budget at 81.7 s emulated (4904 VBlanks). 35454
  command lists, 1.51M command buffer jumps, 167594 draws, 23.7M triangles, 1.41G
  fragments; geometry shader 1560 draws. **Not implemented: none.**
- **Frames:** Language Select; the title with the POKéMON logo and Primal Kyogre; the
  new-game intro (Birch and Azurill on the screen of an in-world handheld, the forest
  scene with lit models such as the truck). The opening before the title still presents
  black frames although it draws (8M triangles in the first frame after loading).
- **Lifted, 3G-block budget, stopped by hand:** passed the old faults at VBlank 6250
  (`f88_00000EF8`) and 6980 (`DllStrInput:0x1BB0`); stopped at VBlank 23030 on the
  naming keyboard (DllStrInput), where the A-every-second script keeps entering "!" and
  the game answers "You can't enter that name". No lift fault before that. Earlier
  lifted frames (to VBlank 4890) matched `--interp` byte for byte.
- **Live (`--window`, lifted, 2026-12-09):** with draws skipped
  (`--render-from-vblank 8900`) the boot holds 100% speed and ~30 fps (the game presents
  every other VBlank) up to the truck. With the renderer on: 3-6 fps at 7-10% speed on the
  boot logos, 2-3 fps at 20-30% speed in the truck. The renderer, not the lifted code,
  sets the pace: ~150 ms per VBlank (~460k fragments) in the truck.
- **Past naming:** with touch taps the name is accepted (svcControlMemory MAP/UNMAP and an
  interworking-veneer entry fixed the two stops after naming). The player gets control in
  the moving truck at VBlank ~9000 and walks out to the right (`E:\Temp\eonRS\rec-walk.txt`,
  recorded live). **Next stop:** the screen stays white after leaving the truck (from
  VBlank ~9480) and Littleroot never loads. `nwm::UDS` now answers as a console with no
  players nearby and `frd:u` as offline, but that was not the blocker: the main thread
  polls the local-wireless thread (id 325) with a zero timeout every frame from VBlank 8683
  on, long before the truck, and that thread's stop byte (object +0x28) is never set. Its
  host/scan cycle is the game's normal background loop. After the exit every other thread
  idles (workers on their job arbiters, GSP/DSP/APT on their events) and no file is read,
  so the game waits on something it polls in memory. Suspect: audio. The HLE DSP
  acknowledges source buffers but never plays them (play position stays 0, the queue never
  advances), so a sound or music fade the exit waits for would never finish.
- **Renderer time:** ~205 ms per VBlank (12x realtime) now that 3D scenes draw and
  lighting runs.
- **`--compare`:** **pending.** A 150M-block run (`E:\Temp\eonRS\run-cfg-compare`, binary
  `eonrs-boot-compare.exe`, built before lighting) was left running; at VBlank ~271 after
  1 h 15 min. Check its report next session.

## Open problems

| Area | State | Next step |
|---|---|---|
| Lighting shadows | Fragment lighting is implemented; shadow attenuation (shadow textures) is not, and has not been counted. | Implement with shadow textures when counted. |
| Opening scene black | Before the title the game draws 3D (since the command buffer jump fix) but presented frames stay black. | Check after lighting; then compare framebuffer addresses and display transfers. |
| Intro device screen | The intro shows Birch on an in-world handheld's screen (render-to-texture, `--trace-draws`). Inside it a pink/blue pattern covers the left and black the right. | Compare with a reference capture before changing anything. |
| White screen after the truck | After walking out of the truck no map loads; every thread but main idles. Not local wireless (now answered as no players nearby; the poll on thread 325 is routine). | Model DSP source playback (advance play position by the source's rate each audio frame, step through the buffer queue, report buffers finished), then replay `rec-walk.txt`. Confirm by watching the source status words the main thread reads. |
| Wireless-off answer | No verified result code for "wireless switch off" on `nwm::UDS` Initialize (3dbrew unreachable, Azahar has none). | Find the code on hardware or 3dbrew before using it. |
| Renderer speed | Live play runs at 7-30% speed with the renderer on (~150 ms per VBlank). | Profile `eonrs-pica` (rasteriser, TEV, lighting); split rendering across threads. |
| `OpenFileDirectly` 0x2345678A | Returns not-found for title 0004009B:00010402 (shared archive); the game continues. | Check what the title expects when it is absent. |
| CFG stubs | Blocks 0x00030001, 0x000B0001-3, 0x000C0000/1 still answer zeros. | Fill from documented defaults when a title reads a value it uses. |
| Other GPU features | Fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted in 82 s of boot. | Implement when the report counts one. |
| Renderer speed | ~205 ms per VBlank over the 82 s run (12x realtime) now that 3D scenes draw; 93% in triangle setup + fragments; slowest list ~1 s. Not profiled with a sampler. | Profile the fragment loop (attribute interpolation for all 24 semantics, per-fragment register decoding in TEV/`write_fragment`, bilinear sampling); then threading or the Vulkan path. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records are rounded to whole instructions; switch cases past a record's end are lifted (extension fallback) or registered as derived entries. | Fix when a run reaches one; use a build without `pica-sw` for fault hunting. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
