//! Bridge operations for mod management: list_mods, set_mod_enabled, set_mod_order,
//! check_conflicts and install_mod. State lives in the launcher's settings.json.
//!
//! Common payload fields (all optional):
//!   settings_path  launcher settings.json (default %LOCALAPPDATA%\eonRS\Launcher\settings.json)
//!   mods_dir       overrides the settings' ModsFolder (default %LOCALAPPDATA%\eonRS\mods)
//!   prepared_dir   prepared game folder holding original-hashes.json
//!   edition        "alpha_sapphire" / "omega_ruby" (picks the prepared folder and checks `game`)

use std::path::{Path, PathBuf};

use eonrs_mods::{state::default_settings_path, ApplyStatus, CheckReport, InstalledMod, ModState, OriginalIndex};
use serde_json::{json, Value};

type OpResult = Result<Value, (String, String)>;

fn s<'a>(payload: &'a Value, key: &str) -> Option<&'a str> {
    payload.get(key).and_then(Value::as_str).map(str::trim).filter(|v| !v.is_empty())
}

fn err(code: &str, e: impl ToString) -> (String, String) {
    (code.to_string(), e.to_string())
}

struct Ctx {
    settings_path: PathBuf,
    state: ModState,
    mods_dir: PathBuf,
    prepared_dir: PathBuf,
    edition: Option<String>,
    originals: Option<OriginalIndex>,
}

fn edition_slug(edition: Option<&str>) -> &'static str {
    match edition {
        Some(e) if e.starts_with("omega") || e.eq_ignore_ascii_case("or") => "or-v1.4",
        _ => "as-v1.4",
    }
}

