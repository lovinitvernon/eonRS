//! `eonrs-boot [--orig <dir>] [--out <dir>] [--max-blocks N] [--font <file>]
//!             [--watch-mem 0xADDR[:LEN]]... [--trace-gx] [--trace-hle] [--trace-calls]
//!             [--trace-entry 0xADDR]... [--peek 0xADDR]... [--interp | --compare]`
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
    let mut max_blocks = 200_000_000u32;
    let mut shared_font = None;
    let mut debug = eonrs_boot::DebugOptions::default();
    let mut exec = eonrs_boot::ExecMode::default();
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
                max_blocks = args[i + 1].parse().expect("--max-blocks N");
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
            "--trace-gx" => debug.trace_gx = true,
            "--trace-hle" => debug.trace_hle = true,
            "--trace-calls" => debug.trace_calls = true,
            "--interp" => exec = eonrs_boot::ExecMode::Interp,
            "--compare" => exec = eonrs_boot::ExecMode::Compare,
            "-h" | "--help" => {
                eprintln!("usage: eonrs-boot [--orig <prepared dump dir>] [--out <report dir>] [--max-blocks N] [--font <system font file>]");
                eprintln!("       debugging (off by default, observe only): [--watch-mem 0xADDR[:LEN]]... [--trace-gx] [--trace-hle] [--trace-calls] [--trace-entry 0xADDR]... [--peek 0xADDR]...");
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
    let Some(orig) = orig else {
        eprintln!("no prepared dump: pass --orig or rebuild with ORAS_ORIG_DIR set");
        return ExitCode::FAILURE;
    };
    if let Err(e) = eonrs_boot::write_lift_report(&out) {
        eprintln!("writing lift report: {e}");
    }
    let opts = eonrs_boot::BootOptions { orig_dir: orig, max_blocks, log_limit: 200_000, shared_font, debug, exec };
    // Lifted code recurses natively with the guest call stack; give it room.
    let handle = std::thread::Builder::new().stack_size(1 << 30).spawn(move || eonrs_boot::boot(&opts)).unwrap();
    let report = match handle.join().unwrap() {
        Ok(r) => r,
        Err(e) => {
            eprintln!("boot failed to start: {e}");
            return ExitCode::FAILURE;
        }
    };
    let md = eonrs_boot::markdown(&report);
    std::fs::create_dir_all(&out).ok();
    std::fs::write(out.join("boot_report.md"), &md).ok();
    std::fs::write(out.join("boot_report.json"), serde_json::to_string_pretty(&report).unwrap()).ok();
    std::fs::write(out.join("hle_calls.csv"), eonrs_boot::hle_log_csv(&report)).ok();
    println!("{md}");
    println!("reports written to {}", out.display());
    ExitCode::SUCCESS
}
