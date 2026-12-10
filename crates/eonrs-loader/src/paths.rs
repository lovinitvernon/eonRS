//! Where eonRS keeps its working files on this machine.
//!
//! Caches, prepared game data, reports and temp files go under the work root `<work>`:
//! `$EONRS_WORK_DIR`, else `<temp>/eonRS` (`%TEMP%\eonRS` on Windows). Nothing here
//! names a drive or user folder; set the env vars (or `[env]` in the gitignored
//! `.cargo/config.local.toml`, which cargo applies to `cargo run`/`cargo test`) to move them.
//! - `EONRS_WORK_DIR`: the whole work root (reports, scratch);
//! - `EONRS_DATA_DIR`: the prepared-data folder (`<data>/as-v1.4`, `<data>/system/shared_font.bin`);
//! - `EONRS_GEN_DIR`: the generated lift.
//!
//! The launcher mirrors this in `launcher/Services/WorkPaths.cs`.

use std::path::PathBuf;

/// Env var overriding [`work_dir`].
pub const WORK_DIR_ENV: &str = "EONRS_WORK_DIR";
/// Env var overriding [`default_data_dir`].
pub const DATA_DIR_ENV: &str = "EONRS_DATA_DIR";
/// Env var overriding [`gen_dir`].
pub const GEN_DIR_ENV: &str = "EONRS_GEN_DIR";

fn env_path(var: &str) -> Option<PathBuf> {
    std::env::var(var).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from)
}

/// Root for caches, reports and temp files: `$EONRS_WORK_DIR`, else `<temp>/eonRS`.
pub fn work_dir() -> PathBuf {
    env_path(WORK_DIR_ENV).unwrap_or_else(|| std::env::temp_dir().join("eonRS"))
}

/// Where `eonrs-gen` writes the lifted game (`sNN.rs` shard sources, `meta.rs`,
/// `functions.bin`): `$EONRS_GEN_DIR`, else `<work_dir>/gen`. The shard and `eonrs-game`
/// build scripts resolve the same folder (they repeat this rule; they have no dependencies).
pub fn gen_dir() -> PathBuf {
    env_path(GEN_DIR_ENV).unwrap_or_else(|| work_dir().join("gen"))
}

/// Default prepared-data folder: `$EONRS_DATA_DIR`, else `<work_dir>/data`. An existing
/// [`legacy_data_dir`] is used instead only while `<work_dir>/data` does not exist yet.
pub fn default_data_dir() -> PathBuf {
    if let Some(p) = env_path(DATA_DIR_ENV) {
        return p;
    }
    let data = work_dir().join("data");
    if env_path(WORK_DIR_ENV).is_none() && !data.is_dir() {
        if let Some(l) = legacy_data_dir().filter(|l| l.is_dir()) {
            return l;
        }
    }
    data
}

/// The data folder used before the move to the work root: `%LOCALAPPDATA%\eonRS\data`
/// (or `~/.local/share/eonRS/data`). Kept as a fallback for existing installs.
pub fn legacy_data_dir() -> Option<PathBuf> {
    if let Some(l) = env_path("LOCALAPPDATA") {
        return Some(l.join("eonRS").join("data"));
    }
    env_path("HOME").map(|h| h.join(".local").join("share").join("eonRS").join("data"))
}