fn context(payload: &Value, data_dir: &Path) -> Result<Ctx, (String, String)> {
    let settings_path = s(payload, "settings_path").map(PathBuf::from).unwrap_or_else(default_settings_path);
    let state = ModState::load(&settings_path).map_err(|e| err("settings_unreadable", e))?;
    // A mods_dir in the payload is used for this call only; ModsFolder in settings is kept.
    let mods_dir = s(payload, "mods_dir").map(PathBuf::from).unwrap_or_else(|| state.mods_dir());
    std::fs::create_dir_all(&mods_dir).map_err(|e| err("mods_dir", format!("{}: {e}", mods_dir.display())))?;
    let edition = s(payload, "edition").map(str::to_string);
    let prepared_dir = s(payload, "prepared_dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| data_dir.join(edition_slug(edition.as_deref())));
    let originals = OriginalIndex::load(&prepared_dir).ok().filter(|i| !i.is_empty());
    Ok(Ctx { settings_path, state, mods_dir, prepared_dir, edition, originals })
}

fn scan(ctx: &Ctx) -> Result<Vec<InstalledMod>, (String, String)> {
    eonrs_mods::scan(&ctx.mods_dir, ctx.originals.as_ref()).map_err(|e| err("scan_failed", e))
}

fn list_value(ctx: &Ctx, mods: &[InstalledMod]) -> Value {
    let report = eonrs_mods::check(mods, &ctx.state);
    let order = eonrs_mods::ordered(mods, &ctx.state);
    let installed: Vec<String> = mods.iter().map(|m| m.id.clone()).collect();
    let items: Vec<Value> = order
        .iter()
        .enumerate()
        .map(|(pos, m)| mod_value(ctx, m, pos, &report, &installed))
        .collect();
    let enabled = order.iter().filter(|m| ctx.state.is_enabled(&m.id) && m.is_valid()).count();
    let summary = match (mods.len(), report.conflicts.len()) {
        (0, _) => format!("No mods installed. Put mod folders or .zip files in {}.", ctx.mods_dir.display()),
        (1, 0) => format!("1 mod installed, {enabled} enabled."),
        (n, 0) => format!("{n} mods installed, {enabled} enabled."),
        (n, c) => format!("{n} mods installed, {enabled} enabled, {c} conflict{}.", if c == 1 { "" } else { "s" }),
    };
    json!({
        "mods_dir": ctx.mods_dir,
        "settings_path": ctx.settings_path,
        "prepared_dir": ctx.prepared_dir,
        "originals": {
            "available": ctx.originals.is_some(),
            "complete": ctx.originals.as_ref().is_some_and(|i| i.complete),
            "files": ctx.originals.as_ref().map_or(0, |i| i.files.len()),
        },
        "mods": items,
        "conflicts": report.conflicts,
        "dependency_problems": report.dependencies,
        "summary": summary,
    })
}

fn mod_value(ctx: &Ctx, m: &InstalledMod, position: usize, report: &CheckReport, installed: &[String]) -> Value {
    let man = m.manifest.as_ref();
    let mut warnings = m.warnings.clone();
    if let (Some(man), Some(ed)) = (man, ctx.edition.as_deref()) {
        if !man.game.includes(ed) {
            let game = if man.game == eonrs_mods::GameTarget::As { "Alpha Sapphire" } else { "Omega Ruby" };
            warnings.push(format!("made for {game}, not the selected game"));
        }
    }
    let status = match ApplyStatus::of(m) {
        ApplyStatus::Ready => "ready",
        ApplyStatus::NeedsRuntime => "needs_runtime",
        ApplyStatus::Invalid => "invalid",
    };
    let conflicts: Vec<Value> = report
        .conflicts
        .iter()
        .filter(|c| c.mods.contains(&m.id))
        .map(|c| {
            json!({
                "with": c.mods.iter().filter(|x| **x != m.id).collect::<Vec<_>>(),
                "winner": c.winner,
                "wins": c.winner == m.id,
                "items": c.items,
                "count": c.count,
            })
        })
        .collect();
    let deps: Vec<Value> = report
        .dependencies
        .iter()
        .filter(|d| d.id == m.id)
        .map(|d| json!({ "dependency": d.dependency, "problem": d.problem }))
        .collect();
    // Dependencies that are not installed show even while the mod is disabled.
    let missing: Vec<&String> = man
        .map(|x| x.dependencies.iter().filter(|d| !installed.contains(d)).collect())
        .unwrap_or_default();
    json!({
        "id": m.id,
        "name": man.map_or(m.entry_name.as_str(), |x| x.name.as_str()),
        "author": man.map_or("", |x| x.author.as_str()),
        "version": man.map_or("", |x| x.version.as_str()),
        "game": man.map(|x| x.game),
        "types": man.map(|x| x.types.clone()).unwrap_or_default(),
        "load_order": man.map_or(0, |x| x.load_order),
        "dependencies": man.map(|x| x.dependencies.clone()).unwrap_or_default(),
        "description": man.map_or("", |x| x.description.as_str()),
        "enabled": ctx.state.is_enabled(&m.id) && m.is_valid(),
        "position": position,
        "status": status,
        "packaging": match &m.source { Some(eonrs_mods::ModSource::Zip { .. }) => "zip", _ => "folder" },
        "entry_name": m.entry_name,
        "path": ctx.mods_dir.join(&m.entry_name),
        "file_count": m.files.len(),
        "errors": m.errors,
        "warnings": warnings,
        "dependency_problems": deps,
        "missing_dependencies": missing,
        "conflicts": conflicts,
    })
}

pub fn list_mods(payload: &Value, data_dir: &Path) -> OpResult {
    let ctx = context(payload, data_dir)?;
    let mods = scan(&ctx)?;
    Ok(list_value(&ctx, &mods))
}

pub fn set_mod_enabled(payload: &Value, data_dir: &Path) -> OpResult {
    let mut ctx = context(payload, data_dir)?;
    let id = s(payload, "id").ok_or_else(|| err("invalid_request", "id is required"))?.to_string();
    let enabled = payload
        .get("enabled")
        .and_then(Value::as_bool)
        .ok_or_else(|| err("invalid_request", "enabled (true/false) is required"))?;
    let mods = scan(&ctx)?;
    let m = mods.iter().find(|m| m.id == id).ok_or_else(|| err("mod_not_found", format!("no installed mod has id `{id}`")))?;
    if enabled && !m.is_valid() {
        return Err(err("mod_invalid", format!("`{id}` cannot be enabled: {}", m.errors.join("; "))));
    }
    ctx.state.set_enabled(&id, enabled);
    if !ctx.state.order.contains(&id) {
        let order: Vec<String> = eonrs_mods::ordered(&mods, &ctx.state).iter().map(|m| m.id.clone()).collect();
        ctx.state.set_order(&order);
    }
    ctx.state.save(&ctx.settings_path).map_err(|e| err("settings_unwritable", e))?;
    Ok(list_value(&ctx, &mods))
}

pub fn set_mod_order(payload: &Value, data_dir: &Path) -> OpResult {
    let mut ctx = context(payload, data_dir)?;
    let order: Vec<String> = payload
        .get("order")
        .and_then(Value::as_array)
        .ok_or_else(|| err("invalid_request", "order (array of mod ids) is required"))?
        .iter()
        .filter_map(|v| v.as_str().map(str::to_string))
        .collect();
    let mods = scan(&ctx)?;
    if let Some(bad) = order.iter().find(|id| !mods.iter().any(|m| &m.id == *id)) {
        return Err(err("mod_not_found", format!("no installed mod has id `{bad}`")));
    }
    ctx.state.set_order(&order);
    ctx.state.save(&ctx.settings_path).map_err(|e| err("settings_unwritable", e))?;
    Ok(list_value(&ctx, &mods))
}

pub fn check_conflicts(payload: &Value, data_dir: &Path) -> OpResult {
    let ctx = context(payload, data_dir)?;
    let mods = scan(&ctx)?;
    let report = eonrs_mods::check(&mods, &ctx.state);
    Ok(json!({
        "conflicts": report.conflicts,
        "dependency_problems": report.dependencies,
        "ok": report.conflicts.is_empty() && report.dependencies.is_empty(),
    }))
}

/// Largest package the hub lists and the launcher downloads (oras-modkit tools/hub.py MAX_PACKAGE).
pub const MAX_HUB_PACKAGE: u64 = 64 * 1024 * 1024;

/// Check a downloaded package against the size cap and the SHA-256 the hub list gave for it.
pub fn verify_package(path: &Path, sha256: &str, max_bytes: u64) -> Result<(), (String, String)> {
    let want = sha256.trim().to_ascii_lowercase();
    if want.len() != 64 || !want.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(err("invalid_request", "sha256 must be 64 hex digits"));
    }
    let len = std::fs::metadata(path).map_err(|e| err("install_refused", format!("{}: {e}", path.display())))?.len();
    if len > max_bytes {
        return Err(err("too_large", format!("the package is {len} bytes, over the {max_bytes}-byte limit")));
    }
    let data = std::fs::read(path).map_err(|e| err("install_refused", format!("{}: {e}", path.display())))?;
    let got = eonrs_loader::sha256_hex(&data);
    if got != want {
        return Err(err("hash_mismatch", format!("the package's SHA-256 is {got}, the hub list says {want}")));
    }
    Ok(())
}

