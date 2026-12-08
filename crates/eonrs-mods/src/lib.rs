//! Mod management for the eonRS launcher: find mods (folders or .zip files with a
//! `mod.toml`), check them, keep the enabled list and load order, report missing
//! dependencies and conflicts, and hand the enabled mods to [`apply_mods`].
//!
//! A mod is laid out like an oras-modkit mod:
//!
//! ```text
//! my-mod/
//!   mod.toml          id, name, author, version, game, load_order, dependencies, type
//!   data/*.toml       table edits (type = "data")
//!   assets/...        new RomFS files or .bps patches (type = "assets")
//!   code/*.toml       code.bin patches (type = "code")
//! ```
//!
//! No game files are read here except the player's own, to hash them.

pub mod apply;
pub mod manifest;
pub mod originals;
pub mod source;
pub mod state;
pub mod touches;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde::Serialize;

pub use apply::{apply_mods, ApplyReport, ApplyStatus};
pub use manifest::{GameTarget, Manifest, ModType};
pub use originals::OriginalIndex;
pub use source::{ModFile, ModSource};
pub use state::ModState;
pub use touches::Touch;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("I/O error at {0}: {1}")]
    Io(String, #[source] std::io::Error),
    #[error("{0}")]
    Invalid(String),
}

pub type Result<T> = std::result::Result<T, Error>;

/// The default mods folder: `%LOCALAPPDATA%\eonRS\mods`.
pub fn default_mods_dir() -> PathBuf {
    if let Ok(d) = std::env::var("LOCALAPPDATA") {
        return PathBuf::from(d).join("eonRS").join("mods");
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h).join(".local").join("share").join("eonRS").join("mods");
    }
    std::env::temp_dir().join("eonRS-mods")
}

/// One mod found in the mods folder, valid or not.
#[derive(Debug, Clone, Serialize)]
pub struct InstalledMod {
    /// The manifest id, or the folder/zip name when the manifest could not be read.
    pub id: String,
    pub manifest: Option<Manifest>,
    pub source: Option<ModSource>,
    /// Folder or zip name inside the mods folder.
    pub entry_name: String,
    pub files: Vec<ModFile>,
    /// What the mod changes, for conflict checks.
    pub touches: Vec<Touch>,
    /// Problems that stop the mod from being enabled.
    pub errors: Vec<String>,
    /// Problems worth showing that do not stop it.
    pub warnings: Vec<String>,
}

impl InstalledMod {
    pub fn is_valid(&self) -> bool {
        self.errors.is_empty() && self.manifest.is_some()
    }

    pub fn types(&self) -> &[ModType] {
        self.manifest.as_ref().map(|m| m.types.as_slice()).unwrap_or(&[])
    }
}

/// Load and check one mod folder or zip.
pub fn load_mod(path: &Path, originals: Option<&OriginalIndex>) -> InstalledMod {
    let entry_name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mut m = InstalledMod {
        id: entry_name.trim_end_matches(".zip").trim_end_matches(".ZIP").to_string(),
        manifest: None,
        source: None,
        entry_name,
        files: Vec::new(),
        touches: Vec::new(),
        errors: Vec::new(),
        warnings: Vec::new(),
    };
    let src = match ModSource::open(path) {
        Ok(s) => s,
        Err(e) => {
            m.errors.push(e.to_string());
            return m;
        }
    };
    match src.read_string("mod.toml").map_err(|e| vec![e.to_string()]).and_then(|t| manifest::parse(&t)) {
        Ok(man) => {
            m.id = man.id.clone();
            m.manifest = Some(man);
        }
        Err(errs) => m.errors.extend(errs),
    }
    match src.files() {
        Ok(f) => m.files = f,
        Err(e) => m.errors.push(e.to_string()),
    }
    check_contents(&src, &mut m, originals);
    m.source = Some(src);
    m
}

