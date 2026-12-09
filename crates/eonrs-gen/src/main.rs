//! `eonrs-gen` (`cargo lift`): lift the game from the player's prepared dump into the
//! generated sources the `eonrs-game` shard crates include.
//!
//! ```text
//! cargo lift [-- --force] [-- --gen-dir <dir>]
//! ```
//!
//! Output, in `eonrs_loader::paths::gen_dir()` (`$EONRS_GEN_DIR`, default
//! `E:\Temp\eonRS\gen`):
//! - `s00.rs` .. `s15.rs`: one shard crate's lifted functions and tables;
//! - `sNN.key`: hash of that shard's function list (slots, bounds, ISA, bytes, jump tables)
//!   and of the lifter/generator sources ([`FINGERPRINT`]);
//! - `meta.rs`, `functions.bin`: module names, skipped records, switch8 helpers and the
//!   planned function table (for `eonrs-game` and the boot interpreter).
//!
//! A shard whose key is unchanged is not lifted again, and a file whose new contents equal
//! the old ones is not rewritten, so cargo recompiles exactly the shards whose code changed.
//! Lifting happens here and not in the shard build scripts because cargo recompiles a crate
//! whenever its build script re-runs, even when the script's output is identical.

mod lift_all;

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Instant;

use lift_all::SHARDS;

/// Fingerprint of `crates/eonrs-lift/src` and `crates/eonrs-gen/src` at build time (see
/// `build_support.rs`). Part of every shard key and of `meta.rs`.
pub const FINGERPRINT: &str = env!("EONRS_GEN_FINGERPRINT");

/// FNV-1a, 64-bit (same as `build_support.rs`).
pub struct Fnv(u64);

impl Fnv {
    pub fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    pub fn finish(&self) -> u64 {
        self.0
    }
}

#[path = "../build_support.rs"]
#[allow(unused)]
mod build_support;

