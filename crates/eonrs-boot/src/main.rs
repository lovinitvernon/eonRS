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
//! to `<work>\frames` (`<work>` = `$EONRS_WORK_DIR`, else `%TEMP%\eonRS`). `--input-script` is a testing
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
//! `lift_failed_functions.csv` to the output directory (default
//! `eonrs_loader::paths::work_dir()/boot-report`; `$EONRS_WORK_DIR` overrides).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args == ["--check-player-build"] {
        if cfg!(all(feature = "window", not(feature = "dev")))
            && eonrs_game::HAS_LIFTED_CODE
            && !eonrs_game::functions().is_empty()
            && !eonrs_game::lift_is_stale()
        {
            return ExitCode::SUCCESS;
        }
        eprintln!("error: a player build requires current lifted code and the window feature");
        return ExitCode::FAILURE;
    }
    let mut orig = eonrs_game::ORIG_DIR.map(PathBuf::from);
    let mut out = eonrs_loader::paths::work_dir().join("boot-report");
    let mut max_blocks = None;
    let mut window = false;
    let mut mute = false;
    let mut window_scale = 2u32;
    let mut fullscreen = false;
    let mut screen_layout = "stacked";
    let mut player_save = None;
    let mut romfs_overlay = None;
    let mut shared_font = None;
    let mut debug = eonrs_boot::DebugOptions::default();
    let mut exec = eonrs_boot::ExecMode::default();
    let mut dump_mem: Vec<(u32, u32)> = Vec::new();
    let (mut dump_frames, mut dump_every, mut frames_dir) = (None, 1u64, None);
    #[cfg(feature = "dev")]
    let mut dev_record = false;
    #[cfg(feature = "dev")]
    let mut verify_checkpoints: Option<PathBuf> = None;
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
            #[cfg(feature = "dev")]
            "--dev-record" => dev_record = true,
            #[cfg(feature = "dev")]
            "--verify-checkpoints" => {
                let Some(path) = args.get(i + 1) else {
                    eprintln!("--verify-checkpoints FILE");
                    return ExitCode::FAILURE;
                };
                verify_checkpoints = Some(PathBuf::from(path));
                i += 1;
            }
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
            "--render-threads" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) => debug.render_threads = v,
                    None => {
                        eprintln!("--render-threads N  (0 = one per logical CPU, 1 = no extra threads)");
                        return ExitCode::FAILURE;
                    }
                }
                i += 1;
            }
            "--gpu" => {
                if !cfg!(feature = "gpu") {
                    eprintln!("--gpu needs a build with --features gpu (or window)");
                    return ExitCode::FAILURE;
                }
                debug.gpu = true;
            }
            "--gpu-sync-flush" => debug.gpu_sync_flush = true,
            "--profile-frames" => {
                match args.get(i + 1).and_then(|v| v.parse().ok()) {
                    Some(v) => debug.profile_every = v,
                    None => {
                        eprintln!("--profile-frames N");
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
            "--mute" => mute = true,
            "--fullscreen" => fullscreen = true,
            "--screen-layout" => {
                i += 1;
                match args.get(i).map(String::as_str) {
                    Some(mode @ ("stacked" | "side_by_side" | "top_only" | "bottom_only")) => screen_layout = mode,
                    _ => {
                        eprintln!("--screen-layout requires stacked, side_by_side, top_only, or bottom_only");
                        return ExitCode::FAILURE;
                    }
                }
            }
            "--romfs-overlay" => {
                i += 1;
                let Some(path) = args.get(i).filter(|path| !path.is_empty() && !path.starts_with("--")) else {
                    eprintln!("--romfs-overlay requires a path to a built RomFS directory");
                    return ExitCode::FAILURE;
                };
                romfs_overlay = Some(PathBuf::from(path));
            }
            "--player-save" => {
                i += 1;
                let Some(path) = args.get(i).filter(|path| !path.is_empty() && !path.starts_with("--")) else {
                    eprintln!("--player-save requires a snapshot path");
                    return ExitCode::FAILURE;
                };
                player_save = Some(PathBuf::from(path));
            }
            "--window-scale" => {
                i += 1;
                match args.get(i).and_then(|value| value.parse::<u32>().ok()) {
                    Some(value @ 1..=4) => window_scale = value,
                    _ => {
                        eprintln!("--window-scale requires an integer from 1 through 4");
                        std::process::exit(2);
                    }
                }
            }
            "--trace-calls" => debug.trace_calls = true,
            "--interp" => exec = eonrs_boot::ExecMode::Interp,
            "--compare" => exec = eonrs_boot::ExecMode::Compare,
            "-h" | "--help" => {
                eprintln!("usage: eonrs-boot [--orig <prepared dump dir>] [--out <report dir>] [--max-blocks N] [--font <system font file>]");
                eprintln!("       debugging (off by default, observe only): [--watch-mem 0xADDR[:LEN]]... [--trace-gx] [--trace-hle] [--trace-calls] [--trace-from-vblank N] [--trace-until-vblank N] [--trace-draws] [--render-from-vblank N] [--stop-at-vblank N] [--trace-entry 0xADDR]... [--peek 0xADDR]... [--dump-mem 0xADDR:LEN]...");
                eprintln!("       frames: [--dump-frames N] write up to N presented frames as PNGs [--dump-every K] at least K VBlanks apart [--frames-dir DIR] (default <work>\\frames)");
                eprintln!("       input: [--input-script FILE] lines `<vblank> <A+B+..|none> [touch X Y] [circle X Y]` fed to the HID rings; [--input-record FILE] save the input in that format; [--input-follow FILE] also apply lines appended to FILE while running (current VBlank in FILE.vblank; while FILE.until holds a VBlank the run has reached, it waits there and writes the screens to FILE.png)");
                eprintln!("       live: [--window] [--window-scale 1..4] [--fullscreen] [--mute] (needs --features window; no block budget unless --max-blocks)");
                eprintln!("       screens: [--screen-layout stacked|side_by_side|top_only|bottom_only]");
                eprintln!("       mods: [--romfs-overlay DIR] mount a built LayeredFS RomFS directory");
                eprintln!("       renderer: [--render-threads N] software renderer threads (default: one per logical CPU; 1 = none); [--gpu] shade on the GPU (wgpu; needs --features gpu or window) [--gpu-sync-flush] with --gpu, also write render targets back at every RENDERBUFFER_FLUSH (slow); [--profile-frames N] print where the emulation thread's time goes (game code, HLE, renderer stages, GPU wait, pacing) every N VBlanks");
                #[cfg(feature = "dev")]
                eprintln!("       dev: [--dev-record] with --window, record the session to replays/auto/<UTC time>.txt, F5 marks a checkpoint; [--verify-checkpoints FILE] replay FILE headless and check its checkpoints' frames");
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
    #[cfg(feature = "dev")]
    let checkpoints = if dev_record {
        if !window {
            eprintln!("--dev-record records a --window session; add --window");
            return ExitCode::FAILURE;
        }
        if debug.input_record.is_some() {
            eprintln!("--dev-record picks its own file; leave out --input-record");
            return ExitCode::FAILURE;
        }
        let path = eonrs_boot::dev::auto_path(std::path::Path::new(eonrs_boot::dev::AUTO_DIR), std::time::SystemTime::now());
        // Shown to the player: absolute, with the platform's separators.
        let path: PathBuf = std::path::absolute(&path).unwrap_or(path).components().collect();
        debug.input_record = Some(path);
        Some(eonrs_boot::dev::Checkpoints::default())
    } else {
        None
    };
    #[cfg(feature = "dev")]
    if let Some(file) = verify_checkpoints {
        return verify(file, orig, out, max_blocks, shared_font, romfs_overlay, debug, exec);
    }
    let max_blocks = max_blocks.unwrap_or(if window { 0 } else { 200_000_000 });
    let opts = eonrs_boot::BootOptions { orig_dir: orig, player_save, romfs_overlay, max_blocks, log_limit: 200_000, shared_font, debug, exec };
    #[cfg(not(feature = "window"))]
    let _ = (mute, window_scale, fullscreen, screen_layout);
    if window {
        #[cfg(feature = "window")]
        {
            use eonrs_boot::live::ScreenLayout;
            let screen_layout = match screen_layout {
                "side_by_side" => ScreenLayout::SideBySide,
                "top_only" => ScreenLayout::TopOnly,
                "bottom_only" => ScreenLayout::BottomOnly,
                _ => ScreenLayout::Stacked,
            };
            #[allow(unused_mut)]
            let mut options = eonrs_boot::live::Options {
                mute, window_scale: Some(window_scale), fullscreen, screen_layout, ..Default::default()
            };
            #[cfg(feature = "dev")]
            let recorded = opts.debug.input_record.clone().filter(|_| checkpoints.is_some());
            #[cfg(feature = "dev")]
            if let Some(path) = &recorded {
                let name = path.file_name().map_or_else(String::new, |n| n.to_string_lossy().into_owned());
                options.title_prefix = format!("REC {name}");
                options.checkpoints = checkpoints.clone();
                eprintln!("dev-record: recording to {} (F5 marks a checkpoint)", path.display());
            }
            let r = eonrs_boot::live::run(
                move |live| match eonrs_boot::boot_with(&opts, Some(live)) {
                    Ok(report) => {
                        write_reports(&out, &report);
                        let why = format!("{}: {}", report.stop_kind, report.stop_detail);
                        if report.stop_kind == "returned"
                            || (report.stop_kind == "kernel stop" && report.stop_detail == "live window closed")
                            || (max_blocks > 0 && report.stop_kind == "block budget exhausted")
                        {
                            Ok(why)
                        } else {
                            Err(why)
                        }
                    }
                    Err(e) => Err(e),
                },
                options,
            );
            #[cfg(feature = "dev")]
            if let (Some(path), Some(list)) = (&recorded, &checkpoints) {
                let list = list.lock().unwrap().clone();
                if let Err(e) = eonrs_boot::dev::append_checkpoints(path, &list) {
                    eprintln!("dev-record: adding checkpoints to {}: {e}", path.display());
                }
                if path.exists() {
                    println!("dev-record: replay saved to {} ({} checkpoints)", path.display(), list.len());
                } else {
                    println!("dev-record: no replay was written (the run stopped before input started)");
                }
            }
            return match r {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("error: {e}");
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

/// `--verify-checkpoints FILE`: replay FILE headless (its input is the script) to its
/// last checkpoint and compare the frame at each checkpoint with the recorded hash.
#[cfg(feature = "dev")]
fn verify(
    file: PathBuf,
    orig: PathBuf,
    out: PathBuf,
    max_blocks: Option<u32>,
    shared_font: Option<PathBuf>,
    romfs_overlay: Option<PathBuf>,
    mut debug: eonrs_boot::DebugOptions,
    exec: eonrs_boot::ExecMode,
) -> ExitCode {
    use eonrs_boot::dev;
    let text = match std::fs::read_to_string(&file) {
        Ok(t) => t,
        Err(e) => {
            eprintln!("--verify-checkpoints {}: {e}", file.display());
            return ExitCode::FAILURE;
        }
    };
    let (script, points) = match (eonrs_runtime::hle::hid::parse_input_script(&text), dev::parse_checkpoints(&text)) {
        (Ok(s), Ok(p)) => (s, p),
        (Err(e), _) | (_, Err(e)) => {
            eprintln!("--verify-checkpoints {}: {e}", file.display());
            return ExitCode::FAILURE;
        }
    };
    let Some(last) = points.iter().map(|c| c.vblank).max() else {
        eprintln!("--verify-checkpoints {}: no `# checkpoint` lines", file.display());
        return ExitCode::FAILURE;
    };
    debug.input_script = script;
    if debug.stop_at_vblank == 0 || debug.stop_at_vblank > last {
        debug.stop_at_vblank = last;
    }
    let opts = eonrs_boot::BootOptions { orig_dir: orig, player_save: None, romfs_overlay, max_blocks: max_blocks.unwrap_or(0), log_limit: 200_000, shared_font, debug, exec };
    let results = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let verifier = dev::Verifier::new(points.clone(), results.clone());
    let handle = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || eonrs_boot::boot_with(&opts, Some(Box::new(verifier))))
        .unwrap();
    match handle.join().unwrap() {
        Ok(report) => write_reports(&out, &report),
        Err(e) => {
            eprintln!("boot failed to start: {e}");
            return ExitCode::FAILURE;
        }
    }
    let checked = dev::verify_results(&points, &results.lock().unwrap());
    let mut ok = true;
    for c in &checked {
        let verdict = match c.got {
            Some(h) if h == c.expected.hash => "same frame".to_string(),
            Some(h) => {
                ok = false;
                format!("DIFFERENT frame {h:016X}")
            }
            None => {
                ok = false;
                "not reached".to_string()
            }
        };
        println!("checkpoint VBlank {} {:016X}: {verdict}", c.expected.vblank, c.expected.hash);
    }
    println!("verify-checkpoints: {} of {} match", checked.iter().filter(|c| c.got == Some(c.expected.hash)).count(), checked.len());
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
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
