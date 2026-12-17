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

## Replay and player captures

Run the replay probe with a lifted boot executable, configured prepared data and a new scratch directory.

```text
python scripts/measure-scene-performance.py <boot-executable> <prepared-data> <new-scratch-directory>
```

The probe retains the existing boot reports and 60-VBlank profiler samples. It checks for complete measurement windows and compares first and repeat process launches. Each invocation uses an isolated eonRS cache. It runs from boot with full rendering and reuses the existing overworld replay, whose inputs match the opening replay through the truck measurement window. These are baseline measurements. Pass `--repeat-budget <scene> <ms>` to fail the run when a repeat-launch block exceeds a budget established on the reference machine.

For live evidence, choose **Capture performance** in a Launcher and boot build containing this change. Play normally and close the window. Captures go under the work directory in the performance folder. Start a separate session for each audio setting with the same renderer, window layout, profile and mods. Record which scenes were visible. Use an isolated profile or replay for new-game scenes if the regular save has passed them.

Successful softbuffer submissions give monotonically timed completion intervals, a source VBlank and a guest VBlank sampled while reading the frame. Ignore sequence zero and the first interval when comparing cadence. Ambient compositor or display repeats require separate display-side evidence. Identical pixels in different handoffs also require separate evidence. GPU wait and pipeline creation are host timings. Device execution timestamps and audio synchronization have yet to be measured.

## Learn and Bug Lab

The opt-in capture is local timing evidence for the existing build, case and evidence model. It omits game input, screen pixels, save contents and raw boot output. Build and ordered-mod identity, case ingestion, deduplication and a live audio comparison are still pending. Keep the profiler output with any later Bug Lab verification so scene windows can be rechecked.

Attach a completed capture to an incomplete Bug Lab attempt using the existing
`python -m tools.bug_lab --store <registry> evidence <record.json>` command
from the legacy workspace. The service fingerprints the local file and associates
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
attempt's required-evidence gate. Automatic report creation and matching are still pending.
