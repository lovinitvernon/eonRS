# Replays

Recorded input sessions used as regression runs. Each file is `eonrs-boot --input-record`
output: one line per input change, `<vblank> <buttons> [touch x y] [circle x y]`. They hold
button timings only, never game data.

`manifest.txt` lists each replay with the VBlank it must reach. The opt-in test boots the
lifted build with `--input-script <file> --stop-at-vblank <N>` and passes when the run
reaches that VBlank:

```powershell
$env:EONRS_REPLAYS = "1"; cargo test --release -p eonrs-boot --test replays -- --nocapture
```

Set `EONRS_REPLAYS` to a file-name prefix (`01`) to run one replay. A run takes minutes.

Recording: run `eonrs-boot --window --input-record FILE` and play, or extend an existing
replay headless with `--input-script OLD --input-follow LIVE --input-record NEW` while
appending lines to `LIVE` (the current VBlank is in `LIVE.vblank`; create `LIVE.stop` to
end the run). Timing changes in the HLE can shift a replay; re-record it when it drifts.
