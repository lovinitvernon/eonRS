# Replays

Recorded input sessions used as regression runs. Each file is `eonrs-boot --input-record`
output: one line per input change, `<vblank> <buttons> [touch x y] [circle x y]`. They hold
button timings only, never game data.

`manifest.txt` lists each replay with the VBlank it must reach. The opt-in test boots the
lifted build with `--input-script <file> --stop-at-vblank <N>` and passes when the run
reaches that VBlank. Built with the software renderer it also renders the last 30 VBlanks
(`--render-from-vblank N-30`) and checks the picture: the top screen at the stop must hold
more than one colour (the boot report's `top_screen`), so a run that ends on a black,
white or single-fill screen fails. Pick each stop VBlank where the game shows something.

```powershell
$env:EONRS_REPLAYS = "1"; cargo test --release -p eonrs-boot --features pica-sw --test replays -- --nocapture
```

Without `--features pica-sw` the test only checks that the VBlank is reached and says
the picture was not checked.

Set `EONRS_REPLAYS` to a file-name prefix (`01`) to run one replay. A run takes minutes.

Recording: run `eonrs-boot --window --input-record FILE` and play, or extend an existing
replay headless with `--input-script OLD --input-follow LIVE --input-record NEW` while
appending lines to `LIVE` (the current VBlank is in `LIVE.vblank`; create `LIVE.stop` to
end the run). To drive it step by step, write a VBlank to `LIVE.until`: the run waits
there, writes both screens to `LIVE.png`, and takes lines appended meanwhile from the next
VBlank on exactly as written; raise `LIVE.until` to go on. Inputs written before the run
reaches them are never shifted, so the recording replays the same. Timing changes in the
HLE can shift a replay; re-record it when it drifts.