fn check_contents(src: &ModSource, m: &mut InstalledMod, originals: Option<&OriginalIndex>) {
    let has = |dir: &str| m.files.iter().any(|f| f.path.starts_with(dir));
    let (has_data, has_assets, has_code) = (has("data/"), has("assets/"), has("code/"));
    if let Some(man) = &m.manifest {
        for (t, present, dir) in
            [(ModType::Data, has_data, "data/"), (ModType::Assets, has_assets, "assets/"), (ModType::Code, has_code, "code/")]
        {
            let declared = man.types.contains(&t);
            if declared && !present {
                m.warnings.push(format!("type includes {t:?} but there is no {dir} folder").to_lowercase());
            }
            if !declared && present {
                m.errors.push(format!("{dir} is present but type does not include \"{}\"", dir.trim_end_matches('/')));
            }
        }
    }
    for f in &m.files {
        let top = f.path.split('/').next().unwrap_or("");
        let known = f.path == "mod.toml" || matches!(top, "data" | "assets" | "code")
            || f.path.eq_ignore_ascii_case("readme.md") || f.path.eq_ignore_ascii_case("readme.txt")
            || f.path.eq_ignore_ascii_case("license") || f.path.to_ascii_lowercase().starts_with("license.");
        if !known {
            m.warnings.push(format!("{} is outside data/, assets/ and code/ and will be ignored", f.path));
        }
    }

    // Refuse unmodified original game files, wherever they sit in the mod.
    if let Some(idx) = originals {
        for f in &m.files {
            if f.path == "mod.toml" || !idx.has_size(f.size) {
                continue;
            }
            match src.read(&f.path) {
                Ok(data) => {
                    if let Some(orig) = idx.find(&data) {
                        m.errors.push(format!(
                            "{} is an unmodified original game file ({orig}); mods may only ship changed files or .bps patches",
                            f.path
                        ));
                    }
                }
                Err(e) => m.errors.push(e.to_string()),
            }
        }
    }

    match touches::collect(src, &m.files) {
        Ok(t) => m.touches = t,
        Err(errs) => m.errors.extend(errs),
    }
}

/// Every mod in the mods folder (folders with a mod.toml and .zip files), sorted by name.
/// Duplicate ids are errors on each copy.
pub fn scan(mods_dir: &Path, originals: Option<&OriginalIndex>) -> Result<Vec<InstalledMod>> {
    let mut out = Vec::new();
    if !mods_dir.exists() {
        return Ok(out);
    }
    let rd = std::fs::read_dir(mods_dir).map_err(|e| Error::Io(mods_dir.display().to_string(), e))?;
    let mut paths: Vec<PathBuf> = rd.flatten().map(|e| e.path()).collect();
    paths.sort();
    for p in paths {
        let name = p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        if name.starts_with('.') || !(p.is_dir() || source::is_zip(&p)) {
            continue;
        }
        out.push(load_mod(&p, originals));
    }
    let mut count: HashMap<String, usize> = HashMap::new();
    for m in &out {
        *count.entry(m.id.clone()).or_default() += 1;
    }
    for m in &mut out {
        if count[&m.id] > 1 {
            m.errors.push(format!("another mod in the folder also has id `{}`", m.id));
        }
    }
    Ok(out)
}

/// Mods in load order: the saved order first, then new mods by (load_order, id).
pub fn ordered<'a>(mods: &'a [InstalledMod], state: &ModState) -> Vec<&'a InstalledMod> {
    let pos: HashMap<&str, usize> = state.order.iter().enumerate().map(|(i, id)| (id.as_str(), i)).collect();
    let mut v: Vec<&InstalledMod> = mods.iter().collect();
    v.sort_by(|a, b| {
        let key = |m: &InstalledMod| {
            (pos.get(m.id.as_str()).copied().unwrap_or(usize::MAX), m.manifest.as_ref().map_or(0, |x| x.load_order), m.id.clone())
        };
        key(a).cmp(&key(b))
    });
    v
}

