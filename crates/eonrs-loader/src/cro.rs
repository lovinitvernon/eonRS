//! Parser for Nintendo 3DS `CRO0` dynamic modules (`*.cro` and `static.crs`).

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::{read_i32_le, read_u32_le, LoaderError, Result};

/// Offset of the `"CRO0"` magic inside a CRO/CRS file (after the 4×32-byte SHA-256 hashes).
pub const CRO_MAGIC_OFFSET: usize = 0x80;
pub const CRO_MAGIC: &[u8; 4] = b"CRO0";
/// Minimum CRO0 header size (`0x80` hashes + `0xB8` header fields).
pub const CRO_HEADER_END: usize = 0x138;

/// Encoded `(segment_index, offset)` tag used throughout CRO0 headers and tables.
///
/// The low 4 bits store the segment index; the upper 28 bits store the byte offset
/// within that segment. A raw value of `0xFFFF_FFFF` denotes "invalid / none".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct SegmentTag(pub u32);

impl SegmentTag {
    pub const INVALID: Self = Self(u32::MAX);

    pub fn is_valid(self) -> bool {
        self.0 != u32::MAX
    }

    pub fn segment_index(self) -> u8 {
        (self.0 & 0xF) as u8
    }

    pub fn offset(self) -> u32 {
        self.0 >> 4
    }
}

/// Segment type ID from the CRO0 segment table.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum SegmentId {
    Text,
    RoData,
    Data,
    Bss,
    Unknown(u32),
}

