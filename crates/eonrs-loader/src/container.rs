//! Streaming parser for Nintendo 3DS containers:
//! NCSD (`.3ds`/`.cci`) and CIA (`.cia`) -> NCCH -> ExHeader, ExeFS (`code.bin` with BLZ
//! decompression), and RomFS (IVFC Level 3 `*.cro` + `static.crs`).
//!
//! Never bundles or downloads encryption keys; if an encrypted container is supplied,
//! returns `LoaderError::EncryptedContainer` with clear decryption instructions.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

use crate::blz::decompress_blz;
use crate::{LoaderError, Result};

const MEDIA_UNIT: u64 = 0x200;

/// Extracted executable payload from a single `.3ds`/`.cci`/`.cia` container.
#[derive(Debug, Clone)]
pub struct ExtractedContainer {
    pub program_id: u64,
    pub exheader_bytes: Option<Vec<u8>>,
    pub code_bin: Option<Vec<u8>>,
    pub static_crs: Option<Vec<u8>>,
    /// CRO files keyed by filename (e.g. `"DllBattle.cro"`).
    pub cro_files: BTreeMap<String, Vec<u8>>,
}

/// Open a user-supplied `.3ds`, `.cci`, or `.cia` file and extract its ExHeader,
/// decompressed `code.bin`, `static.crs`, and all `*.cro` modules in memory.
pub fn extract_container(path: &Path) -> Result<ExtractedContainer> {
    let mut file = File::open(path).map_err(|source| LoaderError::Io {
        path: path.display().to_string(),
        source,
    })?;
    extract_container_from_reader(&mut file, &path.display().to_string())
}

/// Extract from any `Read + Seek` stream (enables synthetic in-memory unit tests).
pub fn extract_container_from_reader<R: Read + Seek>(
    reader: &mut R,
    display_name: &str,
) -> Result<ExtractedContainer> {
    let ncch_offset = locate_ncch_offset(reader, display_name)?;
    parse_ncch(reader, ncch_offset, display_name)
}

fn locate_ncch_offset<R: Read + Seek>(reader: &mut R, display_name: &str) -> Result<u64> {
    let file_len = reader
        .seek(SeekFrom::End(0))
        .map_err(|source| io_err(display_name, source))?;
    if file_len < 0x200 {
        return Err(LoaderError::InvalidContainer {
            path: display_name.to_string(),
            reason: "file is too small to be a 3DS NCSD/CIA/NCCH container".to_string(),
        });
    }

    // Check magic at 0x100 for NCSD (.3ds/.cci) or raw NCCH (.cxi).
    let mut magic = [0u8; 4];
    read_exact_at(reader, 0x100, &mut magic, display_name)?;

    if &magic == b"NCSD" {
        let mut part0 = [0u8; 8];
        read_exact_at(reader, 0x120, &mut part0, display_name)?;
        let off_mu = u32::from_le_bytes([part0[0], part0[1], part0[2], part0[3]]) as u64;
        let size_mu = u32::from_le_bytes([part0[4], part0[5], part0[6], part0[7]]) as u64;
        if size_mu == 0 {
            return Err(LoaderError::InvalidContainer {
                path: display_name.to_string(),
                reason: "NCSD partition 0 has zero size".to_string(),
            });
        }
        return Ok(off_mu * MEDIA_UNIT);
    }

    if &magic == b"NCCH" {
        return Ok(0);
    }

    // Otherwise check for CIA header at 0x00 (header_size == 0x2020).
    let mut hdr = [0u8; 0x20];
    read_exact_at(reader, 0, &mut hdr, display_name)?;
    let header_size = u32::from_le_bytes([hdr[0], hdr[1], hdr[2], hdr[3]]) as u64;
    let cert_size = u32::from_le_bytes([hdr[8], hdr[9], hdr[10], hdr[11]]) as u64;
    let ticket_size = u32::from_le_bytes([hdr[12], hdr[13], hdr[14], hdr[15]]) as u64;
    let tmd_size = u32::from_le_bytes([hdr[16], hdr[17], hdr[18], hdr[19]]) as u64;

    if header_size == 0x2020 && tmd_size > 0 {
        let cert_off = align64(header_size);
        let ticket_off = cert_off + align64(cert_size);
        let tmd_off = ticket_off + align64(ticket_size);
        let content_off = tmd_off + align64(tmd_size);

        // Inspect TMD content 0 encryption flag (bit 0 of content_type at chunk + 6).
        check_cia_tmd_unencrypted(reader, tmd_off, tmd_size, display_name)?;

        if content_off + 0x200 > file_len {
            return Err(LoaderError::InvalidContainer {
                path: display_name.to_string(),
                reason: "CIA content offset exceeds file length".to_string(),
            });
        }
        return Ok(content_off);
    }

    Err(LoaderError::InvalidContainer {
        path: display_name.to_string(),
        reason: "unrecognized container format (expected decrypted .3ds/.cci NCSD, .cia, or .cxi NCCH)".to_string(),
    })
}

