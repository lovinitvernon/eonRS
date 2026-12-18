# Alpha Sapphire v1.4 title and opening performance

The owner observed uneven motion primarily at the title and in opening cutscenes. The tracked renderer already dispatches work across threads. This investigation keeps the normal rendering, guest pacing, audio and profile paths intact.

## Mechanisms to distinguish

| Mechanism | Measurement and falsifier |
| --- | --- |
| First-use shader and pipeline work | Compare a fresh eonRS GPU pipeline-cache directory with a repeat using the same directory. Correlate cumulative pipeline creation time and render wall time by VBlank. A slow interval without a corresponding change in pipeline time needs another explanation. |
| Ongoing renderer, upload or synchronization work | Compare per-VBlank vertex, setup, upload, GX write-back and host GPU-wait costs to the roughly 16.67 ms guest VBlank budget. Intervals with spare guest time and long presentation gaps move the investigation toward the window. |
| Window drops or repeats | Compare delivered frame sequence numbers at successful softbuffer presents. Gaps between successive nonzero sequences count handoffs omitted from successful submissions. Equal sequences count window redraws of the same handoff. Wide interval variation with steady guest VBlank time points to delivery or presentation. |
| Audio output overhead | Repeat the same live input and settings with host audio enabled and muted. Mute suppresses host output while guest DSP work continues. Compare the DSP and guest budgets alongside presentation gaps. |

## Measured baseline

Existing lifted local player executable, RTX 3060 Vulkan, full rendering, headless and no player save. The same replay and eonRS cache directory were used for the repeat. Driver and OS caches were uncontrolled.

| Replay interval | Fresh eonRS cache | Repeat |
| --- | ---: | ---: |
| Startup, VBlank 0–60 | 84.47 ms/VBlank | 11.61 ms/VBlank |
| Opening 3D, VBlank 360–420 | 67.94 ms/VBlank | 21.42 ms/VBlank |
| Opening 3D, VBlank 480–540 | 19.97 ms/VBlank | 19.01 ms/VBlank |
| Title animation, VBlank 780–840 | 13.13 ms/VBlank | 14.57 ms/VBlank |

Through VBlank 840, host pipeline creation fell from 2,274 to 117 ms with 707,260 cache bytes loaded on repeat. Both runs made 2,279 surface and 173 texture uploads. Surface check plus upload took 168 and 155 ms, respectively. Both runs spent about 1.3 s waiting for the GPU. The repeat still exceeded the guest budget in opening 3D. The title sample fits the headless budget, leaving live window behavior open.

The packaged capture-enabled boot was then replayed in a window with an
existing eonRS GPU cache, first with audio enabled and then muted. The enabled
run opened a 48 kHz stereo endpoint. The capture saw 90 presents per opening
sample and 30 per title sample for each mode. Within those windows there were
zero gaps in handoff sequence and zero repeated handoff sequences.

| Scene | Audio enabled, median / p95 | Muted, median / p95 |
| --- | ---: | ---: |
| Opening, VBlank 360–540 | 39.83 / 52.07 ms | 44.59 / 55.66 ms |
| Title, VBlank 780–840 | 35.22 / 40.88 ms | 34.70 / 37.93 ms |

The opening had individual present gaps of up to 153 ms with audio and 131
ms muted. Its guest clock averaged 18.72–23.24 ms per VBlank with audio and
20.05–24.74 ms muted across the measured blocks. The title averaged 17.59 and
17.54 ms per VBlank, respectively. In the enabled opening block at VBlank
360–420, render work took 17.49 ms/VBlank, including 6.98 ms for vertices and
3.72 ms for triangle setup. Host GPU wait was 1.04 ms/VBlank within render and
write-back. Pipeline creation stayed at 141 cumulative ms from VBlank 420
through 840, so later slowdown persisted after those pipelines were created. The recorded symptoms are uneven submission
and guest slowdown. The two live runs overlapped background work and do not
establish an audio performance effect. Windows compositor scanout, identical
pixels in distinct handoffs and audible synchronization remain open.

The longer headless truck replay at VBlanks 9000–9300 averaged 21.30
ms/VBlank on the first launch and 15.60 ms/VBlank on repeat. The worst
60-VBlank blocks were 24.93 and 21.37 ms/VBlank. Host load varied across runs,
so keep these as observations rather than reference-machine budgets. The
headless outdoor movement sample at VBlanks 19800–19980 averaged 18.35
ms/VBlank on the first launch and 14.62 ms/VBlank on repeat, with worst
blocks of 20.09 and 16.11 ms/VBlank.

