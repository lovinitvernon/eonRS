//! Loader for user-supplied Pokémon ORAS 3DS binaries (`exheader.bin`, `code.bin`,
//! `static.crs`, and `romfs/*.cro`).
//!
//! No game files are bundled with this crate; callers pass paths to their own legally
//! dumped game directory.

pub mod bundle;
pub mod code_bin;
pub mod cro;
pub mod exheader;

pub use bundle::{GameImage, LoadOptions};
pub use code_bin::{CodeBin, CodeSection, CodeSectionKind, LayoutSource};
pub use cro::{
    CroHeader, CroModule, ExportedNamedSymbol, ImportModule, Relocation, Segment, SegmentId,
    SegmentTag,
};
pub use exheader::{CodeSetSectionInfo, ExHeader};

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
