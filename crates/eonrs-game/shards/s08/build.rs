#[path = "../../../eonrs-gen/build_support.rs"]
mod build_support;

/// Use `<gen_dir>/s08.rs` written by `eonrs-gen` (`cargo lift`); no lifting happens here, so
/// this crate recompiles only when that file's contents change.
fn main() {
    build_support::generated_or_stub("s08.rs", "EONRS_SHARD_SRC", build_support::EMPTY_SHARD.as_bytes());
}