/// payload: `path` (a .zip); optional `sha256` (checked, with the 64 MB cap, before anything
/// else: hub installs) and `replace` (an installed .zip of the same id is swapped out: updates).
pub fn install_mod(payload: &Value, data_dir: &Path) -> OpResult {
    let ctx = context(payload, data_dir)?;
    let zip = s(payload, "path").ok_or_else(|| err("invalid_request", "path to a .zip is required"))?;
    if let Some(sha) = s(payload, "sha256") {
        verify_package(Path::new(zip), sha, MAX_HUB_PACKAGE)?;
    }
    let replace = payload.get("replace").and_then(Value::as_bool).unwrap_or(false);
    let m = eonrs_mods::install_zip_with(Path::new(zip), &ctx.mods_dir, ctx.originals.as_ref(), replace)
        .map_err(|e| err("install_refused", e))?;
    let mods = scan(&ctx)?;
    let mut v = list_value(&ctx, &mods);
    v["installed"] = json!(m.id);
    Ok(v)
}

/// The enabled, valid mods in load order, handed to `eonrs_mods::apply_mods` before launch.
pub fn apply_enabled(payload: &Value, data_dir: &Path) -> Result<eonrs_mods::ApplyReport, (String, String)> {
    let ctx = context(payload, data_dir)?;
    let mods = scan(&ctx)?;
    let enabled: Vec<&InstalledMod> = eonrs_mods::ordered(&mods, &ctx.state)
        .into_iter()
        .filter(|m| ctx.state.is_enabled(&m.id) && m.is_valid())
        .collect();
    eonrs_mods::apply_mods(&ctx.prepared_dir, &enabled).map_err(|e| err("apply_failed", e))
}