fn check_cia_tmd_unencrypted<R: Read + Seek>(
    reader: &mut R,
    tmd_off: u64,
    tmd_size: u64,
    display_name: &str,
) -> Result<()> {
    if tmd_size < 0x140 {
        return Ok(());
    }
    let mut sig_type_bytes = [0u8; 4];
    read_exact_at(reader, tmd_off, &mut sig_type_bytes, display_name)?;
    let sig_type = u32::from_be_bytes(sig_type_bytes);
    let sig_len: u64 = match sig_type {
        0x0001_0000 | 0x0001_0003 => 0x23C,
        0x0001_0001 | 0x0001_0004 => 0x13C,
        0x0001_0002 | 0x0001_0005 => 0x7C,
        _ => return Ok(()),
    };
    let tmd_hdr = tmd_off + 4 + sig_len;
    let first_chunk = tmd_hdr + 0xC4 + 64 * 36; // 0x9C4 after tmd_hdr
    if first_chunk + 16 <= tmd_off + tmd_size {
        let mut chunk = [0u8; 16];
        read_exact_at(reader, first_chunk, &mut chunk, display_name)?;
        let content_type = u16::from_be_bytes([chunk[6], chunk[7]]);
        if (content_type & 0x0001) != 0 {
            return Err(LoaderError::EncryptedContainer {
                path: display_name.to_string(),
            });
        }
    }
    Ok(())
}

fn parse_ncch<R: Read + Seek>(
    reader: &mut R,
    ncch_off: u64,
    display_name: &str,
) -> Result<ExtractedContainer> {
    let mut hdr = [0u8; 0x200];
    read_exact_at(reader, ncch_off, &mut hdr, display_name)?;

    if &hdr[0x100..0x104] != b"NCCH" {
        return Err(LoaderError::InvalidContainer {
            path: display_name.to_string(),
            reason: format!(
                "expected NCCH magic at 0x{:X}, found {:?}",
                ncch_off + 0x100,
                &hdr[0x100..0x104]
            ),
        });
    }

    // NCCH flags[7] bit 2 (0x04) = NoCrypto. If clear, the NCCH is encrypted.
    let flags7 = hdr[0x18F];
    if (flags7 & 0x04) == 0 {
        return Err(LoaderError::EncryptedContainer {
            path: display_name.to_string(),
        });
    }

    let program_id = u64::from_le_bytes(hdr[0x118..0x120].try_into().unwrap());
    let exheader_size = u32::from_le_bytes(hdr[0x180..0x184].try_into().unwrap()) as usize;
    let exefs_off_mu = u32::from_le_bytes(hdr[0x1A0..0x1A4].try_into().unwrap()) as u64;
    let exefs_size_mu = u32::from_le_bytes(hdr[0x1A4..0x1A8].try_into().unwrap()) as u64;
    let romfs_off_mu = u32::from_le_bytes(hdr[0x1B0..0x1B4].try_into().unwrap()) as u64;
    let romfs_size_mu = u32::from_le_bytes(hdr[0x1B4..0x1B8].try_into().unwrap()) as u64;

    // 1. ExHeader
    let mut code_compressed = false;
    let exheader_bytes = if exheader_size > 0 {
        let len = exheader_size.max(0x400);
        let mut buf = vec![0u8; len];
        read_exact_at(reader, ncch_off + 0x200, &mut buf, display_name)?;
        code_compressed = (buf[0x0D] & 0x01) != 0;
        Some(buf)
    } else {
        None
    };

    // 2. ExeFS -> `.code` (with BLZ decompression if flagged in ExHeader)
    let code_bin = if exefs_size_mu > 0 {
        let exefs_off = ncch_off + exefs_off_mu * MEDIA_UNIT;
        extract_exefs_code(reader, exefs_off, code_compressed, display_name)?
    } else {
        None
    };

    // 3. RomFS (IVFC Level 3) -> `*.cro` and `static.crs`
    let mut static_crs = None;
    let mut cro_files = BTreeMap::new();
    if romfs_size_mu > 0 {
        let romfs_off = ncch_off + romfs_off_mu * MEDIA_UNIT;
        extract_romfs_cros(reader, romfs_off, display_name, &mut static_crs, &mut cro_files)?;
    }

    Ok(ExtractedContainer {
        program_id,
        exheader_bytes,
        code_bin,
        static_crs,
        cro_files,
    })
}