impl SegmentId {
    pub fn from_raw(raw: u32) -> Self {
        match raw {
            0 => Self::Text,
            1 => Self::RoData,
            2 => Self::Data,
            3 => Self::Bss,
            other => Self::Unknown(other),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Segment {
    pub index: usize,
    pub offset: u32,
    pub size: u32,
    pub id: SegmentId,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExportedNamedSymbol {
    pub name: String,
    pub target: SegmentTag,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ImportModule {
    pub name: String,
    pub indexed_patch_offset: u32,
    pub indexed_patch_count: u32,
    pub anonymous_patch_offset: u32,
    pub anonymous_patch_count: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Relocation {
    pub target: SegmentTag,
    pub reloc_type: u8,
    /// `is_end` for external relocations; `source_segment_id` for internal/static relocations.
    pub aux: u8,
    pub is_last: u8,
    pub addend: i32,
}

/// Raw CRO0 header fields (`0x80..0x138`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CroHeader {
    pub name_offset: u32,
    pub file_size: u32,
    pub bss_size: u32,
    pub fixed_size: u32,
    pub nnro_control_object_offset: u32,
    pub on_load: SegmentTag,
    pub on_exit: SegmentTag,
    pub on_unresolved: SegmentTag,
    pub code_offset: u32,
    pub code_size: u32,
    pub data_offset: u32,
    pub data_size: u32,
    pub module_name_offset: u32,
    pub module_name_size: u32,
    pub segment_table_offset: u32,
    pub segment_table_count: u32,
    pub exported_named_symbol_offset: u32,
    pub exported_named_symbol_count: u32,
    pub exported_indexed_symbol_offset: u32,
    pub exported_indexed_symbol_count: u32,
    pub exported_strings_offset: u32,
    pub exported_strings_size: u32,
    pub exported_tree_offset: u32,
    pub exported_tree_count: u32,
    pub import_module_offset: u32,
    pub import_module_count: u32,
    pub external_reloc_offset: u32,
    pub external_reloc_count: u32,
    pub imported_named_symbol_offset: u32,
    pub imported_named_symbol_count: u32,
    pub imported_indexed_symbol_offset: u32,
    pub imported_indexed_symbol_count: u32,
    pub imported_anonymous_symbol_offset: u32,
    pub imported_anonymous_symbol_count: u32,
    pub imported_strings_offset: u32,
    pub imported_strings_size: u32,
    pub static_anonymous_symbol_offset: u32,
    pub static_anonymous_symbol_count: u32,
    pub internal_reloc_offset: u32,
    pub internal_reloc_count: u32,
    pub static_reloc_offset: u32,
    pub static_reloc_count: u32,
}

/// A parsed 3DS `CRO0` (or `static.crs`) module.
#[derive(Debug, Clone)]
pub struct CroModule {
    pub file_name: String,
    pub name: String,
    pub header: CroHeader,
    pub segments: Vec<Segment>,
    pub exported_named_symbols: Vec<ExportedNamedSymbol>,
    pub exported_indexed_symbols: Vec<SegmentTag>,
    pub import_modules: Vec<ImportModule>,
    pub internal_relocations: Vec<Relocation>,
    pub external_relocations: Vec<Relocation>,
    pub static_relocations: Vec<Relocation>,
    pub raw_bytes: Vec<u8>,
}

impl CroModule {
    /// Load and parse a `.cro` or `.crs` file from disk.
    pub fn from_file(path: &Path) -> Result<Self> {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("<unknown>")
            .to_string();
        let bytes = std::fs::read(path).map_err(|source| LoaderError::Io {
            path: path.display().to_string(),
            source,
        })?;
        Self::parse(file_name, bytes)
    }

    /// Parse a CRO0 module from raw bytes.
    pub fn parse(file_name: String, raw_bytes: Vec<u8>) -> Result<Self> {
        if raw_bytes.len() < CRO_HEADER_END {
            return Err(LoaderError::InvalidCro {
                module: file_name,
                reason: format!(
                    "file too small for CRO0 header: 0x{:X} < 0x{CRO_HEADER_END:X}",
                    raw_bytes.len()
                ),
            });
        }

        if &raw_bytes[CRO_MAGIC_OFFSET..CRO_MAGIC_OFFSET + 4] != CRO_MAGIC {
            return Err(LoaderError::InvalidCro {
                module: file_name,
                reason: format!(
                    "expected magic CRO0 at 0x80, found {:?}",
                    &raw_bytes[CRO_MAGIC_OFFSET..CRO_MAGIC_OFFSET + 4]
                ),
            });
        }

        let u = |field_index: usize| -> u32 {
            read_u32_le(&raw_bytes, 0x84 + field_index * 4).unwrap_or(0)
        };

        let header = CroHeader {
            name_offset: u(0),
            // u(1) = next_cro, u(2) = prev_cro
            file_size: u(3),
            bss_size: u(4),
            fixed_size: u(5),
            // u(6) = unknown
            nnro_control_object_offset: u(7),
            on_load: SegmentTag(u(8)),
            on_exit: SegmentTag(u(9)),
            on_unresolved: SegmentTag(u(10)),
            code_offset: u(11),
            code_size: u(12),
            data_offset: u(13),
            data_size: u(14),
            module_name_offset: u(15),
            module_name_size: u(16),
            segment_table_offset: u(17),
            segment_table_count: u(18),
            exported_named_symbol_offset: u(19),
            exported_named_symbol_count: u(20),
            exported_indexed_symbol_offset: u(21),
            exported_indexed_symbol_count: u(22),
            exported_strings_offset: u(23),
            exported_strings_size: u(24),
            exported_tree_offset: u(25),
            exported_tree_count: u(26),
            import_module_offset: u(27),
            import_module_count: u(28),
            external_reloc_offset: u(29),
            external_reloc_count: u(30),
            imported_named_symbol_offset: u(31),
            imported_named_symbol_count: u(32),
            imported_indexed_symbol_offset: u(33),
            imported_indexed_symbol_count: u(34),
            imported_anonymous_symbol_offset: u(35),
            imported_anonymous_symbol_count: u(36),
            imported_strings_offset: u(37),
            imported_strings_size: u(38),
            static_anonymous_symbol_offset: u(39),
            static_anonymous_symbol_count: u(40),
            internal_reloc_offset: u(41),
            internal_reloc_count: u(42),
            static_reloc_offset: u(43),
            static_reloc_count: u(44),
        };

        let name = read_bounded_cstr(
            &raw_bytes,
            header.module_name_offset as usize,
            header.module_name_size as usize,
        )
        .unwrap_or_else(|| {
            read_cstr(&raw_bytes, header.name_offset as usize).unwrap_or_else(|| file_name.clone())
        });

        let segments = parse_segments(
            &file_name,
            &raw_bytes,
            header.segment_table_offset,
            header.segment_table_count,
        )?;
        let exported_named_symbols = parse_exported_named_symbols(
            &file_name,
            &raw_bytes,
            header.exported_named_symbol_offset,
            header.exported_named_symbol_count,
        )?;
        let exported_indexed_symbols = parse_exported_indexed_symbols(
            &file_name,
            &raw_bytes,
            header.exported_indexed_symbol_offset,
            header.exported_indexed_symbol_count,
        )?;
        let import_modules = parse_import_modules(
            &file_name,
            &raw_bytes,
            header.import_module_offset,
            header.import_module_count,
        )?;
        let internal_relocations = parse_relocations(
            &file_name,
            &raw_bytes,
            header.internal_reloc_offset,
            header.internal_reloc_count,
        )?;
        let external_relocations = parse_relocations(
            &file_name,
            &raw_bytes,
            header.external_reloc_offset,
            header.external_reloc_count,
        )?;
        let static_relocations = parse_relocations(
            &file_name,
            &raw_bytes,
            header.static_reloc_offset,
            header.static_reloc_count,
        )?;

        Ok(Self {
            file_name,
            name,
            header,
            segments,
            exported_named_symbols,
            exported_indexed_symbols,
            import_modules,
            internal_relocations,
            external_relocations,
            static_relocations,
            raw_bytes,
        })
    }

    /// Returns the primary `.text` segment metadata if present and non-empty.
    pub fn text_segment(&self) -> Option<Segment> {
        self.segments
            .iter()
            .copied()
            .find(|s| s.id == SegmentId::Text && s.size > 0)
    }

    /// Returns the `.text` bytes slice (only valid for `.cro` modules, not `static.crs`
    /// whose segment offsets are virtual addresses inside `code.bin`).
    pub fn text_bytes(&self) -> Option<&[u8]> {
        let seg = self.text_segment()?;
        let start = seg.offset as usize;
        let end = start.checked_add(seg.size as usize)?;
        self.raw_bytes.get(start..end)
    }

    /// Returns true if `module_relative_offset` (from start of the CRO file) lies inside `.text`.
    pub fn contains_text_offset(&self, module_relative_offset: u32) -> bool {
        if let Some(seg) = self.text_segment() {
            module_relative_offset >= seg.offset
                && module_relative_offset < seg.offset.saturating_add(seg.size)
        } else {
            false
        }
    }

    /// Read a little-endian `u32` at a CRO file offset.
    pub fn read_u32(&self, file_offset: u32) -> Option<u32> {
        read_u32_le(&self.raw_bytes, file_offset as usize)
    }
}

fn read_cstr(bytes: &[u8], offset: usize) -> Option<String> {
    let tail = bytes.get(offset..)?;
    let end = tail.iter().position(|&b| b == 0).unwrap_or(tail.len());
    Some(String::from_utf8_lossy(&tail[..end]).into_owned())
}

fn read_bounded_cstr(bytes: &[u8], offset: usize, max_len: usize) -> Option<String> {
    if max_len == 0 {
        return None;
    }
    let end_limit = offset.checked_add(max_len)?.min(bytes.len());
    let slice = bytes.get(offset..end_limit)?;
    let nul = slice.iter().position(|&b| b == 0).unwrap_or(slice.len());
    Some(String::from_utf8_lossy(&slice[..nul]).into_owned())
}

fn parse_segments(module: &str, bytes: &[u8], offset: u32, count: u32) -> Result<Vec<Segment>> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let base = (offset as usize)
            .checked_add(i * 12)
            .ok_or_else(|| LoaderError::InvalidCro {
                module: module.to_string(),
                reason: "segment table offset overflow".to_string(),
            })?;
        let seg_off = read_u32_le(bytes, base).ok_or_else(|| LoaderError::InvalidCro {
            module: module.to_string(),
            reason: format!("truncated segment[{i}] at 0x{base:X}"),
        })?;
        let seg_size = read_u32_le(bytes, base + 4).unwrap_or(0);
        let seg_id = read_u32_le(bytes, base + 8).unwrap_or(0);
        out.push(Segment {
            index: i,
            offset: seg_off,
            size: seg_size,
            id: SegmentId::from_raw(seg_id),
        });
    }
    Ok(out)
}

fn parse_exported_named_symbols(
    module: &str,
    bytes: &[u8],
    offset: u32,
    count: u32,
) -> Result<Vec<ExportedNamedSymbol>> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let base = (offset as usize)
            .checked_add(i * 8)
            .ok_or_else(|| LoaderError::InvalidCro {
                module: module.to_string(),
                reason: "exported named symbol table overflow".to_string(),
            })?;
        let name_off = read_u32_le(bytes, base).ok_or_else(|| LoaderError::InvalidCro {
            module: module.to_string(),
            reason: format!("truncated exported named symbol[{i}]"),
        })?;
        let tag = read_u32_le(bytes, base + 4).unwrap_or(u32::MAX);
        let name = read_cstr(bytes, name_off as usize).unwrap_or_default();
        out.push(ExportedNamedSymbol {
            name,
            target: SegmentTag(tag),
        });
    }
    Ok(out)
}

fn parse_exported_indexed_symbols(
    module: &str,
    bytes: &[u8],
    offset: u32,
    count: u32,
) -> Result<Vec<SegmentTag>> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let base = (offset as usize)
            .checked_add(i * 4)
            .ok_or_else(|| LoaderError::InvalidCro {
                module: module.to_string(),
                reason: "exported indexed symbol table overflow".to_string(),
            })?;
        let tag = read_u32_le(bytes, base).ok_or_else(|| LoaderError::InvalidCro {
            module: module.to_string(),
            reason: format!("truncated exported indexed symbol[{i}]"),
        })?;
        out.push(SegmentTag(tag));
    }
    Ok(out)
}