The local audio-acceptance package reproduced slower opening replay on a
fresh eonRS pipeline cache and on repeat. This headless replay used muted host
output, the GPU renderer and no player save.

| Scene | Fresh cache mean / worst | Repeat mean / worst |
| --- | ---: | ---: |
| Opening | 32.13 / 56.36 ms/VBlank | 24.17 / 32.62 ms/VBlank |
| Title | 16.37 / 16.37 ms/VBlank | 17.01 / 17.01 ms/VBlank |

The opening still exceeds 16.67 ms/VBlank on repeat. The title has one
60-VBlank block per launch. These samples measure guest throughput, while
the live presentation measurements above cover submission cadence.

## Opening profiler breakdown

The packaged GPU repeat replay produced these per-VBlank timings. GPU wait is
included in render and write-back. Vertex loading is included in vertex work.

| VBlank | Wall | Guest CPU | Render | Vertex (load) | Triangle setup | Remaining list work | GX write-back | GPU wait |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 360–420 | 32.62 | 2.54 | 28.20 | 7.11 (1.37) | 3.72 | 15.63 | 1.19 | 1.66 |
| 420–480 | 20.03 | 2.51 | 15.64 | 7.37 (1.41) | 3.85 | 3.60 | 1.17 | 1.81 |
| 480–540 | 19.87 | 2.59 | 15.12 | 7.21 (1.36) | 3.66 | 3.33 | 1.39 | 1.88 |

Units are milliseconds. Thread wake took 0.12–0.14 ms and DSP processing
0.03 ms per VBlank. File IPC took up to 0.01 ms in the sampled blocks where
it appeared in the profiler summary. Through VBlank 840, the repeat run logged
2,279 surface uploads, 173 texture uploads, 171 ms of surface checks and uploads,
62 ms creating pipelines, and 1,412 read-back waits (1,106 for GX commands and
306 for texture reads). Those totals include startup and title. They cannot
assign upload costs to the opening spike. The fresh-cache VBlank 360–420 block spent 34.91 ms/VBlank in batches
versus 1.74 on repeat. Cumulative pipeline creation through VBlank 840 fell
from 2,260 to 62 ms with the cache, while both runs uploaded the same counts
of surfaces and textures. The fresh-cache spike and the repeat spike land in
different profiler buckets. On repeat, the largest change is remaining list
work, which includes command parsing, GPU command encoding and submission,
and texture-driven read-back work. Subdivide that bucket before choosing a
renderer change. Device execution time and audio-to-video offset need
independent measurements.

### Warm-cache host rendering follow-up

An isolated headless interpreter build reused the known-good generated
metadata and ran the opening replay to VBlank 540, muted and without a
player save. The repeat loaded 707,250 eonRS cache bytes. Through VBlank 540,
pipeline creation fell from 2,064 ms to 56 ms. Both runs uploaded 1,679
surfaces and 114 textures and issued 156 texture read-backs. The interpreter
adds guest CPU time, so wall timing here cannot replace the lifted baseline.

| Warm window | Render | Vertex | Triangle setup | Remaining list work | Draw encoding | Submission | Texture read-back |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 360–420 | 16.95 | 6.68 | 4.56 | 4.05 | 1.11 | 0.78 | 2.28 |
| 420–480 | 15.82 | 6.89 | 4.42 | 3.76 | 1.21 | 0.70 | 2.31 |
| 480–540 | 14.51 | 6.54 | 3.82 | 3.34 | 1.01 | 0.61 | 1.69 |

Values are milliseconds per VBlank. Submission measures host encoder finish
and queue submission, including GX submissions. Texture read-back includes
the submission and draw encoding it forces, GPU wait, conversion and guest
write-back. These columns overlap. Command traversal includes register
dispatch and its triggered draws. Final batch and sink work took 1.51–2.16
ms/VBlank on repeat. CPU-side vertex work and triangle setup led the measured
render costs. Texture read-back was the largest newly measured GPU-side cost.
The earlier lifted 15.63 ms/VBlank remaining-list spike did not recur here.
Its cause needs a lifted replay with the new counters.

On the known-good lifted package, the same warm opening replay averaged
18.06 and 18.34 ms/VBlank with the default 16 logical workers. It averaged
17.96 and 16.89 with `--render-threads 8`. Mean vertex work fell from 6.32 to
6.09 ms/VBlank across those samples. The eight-worker setting helped this
host modestly, with both settings still showing some over-budget blocks.
Interpreter repetitions varied, so the player keeps its current default.
The replay harness accepts `--render-threads` for controlled comparisons.

