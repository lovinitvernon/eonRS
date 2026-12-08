//! Parser for the Nintendo 3DS Extended Header (`exheader.bin`) System Control Info
//! (`CodeSetInfo`) describing `.text`, `.rodata`, `.data`, and `.bss` layout in `code.bin`.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{read_u32_le, LoaderError, Result};

/// 3DS virtual memory page size (4 KiB).
pub const PAGE_SIZE: u32 = 0x1000;

/// Minimum bytes needed to read SCI `CodeSetInfo` (up through `bss_size` at `0x3C..0x40`).
const MIN_EXHEADER_LEN: usize = 0x40;

/// One section entry from the 3DS ExHeader `CodeSetInfo`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSetSectionInfo {
    /// Guest virtual address where the section is mapped.
    pub address: u32,
    /// Number of 4 KiB pages allocated in `code.bin`.
    pub num_max_pages: u32,
    /// Unpadded byte size of the section.
    pub size: u32,
}

impl CodeSetSectionInfo {
    /// Padded byte length inside `code.bin`.
    pub fn padded_size(&self) -> u32 {
        self.num_max_pages.saturating_mul(PAGE_SIZE)
    }
}

/// Parsed System Control Info (`CodeSetInfo`) from `exheader.bin`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExHeader {
    pub process_name: String,
    pub text: CodeSetSectionInfo,
    pub rodata: CodeSetSectionInfo,
    pub data: CodeSetSectionInfo,
    pub bss_size: u32,
}

impl ExHeader {
    /// Load and parse an `exheader.bin` file from disk.
    pub fn from_file(path: &Path) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|source| LoaderError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(&bytes)
    }

    /// Parse SCI `CodeSetInfo` from raw `exheader.bin` bytes.
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        if bytes.len() < MIN_EXHEADER_LEN {
            return Err(LoaderError::InvalidExHeader(format!(
                "expected at least 0x{MIN_EXHEADER_LEN:X} bytes, got 0x{:X}",
                bytes.len()
            )));
        }

        let name_end = bytes[0..8].iter().position(|&b| b == 0).unwrap_or(8);
        let process_name = String::from_utf8_lossy(&bytes[0..name_end]).into_owned();

        let text = parse_section(bytes, 0x10)?;
        let rodata = parse_section(bytes, 0x20)?;
        let data = parse_section(bytes, 0x30)?;
        let bss_size = read_u32_le(bytes, 0x3C).ok_or_else(|| {
            LoaderError::InvalidExHeader("truncated bss_size at 0x3C".to_string())
        })?;

        if text.size == 0 || text.num_max_pages == 0 {
            return Err(LoaderError::InvalidExHeader(
                ".text section has zero size or zero pages".to_string(),
            ));
        }

        Ok(Self {
            process_name,
            text,
            rodata,
            data,
            bss_size,
        })
    }

    /// Total expected byte size of `code.bin` (`(text + rodata + data) * 0x1000`).
    pub fn expected_code_bin_size(&self) -> usize {
        (self.text.padded_size() as usize)
            .saturating_add(self.rodata.padded_size() as usize)
            .saturating_add(self.data.padded_size() as usize)
    }
}

fn parse_section(bytes: &[u8], offset: usize) -> Result<CodeSetSectionInfo> {
    let address = read_u32_le(bytes, offset).ok_or_else(|| {
        LoaderError::InvalidExHeader(format!("truncated section address at 0x{offset:X}"))
    })?;
    let num_max_pages = read_u32_le(bytes, offset + 4).ok_or_else(|| {
        LoaderError::InvalidExHeader(format!("truncated section pages at 0x{:X}", offset + 4))
    })?;
    let size = read_u32_le(bytes, offset + 8).ok_or_else(|| {
        LoaderError::InvalidExHeader(format!("truncated section size at 0x{:X}", offset + 8))
    })?;
    Ok(CodeSetSectionInfo {
        address,
        num_max_pages,
        size,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_valid_exheader() {
        let mut buf = vec![0u8; 0x400];
        buf[0..7].copy_from_slice(b"sango-2");
        // .text
        buf[0x10..0x14].copy_from_slice(&0x0010_0000u32.to_le_bytes());
        buf[0x14..0x18].copy_from_slice(&2u32.to_le_bytes());
        buf[0x18..0x1C].copy_from_slice(&0x1800u32.to_le_bytes());
        // .rodata
        buf[0x20..0x24].copy_from_slice(&0x0010_2000u32.to_le_bytes());
        buf[0x24..0x28].copy_from_slice(&1u32.to_le_bytes());
        buf[0x28..0x2C].copy_from_slice(&0x400u32.to_le_bytes());
        // .data
        buf[0x30..0x34].copy_from_slice(&0x0010_3000u32.to_le_bytes());
        buf[0x34..0x38].copy_from_slice(&1u32.to_le_bytes());
        buf[0x38..0x3C].copy_from_slice(&0x200u32.to_le_bytes());
        // .bss
        buf[0x3C..0x40].copy_from_slice(&0x800u32.to_le_bytes());

        let eh = ExHeader::parse(&buf).expect("should parse");
        assert_eq!(eh.process_name, "sango-2");
        assert_eq!(eh.text.address, 0x0010_0000);
        assert_eq!(eh.text.size, 0x1800);
        assert_eq!(eh.rodata.address, 0x0010_2000);
        assert_eq!(eh.data.address, 0x0010_3000);
        assert_eq!(eh.bss_size, 0x800);
        assert_eq!(eh.expected_code_bin_size(), 4 * 0x1000);
    }
}
