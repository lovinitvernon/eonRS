//! Loader for the decrypted 3DS ExeFS `code.bin` executable image.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::cro::{CroModule, SegmentId};
use crate::exheader::{ExHeader, PAGE_SIZE};
use crate::{read_u32_le, LoaderError, Result};

/// Default 3DS userland `.text` base virtual address.
pub const DEFAULT_CODE_BASE: u32 = 0x0010_0000;

/// How the `.text` / `.rodata` / `.data` / `.bss` boundaries were determined.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum LayoutSource {
    ExHeader,
    StaticCrs,
    RawFallback,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CodeSectionKind {
    Text,
    RoData,
    Data,
    Bss,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CodeSection {
    pub kind: CodeSectionKind,
    /// Guest virtual address.
    pub vaddr: u32,
    /// Byte offset inside `code.bin` (`0` for `.bss`).
    pub file_offset: usize,
    /// Unpadded byte size of the section.
    pub size: u32,
    /// Padded byte size inside `code.bin` (`0` for `.bss`).
    pub file_size: usize,
}

/// Loaded `code.bin` image with parsed section metadata.
#[derive(Debug, Clone)]
pub struct CodeBin {
    pub process_name: Option<String>,
    pub layout_source: LayoutSource,
    pub text: CodeSection,
    pub rodata: CodeSection,
    pub data: CodeSection,
    pub bss: CodeSection,
    pub raw_bytes: Vec<u8>,
}

impl CodeBin {
    /// Load `code.bin` from disk, using `exheader` (preferred), `static_crs` (fallback),
    /// or a raw single-`.text` fallback at `0x0010_0000`.
    pub fn from_file(
        path: &Path,
        exheader: Option<&ExHeader>,
        static_crs: Option<&CroModule>,
    ) -> Result<Self> {
        let bytes = std::fs::read(path).map_err(|source| LoaderError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::from_bytes(bytes, exheader, static_crs)
    }

    /// Construct a `CodeBin` from raw bytes and optional layout metadata.
    pub fn from_bytes(
        raw_bytes: Vec<u8>,
        exheader: Option<&ExHeader>,
        static_crs: Option<&CroModule>,
    ) -> Result<Self> {
        if raw_bytes.is_empty() {
            return Err(LoaderError::InvalidCodeBin("code.bin is empty".to_string()));
        }

        if let Some(eh) = exheader {
            let expected = eh.expected_code_bin_size();
            if raw_bytes.len() < expected {
                return Err(LoaderError::InvalidCodeBin(format!(
                    "code.bin is 0x{:X} bytes, smaller than ExHeader padded size 0x{:X}",
                    raw_bytes.len(),
                    expected
                )));
            }

            let text_file_size = eh.text.padded_size() as usize;
            let rodata_file_size = eh.rodata.padded_size() as usize;
            let data_file_size = eh.data.padded_size() as usize;

            let text = CodeSection {
                kind: CodeSectionKind::Text,
                vaddr: eh.text.address,
                file_offset: 0,
                size: eh.text.size,
                file_size: text_file_size,
            };
            let rodata = CodeSection {
                kind: CodeSectionKind::RoData,
                vaddr: eh.rodata.address,
                file_offset: text_file_size,
                size: eh.rodata.size,
                file_size: rodata_file_size,
            };
            let data = CodeSection {
                kind: CodeSectionKind::Data,
                vaddr: eh.data.address,
                file_offset: text_file_size + rodata_file_size,
                size: eh.data.size,
                file_size: data_file_size,
            };
            let bss = CodeSection {
                kind: CodeSectionKind::Bss,
                vaddr: eh.data.address.saturating_add(eh.data.size),
                file_offset: 0,
                size: eh.bss_size,
                file_size: 0,
            };

            return Ok(Self {
                process_name: Some(eh.process_name.clone()),
                layout_source: LayoutSource::ExHeader,
                text,
                rodata,
                data,
                bss,
                raw_bytes,
            });
        }

        if let Some(crs) = static_crs {
            if let (Some(t), Some(r), Some(d)) = (
                crs.segments.iter().find(|s| s.id == SegmentId::Text && s.size > 0),
                crs.segments.iter().find(|s| s.id == SegmentId::RoData && s.size > 0),
                crs.segments.iter().find(|s| s.id == SegmentId::Data && s.size > 0),
            ) {
                let text_file_size = align_up(t.size, PAGE_SIZE) as usize;
                let rodata_file_size = align_up(r.size, PAGE_SIZE) as usize;
                let data_file_offset = text_file_size + rodata_file_size;
                let remaining = raw_bytes.len().saturating_sub(data_file_offset);
                let data_size = (d.size as usize).min(remaining) as u32;
                let bss_size = d.size.saturating_sub(data_size);

                if data_file_offset <= raw_bytes.len() {
                    return Ok(Self {
                        process_name: None,
                        layout_source: LayoutSource::StaticCrs,
                        text: CodeSection {
                            kind: CodeSectionKind::Text,
                            vaddr: t.offset,
                            file_offset: 0,
                            size: t.size,
                            file_size: text_file_size,
                        },
                        rodata: CodeSection {
                            kind: CodeSectionKind::RoData,
                            vaddr: r.offset,
                            file_offset: text_file_size,
                            size: r.size,
                            file_size: rodata_file_size,
                        },
                        data: CodeSection {
                            kind: CodeSectionKind::Data,
                            vaddr: d.offset,
                            file_offset: data_file_offset,
                            size: data_size,
                            file_size: remaining,
                        },
                        bss: CodeSection {
                            kind: CodeSectionKind::Bss,
                            vaddr: d.offset.saturating_add(data_size),
                            file_offset: 0,
                            size: bss_size,
                            file_size: 0,
                        },
                        raw_bytes,
                    });
                }
            }
        }

        // Raw fallback: treat entire code.bin as .text starting at 0x0010_0000.
        let len = raw_bytes.len();
        let len_u32 = u32::try_from(len).unwrap_or(u32::MAX);
        Ok(Self {
            process_name: None,
            layout_source: LayoutSource::RawFallback,
            text: CodeSection {
                kind: CodeSectionKind::Text,
                vaddr: DEFAULT_CODE_BASE,
                file_offset: 0,
                size: len_u32,
                file_size: len,
            },
            rodata: CodeSection {
                kind: CodeSectionKind::RoData,
                vaddr: DEFAULT_CODE_BASE.saturating_add(len_u32),
                file_offset: len,
                size: 0,
                file_size: 0,
            },
            data: CodeSection {
                kind: CodeSectionKind::Data,
                vaddr: DEFAULT_CODE_BASE.saturating_add(len_u32),
                file_offset: len,
                size: 0,
                file_size: 0,
            },
            bss: CodeSection {
                kind: CodeSectionKind::Bss,
                vaddr: DEFAULT_CODE_BASE.saturating_add(len_u32),
                file_offset: 0,
                size: 0,
                file_size: 0,
            },
            raw_bytes,
        })
    }

    /// Unpadded `.text` instruction bytes.
    pub fn text_bytes(&self) -> &[u8] {
        let end = (self.text.file_offset + self.text.size as usize).min(self.raw_bytes.len());
        &self.raw_bytes[self.text.file_offset..end]
    }

    /// Unpadded `.rodata` bytes.
    pub fn rodata_bytes(&self) -> &[u8] {
        let start = self.rodata.file_offset.min(self.raw_bytes.len());
        let end = (start + self.rodata.size as usize).min(self.raw_bytes.len());
        &self.raw_bytes[start..end]
    }

    /// Unpadded `.data` bytes.
    pub fn data_bytes(&self) -> &[u8] {
        let start = self.data.file_offset.min(self.raw_bytes.len());
        let end = (start + self.data.size as usize).min(self.raw_bytes.len());
        &self.raw_bytes[start..end]
    }

    /// Exclusive guest virtual end address of `.text`.
    pub fn text_end_vaddr(&self) -> u32 {
        self.text.vaddr.saturating_add(self.text.size)
    }

    /// Returns true if `vaddr` falls inside the unpadded `.text` range.
    pub fn contains_text_vaddr(&self, vaddr: u32) -> bool {
        vaddr >= self.text.vaddr && vaddr < self.text_end_vaddr()
    }

    /// Read a little-endian `u32` from `.text`, `.rodata`, or `.data` at guest virtual address `vaddr`.
    pub fn read_u32(&self, vaddr: u32) -> Option<u32> {
        for sec in [&self.text, &self.rodata, &self.data] {
            if vaddr >= sec.vaddr && vaddr.saturating_add(4) <= sec.vaddr.saturating_add(sec.size) {
                let rel = (vaddr - sec.vaddr) as usize;
                return read_u32_le(&self.raw_bytes, sec.file_offset + rel);
            }
        }
        None
    }
}

fn align_up(value: u32, align: u32) -> u32 {
    if align == 0 {
        return value;
    }
    let rem = value % align;
    if rem == 0 {
        value
    } else {
        value.saturating_add(align - rem)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::exheader::CodeSetSectionInfo;

    #[test]
    fn splits_code_bin_using_exheader() {
        let eh = ExHeader {
            process_name: "test".to_string(),
            text: CodeSetSectionInfo {
                address: 0x0010_0000,
                num_max_pages: 1,
                size: 0x100,
            },
            rodata: CodeSetSectionInfo {
                address: 0x0010_1000,
                num_max_pages: 1,
                size: 0x40,
            },
            data: CodeSetSectionInfo {
                address: 0x0010_2000,
                num_max_pages: 1,
                size: 0x20,
            },
            bss_size: 0x80,
        };

        let mut raw = vec![0u8; 3 * 0x1000];
        raw[0..4].copy_from_slice(&0xE12F_FF1Eu32.to_le_bytes()); // bx lr
        raw[0x1000..0x1004].copy_from_slice(&0xDEAD_BEEFu32.to_le_bytes());

        let code = CodeBin::from_bytes(raw, Some(&eh), None).expect("should split");
        assert_eq!(code.layout_source, LayoutSource::ExHeader);
        assert_eq!(code.text_bytes().len(), 0x100);
        assert_eq!(code.rodata_bytes().len(), 0x40);
        assert_eq!(code.data_bytes().len(), 0x20);
        assert_eq!(code.read_u32(0x0010_0000), Some(0xE12F_FF1E));
        assert_eq!(code.read_u32(0x0010_1000), Some(0xDEAD_BEEF));
        assert!(code.contains_text_vaddr(0x0010_00FC));
        assert!(!code.contains_text_vaddr(0x0010_0100));
    }
}
