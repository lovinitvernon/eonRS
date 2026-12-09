//! `eonrs-diff` build script. The differential harness (lifting the test functions and
//! compiling their `oras-decomp` C++ counterparts, `build/harness.rs`) runs only with the
//! default `harness` feature; `eonrs-boot` uses just the reference interpreter and turns it off.

#[cfg(feature = "harness")]
#[path = "build/harness.rs"]
mod harness;

fn main() {
    println!("cargo:rustc-check-cfg=cfg(has_diff_targets)");
    #[cfg(feature = "harness")]
    harness::main();
}
