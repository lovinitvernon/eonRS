"""Run the native GPU replay baseline without loading or writing a player save."""
import argparse
import json
import math
import os
from pathlib import Path
import re
import subprocess

ROOT = Path(__file__).resolve().parents[1]
SCENES = {
    "opening": (360, 540),
    "title": (780, 840),
    "truck": (9000, 9300),
    "overworld": (19800, 19980),
    "battle": (34440, 34560),
}
PROFILE = re.compile(r"^profile VBlank (\d+)-(\d+): (\d+\.\d+) ms/VBlank wall", re.M)
GPU_PROFILE = re.compile(r"^profile VBlank \d+-(\d+): GPU cumulative: (.*)$", re.M)
GPU_STAGES = ("GPU draw encoding us", "GPU submission us", "texture read-back us", "pipeline cache save us")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("boot", type=Path)
    parser.add_argument("orig", type=Path)
    parser.add_argument("output", type=Path, help="New scratch directory for reports and pipeline caches")
    parser.add_argument("--scene", choices=SCENES, action="append",
                        help="Repeat to select several scenes. Default excludes battle.")
    parser.add_argument("--repeat-budget", nargs=2, action="append", default=[],
                        metavar=("SCENE", "MS"), help="Limit the worst repeat-launch block in ms/VBlank.")
    parser.add_argument("--render-threads", type=int, help="Set the existing renderer worker count for both launches.")
    args = parser.parse_args()
    if args.render_threads is not None and args.render_threads < 1:
        parser.error("--render-threads must be positive")
    scenes = args.scene or [scene for scene in SCENES if scene != "battle"]
    budgets = {}
    for scene, limit in args.repeat_budget:
        try:
            value = float(limit)
        except ValueError:
            parser.error(f"Invalid budget for {scene}: {limit}")
        if scene not in scenes or scene in budgets or not math.isfinite(value) or value <= 0:
            parser.error(f"Expected one positive, finite budget for each selected scene: {scene} {limit}")
        budgets[scene] = value
    output = args.output.resolve()
    output.mkdir(parents=True, exist_ok=False)
    stop = max(SCENES[scene][1] for scene in scenes)
    replay = "07-first-battle.txt" if "battle" in scenes else "03-outside.txt"
    env = dict(os.environ, EONRS_WORK_DIR=str(output))
    regressions = []
    for launch in ("first", "repeat"):
        report = output / launch
        report.mkdir()
        log = report / "timing.log"
        command = [
            str(args.boot.resolve()), "--orig", str(args.orig.resolve()),
            "--out", str(report), "--gpu", "--mute", "--profile-frames", "60",
            "--max-blocks", "0", "--input-script",
            str(ROOT / "replays" / replay), "--stop-at-vblank", str(stop),
        ]
        if args.render_threads is not None:
            command.extend(("--render-threads", str(args.render_threads)))
        with log.open("wb") as stream:
            subprocess.run(command, env=env, stdout=stream, stderr=subprocess.STDOUT, check=True)
        boot_report = json.loads((report / "boot_report.json").read_text(encoding="utf-8"))
        if boot_report.get("stop_detail") != f"reached --stop-at-vblank {stop}":
            raise SystemExit(f"{launch}: replay stopped early: {boot_report.get('stop_detail')}; see {log}")
        diagnostics = log.read_text(encoding="utf-8", errors="replace")
        timings = {(int(a), int(b)): float(ms) for a, b, ms in PROFILE.findall(diagnostics)}
        gpu_totals = {
            int(end): {key: int(value) for key, value in (item.rsplit("=", 1) for item in counters.split(", ") if "=" in item)
                       if key in GPU_STAGES and value.isdecimal()}
            for end, counters in GPU_PROFILE.findall(diagnostics)
        }
        for scene in scenes:
            start, end = SCENES[scene]
            expected = [(a, a + 60) for a in range(start, end, 60)]
            if any(interval not in timings for interval in expected):
                raise SystemExit(f"{scene}/{launch}: incomplete timing window in {log}")
            values = [timings[interval] for interval in expected]
            worst = max(values)
            print(f"{scene}/{launch}: mean {sum(values)/len(values):.2f}, "
                  f"worst 60-VBlank block {worst:.2f} ms/VBlank", flush=True)
            before, after = gpu_totals.get(start, {}), gpu_totals.get(end, {})
            if all(key in before and key in after for key in GPU_STAGES):
                parts = [f"{key.removesuffix(' us')} {(after[key] - before[key]) / (1000 * (end - start)):.2f}"
                         for key in GPU_STAGES]
                print(f"{scene}/{launch}: host ms/VBlank (overlapping): {', '.join(parts)}", flush=True)
            if launch == "repeat" and scene in budgets and worst > budgets[scene]:
                regressions.append(f"{scene}: {worst:.2f} > {budgets[scene]:.2f} ms/VBlank")
    if regressions:
        raise SystemExit("Repeat-launch budget exceeded:\n" + "\n".join(regressions))


if __name__ == "__main__":
    main()