fn parse_import_modules(
    module: &str,
    bytes: &[u8],
    offset: u32,
    count: u32,
) -> Result<Vec<ImportModule>> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let base = (offset as usize)
            .checked_add(i * 20)
            .ok_or_else(|| LoaderError::InvalidCro {
                module: module.to_string(),
                reason: "import module table overflow".to_string(),
            })?;
        let name_off = read_u32_le(bytes, base).ok_or_else(|| LoaderError::InvalidCro {
            module: module.to_string(),
            reason: format!("truncated import module[{i}]"),
        })?;
        let indexed_patch_offset = read_u32_le(bytes, base + 4).unwrap_or(0);
        let indexed_patch_count = read_u32_le(bytes, base + 8).unwrap_or(0);
        let anonymous_patch_offset = read_u32_le(bytes, base + 12).unwrap_or(0);
        let anonymous_patch_count = read_u32_le(bytes, base + 16).unwrap_or(0);
        let name = read_cstr(bytes, name_off as usize).unwrap_or_default();
        out.push(ImportModule {
            name,
            indexed_patch_offset,
            indexed_patch_count,
            anonymous_patch_offset,
            anonymous_patch_count,
        });
    }
    Ok(out)
}

fn parse_relocations(
    module: &str,
    bytes: &[u8],
    offset: u32,
    count: u32,
) -> Result<Vec<Relocation>> {
    let mut out = Vec::with_capacity(count as usize);
    for i in 0..count as usize {
        let base = (offset as usize)
            .checked_add(i * 12)
            .ok_or_else(|| LoaderError::InvalidCro {
                module: module.to_string(),
                reason: "relocation table overflow".to_string(),
            })?;
        let target = read_u32_le(bytes, base).ok_or_else(|| LoaderError::InvalidCro {
            module: module.to_string(),
            reason: format!("truncated relocation[{i}]"),
        })?;
        let reloc_type = *bytes.get(base + 4).unwrap_or(&0);
        let aux = *bytes.get(base + 5).unwrap_or(&0);
        let is_last = *bytes.get(base + 6).unwrap_or(&0);
        let addend = read_i32_le(bytes, base + 8).unwrap_or(0);
        out.push(Relocation {
            target: SegmentTag(target),
            reloc_type,
            aux,
            is_last,
            addend,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put_u32(buf: &mut [u8], off: usize, val: u32) {
        buf[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }

    #[test]
    fn parses_synthetic_cro0() {
        let mut buf = vec![0u8; 0x300];
        buf[0x80..0x84].copy_from_slice(b"CRO0");
        put_u32(&mut buf, 0x90, 0x300); // file_size
        put_u32(&mut buf, 0x94, 0x40); // bss_size
        // module name at 0x180
        buf[0x180..0x188].copy_from_slice(b"DllTest\0");
        put_u32(&mut buf, 0xC0, 0x180); // module_name_offset
        put_u32(&mut buf, 0xC4, 8); // module_name_size
        // segment table at 0x190 (1 segment: .text at 0x200 size 0x10)
        put_u32(&mut buf, 0xC8, 0x190);
        put_u32(&mut buf, 0xCC, 1);
        put_u32(&mut buf, 0x190, 0x200);
        put_u32(&mut buf, 0x194, 0x10);
        put_u32(&mut buf, 0x198, 0); // Text
        // 1 exported named symbol at 0x1B0
        buf[0x1C0..0x1C5].copy_from_slice(b"init\0");
        put_u32(&mut buf, 0xD0, 0x1B0);
        put_u32(&mut buf, 0xD4, 1);
        put_u32(&mut buf, 0x1B0, 0x1C0);
        put_u32(&mut buf, 0x1B4, (0x04 << 4) | 0); // seg 0, off 0x04

        let cro = CroModule::parse("DllTest.cro".to_string(), buf).expect("should parse");
        assert_eq!(cro.name, "DllTest");
        assert_eq!(cro.segments.len(), 1);
        assert_eq!(cro.text_bytes().unwrap().len(), 0x10);
        assert!(cro.contains_text_offset(0x200));
        assert!(!cro.contains_text_offset(0x1FC));
        assert_eq!(cro.exported_named_symbols.len(), 1);
        assert_eq!(cro.exported_named_symbols[0].name, "init");
        assert_eq!(cro.exported_named_symbols[0].target.offset(), 0x04);
    }
}
