# Project state

Current runtime status, boot frontier and open problems. Keep it current and short; the
history of each change belongs in [translator.md](history/translator.md) and in commit messages.
For who owns what, see [CODEMAP.md](development/CODEMAP.md).
For the authoritative platform roadmap and legacy migration gates, see [ROADMAP.md](ROADMAP.md).

Native Launcher progress includes saved initial window scale and borderless fullscreen,
missing executable feedback, and a private packaging lane for a current local lift.
F11 toggles borderless fullscreen during native Play.
Saved screen layout now selects stacked, side-by-side, top-only or bottom-only
native presentation without changing guest rendering or replay frames.
Native Play writes the HLE save snapshot on clean game-window exit when the archive
state changed.

The owner confirmed the isolated save, clean exit and relaunch. The ExtData
directory and secure-value regressions remain in place. Native boot also
accepts a built oras-modkit RomFS tree via `--romfs-overlay`. Launcher Play builds
the enabled list through the bridge when the local builder is installed.

The packaged bridge passed fresh extraction from the configured base and update
containers. Packaged boot reached VBlank 560 using that extraction. An isolated
process restart preserved display and mute settings, the mods folder, enabled mod
and mod order. The corrected WASAPI stream passed an interpreter-mode GPU
window smoke test through VBlank 961. Lifted packaged audio and installation
in the owner's Windows session remain open acceptance items in the roadmap.
The File Explorer installer stages updates beside the prior build. An
isolated install and update preserved the prior executable and the save,
settings, mod and recovery fixtures byte for byte.

_Last updated: 2026-12-17._

The corrected windowed release (Thumb corrections regenerated for the F6 table) built and ran lifted with `--gpu` and audio at 59.6 fps, 99-100% speed, to VBlank 961 with 0 lift failures. Isolated packaged Launcher Play then stopped at VBlank 2731 when the idle title starts its attract movie. The `y2r:u` service is now implemented (`hle::y2r`), and the fault remains: the movie codec calls its macroblock routines with `add lr, pc, #0; bx r4`, which the lifter and the interpreter both treat as a tail call, so the codec's saved registers are never restored and its caller reads through `r4 = 1` (see the roadmap's Packaged Launcher Play item). Calls to addresses the function table misses are now interpreted and listed in the boot report instead of stopping the game.

The packaged Launcher saved a performance capture from isolated Play. Live title and opening samples showed uneven presentation and slow guest VBlanks, with no sequence gaps or repeated handoffs in the measured windows. Controlled live overworld and audio comparisons remain open. See [scene performance](research/investigations/scene-performance.md).

