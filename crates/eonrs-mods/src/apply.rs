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
use std::{fs, io::Write, path::PathBuf, process::Command};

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

/// Run the existing builder in a launch-owned directory. Source packages and
/// prepared game files are read-only. Physical staging lets the builder accept
/// both installed folders and ZIP mods through the same validation path.
pub fn build_overlay(builder: &Path, prepared: &Path, scratch: &Path, mods: &[&InstalledMod], title_id: &str) -> Result<PathBuf> {
    let io_error = |e: std::io::Error| crate::Error::Io(scratch.display().to_string(), e);
    let inputs = scratch.join("mods");
    stage_builder_inputs(&inputs, mods)?;
    let out_dir = scratch.join("build");
    let result = Command::new(builder).arg("build").arg("--game").arg(prepared)
        .arg("--mods").arg(inputs).arg("--out").arg(&out_dir).output().map_err(io_error)?;
    if !result.status.success() {
        return Err(crate::Error::Invalid(String::from_utf8_lossy(&result.stderr).trim().to_owned()));
    }
    let title = out_dir.join("luma").join("titles").join(title_id);
    let romfs = title.join("romfs");
    if title.join("code.ips").exists() || !romfs.is_dir() {
        return Err(crate::Error::Invalid("The mod builder did not produce a RomFS-only overlay.".into()));
    }
    Ok(romfs)
}

fn stage_builder_inputs(inputs: &Path, mods: &[&InstalledMod]) -> Result<()> {
    let io_error = |e: std::io::Error| crate::Error::Io(inputs.display().to_string(), e);
    fs::create_dir(&inputs).map_err(io_error)?;
    for (index, m) in mods.iter().enumerate() {
        let source = m.source.as_ref().ok_or_else(|| crate::Error::Invalid(format!("{} has no mod source", m.id)))?;
        let root = inputs.join(&m.id);
        fs::create_dir(&root).map_err(io_error)?;
        let mut manifest: toml::Table = source.read_string("mod.toml")?.parse()
            .map_err(|e: toml::de::Error| crate::Error::Invalid(e.to_string()))?;
        // Older oras-mod builds infer types from the layout. The launcher
        // already validated the declared types before making this copy.
        manifest.remove("type");
        manifest.insert("load_order".into(), toml::Value::Integer(index as i64));
        manifest.insert("enabled".into(), toml::Value::Boolean(true));
        fs::write(root.join("mod.toml"), manifest.to_string()).map_err(io_error)?;
        for file in &m.files {
            if !file.path.starts_with("assets/") && !file.path.starts_with("data/") {
                continue;
            }
            if file.path.split('/').any(|part| part.is_empty() || part == "." || part == ".."
                || part.ends_with(['.', ' ']) || part.contains(['\\', ':']))
            {
                return Err(crate::Error::Invalid(format!("Unsafe mod file path in {}", m.id)));
            }
            let target = root.join(&file.path);
            fs::create_dir_all(target.parent().expect("staged file parent")).map_err(io_error)?;
            let bytes = source.read(&file.path)?;
            fs::OpenOptions::new().write(true).create_new(true).open(target)
                .and_then(|mut output| output.write_all(&bytes)).map_err(io_error)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stages_saved_order_without_changing_installed_manifests() {
        let root = std::env::temp_dir().join(format!("eonrs-stage-order-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let load = |id: &str| {
            let dir = root.join(id);
            fs::create_dir_all(dir.join("assets")).unwrap();
            fs::write(dir.join("assets/test.bin"), id).unwrap();
            fs::write(dir.join("mod.toml"), format!(
                "id = {id:?}\nname = {id:?}\nauthor = 'test'\nversion = '1.0.0'\ngame = 'as'\ntype = 'assets'\nenabled = false\nload_order = 90\n"
            )).unwrap();
            crate::load_mod(&dir, None)
        };
        let first = load("first");
        let second = load("second");
        let staged = root.join("output");
        stage_builder_inputs(&staged, &[&second, &first]).unwrap();
        for (id, order) in [("second", 0), ("first", 1)] {
            let raw = fs::read_to_string(staged.join(id).join("mod.toml")).unwrap();
            let manifest: toml::Table = raw.parse().unwrap();
            assert_eq!(manifest["load_order"].as_integer(), Some(order));
            assert_eq!(manifest["enabled"].as_bool(), Some(true));
            assert!(!manifest.contains_key("type"));
            assert_eq!(fs::read_to_string(staged.join(id).join("assets/test.bin")).unwrap(), id);
            assert!(fs::read_to_string(root.join(id).join("mod.toml")).unwrap().contains("enabled = false"));
        }
        fs::remove_dir_all(root).unwrap();
    }
}
