//! SHA-256 index of the player's original game files, so a mod that ships an unmodified
//! original file can be refused. The index holds paths, sizes and hashes only, and lives in
//! the user-local prepared folder (`<prepared>/original-hashes.json`), never in a repository.

use std::collections::{BTreeMap, HashMap};
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{Error, Result};

pub const INDEX_FILE: &str = "original-hashes.json";

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct OriginalIndex {
    pub version: u32,
    /// "romfs/a/0/1/3" -> (size, sha256 hex). Paths: `romfs/...`, `exefs/code.bin`, `exheader.bin`.
    pub files: BTreeMap<String, (u64, String)>,
    /// True when built from the full containers (every RomFS file), false when it only covers
    /// the files in the prepared folder (code.bin, exheader, CROs).
    pub complete: bool,
    #[serde(skip)]
    by_size: HashMap<u64, Vec<(String, String)>>,
}

impl OriginalIndex {
    fn finish(mut self) -> Self {
        self.by_size.clear();
        for (path, (size, hash)) in &self.files {
            self.by_size.entry(*size).or_default().push((hash.clone(), path.clone()));
        }
        self
    }

    /// Build the full index from the player's base game and v1.4 update containers plus the
    /// prepared folder, and save it to `<prepared_dir>/original-hashes.json`.
    pub fn build(prepared_dir: &Path, base: &Path, update: &Path) -> Result<OriginalIndex> {
        let mut idx = Self::from_prepared_dir(prepared_dir)?;
        for container in [base, update] {
            let hashes = eonrs_loader::romfs_file_hashes(container)
                .map_err(|e| Error::Invalid(format!("hashing {}: {e}", container.display())))?;
            for (path, v) in hashes {
                // the base and update copies of a path are both originals: keep both
                let key = format!("romfs/{path}");
                if idx.files.get(&key).is_some_and(|old| old != &v) {
                    idx.files.insert(format!("{key}#base"), idx.files[&key].clone());
                }
                idx.files.insert(key, v);
            }
        }
        idx.complete = true;
        let idx = idx.finish();
        let text = serde_json::to_string(&idx).map_err(|e| Error::Invalid(e.to_string()))?;
        let out = prepared_dir.join(INDEX_FILE);
        std::fs::write(&out, text).map_err(|e| Error::Io(out.display().to_string(), e))?;
        Ok(idx)
    }

    /// Load the saved index, or index the files of the prepared folder when there is none.
    pub fn load(prepared_dir: &Path) -> Result<OriginalIndex> {
        let p = prepared_dir.join(INDEX_FILE);
        if p.is_file() {
            let text = std::fs::read_to_string(&p).map_err(|e| Error::Io(p.display().to_string(), e))?;
            let idx: OriginalIndex =
                serde_json::from_str(&text).map_err(|e| Error::Invalid(format!("{}: {e}", p.display())))?;
            return Ok(idx.finish());
        }
        Ok(Self::from_prepared_dir(prepared_dir)?.finish())
    }

    fn from_prepared_dir(prepared_dir: &Path) -> Result<OriginalIndex> {
        let mut idx = OriginalIndex { version: 1, ..Default::default() };
        if prepared_dir.is_dir() {
            hash_tree(prepared_dir, prepared_dir, &mut idx.files)?;
        }
        Ok(idx)
    }

    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Whether a file of this size could be an original (cheap pre-check before hashing).
    pub fn has_size(&self, size: u64) -> bool {
        self.by_size.contains_key(&size)
    }

    /// The original path whose bytes equal `data`, if any.
    pub fn find(&self, data: &[u8]) -> Option<&str> {
        let cands = self.by_size.get(&(data.len() as u64))?;
        let h = eonrs_loader::sha256_hex(data);
        cands.iter().find(|(hash, _)| *hash == h).map(|(_, p)| p.trim_end_matches("#base"))
    }
}

fn hash_tree(root: &Path, dir: &Path, out: &mut BTreeMap<String, (u64, String)>) -> Result<()> {
    let rd = std::fs::read_dir(dir).map_err(|e| Error::Io(dir.display().to_string(), e))?;
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            hash_tree(root, &p, out)?;
        } else if p.file_name().is_some_and(|n| n != INDEX_FILE) {
            let data = std::fs::read(&p).map_err(|e| Error::Io(p.display().to_string(), e))?;
            let rel = p.strip_prefix(root).unwrap_or(&p).to_string_lossy().replace('\\', "/");
            out.insert(rel, (data.len() as u64, eonrs_loader::sha256_hex(&data)));
        }
    }
    Ok(())
}
