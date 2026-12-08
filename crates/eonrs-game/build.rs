#[path = "gen/lift_all.rs"]
mod lift_all;

use std::fmt::Write as _;

fn main() {
    println!("cargo:rerun-if-changed=gen/lift_all.rs");
    let out = std::path::PathBuf::from(std::env::var("OUT_DIR").unwrap()).join("meta.rs");
    let mut src = String::new();
    match lift_all::find_inputs() {
        Some(inputs) => {
            let plan = lift_all::plan(&inputs);
            writeln!(src, "pub static MODULE_NAMES: &[&str] = &{:?};", plan.modules).unwrap();
            writeln!(src, "pub static ORIG_DIR: Option<&str> = Some({:?});", inputs.orig_dir.display().to_string()).unwrap();
            writeln!(src, "pub const ATLAS_RECORDS: usize = {};", plan.jobs.iter().filter(|j| !j.derived).count() + plan.skipped.len()).unwrap();
            writeln!(src, "pub static SKIPPED: &[(&str, u32, &str)] = &{:?};", plan.skipped).unwrap();
        }
        None => {
            src.push_str("pub static MODULE_NAMES: &[&str] = &[];\npub static ORIG_DIR: Option<&str> = None;\npub const ATLAS_RECORDS: usize = 0;\npub static SKIPPED: &[(&str, u32, &str)] = &[];\n");
        }
    }
    std::fs::write(out, src).unwrap();
}
