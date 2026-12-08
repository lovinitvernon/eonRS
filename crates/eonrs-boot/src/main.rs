//! `eonrs-boot [--orig <dir>] [--out <dir>] [--max-blocks N] [--font <file>]`
//!
//! Boots the lifted game from its entry point with the player's prepared files and writes
//! `boot_report.{md,json}`, `hle_calls.csv`, `lift_gaps.csv` and
//! `lift_failed_functions.csv` to the output directory (default `target/boot-report`).

use std::path::PathBuf;
use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut orig = eonrs_game::ORIG_DIR.map(PathBuf::from);
    let mut out = PathBuf::from("target").join("boot-report");
    let mut max_blocks = 200_000_000u32;
    let mut shared_font = None;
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
            "-h" | "--help" => {
                eprintln!("usage: eonrs-boot [--orig <prepared dump dir>] [--out <report dir>] [--max-blocks N] [--font <system font file>]");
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
    let opts = eonrs_boot::BootOptions { orig_dir: orig, max_blocks, log_limit: 200_000, shared_font };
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
