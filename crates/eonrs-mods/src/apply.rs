//! The apply hook: where enabled mods meet the prepared game.
//!
//! **Today nothing is applied.** [`apply_mods`] only reports what each enabled mod would
//! need, and the launcher shows it:
//!
//! - `data` and `assets` mods are [`ApplyStatus::Ready`]: their changes are RomFS files.
//! - `code` mods are [`ApplyStatus::NeedsRuntime`]: they patch code.bin, which the static
//!   recompiler does not load from patches yet.
//!
//! Plug-in points, in the order they are expected to land:
//!
//! 1. **oras-modkit** (`oras_modkit::build::Workspace`): for Ready mods, build the changed
//!    RomFS files from the player's own game into `prepared_dir/mods-romfs/` (an overlay the
//!    runtime's file system reads before `romfs/`). Replace the body of the `Ready` arm.
//! 2. **The runtime hook API**: for NeedsRuntime mods, resolve each `code/*.toml` patch to a
//!    recompiled function and register it with the runtime instead of byte patching.
//!
//! Callers pass mods already filtered to the enabled ones, in load order (first loads first,
//! last wins), as `eonrs_mods::ordered` gives them.

use std::path::Path;

use serde::Serialize;

use crate::{InstalledMod, ModType, Result};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ApplyStatus {
    /// Data or asset changes that a RomFS overlay can carry.
    Ready,
    /// Includes code.bin patches: waits for the runtime hook API.
    NeedsRuntime,
    /// Not applied because the mod has errors.
    Invalid,
}

impl ApplyStatus {
    pub fn of(m: &InstalledMod) -> ApplyStatus {
        if !m.is_valid() {
            ApplyStatus::Invalid
        } else if m.types().contains(&ModType::Code) {
            ApplyStatus::NeedsRuntime
        } else {
            ApplyStatus::Ready
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ModApplyResult {
    pub id: String,
    pub status: ApplyStatus,
    /// False for every mod until a plug-in point above is filled in.
    pub applied: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ApplyReport {
    pub prepared_dir: String,
    pub mods: Vec<ModApplyResult>,
    /// True when any mod changed the prepared game.
    pub applied_any: bool,
}

/// Apply the enabled mods to the prepared game in `prepared_dir`. Currently applies nothing;
/// see the module docs for where oras-modkit and the runtime hook API plug in.
pub fn apply_mods(prepared_dir: &Path, enabled_mods: &[&InstalledMod]) -> Result<ApplyReport> {
    let mods = enabled_mods
        .iter()
        .map(|m| {
            let status = ApplyStatus::of(m);
            let applied = match status {
                ApplyStatus::Ready => false,        // plug-in point 1: oras-modkit RomFS overlay
                ApplyStatus::NeedsRuntime => false, // plug-in point 2: runtime hook API
                ApplyStatus::Invalid => false,
            };
            ModApplyResult { id: m.id.clone(), status, applied }
        })
        .collect::<Vec<_>>();
    Ok(ApplyReport {
        prepared_dir: prepared_dir.display().to_string(),
        applied_any: mods.iter().any(|m| m.applied),
        mods,
    })
}