### Corrected lift, three scenes (2026-12-17)

`scripts/measure-scene-performance.py` with the corrected windowed release (`--gpu`, all
render threads), each scene twice (first launch fills the pipeline cache):

| Scene | First mean / worst block (ms/VBlank) | Repeat mean / worst block |
| --- | --- | --- |
| Opening (360-540) | 30.14 / 52.03 | 20.79 / 25.21 |
| Overworld (19800-19980) | 12.82 / 13.82 | 12.90 / 14.12 |
| Battle (34440-34560) | 25.09 / 29.30 | 22.01 / 24.96 |

The overworld holds the 16.7 ms budget; the opening and battle do not. The GPU host
stages (draw encoding, submission, texture read-back) total about 3 ms in every scene.
Battle's worst repeat block splits as game 3.84 + HLE 0.76 + render 19.06 ms, and render as
vertex 7.28 (load 1.22) + setup 5.79 + batches 1.57 + list rest 4.42. CPU vertex shading
and triangle setup are the measured targets; the guest code is not. Against the earlier
headless field/battle pass (11.49 and 30.85 ms), battle is faster and the overworld is
within noise.

### Vertex shader interpreter (2026-12-18)

A battle replay with `EONRS_PROBE_VS_DIR` recorded 103 vertex programs: 1.59 M draws and
210 M vertices at about 563 ns per vertex on the renderer pool. One program takes 34% of
that time and executes 88 instructions per vertex, about 14 ns each, so the per-instruction
work, not the arithmetic, is the cost. `examples/vs_bench.rs` replays the probe's captures
on one thread and hashes every output bit. Decoding the operand descriptors once on upload
and a fixed-size control stack took it from 1,524 to about 1,315 ns per vertex (-14%), with
identical outputs. In the battle scene the repeat mean fell from 22.01 to 20.67 ms/VBlank
and the worst block's vertex time from 7.28 to 6.40 ms. Triangle setup (5.79 ms) is now
the larger measured target. A fully pre-decoded program, or running several vertices
together, is the next interpreter step.

### Triangle setup (2026-12-18)

The profile now splits setup into batch opening (`raster::begin_batch`: render-target
binding, texture write-back checks and lookups, lighting and combiner state) and the rest.
In the battle scene's worst block, setup is 5.69 ms per VBlank, of which 2.87 ms is opening
batches. Clipping no longer allocates and skips the intersection loop for triangles wholly
inside or outside (bit-identical to the previous clipper on 1 M random triangles). Setup
did not move measurably (5.79 to 5.69 ms; this run's vertex time, unchanged code, differed
by 0.4 ms and the repeat mean by 1.3 ms from the previous run). Batch opening is the next
measured target. Split further (window build, battle repeat, worst block): binding targets
0.02 ms, writing back targets that textures read 1.23 ms, texture lookup 0.59 ms per VBlank.
The GPU sink's own counter agrees: texture read-back 71.6 ms per 60 VBlanks (1.19 ms/VBlank),
render targets copied back to guest memory for a later draw to sample. The lifter's
subroutine-return change left this replay's final top screen unchanged (`336B04276E600812`).

## Replay and player captures

Run the replay probe with a lifted boot executable, configured prepared data and a new scratch directory.

```text
python scripts/measure-scene-performance.py <boot-executable> <prepared-data> <new-scratch-directory>
```

Select `--scene overworld --scene battle` to profile both windows using the
first-battle replay. Use separate scratch directories for each worker
configuration and run them sequentially on the same host. The first-battle
window covers VBlank 34440–34560 around the battle-menu checkpoint at 34540.

The known-good lifted package reached VBlank 34560 with the default renderer
worker count and a fresh work cache. The boot report recorded 4,096 top-screen
colours and no first unimplemented service call. The headless probe measures
guest throughput with audio muted.

| Window | Mean wall ms/VBlank | Worst 60-VBlank block | Mean vertex | Mean setup |
| --- | ---: | ---: | ---: | ---: |
| Overworld | 11.49 | 13.00 | 3.64 | 1.77 |
| First battle | 30.85 | 36.10 | 7.23 | 6.62 |