pub fn build_launch_overlay(payload: &Value, data_dir: &Path) -> OpResult {
    let ctx = context(payload, data_dir)?;
    if ctx.state.enabled.is_empty() {
        return Ok(json!({ "romfs_overlay": null }));
    }
    let mods = scan(&ctx)?;
    for id in &ctx.state.enabled {
        let m = mods.iter().find(|m| &m.id == id)
            .ok_or_else(|| err("mod_missing", format!("Enabled mod {id} is missing.")))?;
        if !m.is_valid() {
            return Err(err("mod_invalid", format!("{id}: {}", m.errors.join("; "))));
        }
        if ctx.edition.as_deref().is_some_and(|edition| !m.manifest.as_ref().unwrap().game.includes(edition)) {
            return Err(err("mod_wrong_title", format!("{id} does not support the selected game.")));
        }
        if m.types().contains(&eonrs_mods::ModType::Code) {
            return Err(err("mod_needs_runtime", format!("Disable {id} before playing. Native code mods are pending.")));
        }
    }
    let report = eonrs_mods::check(&mods, &ctx.state);
    if let Some(dep) = report.dependencies.first() {
        return Err(err("mod_dependency", format!("{} depends on {}, which is {}.", dep.id, dep.dependency, dep.problem)));
    }
    let enabled: Vec<_> = eonrs_mods::ordered(&mods, &ctx.state).into_iter()
        .filter(|m| ctx.state.is_enabled(&m.id)).collect();
    let scratch = s(payload, "scratch_dir").map(Path::new)
        .filter(|p| p.is_absolute() && p.is_dir())
        .ok_or_else(|| err("invalid_request", "A launch staging directory is required."))?;
    let builder = std::env::current_exe().map_err(|e| err("mod_builder", e))?
        .with_file_name(if cfg!(windows) { "oras-mod.exe" } else { "oras-mod" });
    if !builder.is_file() {
        return Err(err("mod_builder_missing", "Install oras-mod next to the player executables, or disable the selected mods."));
    }
    let title_id = match edition_slug(ctx.edition.as_deref()) {
        "or-v1.4" => "000400000011C400",
        _ => "000400000011C500",
    };
    let overlay = eonrs_mods::apply::build_overlay(&builder, &ctx.prepared_dir, scratch, &enabled, title_id)
        .map_err(|e| err("apply_failed", e))?;
    let ordered_mods: Vec<_> = enabled.iter().map(|m| &m.id).collect();
    Ok(json!({ "romfs_overlay": overlay, "conflicts": report.conflicts, "ordered_mods": ordered_mods }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp_file(name: &str, data: &[u8]) -> PathBuf {
        let d = std::env::temp_dir().join(format!("eonrs-cli-verify-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        let p = d.join(name);
        std::fs::write(&p, data).unwrap();
        p
    }

    #[test]
    fn verify_package_accepts_matching_hash() {
        let p = tmp_file("ok.zip", b"abc");
        let sha = "BA7816BF8F01CFEA414140DE5DAE2223B00361A396177A9CB410FF61F20015AD";
        verify_package(&p, sha, 1024).unwrap();
    }

    #[test]
    fn verify_package_refuses_hash_mismatch() {
        let p = tmp_file("bad.zip", b"abd");
        let sha = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
        assert_eq!(verify_package(&p, sha, 1024).unwrap_err().0, "hash_mismatch");
        assert_eq!(verify_package(&p, "1234", 1024).unwrap_err().0, "invalid_request");
    }

    #[test]
    fn verify_package_refuses_too_large() {
        let p = tmp_file("big.zip", &[0u8; 2048]);
        let sha = eonrs_loader::sha256_hex(&[0u8; 2048]);
        assert_eq!(verify_package(&p, &sha, 1024).unwrap_err().0, "too_large");
        verify_package(&p, &sha, 2048).unwrap();
    }
}