/// Write `contents` unless the file already holds exactly that (keeps its mtime, so cargo
/// sees no change). Returns whether it wrote.
fn write_if_changed(path: &Path, contents: &[u8]) -> std::io::Result<bool> {
    if std::fs::read(path).ok().as_deref() == Some(contents) {
        return Ok(false);
    }
    // Write-then-rename so a concurrent cargo build never includes a half-written file.
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)?;
    Ok(true)
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut force = false;
    let mut dir = eonrs_loader::paths::gen_dir();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--force" => force = true,
            "--gen-dir" => {
                i += 1;
                dir = PathBuf::from(&args[i]);
            }
            "-h" | "--help" => {
                eprintln!("usage: eonrs-gen [--force] [--gen-dir <dir>]   (default dir: $EONRS_GEN_DIR or <work_dir>/gen)");
                return ExitCode::SUCCESS;
            }
            other => {
                eprintln!("unknown argument {other}");
                return ExitCode::FAILURE;
            }
        }
        i += 1;
    }
    if let Err(e) = std::fs::create_dir_all(&dir) {
        eprintln!("creating {}: {e}", dir.display());
        return ExitCode::FAILURE;
    }
    match run(&dir, force) {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("eonrs-gen: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(dir: &Path, force: bool) -> std::io::Result<()> {
    let t0 = Instant::now();
    let Some(inputs) = lift_all::find_inputs() else {
        eprintln!("eonrs-gen: no prepared dump/atlas found (set ORAS_ORIG_DIR / ORAS_DECOMP_DIR); writing empty tables");
        let mut wrote = 0;
        for s in 0..SHARDS {
            wrote += usize::from(write_if_changed(&dir.join(format!("s{s:02}.rs")), build_support::EMPTY_SHARD.as_bytes())?);
            let _ = std::fs::remove_file(dir.join(format!("s{s:02}.key")));
        }
        wrote += usize::from(write_if_changed(&dir.join("meta.rs"), build_support::EMPTY_META.as_bytes())?);
        wrote += usize::from(write_if_changed(&dir.join("functions.bin"), b"")?);
        eprintln!("eonrs-gen: {wrote} file(s) written in {}", dir.display());
        return Ok(());
    };
    let plan = lift_all::plan(&inputs);
    let t_plan = t0.elapsed();
    let shards = lift_all::shard_jobs(&plan);

    // Decide which shards need lifting.
    let keys: Vec<String> = shards.iter().map(|jobs| lift_all::shard_key(&plan, jobs, FINGERPRINT)).collect();
    let dirty: Vec<usize> = (0..SHARDS)
        .filter(|&s| {
            force
                || !dir.join(format!("s{s:02}.rs")).is_file()
                || std::fs::read_to_string(dir.join(format!("s{s:02}.key"))).ok().as_deref() != Some(keys[s].as_str())
        })
        .collect();

    // Lift the dirty shards in parallel.
    let t1 = Instant::now();
    let sources: Vec<(usize, String)> = std::thread::scope(|scope| {
        let handles: Vec<_> = dirty
            .iter()
            .map(|&s| {
                let (plan, jobs) = (&plan, &shards[s]);
                scope.spawn(move || (s, lift_all::generate_shard(plan, s, jobs)))
            })
            .collect();
        handles.into_iter().map(|h| h.join().expect("shard generation panicked")).collect()
    });
    let t_lift = t1.elapsed();

    let mut report = String::new();
    let mut written = 0;
    for (s, src) in &sources {
        let changed = write_if_changed(&dir.join(format!("s{s:02}.rs")), src.as_bytes())?;
        write_if_changed(&dir.join(format!("s{s:02}.key")), keys[*s].as_bytes())?;
        written += usize::from(changed);
        writeln!(report, "  s{s:02}: {} functions, lifted, {}", shards[*s].len(), if changed { "source changed" } else { "source identical (not rewritten)" }).unwrap();
    }

    // Metadata for eonrs-game and the interpreter.
    let mut meta = String::from("// AUTO-GENERATED by crates/eonrs-gen (`cargo lift`). DO NOT EDIT OR COMMIT.\n");
    writeln!(meta, "pub static MODULE_NAMES: &[&str] = &{:?};", plan.modules).unwrap();
    writeln!(meta, "pub static ORIG_DIR: Option<&str> = Some({:?});", inputs.orig_dir.display().to_string()).unwrap();
    writeln!(meta, "pub const ATLAS_RECORDS: usize = {};", plan.jobs.iter().filter(|j| !j.derived).count() + plan.skipped.len()).unwrap();
    writeln!(meta, "pub static SKIPPED: &[(&str, u32, &str)] = &{:?};", plan.skipped).unwrap();
    writeln!(meta, "pub static SWITCH8_HELPERS: &[u32] = &{:?};", plan.switch8).unwrap();
    writeln!(meta, "pub const GEN_FINGERPRINT: &str = {FINGERPRINT:?};").unwrap();
    let meta_changed = write_if_changed(&dir.join("meta.rs"), meta.as_bytes())?;
    let mut table = Vec::with_capacity(plan.jobs.len() * 12);
    for j in &plan.jobs {
        let slot = plan.modules.iter().position(|m| *m == j.module).unwrap() as u16;
        table.extend_from_slice(&slot.to_le_bytes());
        table.push(u8::from(j.thumb));
        table.push(0);
        table.extend_from_slice(&j.addr.to_le_bytes());
        table.extend_from_slice(&j.size.to_le_bytes());
    }
    let table_changed = write_if_changed(&dir.join("functions.bin"), &table)?;

    eprintln!(
        "eonrs-gen: {} functions in {} modules; planned in {:.1}s; {} of {SHARDS} shard(s) lifted in {:.1}s, {written} rewritten; meta {}, function table {} ({})",
        plan.jobs.len(),
        plan.modules.len(),
        t_plan.as_secs_f64(),
        dirty.len(),
        t_lift.as_secs_f64(),
        if meta_changed { "rewritten" } else { "unchanged" },
        if table_changed { "rewritten" } else { "unchanged" },
        dir.display()
    );
    eprint!("{report}");
    Ok(())
}