Both battle blocks exceeded the 16.67 ms VBlank budget. Vertex work and
triangle setup were the two largest measured renderer components in both
windows. The warm repeat overlapped the corrected-lift build and was
stopped before the battle window. Renderer defaults stay at their existing
settings pending a controlled worker comparison.

The probe retains the existing boot reports and 60-VBlank profiler samples. It checks for complete measurement windows and compares first and repeat process launches. Each invocation uses an isolated eonRS cache. It runs from boot with full rendering and reuses the existing overworld replay, whose inputs match the opening replay through the truck measurement window. These are baseline measurements. Pass `--repeat-budget <scene> <ms>` to fail the run when a repeat-launch block exceeds a budget established on the reference machine.

For live evidence, choose **Capture performance** in a Launcher and boot build containing this change. Play normally and close the window. Captures go under the work directory in the performance folder. Start a separate session for each audio setting with the same renderer, window layout, profile and mods. Record which scenes were visible. Use an isolated profile or replay for new-game scenes if the regular save has passed them.

Successful softbuffer submissions give monotonically timed completion intervals, a source VBlank and a guest VBlank sampled while reading the frame. Ignore sequence zero and the first interval when comparing cadence. Ambient compositor or display repeats require separate display-side evidence. Identical pixels in different handoffs also require separate evidence. GPU wait and pipeline creation are host timings. Device execution timestamps and audio synchronization have yet to be measured.

## Learn and Bug Lab

The opt-in capture is local timing evidence for the existing build, case and evidence model. It omits game input, screen pixels, save contents and raw boot output. The v2 header and optional registry intake are described in [Bug Lab recovery](bug-lab-recovery.md). Keep the profiler output with any later Bug Lab verification so scene windows can be rechecked.

Attach a completed capture to an incomplete Bug Lab attempt using the existing
`python -m tools.bug_lab --store <registry> evidence <record.json>` command
with the archived service and a scratch registry. See [Bug Lab recovery](bug-lab-recovery.md) for archive and export details. The service fingerprints the local file and associates
it with the attempt and its registered build. Set the case's required evidence
kind to `native-performance` when this capture is required for verification.

```json
{
  "schema_version": 1,
  "id": "native-performance-example",
  "attempt_id": "existing-incomplete-attempt",
  "kind": "native-performance",
  "path": "<absolute path to the local capture>",
  "sha256": null,
  "description": "Alpha Sapphire v1.4 title and opening presentation capture"
}
```

The packaged Launcher was tested with an isolated profile. Closing a normal
Capture performance session returned the Launcher to Ready to play and saved
311 presentation and 15 profiler records. An isolated Bug Lab registry linked
and fingerprinted that capture and its packaged boot build, then passed the
attempt's required-evidence gate. Bulk v2 report creation and matching pass
synthetic checks. The packaged evidence above used v1.

Reanalysis of the archived live A/B logs found 90 opening and 30 title
submissions per mode, with zero missed sequence numbers and zero repeated
sequence numbers inside each window. Opening median / p95 were 39.78 / 52.30 ms
with audio and 44.53 / 55.72 ms muted. These values select by guest VBlank
inside each half-open scene interval and differ slightly from the original
window selection above. Audio opened a host endpoint. The logs have no
audio presentation timestamps, so they cannot measure audio-to-video offset.

The separate packaged Launcher smoke capture exported to the private vault
with a 16.62 ms median, 18.14 ms p95 and 240.34 ms maximum present interval.
It covers VBlank 1–312, before the opening measurement window.

### Sequential live replay

The capture-enabled package ran the same windowed GPU replay to VBlank 840
three times from scratch, with no player save. Both warm runs loaded 707,245
bytes from the same pipeline cache. Each opening sample has 90 submissions
and each title sample has 30. All six sample windows show zero gaps and zero
repeats in handoff sequence.

| Run | Opening median / p95 / max (ms) | Title median / p95 / max (ms) |
| --- | ---: | ---: |
| Fresh pipeline cache, audio enabled | 41.91 / 158.13 / 1389.63 | 32.04 / 35.60 / 36.94 |
| Warm pipeline cache, muted | 41.36 / 54.76 / 155.93 | 31.35 / 34.71 / 35.61 |
| Warm pipeline cache, audio enabled | 40.44 / 52.58 / 149.77 | 33.38 / 36.60 / 37.30 |

The warmed opening still presents unevenly. The warm audio and mute runs
were single samples in a fixed order and do not establish an audio effect.
The audio log confirms a 48 kHz stereo endpoint. Comparing audiovisual
sync requires an audio and video reference on a common presentation clock.
