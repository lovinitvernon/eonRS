//! High-level base + v1.4 update CIA overlay, SHA-256 verification against known
//! Pokémon Alpha Sapphire / Omega Ruby v1.4 hashes, and export to user-local data folder.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::container::{extract_container, extract_romfs_tree};
use crate::sha256::sha256_hex;
use crate::{LoaderError, Result};

/// Verified SHA-256 of Pokémon Alpha Sapphire v1.4 decompressed `code.bin` (5,439,488 bytes).
pub const AS_V14_CODE_SHA256: &str =
    "d0e00228973241650f05a0dd01e4a2f798b23b58426521ea14195ce01caf938e";
/// Verified SHA-256 of Pokémon Omega Ruby v1.4 decompressed `code.bin` (5,439,488 bytes).
pub const OR_V14_CODE_SHA256: &str =
    "ff2ce8f4e95ce7dd0448629be43a8e6524df8ed81a848f52bddc5da06ffd7e80";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum OrasEdition {
    AlphaSapphireV14,
    OmegaRubyV14,
}

impl OrasEdition {
    pub fn label(self) -> &'static str {
        match self {
            Self::AlphaSapphireV14 => "Pokémon Alpha Sapphire v1.4",
            Self::OmegaRubyV14 => "Pokémon Omega Ruby v1.4",
        }
    }

    pub fn folder_slug(self) -> &'static str {
        match self {
            Self::AlphaSapphireV14 => "as-v1.4",
            Self::OmegaRubyV14 => "or-v1.4",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PreparedGameReport {
    pub edition: OrasEdition,
    pub code_sha256: String,
    pub code_bytes: usize,
    pub cro_count: usize,
    pub has_static_crs: bool,
    pub output_dir: String,
    /// Files in the prepared `romfs/` (base RomFS with the update's laid over it).
    #[serde(default)]
    pub romfs_files: usize,
    #[serde(default)]
    pub romfs_bytes: u64,
}

/// Extract base `.3ds`/`.cci`/`.cia` + overlay v1.4 update `.cia` in memory, verify the
/// resulting `code.bin` SHA-256 against known AS/OR v1.4 hashes, and write the extracted
/// files ONLY into `output_dir` (user-local data folder, never the repository).
pub fn prepare_from_containers(
    base_path: &Path,
    update_path: &Path,
    output_dir: &Path,
) -> Result<PreparedGameReport> {
    let mut merged = extract_container(base_path)?;
    let update = extract_container(update_path)?;

    // Overlay v1.4 update ExHeader, code.bin, static.crs, and any updated CROs over base.
    if update.exheader_bytes.is_some() {
        merged.exheader_bytes = update.exheader_bytes;
    }
    if update.code_bin.is_some() {
        merged.code_bin = update.code_bin;
    }
    if update.static_crs.is_some() {
        merged.static_crs = update.static_crs;
    }
    for (name, bytes) in update.cro_files {
        merged.cro_files.insert(name, bytes);
    }

    let code_bin = merged.code_bin.ok_or_else(|| LoaderError::InvalidCodeBin(
        "neither base nor update container contained ExeFS .code".to_string(),
    ))?;

    let code_sha256 = sha256_hex(&code_bin);
    let edition = match code_sha256.as_str() {
        AS_V14_CODE_SHA256 => OrasEdition::AlphaSapphireV14,
        OR_V14_CODE_SHA256 => OrasEdition::OmegaRubyV14,
        _ => {
            return Err(LoaderError::HashMismatch {
                actual: code_sha256,
            });
        }
    };

    // Write extracted files into user-local `output_dir/<edition>/` (exheader.bin, exefs/code.bin, romfs/**).
    let target_root = output_dir.join(edition.folder_slug());
    let exefs_dir = target_root.join("exefs");
    let romfs_dir = target_root.join("romfs");
    std::fs::create_dir_all(&exefs_dir).map_err(|source| LoaderError::Io {
        path: exefs_dir.display().to_string(),
        source,
    })?;
    std::fs::create_dir_all(&romfs_dir).map_err(|source| LoaderError::Io {
        path: romfs_dir.display().to_string(),
        source,
    })?;

    if let Some(eh) = &merged.exheader_bytes {
        let p = target_root.join("exheader.bin");
        std::fs::write(&p, eh).map_err(|source| LoaderError::Io {
            path: p.display().to_string(),
            source,
        })?;
    }
    let code_out = exefs_dir.join("code.bin");
    std::fs::write(&code_out, &code_bin).map_err(|source| LoaderError::Io {
        path: code_out.display().to_string(),
        source,
    })?;
    // Full RomFS: the base game's, then the update's over it (an update's files replace the
    // base's; files only the base has stay).
    extract_romfs_tree(base_path, &romfs_dir)?;
    extract_romfs_tree(update_path, &romfs_dir)?;
    let (romfs_files, romfs_bytes) = count_tree(&romfs_dir)?;

    if let Some(crs) = &merged.static_crs {
        let p = romfs_dir.join("static.crs");
        std::fs::write(&p, crs).map_err(|source| LoaderError::Io {
            path: p.display().to_string(),
            source,
        })?;
    }
    for (name, bytes) in &merged.cro_files {
        let p = romfs_dir.join(name);
        std::fs::write(&p, bytes).map_err(|source| LoaderError::Io {
            path: p.display().to_string(),
            source,
        })?;
    }

    Ok(PreparedGameReport {
        edition,
        code_sha256,
        code_bytes: code_bin.len(),
        cro_count: merged.cro_files.len(),
        has_static_crs: merged.static_crs.is_some(),
        output_dir: target_root.display().to_string(),
        romfs_files,
        romfs_bytes,
    })
}

fn count_tree(dir: &Path) -> Result<(usize, u64)> {
    let mut files = 0;
    let mut bytes = 0;
    let rd = std::fs::read_dir(dir).map_err(|source| LoaderError::Io { path: dir.display().to_string(), source })?;
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            let (f, b) = count_tree(&p)?;
            files += f;
            bytes += b;
        } else {
            files += 1;
            bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
        }
    }
    Ok((files, bytes))
}
