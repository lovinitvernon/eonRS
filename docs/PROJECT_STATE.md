# Project state

Current milestone, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](CODEMAP.md).

_Last updated: 2026-12-10._

## Milestone

Step 11: a software PICA200 renderer (`crates/eonrs-pica`, feature `pica-sw`). With it
the boot renders Language Select, the title logo and the opening dialogue. See "Software
PICA200 renderer (Step 11)" in [translator.md](translator.md). Step 11b adds geometry
shaders (point, fixed and variable input modes, EMIT/SETEMIT) and geometry primitive mode,
plus renderer stage timings and drop counters in the boot report; see "Geometry shaders
and renderer diagnostics (Step 11b)". Step 11c follows command buffer jumps (0x238-0x23D) and fills CFG block 0x00050005 (stereo camera settings), which brought the 3D title and intro scenes; see "Command buffer jumps and the stereo camera block (Step 11c)". Step 11d adds fragment lighting, render-target/texture coherency, `--trace-draws`, fixes switch cases the atlas split off (lifted fault at VBlank 6250) and pins the `diff_arm_200` case set; see "Fragment lighting, render target coherency, switch case extension (Step 11d)". Step 12 makes the
renderer fast enough for live play in most scenes: a draw's triangles are shaded as one
batch split into row bands across threads (byte-identical to one thread), decoded textures
are kept across command lists, guest bulk reads copy a page at a time; a wgpu renderer is
started in `crates/eonrs-gpu` (feature `wgpu`, not wired in) and developer builds record
every live session (`dev-play.bat`, [dev-play.md](dev-play.md)); see "Renderer speed:
threaded shading, texture cache, dev recording (Step 12)". Step 13 wires
`crates/eonrs-gpu` in behind `--gpu` (off by default): fragments are shaded on the GPU
(TEV stages 0-5, textures 0-2, stencil, fragment lighting) into GPU-resident render
targets written back to guest memory at GX commands and texture reads; the truck runs at
16.2 ms per VBlank (software 26.2) and 21-23 fps live; see "GPU renderer behind `--gpu`
(Step 13)". Step 11 also pins the
`diff_vfp_50` cases, fixes misaligned ARM lift records and makes `--compare` skip calls
that span a CRO unmap.

Live mode: `cargo build --release -p eonrs-boot --features window`, then
`eonrs-boot --window` shows both screens in a window (top over bottom, scaled and
centred), paced to 60 Hz, with fps, emulated speed and VBlank in the title. Keyboard
(A=A, S=B, Z=X, X=Y, Q/W=L/R, M or Enter=Start, N or Backspace=Select, T/F/G/H=D-pad,
arrows=circle pad), gamepads (positional, left stick=circle pad) and the mouse on the
bottom screen (touch). `--input-record FILE` saves the merged input in the input-script
format (`<vblank> <buttons> [touch x y] [circle x y]`), so a session replays with
`--input-script FILE`. `--render-from-vblank N` also works live, to skip to a scene. Headless sessions:
`--render-threads N` sets the renderer's threads (default: logical CPUs).
Developer builds (`--features dev`, never player builds) add `--dev-record`: each
`--window` session writes `replays/auto/<UTC time>.txt`, F5 marks a checkpoint (VBlank +
frame hash), and `--verify-checkpoints FILE` replays it headless and compares the frames;
`dev-play.bat` builds and starts this. `--input-follow FILE` reads lines appended to FILE while the run goes (current VBlank in
`FILE.vblank`; creating `FILE.stop` ends the run; while `FILE.until` holds a VBlank the
run has reached it waits there and writes the screens to `FILE.png`) and `--stop-at-vblank N` stops at a
VBlank. `crates/eonrs-diff/examples/ref_call.rs` runs one guest function under the
reference interpreter on memory dumps.

Debug flags in `eonrs-boot`: `--dump-frames N [--dump-every K] [--frames-dir DIR]`,
`--input-script FILE` (testing only), `--dump-mem 0xADDR:LEN`, `--compare`,
`--trace-from-vblank N`/`--trace-until-vblank N` (bound `--trace-hle`/`--trace-calls`), `--probe-clipped N`, `--trace-draws`.
Build with `--features pica-sw` to render.

## Boot frontier

