//! Loader for user-supplied Pokémon ORAS 3DS binaries (`exheader.bin`, `code.bin`,
//! `static.crs`, and `romfs/*.cro`).
//!
//! No game files are bundled with this crate; callers pass paths to their own legally
//! dumped game directory.

pub mod blz;
pub mod bundle;
pub mod code_bin;
pub mod container;
pub mod cro;
pub mod exheader;
pub mod paths;
pub mod prepare;
pub mod sha256;
pub mod sysfont;

pub use blz::decompress_blz;
pub use bundle::{GameImage, LoadOptions};
pub use code_bin::{CodeBin, CodeSection, CodeSectionKind, LayoutSource};
pub use container::{
    extract_container, extract_container_from_reader, extract_romfs_tree, extract_romfs_tree_from_reader,
    list_romfs, romfs_file_hashes, romfs_file_hashes_from_reader, ExtractedContainer, RomfsEntry,
    RomfsExtractStats,
};
pub use cro::{
    CroHeader, CroModule, ExportedNamedSymbol, ImportModule, Relocation, Segment, SegmentId,
    SegmentTag,
};
pub use exheader::{CodeSetSectionInfo, ExHeader};
pub use prepare::{
    prepare_from_containers, OrasEdition, PreparedGameReport, AS_V14_CODE_SHA256,
    OR_V14_CODE_SHA256,
};
pub use sha256::{sha256, sha256_hex};

use thiserror::Error;

/// Errors returned while loading or parsing 3DS binaries.
#[derive(Debug, Error)]
pub enum LoaderError {
    #[error("I/O error at {path}: {source}")]
    Io {
        path: String,
        #[source]
        source: std::io::Error,
    },

    #[error("invalid ExHeader: {0}")]
    InvalidExHeader(String),

    #[error("invalid code.bin: {0}")]
    InvalidCodeBin(String),

    #[error("invalid CRO0/CRS module ({module}): {reason}")]
    InvalidCro { module: String, reason: String },

    #[error("invalid 3DS container ({path}): {reason}")]
    InvalidContainer { path: String, reason: String },

    #[error("'{path}' is encrypted. eonRS never bundles or downloads encryption keys. Please decrypt your own dump on your 3DS using GodMode9 (select the .3ds/.cia -> NCSD/CIA image options -> Decrypt file) and try again.")]
    EncryptedContainer { path: String },

    #[error("extracted code.bin SHA-256 ({actual}) does not match verified Pokémon Alpha Sapphire v1.4 or Omega Ruby v1.4. Make sure you supplied a decrypted ORAS base game and the official v1.4 update CIA.")]
    HashMismatch { actual: String },

    #[error("missing required game file: {0}")]
    MissingFile(String),
}

pub type Result<T> = std::result::Result<T, LoaderError>;

pub(crate) fn read_u32_le(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}

pub(crate) fn read_i32_le(bytes: &[u8], offset: usize) -> Option<i32> {
    let slice = bytes.get(offset..offset + 4)?;
    Some(i32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]]))
}
