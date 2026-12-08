//! Reading a mod's files from a folder or a .zip.

use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::{Error, Result};

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "lowercase", tag = "kind")]
pub enum ModSource {
    Folder { path: PathBuf },
    /// `prefix` is the folder inside the zip that holds `mod.toml` ("" for the root).
    Zip { path: PathBuf, prefix: String },
}

/// One file of a mod: its path relative to the mod root (with `/`) and its size.
#[derive(Debug, Clone, Serialize)]
pub struct ModFile {
    pub path: String,
    pub size: u64,
}

impl ModSource {
    /// Open a folder or .zip as a mod source. Fails when no `mod.toml` is found.
    pub fn open(path: &Path) -> Result<ModSource> {
        if path.is_dir() {
            if !path.join("mod.toml").is_file() {
                return Err(Error::Invalid("no mod.toml in the folder".into()));
            }
            return Ok(ModSource::Folder { path: path.to_path_buf() });
        }
        if !is_zip(path) {
            return Err(Error::Invalid("not a folder or .zip".into()));
        }
        let mut zip = open_zip(path)?;
        let names: Vec<String> = zip.file_names().map(str::to_string).collect();
        let prefix = if names.iter().any(|n| n == "mod.toml") {
            String::new()
        } else {
            let tops: Vec<&String> = names
                .iter()
                .filter(|n| n.ends_with("/mod.toml") && n.matches('/').count() == 1)
                .collect();
            match tops.as_slice() {
                [one] => one.trim_end_matches("mod.toml").to_string(),
                [] => return Err(Error::Invalid("no mod.toml at the root of the zip or in its top folder".into())),
                _ => return Err(Error::Invalid("the zip holds more than one mod.toml; one mod per zip".into())),
            }
        };
        // reject entries that would escape the mod root
        for i in 0..zip.len() {
            let f = zip.by_index(i).map_err(zip_err)?;
            if f.enclosed_name().is_none() {
                return Err(Error::Invalid(format!("unsafe path in zip: {}", f.name())));
            }
        }
        Ok(ModSource::Zip { path: path.to_path_buf(), prefix })
    }

    pub fn path(&self) -> &Path {
        match self {
            ModSource::Folder { path } | ModSource::Zip { path, .. } => path,
        }
    }

    /// Every file of the mod (not directories), sorted by path.
    pub fn files(&self) -> Result<Vec<ModFile>> {
        let mut out = Vec::new();
        match self {
            ModSource::Folder { path } => walk(path, path, &mut out)?,
            ModSource::Zip { path, prefix } => {
                let mut zip = open_zip(path)?;
                for i in 0..zip.len() {
                    let f = zip.by_index(i).map_err(zip_err)?;
                    if f.is_dir() {
                        continue;
                    }
                    if let Some(rel) = f.name().strip_prefix(prefix.as_str()) {
                        out.push(ModFile { path: rel.to_string(), size: f.size() });
                    }
                }
            }
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    /// Read one file by its mod-relative path.
    pub fn read(&self, rel: &str) -> Result<Vec<u8>> {
        match self {
            ModSource::Folder { path } => {
                let p = path.join(rel);
                std::fs::read(&p).map_err(|e| Error::Io(p.display().to_string(), e))
            }
            ModSource::Zip { path, prefix } => {
                let mut zip = open_zip(path)?;
                let mut f = zip.by_name(&format!("{prefix}{rel}")).map_err(zip_err)?;
                let mut buf = Vec::with_capacity(f.size() as usize);
                f.read_to_end(&mut buf).map_err(|e| Error::Io(rel.to_string(), e))?;
                Ok(buf)
            }
        }
    }

    pub fn read_string(&self, rel: &str) -> Result<String> {
        String::from_utf8(self.read(rel)?).map_err(|_| Error::Invalid(format!("{rel} is not UTF-8 text")))
    }
}

pub fn is_zip(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("zip"))
}

fn open_zip(path: &Path) -> Result<zip::ZipArchive<File>> {
    let f = File::open(path).map_err(|e| Error::Io(path.display().to_string(), e))?;
    zip::ZipArchive::new(f).map_err(zip_err)
}

fn zip_err(e: zip::result::ZipError) -> Error {
    Error::Invalid(format!("zip: {e}"))
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<ModFile>) -> Result<()> {
    let rd = std::fs::read_dir(dir).map_err(|e| Error::Io(dir.display().to_string(), e))?;
    for entry in rd {
        let entry = entry.map_err(|e| Error::Io(dir.display().to_string(), e))?;
        let p = entry.path();
        let ft = entry.file_type().map_err(|e| Error::Io(p.display().to_string(), e))?;
        if ft.is_dir() {
            walk(root, &p, out)?;
        } else if ft.is_file() {
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            let size = entry.metadata().map(|m| m.len()).unwrap_or(0);
            out.push(ModFile { path: rel, size });
        }
    }
    Ok(())
}