Measured on 2026-12-09, release builds with `pica-sw`, input script: A at VBlank 180 and
240 (Language Select, then "Begin game"), nothing until VBlank 1400, then A once a
second (`<work>\input-gs-title2.txt`).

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
- **Live after Step 12 (2026-12-10):** the truck (`01-house` replayed, draws from VBlank
  8900) plays at 14-18 fps, 46-60% speed (before: 3-4 fps, 10-13%). From power-on with the renderer
  on: Language Select ~30 fps at ~50% speed, the opening and title 3D 10-19 fps at 33-63%
  (not yet measured before/after with a sampler; the early 2D screens being at 50% is
  unexplained). A session recorded live with `--dev-record` replays to the same frame
  at each checkpoint (`--verify-checkpoints`: 2 of 2; a tampered hash fails).
- **Live with `--gpu` (Step 13, 2026-12-10, RTX 3060):** the truck plays at 21-23 fps,
  70-76% speed; Littleroot after it (VBlank 9454+) 14-15 fps, 46-50%. Frames against
  software (8900-9500): 0.039% of pixels differ by more than 8 levels (triangle edges),
  25% by any amount (mostly 1-2 levels of blend rounding).
- **Live (`--window`, lifted, 2026-12-09):** with draws skipped
  (`--render-from-vblank 8900`) the boot holds 100% speed and ~30 fps (the game presents
  every other VBlank) up to the truck. With the renderer on: 3-6 fps at 7-10% speed on the
  boot logos, 2-3 fps at 20-30% speed in the truck. The renderer, not the lifted code,
  sets the pace: ~150 ms per VBlank (~460k fragments) in the truck.
- **Past naming:** with touch taps the name is accepted (svcControlMemory MAP/UNMAP and an
  interworking-veneer entry fixed the two stops after naming). The player gets control in
  the moving truck at VBlank ~9000 and walks out to the right (`<work>\rec-walk.txt`,
  recorded live). **Littleroot reached (2026-12-09):** the white screen after the truck was
  audio. A dump of the DSP regions at VBlank ~9700 showed every voice enabled with buffers
  queued but its play position at 0 and its buffer id never changing, so the exit waited
  on sounds that never ended. The HLE DSP now plays each voice (`hle::dsp::Voice`): the
  position moves rate x 160 samples per audio frame through the embedded buffer and the
  4-slot queue, a finished buffer hands over to the next, a voice whose queue runs dry
  disables itself and reports the last buffer id (timing and status only, no samples
  decoded). Replaying `rec-walk.txt`, the move-in cutscene runs from VBlank ~9500 and Mom
  greets the player outside the new house by VBlank ~11370.
- **Into the house and upstairs (2026-12-09):** entering the house faulted at VBlank
  ~12337 (null read in `main:0x132378` from `DllField:0x6F47C0`). A field resource loader
  checks its file-loader thread twice in one function with zero-timeout waits; the
  scheduler yielded on such a poll, so the loader (priority 0x31) finished between the two
  checks, one file slot was skipped and later read as null. A zero-timeout wait is a poll
  and no longer reschedules (`Os::block`; test
  `polling_a_wait_does_not_let_other_threads_run`). The house loads, Mom's dialogue runs,
  the bottom screen shows PlayNav (AreaNav map) once the player has control, and the
  player walks upstairs to the bedroom. Replays: `replays/01-house.txt` (VBlank 12700),
  `replays/02-clock.txt` (VBlank 15460).
- **Bottom screen during the cutscene:** black by the game's own choice. Top and bottom
  render into one colour buffer and are copied out by separate display transfers; after
  ~54 bottom-screen draws an immediate-mode full-screen quad (vertex colour black, alpha 1,
  last TEV stage passes the primary colour) covers it. Draw, copy and present all work.
- **The clock (2026-12-10): not a bug.** After "You've got to set the time!" the script
  fades to black, waits, plays `SEQ_SE_FLD_300` (~6 s) and waits for it, then fades in at
  VBlank ~15280: "The hour hand was set to 12 and the minute hand to 04!" (our 12:00 start
  plus emulated time). The old runs stopped at 14980, inside that ~7.5 s black. Details:
  "The clock black screen is the game's own pause" in [translator.md](translator.md).
- **Route 101 reached (2026-12-10):** Mom's upstairs talk, the TV event, out of the house,
  Birch's house next door (rival intro upstairs), back out, the north exit ("I think I hear
  someone screaming up ahead!") and onto Route 101, where Birch is chased by a Poochyena
  and his bag lies on the ground (VBlank ~32880). No faults or HLE gaps on the way.
  Replays `03-outside` (20200), `04-may` (27740), `05-route101` (32880).
