//! High-level loader for a user-dumped ORAS directory (`exheader.bin`, `exefs/code.bin`,
//! `romfs/static.crs`, and all `romfs/*.cro`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::code_bin::CodeBin;
use crate::cro::CroModule;
use crate::exheader::ExHeader;
use crate::{LoaderError, Result};

/// Explicit or discovered file paths for a user's ORAS dump.
#[derive(Debug, Clone)]
pub struct LoadOptions {
    pub code_bin: PathBuf,
    pub exheader: Option<PathBuf>,
    pub romfs_dir: PathBuf,
}

impl LoadOptions {
    /// Discover standard dump layout under `orig_dir`:
    /// - `<orig_dir>/exefs/code.bin` (or `<orig_dir>/code.bin`)
    /// - `<orig_dir>/exheader.bin` (optional)
    /// - `<orig_dir>/romfs/` (or `<orig_dir>/` if `.cro` files sit directly inside)
    pub fn from_orig_dir(orig_dir: &Path) -> Result<Self> {
        let code_bin = [orig_dir.join("exefs").join("code.bin"), orig_dir.join("code.bin")]
            .into_iter()
            .find(|p| p.is_file())
            .ok_or_else(|| {
                LoaderError::MissingFile(format!(
                    "could not find exefs/code.bin or code.bin under {}",
                    orig_dir.display()
                ))
            })?;

        let exheader = [
            orig_dir.join("exheader.bin"),
            orig_dir.join("exefs").join("exheader.bin"),
        ]
        .into_iter()
        .find(|p| p.is_file());

        let romfs_dir = if orig_dir.join("romfs").is_dir() {
            orig_dir.join("romfs")
        } else {
            orig_dir.to_path_buf()
        };

        Ok(Self {
            code_bin,
            exheader,
            romfs_dir,
        })
    }
}

/// Complete loaded executable image (`code.bin` + optional `static.crs` + all `*.cro` modules).
#[derive(Debug)]
pub struct GameImage {
    pub exheader: Option<ExHeader>,
    pub code_bin: CodeBin,
    pub static_crs: Option<CroModule>,
    /// CRO0 modules keyed by internal CRO module name (e.g. `"DllBattle"`).
    pub cros: BTreeMap<String, CroModule>,
}

impl GameImage {
    /// Load `code.bin`, optional `exheader.bin`, optional `static.crs`, and all `*.cro` files.
    pub fn load(opts: &LoadOptions) -> Result<Self> {
        let exheader = match &opts.exheader {
            Some(p) => Some(ExHeader::from_file(p)?),
            None => None,
        };

        let crs_path = opts.romfs_dir.join("static.crs");
        let static_crs = if crs_path.is_file() {
            Some(CroModule::from_file(&crs_path)?)
        } else {
            None
        };

        let code_bin = CodeBin::from_file(&opts.code_bin, exheader.as_ref(), static_crs.as_ref())?;

        let mut cros = BTreeMap::new();
        if opts.romfs_dir.is_dir() {
            let entries = std::fs::read_dir(&opts.romfs_dir).map_err(|source| LoaderError::Io {
                path: opts.romfs_dir.display().to_string(),
                source,
            })?;

            let mut cro_paths = Vec::new();
            for entry in entries {
                let entry = entry.map_err(|source| LoaderError::Io {
                    path: opts.romfs_dir.display().to_string(),
                    source,
                })?;
                let path = entry.path();
                if path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("cro"))
                {
                    cro_paths.push(path);
                }
            }
            cro_paths.sort();

            for path in cro_paths {
                let cro = CroModule::from_file(&path)?;
                cros.insert(cro.name.clone(), cro);
            }
        }

        Ok(Self {
            exheader,
            code_bin,
            static_crs,
            cros,
        })
    }

    /// Total unpadded `.text` bytes across `code.bin` and all loaded CRO modules.
    pub fn total_text_bytes(&self) -> u64 {
        let mut total = self.code_bin.text.size as u64;
        for cro in self.cros.values() {
            if let Some(seg) = cro.text_segment() {
                total += seg.size as u64;
            }
        }
        total
    }
}