fn extract_exefs_code<R: Read + Seek>(
    reader: &mut R,
    exefs_off: u64,
    compressed: bool,
    display_name: &str,
) -> Result<Option<Vec<u8>>> {
    let mut header = [0u8; 0x200];
    read_exact_at(reader, exefs_off, &mut header, display_name)?;

    for i in 0..10 {
        let entry = &header[i * 16..(i + 1) * 16];
        let name_end = entry[0..8].iter().position(|&b| b == 0).unwrap_or(8);
        let name = std::str::from_utf8(&entry[0..name_end]).unwrap_or("");
        if name == ".code" {
            let offset = u32::from_le_bytes(entry[8..12].try_into().unwrap()) as u64;
            let size = u32::from_le_bytes(entry[12..16].try_into().unwrap()) as usize;
            let mut raw = vec![0u8; size];
            read_exact_at(reader, exefs_off + 0x200 + offset, &mut raw, display_name)?;
            let code = if compressed {
                decompress_blz(&raw)?
            } else {
                raw
            };
            return Ok(Some(code));
        }
    }
    Ok(None)
}

fn extract_romfs_cros<R: Read + Seek>(
    reader: &mut R,
    romfs_off: u64,
    display_name: &str,
    static_crs: &mut Option<Vec<u8>>,
    cro_files: &mut BTreeMap<String, Vec<u8>>,
) -> Result<()> {
    let mut ivfc = [0u8; 0x60];
    read_exact_at(reader, romfs_off, &mut ivfc, display_name)?;
    if &ivfc[0..4] != b"IVFC" {
        return Err(LoaderError::InvalidContainer {
            path: display_name.to_string(),
            reason: format!("expected IVFC magic at RomFS 0x{romfs_off:X}"),
        });
    }

    let master_hash_size = u32::from_le_bytes(ivfc[0x08..0x0C].try_into().unwrap()) as u64;
    let l3_block_log2 = u32::from_le_bytes(ivfc[0x4C..0x50].try_into().unwrap());
    let l3_block = 1u64.checked_shl(l3_block_log2).unwrap_or(0x1000).max(0x1000);
    let level3_off = romfs_off + align_up(0x60 + master_hash_size, l3_block);

    let mut l3_hdr = [0u8; 0x28];
    read_exact_at(reader, level3_off, &mut l3_hdr, display_name)?;
    let dir_meta_off = u32::from_le_bytes(l3_hdr[0x0C..0x10].try_into().unwrap()) as u64;
    let dir_meta_len = u32::from_le_bytes(l3_hdr[0x10..0x14].try_into().unwrap()) as usize;
    let file_meta_off = u32::from_le_bytes(l3_hdr[0x1C..0x20].try_into().unwrap()) as u64;
    let file_meta_len = u32::from_le_bytes(l3_hdr[0x20..0x24].try_into().unwrap()) as usize;
    let file_data_off = u32::from_le_bytes(l3_hdr[0x24..0x28].try_into().unwrap()) as u64;

    if dir_meta_len < 24 || file_meta_len == 0 {
        return Ok(());
    }

    let mut dir_meta = vec![0u8; dir_meta_len];
    read_exact_at(reader, level3_off + dir_meta_off, &mut dir_meta, display_name)?;
    let mut file_meta = vec![0u8; file_meta_len];
    read_exact_at(reader, level3_off + file_meta_off, &mut file_meta, display_name)?;

    // Walk root directory's file linked list (ORAS places static.crs and all *.cro in root).
    let mut file_cursor = u32::from_le_bytes(dir_meta[0x0C..0x10].try_into().unwrap());
    let mut safety = 0usize;
    while file_cursor != u32::MAX && safety < 100_000 {
        safety += 1;
        let off = file_cursor as usize;
        if off + 0x20 > file_meta.len() {
            break;
        }
        let sibling = u32::from_le_bytes(file_meta[off + 0x04..off + 0x08].try_into().unwrap());
        let data_off = u64::from_le_bytes(file_meta[off + 0x08..off + 0x10].try_into().unwrap());
        let data_size = u64::from_le_bytes(file_meta[off + 0x10..off + 0x18].try_into().unwrap()) as usize;
        let name_len = u32::from_le_bytes(file_meta[off + 0x1C..off + 0x20].try_into().unwrap()) as usize;

        if off + 0x20 + name_len <= file_meta.len() {
            let name = decode_utf16le(&file_meta[off + 0x20..off + 0x20 + name_len]);
            let is_crs = name.eq_ignore_ascii_case("static.crs");
            let is_cro = name.to_ascii_lowercase().ends_with(".cro");
            if is_crs || is_cro {
                let mut data = vec![0u8; data_size];
                read_exact_at(
                    reader,
                    level3_off + file_data_off + data_off,
                    &mut data,
                    display_name,
                )?;
                if is_crs {
                    *static_crs = Some(data);
                } else {
                    cro_files.insert(name, data);
                }
            }
        }
        file_cursor = sibling;
    }

    Ok(())
}

