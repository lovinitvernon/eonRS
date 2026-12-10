//! `eonrs-boot [--orig <dir>] [--out <dir>] [--max-blocks N] [--font <file>]
//!             [--watch-mem 0xADDR[:LEN]]... [--trace-gx] [--trace-hle] [--trace-calls] [--trace-from-vblank N] [--trace-until-vblank N] [--trace-draws] [--render-from-vblank N] [--stop-at-vblank N]
//!             [--trace-entry 0xADDR]... [--peek 0xADDR]... [--interp | --compare]
//!             [--dump-frames N [--dump-every K] [--frames-dir DIR]] [--input-script FILE]
//!             [--input-record FILE] [--window]`
//!
//! `--window` (build with `--features window`) plays the boot live: both screens in a
//! window, keyboard/gamepad/mouse input, paced to 60 Hz (see `eonrs_boot::live`). It runs
//! with no block budget unless `--max-blocks` is given. `--input-record FILE` writes every
//! change of the HID input to FILE in the `--input-script` format, so a live session can
//! be replayed as a test.
//!
//! `--dump-frames N` writes up to N presented frames (top screen over bottom, 400x480 PNG)
//! to `<work>\frames` (`E:\Temp\eonRS\frames` by default). `--input-script` is a testing
//! aid that feeds scripted buttons/touch to the HID shared memory, one state per VBlank.
//!
//! `--interp` runs every guest function through `eonrs-diff`'s `arm_ref` interpreter with
//! the same HLE kernel, scheduler and memory (no lifted code needed: build with
//! `--no-default-features` to skip the shards entirely). `--compare` runs the lifted and
//! interpreted body of each call side by side and stops at the first divergence.
//!
//! The debugging flags only observe the run (traces go to stderr, watched writes to the
//! report); none is on by default. `--watch-mem` takes any range up to 1 MiB and logs each
//! aligned word a write changes.
//!
//! Boots the lifted game from its entry point with the player's prepared files and writes
//! `boot_report.{md,json}`, `hle_calls.csv`, `lift_gaps.csv` and
//! `lift_failed_functions.csv` to the output directory (default `E:\Temp\eonRS\boot-report`,
//! i.e. `eonrs_loader::paths::work_dir()/boot-report`; `$EONRS_WORK_DIR` overrides).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut orig = eonrs_game::ORIG_DIR.map(PathBuf::from);
    let mut out = eonrs_loader::paths::work_dir().join("boot-report");
    let mut max_blocks = None;
    let mut window = false;
    let mut shared_font = None;
    let mut debug = eonrs_boot::DebugOptions::default();
    let mut exec = eonrs_boot::ExecMode::default();
    let mut dump_mem: Vec<(u32, u32)> = Vec::new();
    let (mut dump_frames, mut dump_every, mut frames_dir) = (None, 1u64, None);
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--orig" => {
                orig = args.get(i + 1).map(PathBuf::from);
                i += 1;
            }
            "--out" => {
                out = PathBuf::from(&args[i + 1]);
                i += 1;
            }
            "--max-blocks" => {
                max_blocks = Some(args[i + 1].parse().expect("--max-blocks N"));
                i += 1;
            }
            "--font" => {
                shared_font = args.get(i + 1).map(PathBuf::from);
                i += 1;
            }
            "--watch-mem" => {
                match args.get(i + 1).and_then(|a| eonrs_boot::parse_watch(a)) {
                    Some(w) => debug.watch_mem.push(w),
                    None => {
                        eprintln!("--watch-mem 0xADDR[:LEN]  (LEN decimal or 0x-hex, 1 byte to 1 MiB, default 4)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--trace-entry" => {
                match args.get(i + 1).and_then(|a| eonrs_boot::parse_watch(a)) {
                    Some((a, _)) => debug.trace_entries.push(a),
                    None => {
                        eprintln!("--trace-entry 0xADDR");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--dump-mem" => {
                match args.get(i + 1).and_then(|a| eonrs_boot::parse_watch(a)) {
                    Some((a, len)) => dump_mem.push((a, len)),
                    None => {
                        eprintln!("--dump-mem 0xADDR:LEN  (up to 1 MiB, written to <out>/mem_ADDR.bin after the stop)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--peek" => {
                match args.get(i + 1).and_then(|a| eonrs_boot::parse_watch(a)) {
                    Some((a, _)) => debug.peek.push(a),
                    None => {
                        eprintln!("--peek 0xADDR");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--dump-frames" => {
                match args.get(i + 1).and_then(|a| a.parse::<u32>().ok()) {
                    Some(n) => dump_frames = Some(n),
                    None => {
                        eprintln!("--dump-frames N  (most PNGs to write)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--dump-every" => {
                match args.get(i + 1).and_then(|a| a.parse::<u64>().ok()) {
                    Some(n) if n > 0 => dump_every = n,
                    _ => {
                        eprintln!("--dump-every K  (fewest VBlanks between two dumped frames)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--frames-dir" => {
                frames_dir = args.get(i + 1).map(PathBuf::from);
                i += 1;
            }
            "--input-script" => {
                let Some(path) = args.get(i + 1) else {
                    eprintln!("--input-script FILE");
                    return ExitCode::FAILURE;
                };
                match std::fs::read_to_string(path).map_err(|e| e.to_string()).and_then(|t| eonrs_runtime::hle::hid::parse_input_script(&t)) {
                    Ok(s) => debug.input_script = s,
                    Err(e) => {
                        eprintln!("--input-script {path}: {e}");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--input-follow" => {
                let Some(path) = args.get(i + 1) else {
                    eprintln!("--input-follow FILE");
                    return ExitCode::FAILURE;
                };
                debug.input_follow = Some(PathBuf::from(path));
                i += 1;
            }
            "--input-record" => {
                let Some(path) = args.get(i + 1) else {
                    eprintln!("--input-record FILE");
                    return ExitCode::FAILURE;
                };
                debug.input_record = Some(PathBuf::from(path));
                i += 1;
            }
            "--window" => window = true,
            "--trace-gx" => debug.trace_gx = true,
            "--trace-hle" => debug.trace_hle = true,
            "--trace-draws" => debug.trace_draws = true,
            "--probe-clipped" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) => debug.probe_clipped = v,
                    None => {
                        eprintln!("--probe-clipped N");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--stop-at-vblank" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) => debug.stop_at_vblank = v,
                    None => {
                        eprintln!("--stop-at-vblank N");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--render-from-vblank" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) => debug.render_from_vblank = v,
                    None => {
                        eprintln!("--render-from-vblank N");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--trace-from-vblank" | "--trace-until-vblank" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) if args[i] == "--trace-from-vblank" => debug.trace_from_vblank = v,
                    Some(v) => debug.trace_until_vblank = v,
                    None => {
                        eprintln!("{} N", args[i]);
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--trace-calls" => debug.trace_calls = true,
            "--interp" => exec = eonrs_boot::ExecMode::Interp,
            "--compare" => exec = eonrs_boot::ExecMode::Compare,
            "-h" | "--help" => {
                eprintln!("usage: eonrs-boot [--orig <prepared dump dir>] [--out <report dir>] [--max-blocks N] [--font <system font file>]");
                eprintln!("       debugging (off by default, observe only): [--watch-mem 0xADDR[:LEN]]... [--trace-gx] [--trace-hle] [--trace-calls] [--trace-from-vblank N] [--trace-until-vblank N] [--trace-draws] [--render-from-vblank N] [--stop-at-vblank N] [--trace-entry 0xADDR]... [--peek 0xADDR]... [--dump-mem 0xADDR:LEN]...");
                eprintln!("       frames: [--dump-frames N] write up to N presented frames as PNGs [--dump-every K] at least K VBlanks apart [--frames-dir DIR] (default <work>\\frames)");
                eprintln!("       input: [--input-script FILE] lines `<vblank> <A+B+..|none> [touch X Y] [circle X Y]` fed to the HID rings; [--input-record FILE] save the input in that format; [--input-follow FILE] also apply lines appended to FILE while running (current VBlank in FILE.vblank)");
                eprintln!("       live: [--window] play in a window at 60 Hz (needs --features window; no block budget unless --max-blocks)");
                eprintln!("       execution: [--interp] run guest code in the arm_ref interpreter | [--compare] lifted vs interpreted per call, stop at the first divergence");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument {other}");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }
    debug.dump_mem = dump_mem.iter().map(|&(a, len)| (a, len, out.join(format!("mem_{a:08X}.bin")))).collect();
    if let Some(n) = dump_frames {
        let dir = frames_dir.unwrap_or_else(|| eonrs_loader::paths::work_dir().join("frames"));
        debug.dump_frames = Some((dir, n, dump_every));
    }
    let Some(orig) = orig else {
        eprintln!("no prepared dump: pass --orig or rebuild with ORAS_ORIG_DIR set");
        return ExitCode::FAILURE;
    };
    if let Err(e) = eonrs_boot::write_lift_report(&out) {
        eprintln!("writing lift report: {e}");
    }
    let max_blocks = max_blocks.unwrap_or(if window { 0 } else { 200_000_000 });
    let opts = eonrs_boot::BootOptions { orig_dir: orig, max_blocks, log_limit: 200_000, shared_font, debug, exec };
    if window {
        #[cfg(feature = "window")]
        {
            let r = eonrs_boot::live::run(move |live| match eonrs_boot::boot_with(&opts, Some(live)) {
                Ok(report) => {
                    write_reports(&out, &report);
                    format!("{}: {}", report.stop_kind, report.stop_detail)
                }
                Err(e) => format!("boot failed to start: {e}"),
            });
            return match r {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("--window: {e}");
                    ExitCode::FAILURE
                }
            };
        }
        #[cfg(not(feature = "window"))]
        {
            eprintln!("--window needs a build with `--features window`");
            return ExitCode::FAILURE;
        }
    }
    // Lifted code recurses natively with the guest call stack; give it room.
    let handle = std::thread::Builder::new().stack_size(1 << 30).spawn(move || eonrs_boot::boot(&opts)).unwrap();
    let report = match handle.join().unwrap() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("boot failed to start: {e}");
            return ExitCode::FAILURE;
        }
    };
    write_reports(&out, &report);
    ExitCode::SUCCESS
}

fn write_reports(out: &std::path::Path, report: &eonrs_boot::BootReport) {
    let md = eonrs_boot::markdown(report);
    std::fs::create_dir_all(out).ok();
    std::fs::write(out.join("boot_report.md"), &md).ok();
    std::fs::write(out.join("boot_report.json"), serde_json::to_string_pretty(report).unwrap()).ok();
    std::fs::write(out.join("hle_calls.csv"), eonrs_boot::hle_log_csv(report)).ok();
    println!("{md}");
    println!("reports written to {}", out.display());
}
