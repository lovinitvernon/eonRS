#[path = "../eonrs-gen/build_support.rs"]
mod build_support;

/// Pick up `meta.rs` and `functions.bin` from `eonrs-gen`'s output (empty stand-ins when
/// nothing was generated) and record the current lifter fingerprint, so the boot runner
/// can tell when the generated shards predate a lifter change.
fn main() {
    let meta = build_support::generated_or_stub("meta.rs", "EONRS_GAME_META", build_support::EMPTY_META.as_bytes());
    build_support::generated_or_stub("functions.bin", "EONRS_GAME_FUNCTIONS", b"");
    if !meta {
        println!(
            "cargo:warning=eonrs-game: no generated lift in {}; building empty tables (run `cargo lift`, see crates/eonrs-gen)",
            build_support::gen_dir().display()
        );
    }
    let crates = std::path::PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").unwrap()).join("..");
    println!("cargo:rustc-env=EONRS_LIFTER_FINGERPRINT={}", build_support::lifter_fingerprint(&crates));
}
