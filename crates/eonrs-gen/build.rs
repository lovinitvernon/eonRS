#[path = "build_support.rs"]
mod build_support;

fn main() {
    let crates = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    println!("cargo:rustc-env=EONRS_GEN_FINGERPRINT={}", build_support::lifter_fingerprint(&crates));
}