/// SHA-256 and size of every RomFS file in a `.3ds`/`.cci`/`.cia`, keyed by its RomFS path
/// (`"a/0/1/3"`, `"DllBattle.cro"`). Reads one file at a time; returns hashes, never bytes.
/// Used to recognise unmodified original game files inside mods.
pub fn romfs_file_hashes(path: &Path) -> Result<BTreeMap<String, (u64, String)>> {
    let mut file = File::open(path).map_err(|source| io_err(&path.display().to_string(), source))?;
    romfs_file_hashes_from_reader(&mut file, &path.display().to_string())
}

/// [`romfs_file_hashes`] over any `Read + Seek` stream.
pub fn romfs_file_hashes_from_reader<R: Read + Seek>(
    reader: &mut R,
    display_name: &str,
) -> Result<BTreeMap<String, (u64, String)>> {
    let mut out = BTreeMap::new();
    for e in list_romfs(reader, display_name)? {
        let mut data = vec![0u8; e.size as usize];
        read_exact_at(reader, e.offset, &mut data, display_name)?;
        out.insert(e.path, (e.size, crate::sha256::sha256_hex(&data)));
    }
    Ok(out)
}

/// One file of a container's RomFS.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RomfsEntry {
    /// `/`-separated path without a leading slash (`"a/0/1/3"`, `".crr/static.crr"`).
    pub path: String,
    /// Absolute offset of the file data in the container.
    pub offset: u64,
    pub size: u64,
}