/// Two or more enabled mods changing the same thing. The last one in load order wins.
#[derive(Debug, Clone, Serialize)]
pub struct Conflict {
    /// The mods involved, in load order.
    pub mods: Vec<String>,
    /// The mod whose change is used.
    pub winner: String,
    /// What they both change (first few), and how many in all.
    pub items: Vec<String>,
    pub count: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct DependencyProblem {
    pub id: String,
    pub dependency: String,
    /// "missing" (not installed), "disabled", "invalid" or "after" (loads after this mod).
    pub problem: String,
}

#[derive(Debug, Clone, Default, Serialize)]
pub struct CheckReport {
    pub conflicts: Vec<Conflict>,
    pub dependencies: Vec<DependencyProblem>,
}

/// Conflicts and dependency problems among the enabled mods, in load order.
pub fn check(mods: &[InstalledMod], state: &ModState) -> CheckReport {
    let order = ordered(mods, state);
    let enabled: Vec<&InstalledMod> = order.iter().copied().filter(|m| state.is_enabled(&m.id)).collect();
    let mut report = CheckReport::default();

    let position: HashMap<&str, usize> = enabled.iter().enumerate().map(|(i, m)| (m.id.as_str(), i)).collect();
    for m in &enabled {
        let Some(man) = &m.manifest else { continue };
        for dep in &man.dependencies {
            let installed = mods.iter().find(|x| &x.id == dep);
            let problem = match installed {
                None => "missing",
                Some(d) if !d.is_valid() => "invalid",
                Some(_) if !state.is_enabled(dep) => "disabled",
                Some(_) if position.get(dep.as_str()) > position.get(m.id.as_str()) => "after",
                _ => continue,
            };
            report.dependencies.push(DependencyProblem { id: m.id.clone(), dependency: dep.clone(), problem: problem.into() });
        }
    }

    // key -> mods touching it, in load order
    let mut by_key: BTreeMap<&str, (Vec<&str>, &str)> = BTreeMap::new();
    for m in &enabled {
        for t in &m.touches {
            let e = by_key.entry(t.key.as_str()).or_insert((Vec::new(), t.label.as_str()));
            if !e.0.contains(&m.id.as_str()) {
                e.0.push(m.id.as_str());
            }
        }
    }
    let mut groups: BTreeMap<Vec<&str>, Vec<&str>> = BTreeMap::new();
    for (_, (ids, label)) in by_key {
        if ids.len() > 1 {
            groups.entry(ids).or_default().push(label);
        }
    }
    let mut conflicts: Vec<Conflict> = groups
        .into_iter()
        .map(|(ids, labels)| Conflict {
            winner: ids.last().unwrap().to_string(),
            mods: ids.iter().map(|s| s.to_string()).collect(),
            count: labels.len(),
            items: labels.iter().take(12).map(|s| s.to_string()).collect(),
        })
        .collect();
    conflicts.sort_by_key(|c| c.mods.iter().map(|id| position[id.as_str()]).collect::<Vec<_>>());
    report.conflicts = conflicts;
    report
}

/// Copy a mod .zip into the mods folder after checking it. Refuses invalid mods (including
/// ones that ship unmodified original files) and ids that are already installed.
pub fn install_zip(zip: &Path, mods_dir: &Path, originals: Option<&OriginalIndex>) -> Result<InstalledMod> {
    install_zip_with(zip, mods_dir, originals, false)
}

/// Like [`install_zip`]; with `replace`, a mod of the same id that is installed as a `.zip`
/// (an update from the hub) is removed once the new package has passed every check.
/// Mods installed as folders are never removed.
pub fn install_zip_with(zip: &Path, mods_dir: &Path, originals: Option<&OriginalIndex>, replace: bool) -> Result<InstalledMod> {
    if !source::is_zip(zip) {
        return Err(Error::Invalid(format!("{} is not a .zip file", zip.display())));
    }
    let m = load_mod(zip, originals);
    if !m.errors.is_empty() {
        return Err(Error::Invalid(m.errors.join("; ")));
    }
    let existing = scan(mods_dir, None)?;
    let same: Vec<&InstalledMod> = existing.iter().filter(|x| x.id == m.id).collect();
    if let Some(other) = same.first() {
        let all_zips = same.iter().all(|x| matches!(x.source, Some(ModSource::Zip { .. })));
        if !replace {
            return Err(Error::Invalid(format!(
                "a mod with id `{}` is already installed ({}); remove it first",
                m.id, other.entry_name
            )));
        }
        if !all_zips {
            return Err(Error::Invalid(format!(
                "`{}` is installed as a folder ({}); remove it yourself before updating",
                m.id, other.entry_name
            )));
        }
    }
    std::fs::create_dir_all(mods_dir).map_err(|e| Error::Io(mods_dir.display().to_string(), e))?;
    let dest = mods_dir.join(format!("{}.zip", m.id));
    let staged = mods_dir.join(format!(".{}.zip.part", m.id));
    std::fs::copy(zip, &staged).map_err(|e| Error::Io(staged.display().to_string(), e))?;
    if replace {
        for old in &same {
            let p = mods_dir.join(&old.entry_name);
            std::fs::remove_file(&p).map_err(|e| Error::Io(p.display().to_string(), e))?;
        }
    } else if dest.exists() {
        let _ = std::fs::remove_file(&staged);
        return Err(Error::Invalid(format!("{} already exists", dest.display())));
    }
    if dest.exists() {
        // a non-mod file squatting on <id>.zip
        let _ = std::fs::remove_file(&staged);
        return Err(Error::Invalid(format!("{} already exists", dest.display())));
    }
    std::fs::rename(&staged, &dest).map_err(|e| Error::Io(dest.display().to_string(), e))?;
    Ok(load_mod(&dest, originals))
}