- **First battle won (2026-12-10, `--gpu`):** Birch's bag, starter choice (Mudkip; D-pad,
  the ball tap used was not taken), the wild Poochyena battle (FIGHT and Water Gun by
  touch, two turns), back on Route 101 with Birch (VBlank 36850). The battle stopped at
  first at VBlank 33999 on "unregistered call target main:0x003397FC", then
  main:0x00339784: two vtable targets inside atlas records (fixed in `eonrs-gen`, see
  "Vtable targets behind padding and fall-through" in [translator.md](translator.md)).
  Replays `06-starter` (33780), `07-first-battle` (34540), `08-battle-won` (36850). Next:
  Birch's lab, the rival battle on Route 103.
- **Renderer time:** ~205 ms per VBlank (12x realtime) over the 82 s boot before Step 12.
  Truck scene (`01-house`, VBlanks 8900-9200, headless, 16 threads): 142 ms per VBlank
  before Step 12, 27.6 ms after (5.2x); frames byte-identical. Step 13 `--gpu`: 16.2 ms
  (software 26.2 ms on the same binary).
- **`--compare`:** **pending.** A 150M-block run (`<work>\run-cfg-compare`, binary
  `eonrs-boot-compare.exe`, built before lighting) was left running; at VBlank ~271 after
  1 h 15 min. Check its report next session.

## Open problems

| Area | State | Next step |
|---|---|---|
| Lighting shadows | Fragment lighting is implemented; shadow attenuation (shadow textures) is not, and has not been counted. | Implement with shadow textures when counted. |
| Opening scene black | Before the title the game draws 3D (since the command buffer jump fix) but presented frames stay black. | Check after lighting; then compare framebuffer addresses and display transfers. |
| Intro device screen | The intro shows Birch on an in-world handheld's screen (render-to-texture, `--trace-draws`). Inside it a pink/blue pattern covers the left and black the right. | Compare with a reference capture before changing anything. |
| Audio output | DSP voices advance and report status but decode no samples; output is silence. | Decode PCM8/PCM16/ADPCM, mix with gains, and feed the output to the live window. |
| Regression replays | `replays/` (01-08, to the first battle won) + opt-in `EONRS_REPLAYS=1` test boot the game with recorded input; with `--features pica-sw` the top screen at each stop must not be a single colour. 01-04 take ~16 min together. | Re-record a replay when an HLE timing change shifts it. |
| Wireless-off answer | No verified result code for "wireless switch off" on `nwm::UDS` Initialize (3dbrew unreachable, Azahar has none). | Find the code on hardware or 3dbrew before using it. |
| `OpenFileDirectly` 0x2345678A | Returns not-found for title 0004009B:00010402 (shared archive); the game continues. | Check what the title expects when it is absent. |
| CFG stubs | Blocks 0x00030001, 0x000B0001-3, 0x000C0000/1 still answer zeros. | Fill from documented defaults when a title reads a value it uses. |
| Other GPU features | Fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted in 82 s of boot. | Implement when the report counts one. |
| Renderer speed | Step 12: shading on all cores, truck 27.6 ms per VBlank. Step 13 `--gpu`: 16.2 ms, live 21-23 fps (70-76%); Littleroot 14-15 fps. GX memory fills no longer copy byte by byte: live truck 28 fps (94%), Littleroot 22 fps (73%); see `--profile-frames`. Vertex shader per draw on all cores: truck 30 fps (100%), Littleroot 28 fps (94%). Left on the CPU: vertex loading + shaders 1.0 s, triangle setup, list overhead, surface checks 0.5 s and write-back re-tiling 0.3 s per 301 VBlanks. | Littleroot: triangle setup and GPU target write-back are next; check surfaces by write tracking instead of comparing bytes. |
| GPU renderer | Step 13: `--gpu` shades on the GPU (TEV 0-5, textures 0-2, stencil, lighting); nothing untranslated in the truck. Write-back on GX commands and texture reads; `RENDERBUFFER_FLUSH` write-back is opt-in (`--gpu-sync-flush`, 840k flushes per 301 VBlanks). Small differences from software (blend rounding, edge coverage). | Watch for stale pixels from CPU reads of drawn targets (try `--gpu-sync-flush`); measure other scenes; consider making it the `--window` default once more scenes are checked. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records are rounded to whole instructions; switch cases past a record's end are lifted (extension fallback) or registered as derived entries. | Fix when a run reaches one; use a build without `pica-sw` for fault hunting. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |

## Docs status

- `docs/specs/` and `docs/investigations/` (named in AGENTS.md) do not exist yet.
- The boot frontiers recorded at the end of earlier steps in `translator.md` (Step 9
  and before) are superseded by the frontier above.