/// Every file of a container's RomFS (metadata only), in directory-walk order.
pub fn list_romfs<R: Read + Seek>(reader: &mut R, display_name: &str) -> Result<Vec<RomfsEntry>> {
    let ncch_off = locate_ncch_offset(reader, display_name)?;
    let mut hdr = [0u8; 0x200];
    read_exact_at(reader, ncch_off, &mut hdr, display_name)?;
    if &hdr[0x100..0x104] != b"NCCH" {
        return Err(LoaderError::InvalidContainer {
            path: display_name.to_string(),
            reason: "expected NCCH magic".to_string(),
        });
    }
    if (hdr[0x18F] & 0x04) == 0 {
        return Err(LoaderError::EncryptedContainer { path: display_name.to_string() });
    }
    let romfs_off_mu = u32::from_le_bytes(hdr[0x1B0..0x1B4].try_into().unwrap()) as u64;
    let romfs_size_mu = u32::from_le_bytes(hdr[0x1B4..0x1B8].try_into().unwrap()) as u64;
    let mut out = Vec::new();
    if romfs_size_mu == 0 {
        return Ok(out);
    }
    let romfs_off = ncch_off + romfs_off_mu * MEDIA_UNIT;
    let mut ivfc = [0u8; 0x60];
    read_exact_at(reader, romfs_off, &mut ivfc, display_name)?;
    if &ivfc[0..4] != b"IVFC" {
        return Err(LoaderError::InvalidContainer {
            path: display_name.to_string(),
            reason: format!("expected IVFC magic at RomFS 0x{romfs_off:X}"),
        });
    }
    let master_hash_size = u32::from_le_bytes(ivfc[0x08..0x0C].try_into().unwrap()) as u64;
    let l3_block_log2 = u32::from_le_bytes(ivfc[0x4C..0x50].try_into().unwrap());
    let l3_block = 1u64.checked_shl(l3_block_log2).unwrap_or(0x1000).max(0x1000);
    let level3_off = romfs_off + align_up(0x60 + master_hash_size, l3_block);
    let mut l3_hdr = [0u8; 0x28];
    read_exact_at(reader, level3_off, &mut l3_hdr, display_name)?;
    let dir_meta_off = u32::from_le_bytes(l3_hdr[0x0C..0x10].try_into().unwrap()) as u64;
    let dir_meta_len = u32::from_le_bytes(l3_hdr[0x10..0x14].try_into().unwrap()) as usize;
    let file_meta_off = u32::from_le_bytes(l3_hdr[0x1C..0x20].try_into().unwrap()) as u64;
    let file_meta_len = u32::from_le_bytes(l3_hdr[0x20..0x24].try_into().unwrap()) as usize;
    let file_data_off = u32::from_le_bytes(l3_hdr[0x24..0x28].try_into().unwrap()) as u64;
    if dir_meta_len < 0x18 || file_meta_len == 0 {
        return Ok(out);
    }
    let mut dir_meta = vec![0u8; dir_meta_len];
    read_exact_at(reader, level3_off + dir_meta_off, &mut dir_meta, display_name)?;
    let mut file_meta = vec![0u8; file_meta_len];
    read_exact_at(reader, level3_off + file_meta_off, &mut file_meta, display_name)?;
    let u32_at = |b: &[u8], o: usize| u32::from_le_bytes(b[o..o + 4].try_into().unwrap());

    // (dir offset, path prefix); iterative walk with a visit limit against malformed tables.
    let mut stack = vec![(0u32, String::new())];
    let mut seen = std::collections::HashSet::new();
    let mut visits = 0usize;
    while let Some((dir, prefix)) = stack.pop() {
        if !seen.insert(dir) {
            continue;
        }
        visits += 1;
        if visits > 200_000 {
            break;
        }
        let d = dir as usize;
        if d + 0x18 > dir_meta.len() {
            continue;
        }
        let mut child = u32_at(&dir_meta, d + 0x08);
        while child != u32::MAX && (child as usize) + 0x18 <= dir_meta.len() && visits <= 200_000 {
            visits += 1;
            let c = child as usize;
            let name_len = u32_at(&dir_meta, c + 0x14) as usize;
            let name = dir_meta
                .get(c + 0x18..c + 0x18 + name_len)
                .map(decode_utf16le)
                .unwrap_or_default();
            if !seen.contains(&child) {
                stack.push((child, format!("{prefix}{name}/")));
            }
            let next = u32_at(&dir_meta, c + 0x04);
            if next == child {
                break;
            }
            child = next;
        }
        let mut f = u32_at(&dir_meta, d + 0x0C);
        while f != u32::MAX && (f as usize) + 0x20 <= file_meta.len() && visits <= 200_000 {
            visits += 1;
            let o = f as usize;
            let data_off = u64::from_le_bytes(file_meta[o + 0x08..o + 0x10].try_into().unwrap());
            let size = u64::from_le_bytes(file_meta[o + 0x10..o + 0x18].try_into().unwrap());
            let name_len = u32_at(&file_meta, o + 0x1C) as usize;
            let name = file_meta
                .get(o + 0x20..o + 0x20 + name_len)
                .map(decode_utf16le)
                .unwrap_or_default();
            out.push(RomfsEntry { path: format!("{prefix}{name}"), offset: level3_off + file_data_off + data_off, size });
            let next = u32_at(&file_meta, o + 0x04);
            if next == f {
                break;
            }
            f = next;
        }
    }
    Ok(out)
}