The warm opening follow-up measured CPU-side vertex work, triangle setup and texture read-back separately. The first headless field/battle pass saw mean wall times of 11.49 and 30.85 ms/VBlank, respectively. Single-capture and bulk intake passed synthetic checks using the existing gameplay registry. Packaged v2 intake validation is tracked in the [roadmap](ROADMAP.md#learn-acceptance).

The corrected Alpha Sapphire table passed the isolated software-rendered house replay at VBlank 12700. Windowed Launcher promotion is tracked in the [roadmap](ROADMAP.md#acceptance-handoff).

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
  "The clock black screen is the game's own pause" in [translator.md](history/translator.md).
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
  "Vtable targets behind padding and fall-through" in [translator.md](history/translator.md)).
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
| Intro device screen | The intro shows Birch on an in-world handheld's screen (`0x18256A00`, 256×512). The 2D layout draws only the centered 280×168 stage (`35..204, 60..340`) and the screen quad (`draw #61557`) samples the full 240×400 region (`uv 0.002..0.935, 0.001..0.780`, `alpha > 0`). No `GX::Fill`/DMA/CPU write clears `0x1F256A00` after VBlank 1466's `DMA 0x14AEE600->0x1F121800 0x18F000`, so the border shows that leftover VRAM (`0x1F256A00..0x1F2B0800`, pink/blue pattern) on the left and zeros on the right. | Check against Azahar/hardware whether `0x1F256A00` is ever cleared or placed elsewhere; check the starter-pick confirmation screen for the same pattern. |
| Audio output | PCM8/PCM16/DSP-ADPCM decoding, IIR filters, gain/master mixing, `FinalMixSamples` write-back, and `cpal` live playback (`--window`, opt-out `--mute`) with ~62 ms pre-buffering and dynamic rate control are implemented (`hle/dsp.rs`, `hle/dsp_codec.rs`, `eonrs-boot/src/audio.rs`). Live play-test confirmed audio decodes and mixes cleanly; DSP delay/reverb effects are not yet implemented. | Verify dynamic rate control on frame-dip scenes; add delay/reverb effects if needed. |
| Regression replays | `replays/` (01-08, to the first battle won) + opt-in `EONRS_REPLAYS=1` test boot the game with recorded input; with `--features pica-sw` the top screen at each stop must not be a single colour. 01-04 take ~16 min together. | Re-record a replay when an HLE timing change shifts it. |
| Wireless-off answer | No verified result code for "wireless switch off" on `nwm::UDS` Initialize (3dbrew unreachable, Azahar has none). | Find the code on hardware or 3dbrew before using it. |
| `OpenFileDirectly` 0x2345678A | Returns not-found for title 0004009B:00010402 (shared archive); the game continues. | Check what the title expects when it is absent. |
| CFG stubs | Blocks 0x00030001, 0x000B0001-3, 0x000C0000/1 still answer zeros. | Fill from documented defaults when a title reads a value it uses. |
| Other GPU features | Fog/gas, procedural textures, cube/shadow textures, mipmaps and 32x32 block targets are not implemented; none counted in 82 s of boot. | Implement when the report counts one. |
| Renderer speed | Step 12: shading on all cores, truck 27.6 ms per VBlank. Step 13 `--gpu`: 16.2 ms, live 21-23 fps (70-76%); Littleroot 14-15 fps. GX memory fills no longer copy byte by byte: live truck 28 fps (94%), Littleroot 22 fps (73%); see `--profile-frames`. Vertex shader per draw on all cores: truck 30 fps (100%), Littleroot 28 fps (94%). Page write-tracking (`PageMap`/`GpuMem`), GPU `LoadOp::Clear` fast path for uniform `GX::Fill` clears, Morton-LUT zero-copy strided write-back, `GX::MemoryFill` GPU target discard (`sync_for_overwrite`), and a fast tiled-RGBA8→RGB8 `DisplayTransfer` path cut truck `surface check + upload` from 313 ms to 35 ms (8.9x), `write-back conversion` from 244 ms to 186 ms, and title screen (VBlanks 780–840) wall time from 18.16 ms to 13.61 ms/VBlank (`GX2` 1.10→0.09 ms, `HLE` 1.86→0.49 ms, `GX write-back` 2.96→1.46 ms). | Remaining on CPU/GPU: vertex shader interpreter (~4.6 ms/VBlank on title), triangle setup (~2.6 ms), and read-back buffer reuse. |
| GPU renderer | Step 13: `--gpu` shades on the GPU (TEV 0-5, textures 0-2, stencil, lighting); nothing untranslated in the truck. Write-back on GX commands and texture reads; `RENDERBUFFER_FLUSH` write-back is opt-in (`--gpu-sync-flush`, 840k flushes per 301 VBlanks). Small differences from software (blend rounding, edge coverage). | Watch for stale pixels from CPU reads of drawn targets (try `--gpu-sync-flush`); measure other scenes; consider making it the `--window` default once more scenes are checked. |
| `UnloadCRO` | Unlists and unmaps only; imports others took from the module are not unlinked, and the buffer is not un-rebased. | Implement when a reload of the same CRO or a stale import shows up. |
| `--compare` and unmaps | A lifted call that spans a CRO unmap is skipped (the reference would fault in the unmapped module); counted as "with an unmap". `UnloadCRO` clears the module base so a CRO loaded at the same address resolves correctly. | Fine as long as the count stays small. |
| Lift gaps | Untranslated sites and failed records are listed in the boot report. Odd-size ARM records are rounded to whole instructions; switch cases past a record's end are lifted (extension fallback) or registered as derived entries. | Fix when a run reaches one; use a build without `pica-sw` for fault hunting. |
| `--interp` block budget | Counts taken local branches, not lifted basic blocks, so budgets differ between modes. | Only matters when comparing stop points between modes. |
| HID rate | One update per VBlank (real HID ~234 Hz); no accelerometer/gyro data. | Only if a title needs it. |