/// Totals of a RomFS extraction.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct RomfsExtractStats {
    pub files: usize,
    pub bytes: u64,
}

/// Copy every RomFS file of a container to `out_dir/<path>`, one file at a time (a later
/// call over the same folder overwrites, which is how the update's RomFS is laid over the
/// base game's). Paths that would leave `out_dir` are refused.
pub fn extract_romfs_tree(container: &Path, out_dir: &Path) -> Result<RomfsExtractStats> {
    let display = container.display().to_string();
    let mut reader = std::io::BufReader::with_capacity(1 << 20, File::open(container).map_err(|e| io_err(&display, e))?);
    extract_romfs_tree_from_reader(&mut reader, &display, out_dir)
}

/// [`extract_romfs_tree`] over any `Read + Seek` stream.
pub fn extract_romfs_tree_from_reader<R: Read + Seek>(
    reader: &mut R,
    display_name: &str,
    out_dir: &Path,
) -> Result<RomfsExtractStats> {
    let mut stats = RomfsExtractStats::default();
    let mut buf = vec![0u8; 1 << 20];
    for e in list_romfs(reader, display_name)? {
        let parts: Vec<&str> = e.path.split('/').collect();
        if parts.iter().any(|p| p.is_empty() || *p == "." || *p == ".." || p.contains(['\\', ':'])) {
            return Err(LoaderError::InvalidContainer {
                path: display_name.to_string(),
                reason: format!("RomFS path {:?} is not a plain relative path", e.path),
            });
        }
        let dest = parts.iter().fold(out_dir.to_path_buf(), |p, part| p.join(part));
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent).map_err(|source| io_err(&parent.display().to_string(), source))?;
        }
        let dest_name = dest.display().to_string();
        let mut out = std::io::BufWriter::new(File::create(&dest).map_err(|source| io_err(&dest_name, source))?);
        reader.seek(SeekFrom::Start(e.offset)).map_err(|source| io_err(display_name, source))?;
        let mut left = e.size;
        while left > 0 {
            let n = left.min(buf.len() as u64) as usize;
            reader.read_exact(&mut buf[..n]).map_err(|source| io_err(display_name, source))?;
            std::io::Write::write_all(&mut out, &buf[..n]).map_err(|source| io_err(&dest_name, source))?;
            left -= n as u64;
        }
        std::io::Write::flush(&mut out).map_err(|source| io_err(&dest_name, source))?;
        stats.files += 1;
        stats.bytes += e.size;
    }
    Ok(stats)
}

fn decode_utf16le(bytes: &[u8]) -> String {
    let units: Vec<u16> = bytes
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .collect();
    String::from_utf16_lossy(&units)
}

fn align64(v: u64) -> u64 {
    (v + 63) & !63
}

fn align_up(v: u64, align: u64) -> u64 {
    (v + align - 1) & !(align - 1)
}

fn io_err(path: &str, source: std::io::Error) -> LoaderError {
    LoaderError::Io {
        path: path.to_string(),
        source,
    }
}

fn read_exact_at<R: Read + Seek>(
    reader: &mut R,
    offset: u64,
    buf: &mut [u8],
    display_name: &str,
) -> Result<()> {
    reader
        .seek(SeekFrom::Start(offset))
        .map_err(|s| io_err(display_name, s))?;
    reader
        .read_exact(buf)
        .map_err(|s| io_err(display_name, s))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    fn build_synthetic_ncch(encrypted: bool, code_payload: &[u8], cro_name: &str, cro_bytes: &[u8]) -> Vec<u8> {
        let mut ncch = vec![0u8; 0x4000];
        ncch[0x100..0x104].copy_from_slice(b"NCCH");
        ncch[0x118..0x120].copy_from_slice(&0x00040000_0011C500u64.to_le_bytes());
        ncch[0x180..0x184].copy_from_slice(&0x400u32.to_le_bytes()); // exheader_size
        ncch[0x18F] = if encrypted { 0x00 } else { 0x04 }; // NoCrypto flag
        // ExeFS at 0x1000 (mu = 8), size 0x1000 (mu = 8)
        ncch[0x1A0..0x1A4].copy_from_slice(&8u32.to_le_bytes());
        ncch[0x1A4..0x1A8].copy_from_slice(&8u32.to_le_bytes());
        // RomFS at 0x2000 (mu = 16), size 0x2000 (mu = 16)
        ncch[0x1B0..0x1B4].copy_from_slice(&16u32.to_le_bytes());
        ncch[0x1B4..0x1B8].copy_from_slice(&16u32.to_le_bytes());

        // ExHeader at 0x200 (uncompressed .code)
        ncch[0x200..0x207].copy_from_slice(b"sango-2");
        ncch[0x20D] = 0x00;

        // ExeFS at 0x1000: entry 0 = ".code"
        ncch[0x1000..0x1005].copy_from_slice(b".code");
        ncch[0x1008..0x100C].copy_from_slice(&0u32.to_le_bytes());
        ncch[0x100C..0x1010].copy_from_slice(&(code_payload.len() as u32).to_le_bytes());
        ncch[0x1200..0x1200 + code_payload.len()].copy_from_slice(code_payload);

        // RomFS IVFC at 0x2000 -> Level 3 at 0x3000 (block_log2 = 12 => 0x1000)
        ncch[0x2000..0x2004].copy_from_slice(b"IVFC");
        ncch[0x2004..0x2008].copy_from_slice(&0x0001_0000u32.to_le_bytes());
        ncch[0x2008..0x200C].copy_from_slice(&0x20u32.to_le_bytes()); // master_hash_size
        ncch[0x204C..0x2050].copy_from_slice(&12u32.to_le_bytes()); // l3_block_log2

        // Level 3 header at 0x3000
        let l3 = 0x3000usize;
        ncch[l3..l3 + 4].copy_from_slice(&0x28u32.to_le_bytes());
        ncch[l3 + 0x0C..l3 + 0x10].copy_from_slice(&0x40u32.to_le_bytes()); // dir_meta_off
        ncch[l3 + 0x10..l3 + 0x14].copy_from_slice(&0x20u32.to_le_bytes()); // dir_meta_len
        ncch[l3 + 0x1C..l3 + 0x20].copy_from_slice(&0x80u32.to_le_bytes()); // file_meta_off
        ncch[l3 + 0x20..l3 + 0x24].copy_from_slice(&0x80u32.to_le_bytes()); // file_meta_len
        ncch[l3 + 0x24..l3 + 0x28].copy_from_slice(&0x100u32.to_le_bytes()); // file_data_off

        // Root dir meta at l3 + 0x40: no sibling, no child dir, first_file_off = 0
        ncch[l3 + 0x44..l3 + 0x48].copy_from_slice(&u32::MAX.to_le_bytes());
        ncch[l3 + 0x48..l3 + 0x4C].copy_from_slice(&u32::MAX.to_le_bytes());
        ncch[l3 + 0x4C..l3 + 0x50].copy_from_slice(&0u32.to_le_bytes());

        // File 0 meta at l3 + 0x80
        let fm = l3 + 0x80;
        let name_utf16: Vec<u8> = cro_name
            .encode_utf16()
            .flat_map(|u| u.to_le_bytes())
            .collect();
        ncch[fm + 0x04..fm + 0x08].copy_from_slice(&u32::MAX.to_le_bytes()); // sibling = none
        ncch[fm + 0x08..fm + 0x10].copy_from_slice(&0u64.to_le_bytes()); // data_off
        ncch[fm + 0x10..fm + 0x18].copy_from_slice(&(cro_bytes.len() as u64).to_le_bytes());
        ncch[fm + 0x1C..fm + 0x20].copy_from_slice(&(name_utf16.len() as u32).to_le_bytes());
        ncch[fm + 0x20..fm + 0x20 + name_utf16.len()].copy_from_slice(&name_utf16);
        ncch[l3 + 0x100..l3 + 0x100 + cro_bytes.len()].copy_from_slice(cro_bytes);

        ncch
    }

    #[test]
    fn parses_synthetic_ncsd_container() {
        let ncch = build_synthetic_ncch(false, b"CODE_BYTES", "DllTest.cro", b"CRO_BYTES");
        let mut ncsd = vec![0u8; 0x1000 + ncch.len()];
        ncsd[0x100..0x104].copy_from_slice(b"NCSD");
        ncsd[0x120..0x124].copy_from_slice(&8u32.to_le_bytes()); // offset 0x1000
        ncsd[0x124..0x128].copy_from_slice(&((ncch.len() / 0x200) as u32).to_le_bytes());
        ncsd[0x1000..].copy_from_slice(&ncch);

        let mut cursor = Cursor::new(ncsd);
        let out = extract_container_from_reader(&mut cursor, "test.3ds").expect("parse NCSD");
        assert_eq!(out.program_id, 0x00040000_0011C500);
        assert_eq!(out.code_bin.as_deref(), Some(&b"CODE_BYTES"[..]));
        assert_eq!(out.cro_files.get("DllTest.cro").map(Vec::as_slice), Some(&b"CRO_BYTES"[..]));

        let hashes = romfs_file_hashes_from_reader(&mut cursor, "test.3ds").expect("hash RomFS");
        assert_eq!(hashes.len(), 1);
        assert_eq!(hashes["DllTest.cro"], (9, crate::sha256::sha256_hex(b"CRO_BYTES")));

        let out_dir = std::env::temp_dir().join(format!("eonrs-romfs-tree-{}", std::process::id()));
        let stats = extract_romfs_tree_from_reader(&mut cursor, "test.3ds", &out_dir).expect("extract RomFS");
        assert_eq!(stats, RomfsExtractStats { files: 1, bytes: 9 });
        assert_eq!(std::fs::read(out_dir.join("DllTest.cro")).unwrap(), b"CRO_BYTES");
        std::fs::remove_dir_all(out_dir).ok();
    }

    #[test]
    fn rejects_encrypted_ncch_with_friendly_error() {
        let ncch = build_synthetic_ncch(true, b"ENC", "DllTest.cro", b"ENC");
        let mut cursor = Cursor::new(ncch);
        let err = extract_container_from_reader(&mut cursor, "enc.3ds").unwrap_err();
        assert!(matches!(err, LoaderError::EncryptedContainer { .. }));
        assert!(err.to_string().contains("GodMode9"));
    }
}
