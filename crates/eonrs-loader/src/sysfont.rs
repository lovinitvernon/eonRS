//! The 3DS system shared font (`cbf_std.bcfnt`) as the system hands it to a title.
//!
//! NS reads `cbf_std.bcfnt.lz` from the system font archive, decompresses it (LZ11) to
//! offset 0x80 of a kernel memory block, writes a 0x80-byte header (status 2 = loaded,
//! region, decompressed size) and, when a title asks for it with `APT:GetSharedFont`,
//! rewrites the font's internal offsets into absolute addresses for where the block is
//! mapped, marking the font as relocated by changing its magic from `CFNT` to `CFNU`.
//!
//! [`build_shared_font_block`] accepts the player's own font in any of the forms it is
//! usually dumped in (`cbf_std.bcfnt.lz`, a plain `.bcfnt`, or a `shared_font.bin` memory
//! dump) and returns that block with the offsets un-relocated (file offsets, magic
//! `CFNT`); [`relocate_shared_font`] performs the GetSharedFont step.

/// Size of the shared font memory block.
pub const SHARED_FONT_BLOCK_SIZE: usize = 0x33_2000;
/// Offset of the font inside the block, after the header.
pub const SHARED_FONT_FONT_OFFSET: usize = 0x80;
/// Header `status` once the font is loaded.
pub const SHARED_FONT_STATUS_LOADED: u32 = 2;
/// Header `region`: 1 = the JPN/USA/EUR standard font.
pub const SHARED_FONT_REGION_STD: u32 = 1;

const CFNT_HEADER_SIZE: usize = 0x14;
const SECTION_HEADER: u32 = 8;

/// What the input was.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FontSource {
    /// LZ11 (or LZ10) compressed `.bcfnt`, as stored in the system font archive.
    Compressed,
    /// Plain `.bcfnt`.
    Bcfnt,
    /// A dumped shared font block (`shared_font.bin`: 0x80-byte header + font).
    BlockDump,
    /// A `CFNT` extracted automatically from the game's own RomFS when no system font is installed.
    RomfsFallback,
}

/// A shared font block ready to hand to a title, with the facts checked while building it.
#[derive(Debug, Clone)]
pub struct SharedFontBlock {
    /// `SHARED_FONT_BLOCK_SIZE` bytes: header, then the font with file-relative offsets.
    pub block: Vec<u8>,
    pub source: FontSource,
    /// Size of the font (the CFNT file).
    pub font_size: usize,
    pub sections: usize,
    pub glyph_sheets: u32,
}

fn u16_at(b: &[u8], o: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(o..o + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], o: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(o..o + 4)?.try_into().ok()?))
}

fn put_u32(b: &mut [u8], o: usize, v: u32) {
    b[o..o + 4].copy_from_slice(&v.to_le_bytes());
}

/// Decompress Nintendo LZ11 (type 0x11) or LZ10 (type 0x10) data.
pub fn lz_decompress(src: &[u8]) -> Result<Vec<u8>, String> {
    let kind = *src.first().ok_or("empty input")?;
    if kind != 0x11 && kind != 0x10 {
        return Err(format!("not LZ10/LZ11 data (type byte 0x{kind:02X})"));
    }
    let mut size = (u32_at(src, 0).ok_or("truncated header")? >> 8) as usize;
    let mut i = 4;
    if size == 0 {
        size = u32_at(src, 4).ok_or("truncated header")? as usize;
        i = 8;
    }
    if size > 64 << 20 {
        return Err(format!("implausible decompressed size {size}"));
    }
    let mut out = Vec::with_capacity(size);
    let next = |i: &mut usize| -> Result<u8, String> {
        let b = *src.get(*i).ok_or("compressed data ends early")?;
        *i += 1;
        Ok(b)
    };
    while out.len() < size {
        let flags = next(&mut i)?;
        for bit in (0..8).rev() {
            if out.len() >= size {
                break;
            }
            if flags & (1 << bit) == 0 {
                out.push(next(&mut i)?);
                continue;
            }
            let b0 = usize::from(next(&mut i)?);
            let (len, disp) = if kind == 0x10 {
                let b1 = usize::from(next(&mut i)?);
                ((b0 >> 4) + 3, ((b0 & 0xF) << 8 | b1) + 1)
            } else {
                match b0 >> 4 {
                    0 => {
                        let (b1, b2) = (usize::from(next(&mut i)?), usize::from(next(&mut i)?));
                        (
                            ((b0 & 0xF) << 4 | b1 >> 4) + 0x11,
                            ((b1 & 0xF) << 8 | b2) + 1,
                        )
                    }
                    1 => {
                        let (b1, b2, b3) = (
                            usize::from(next(&mut i)?),
                            usize::from(next(&mut i)?),
                            usize::from(next(&mut i)?),
                        );
                        (
                            ((b0 & 0xF) << 12 | b1 << 4 | b2 >> 4) + 0x111,
                            ((b2 & 0xF) << 8 | b3) + 1,
                        )
                    }
                    n => {
                        let b1 = usize::from(next(&mut i)?);
                        (n + 1, ((b0 & 0xF) << 8 | b1) + 1)
                    }
                }
            };
            if disp > out.len() {
                return Err(format!(
                    "back-reference {disp} before the start of the output at {}",
                    out.len()
                ));
            }
            for _ in 0..len.min(size - out.len()) {
                out.push(out[out.len() - disp]);
            }
        }
    }
    Ok(out)
}

/// Section positions of a CFNT/CFNU font at `font[..]`, relative to the font start.
struct Layout {
    finf: usize,
    tglps: Vec<usize>,
    cwdhs: Vec<usize>,
    cmaps: Vec<usize>,
    file_size: usize,
}

fn layout(font: &[u8]) -> Result<Layout, String> {
    let magic = font.get(0..4).ok_or("font too small")?;
    if magic != b"CFNT" && magic != b"CFNU" {
        return Err("no CFNT header".into());
    }
    if u16_at(font, 4) != Some(0xFEFF) {
        return Err("CFNT byte-order mark is not little endian".into());
    }
    let header_size = usize::from(u16_at(font, 6).ok_or("font too small")?);
    if header_size != CFNT_HEADER_SIZE {
        return Err(format!("unexpected CFNT header size 0x{header_size:X}"));
    }
    let file_size = u32_at(font, 0xC).ok_or("font too small")? as usize;
    if file_size > font.len() || file_size + SHARED_FONT_FONT_OFFSET > SHARED_FONT_BLOCK_SIZE {
        return Err(format!(
            "CFNT size 0x{file_size:X} does not fit (have 0x{:X} bytes, block holds 0x{:X})",
            font.len(),
            SHARED_FONT_BLOCK_SIZE - SHARED_FONT_FONT_OFFSET
        ));
    }
    let blocks = u32_at(font, 0x10).ok_or("font too small")?;
    if blocks == 0 || blocks > 4096 {
        return Err(format!("implausible section count {blocks}"));
    }
    let mut l = Layout {
        finf: 0,
        tglps: vec![],
        cwdhs: vec![],
        cmaps: vec![],
        file_size,
    };
    let mut at = header_size;
    for _ in 0..blocks {
        let magic = font
            .get(at..at + 4)
            .ok_or("section header past the end of the font")?;
        let size = u32_at(font, at + 4).ok_or("section header past the end of the font")? as usize;
        if size < SECTION_HEADER as usize || at + size > file_size {
            return Err(format!("section at 0x{at:X} has bad size 0x{size:X}"));
        }
        match magic {
            b"FINF" if l.finf == 0 => l.finf = at,
            b"TGLP" => l.tglps.push(at),
            b"CWDH" => l.cwdhs.push(at),
            b"CMAP" => l.cmaps.push(at),
            _ => {
                return Err(format!(
                    "unknown section {:?} at 0x{at:X}",
                    String::from_utf8_lossy(magic)
                ))
            }
        }
        at += size;
    }
    if l.finf == 0 || l.tglps.is_empty() || l.cwdhs.is_empty() || l.cmaps.is_empty() {
        return Err("font lacks one of FINF/TGLP/CWDH/CMAP".into());
    }
    Ok(l)
}

/// The base the font's offsets currently assume: a pointer `p` means font offset `p - base`.
fn current_base(font: &[u8], l: &Layout) -> Result<u32, String> {
    let ptr = |o| u32_at(font, l.finf + o).ok_or("FINF too small");
    let bases = [
        ptr(0x10)?.wrapping_sub(l.tglps[0] as u32 + SECTION_HEADER),
        ptr(0x14)?.wrapping_sub(l.cwdhs[0] as u32 + SECTION_HEADER),
        ptr(0x18)?.wrapping_sub(l.cmaps[0] as u32 + SECTION_HEADER),
    ];
    if bases[0] != bases[1] || bases[1] != bases[2] {
        return Err(format!(
            "FINF offsets disagree about the font's base: {bases:08X?}"
        ));
    }
    Ok(bases[0])
}

/// Rewrite every internal offset of the font at `block[0x80..]` so that it addresses the font
/// as if it started at `font_addr`, and mark it relocated (`CFNU`). Works from any current
/// base, so it also un-relocates (`font_addr` = 0) a dumped block.
pub fn relocate_shared_font(block: &mut [u8], font_addr: u32) -> Result<(), String> {
    let font = block
        .get_mut(SHARED_FONT_FONT_OFFSET..)
        .ok_or("block too small")?;
    let l = layout(font)?;
    let delta = font_addr.wrapping_sub(current_base(font, &l)?);
    let shift = |font: &mut [u8], o: usize| {
        let v = u32_at(font, o).unwrap_or(0);
        put_u32(font, o, v.wrapping_add(delta));
    };
    for o in [0x10, 0x14, 0x18] {
        shift(font, l.finf + o);
    }
    for &t in &l.tglps {
        shift(font, t + 0x1C);
    }
    for &c in &l.cwdhs {
        if u32_at(font, c + 0xC) != Some(0) {
            shift(font, c + 0xC);
        }
    }
    for &c in &l.cmaps {
        if u32_at(font, c + 0x10) != Some(0) {
            shift(font, c + 0x10);
        }
    }
    font[0..4].copy_from_slice(if font_addr == 0 { b"CFNT" } else { b"CFNU" });
    Ok(())
}

/// Check that every pointer of the font at `block[0x80..]` lands where it should when the
/// font starts at `font_addr`.
pub fn check_pointers(block: &[u8], font_addr: u32) -> Result<(), String> {
    let font = block
        .get(SHARED_FONT_FONT_OFFSET..)
        .ok_or("block too small")?;
    let l = layout(font)?;
    let base = current_base(font, &l)?;
    if base != font_addr {
        return Err(format!(
            "font is relocated to 0x{base:08X}, expected 0x{font_addr:08X}"
        ));
    }
    let section_at = |p: u32, magic: &[u8; 4]| -> Result<(), String> {
        let o = p.wrapping_sub(base).wrapping_sub(SECTION_HEADER) as usize;
        if font.get(o..o + 4) == Some(&magic[..]) {
            Ok(())
        } else {
            Err(format!(
                "pointer 0x{p:08X} does not reach a {} section",
                String::from_utf8_lossy(magic)
            ))
        }
    };
    for &c in &l.cwdhs {
        let next = u32_at(font, c + 0xC).unwrap_or(0);
        if next != 0 {
            section_at(next, b"CWDH")?;
        }
    }
    for &c in &l.cmaps {
        let next = u32_at(font, c + 0x10).unwrap_or(0);
        if next != 0 {
            section_at(next, b"CMAP")?;
        }
    }
    for &t in &l.tglps {
        let sheet_size = u32_at(font, t + 0xC).unwrap_or(0) as usize;
        let sheets = usize::from(u16_at(font, t + 0x10).unwrap_or(0));
        let data = u32_at(font, t + 0x1C).unwrap_or(0).wrapping_sub(base) as usize;
        if sheets == 0 || data + sheet_size * sheets > l.file_size {
            return Err(format!(
                "glyph sheets ({sheets} x 0x{sheet_size:X} at 0x{data:X}) do not fit the font"
            ));
        }
    }
    Ok(())
}

/// Build the shared font block from the player's font file (see the module docs).
pub fn build_shared_font_block(input: &[u8]) -> Result<SharedFontBlock, String> {
    let (font, source): (&[u8], FontSource);
    let decompressed;
    if input.first().is_some_and(|&b| b == 0x11 || b == 0x10) {
        decompressed = lz_decompress(input)?;
        font = &decompressed;
        source = FontSource::Compressed;
    } else if input.get(0..4) == Some(&b"CFNT"[..]) || input.get(0..4) == Some(&b"CFNU"[..]) {
        font = input;
        source = FontSource::Bcfnt;
    } else if matches!(input.get(0x80..0x84), Some(b"CFNT") | Some(b"CFNU")) {
        font = &input[SHARED_FONT_FONT_OFFSET..];
        source = FontSource::BlockDump;
    } else {
        return Err(
            "not a 3DS system font: expected cbf_std.bcfnt.lz, a .bcfnt, or a shared_font.bin dump"
                .into(),
        );
    }
    let l = layout(font)?;
    let font = &font[..l.file_size];
    let mut block = vec![0u8; SHARED_FONT_BLOCK_SIZE];
    put_u32(&mut block, 0, SHARED_FONT_STATUS_LOADED);
    put_u32(&mut block, 4, SHARED_FONT_REGION_STD);
    put_u32(&mut block, 8, font.len() as u32);
    block[SHARED_FONT_FONT_OFFSET..SHARED_FONT_FONT_OFFSET + font.len()].copy_from_slice(font);
    relocate_shared_font(&mut block, 0)?;
    check_pointers(&block, 0)?;
    let glyph_sheets = l
        .tglps
        .iter()
        .map(|&t| u32::from(u16_at(font, t + 0x10).unwrap_or(0)))
        .sum();
    Ok(SharedFontBlock {
        block,
        source,
        font_size: l.file_size,
        sections: 1 + l.tglps.len() + l.cwdhs.len() + l.cmaps.len(),
        glyph_sheets,
    })
}

/// A tiny well-formed font (FINF, TGLP with one 0x20-byte sheet, two CWDH, two CMAP) for
/// tests in this and other crates. Not a real font.
#[doc(hidden)]
pub fn sample_font() -> Vec<u8> {
    let mut f = vec![0u8; 0x200];
    f[0..4].copy_from_slice(b"CFNT");
    f[4..6].copy_from_slice(&0xFEFFu16.to_le_bytes());
    f[6..8].copy_from_slice(&0x14u16.to_le_bytes());
    put_u32(&mut f, 0x8, 0x0300_0000);
    put_u32(&mut f, 0x10, 6);
    let mut at = 0x14usize;
    let mut sec = |f: &mut Vec<u8>, magic: &[u8; 4], size: usize| {
        let o = at;
        f[o..o + 4].copy_from_slice(magic);
        put_u32(f, o + 4, size as u32);
        at += size;
        o
    };
    let finf = sec(&mut f, b"FINF", 0x20);
    let tglp = sec(&mut f, b"TGLP", 0x20);
    let cwdh1 = sec(&mut f, b"CWDH", 0x10);
    let cwdh2 = sec(&mut f, b"CWDH", 0x10);
    let cmap1 = sec(&mut f, b"CMAP", 0x14);
    let cmap2 = sec(&mut f, b"CMAP", 0x14);
    let sheet = (at + 0x7F) & !0x7F;
    put_u32(&mut f, finf + 0x10, (tglp + 8) as u32);
    put_u32(&mut f, finf + 0x14, (cwdh1 + 8) as u32);
    put_u32(&mut f, finf + 0x18, (cmap1 + 8) as u32);
    put_u32(&mut f, tglp + 0xC, 0x20);
    f[tglp + 0x10..tglp + 0x12].copy_from_slice(&1u16.to_le_bytes());
    put_u32(&mut f, tglp + 0x1C, sheet as u32);
    put_u32(&mut f, cwdh1 + 0xC, (cwdh2 + 8) as u32);
    put_u32(&mut f, cmap1 + 0x10, (cmap2 + 8) as u32);
    f.truncate(sheet + 0x20);
    let len = f.len() as u32;
    put_u32(&mut f, 0xC, len);
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    /// LZ11-compress with literals only (valid, if not small).
    fn lz11_literals(data: &[u8]) -> Vec<u8> {
        let mut out = vec![0x11];
        out.extend_from_slice(&(data.len() as u32).to_le_bytes()[..3]);
        for chunk in data.chunks(8) {
            out.push(0);
            out.extend_from_slice(chunk);
        }
        out
    }

    #[test]
    fn lz11_back_references() {
        // "abcabcabcabcX": literal a,b,c then a 9-byte copy at distance 3 (form n+1), then X.
        let src = [
            0x11,
            13,
            0,
            0,
            0b0001_0000,
            b'a',
            b'b',
            b'c',
            0x80,
            0x02,
            b'X',
        ];
        assert_eq!(lz_decompress(&src).unwrap(), b"abcabcabcabcX");
        // 0x11-byte+ form (indicator 0): length 0x11 + 0x0F = 0x20, distance 1.
        let src = [0x11, 0x21, 0, 0, 0b0100_0000, b'z', 0x00, 0xF0, 0x00];
        assert_eq!(lz_decompress(&src).unwrap(), vec![b'z'; 0x21]);
        assert!(lz_decompress(&[0x11, 4, 0, 0, 0x80, 0x10, 0x05]).is_err());
    }

    #[test]
    fn builds_block_from_every_input_form() {
        let font = sample_font();
        for (input, source) in [
            (lz11_literals(&font), FontSource::Compressed),
            (font.clone(), FontSource::Bcfnt),
        ] {
            let b = build_shared_font_block(&input).unwrap();
            assert_eq!(b.source, source);
            assert_eq!(b.block.len(), SHARED_FONT_BLOCK_SIZE);
            assert_eq!(u32_at(&b.block, 0), Some(2));
            assert_eq!(u32_at(&b.block, 8), Some(font.len() as u32));
            assert_eq!(&b.block[0x80..0x80 + font.len()], &font[..]);
            assert_eq!(b.sections, 6);
        }
        // A dump relocated to 0x18000080 un-relocates to the same block.
        let mut b = build_shared_font_block(&font).unwrap().block;
        relocate_shared_font(&mut b, 0x1800_0080).unwrap();
        assert_eq!(&b[0x80..0x84], b"CFNU");
        check_pointers(&b, 0x1800_0080).unwrap();
        let again = build_shared_font_block(&b[..0x80 + font.len()]).unwrap();
        assert_eq!(again.source, FontSource::BlockDump);
        assert_eq!(&again.block[0x80..0x80 + font.len()], &font[..]);
    }

    #[test]
    fn relocation_targets_sections() {
        let font = sample_font();
        let mut b = build_shared_font_block(&font).unwrap().block;
        relocate_shared_font(&mut b, 0x1800_0080).unwrap();
        let f = &b[0x80..];
        let finf = 0x14;
        let tglp_ptr = u32_at(f, finf + 0x10).unwrap();
        assert_eq!(&b[(tglp_ptr - 0x1800_0000 - 8) as usize..][..4], b"TGLP");
        let cmap_ptr = u32_at(f, finf + 0x18).unwrap();
        let cmap = (cmap_ptr - 0x1800_0080 - 8) as usize;
        let next = u32_at(f, cmap + 0x10).unwrap();
        assert_eq!(&b[(next - 0x1800_0000 - 8) as usize..][..4], b"CMAP");
        let last = (next - 0x1800_0080 - 8) as usize;
        assert_eq!(u32_at(f, last + 0x10), Some(0), "end of chain stays 0");
    }

    #[test]
    fn rejects_bad_fonts() {
        assert!(build_shared_font_block(b"hello world, not a font").is_err());
        let mut font = sample_font();
        put_u32(&mut font, 0x14 + 0x14, 0x1234); // CWDH pointer disagrees with the others
        assert!(build_shared_font_block(&font).is_err());
        let mut font = sample_font();
        put_u32(&mut font, 0xC, 0x40_0000); // claims to be larger than the data
        assert!(build_shared_font_block(&font).is_err());
    }

    /// Optional check against the player's own font: `EONRS_TEST_FONT=<path to cbf_std.bcfnt.lz>`.
    #[test]
    fn players_font_if_given() {
        let Ok(path) = std::env::var("EONRS_TEST_FONT") else {
            return;
        };
        let data = std::fs::read(path).unwrap();
        let b = build_shared_font_block(&data).unwrap();
        let mut block = b.block.clone();
        relocate_shared_font(&mut block, 0x1800_0080).unwrap();
        check_pointers(&block, 0x1800_0080).unwrap();
        eprintln!(
            "font: {:?}, 0x{:X} bytes, {} sections, {} sheets",
            b.source, b.font_size, b.sections, b.glyph_sheets
        );
    }
}

/// File name of the prepared shared font block inside `<data>/system/`.
pub const SHARED_FONT_FILE: &str = "shared_font.bin";

/// Where the prepared shared font lives for a user data folder
/// ([`crate::paths::default_data_dir`], `<work>/data` by default).
pub fn prepared_font_path(data_dir: &std::path::Path) -> std::path::PathBuf {
    data_dir.join("system").join(SHARED_FONT_FILE)
}

/// Find the prepared shared font for a prepared game folder (`<data>/as-v1.4`): the game
/// folder's own `system/` first, then the data folder's.
pub fn find_prepared_font(game_dir: &std::path::Path) -> Option<std::path::PathBuf> {
    let own = prepared_font_path(game_dir);
    if own.is_file() {
        return Some(own);
    }
    let shared = prepared_font_path(game_dir.parent()?);
    shared.is_file().then_some(shared)
}

/// Extract the first valid little-endian `CFNT` embedded in a binary archive (such as a
/// game's RomFS font GARC) and wrap it as a [`SharedFontBlock`] marked [`FontSource::RomfsFallback`].
pub fn extract_embedded_cfnt(data: &[u8]) -> Option<SharedFontBlock> {
    const SIG: &[u8; 8] = b"CFNT\xFF\xFE\x14\x00";
    let mut pos = 0;
    while pos + SIG.len() <= data.len() {
        let rel = data[pos..].windows(SIG.len()).position(|w| w == SIG)?;
        let idx = pos + rel;
        if let Some(file_size) = u32_at(data, idx + 0xC).map(|n| n as usize) {
            if file_size >= CFNT_HEADER_SIZE && idx.saturating_add(file_size) <= data.len() {
                if let Ok(mut built) = build_shared_font_block(&data[idx..idx + file_size]) {
                    built.source = FontSource::RomfsFallback;
                    return Some(built);
                }
            }
        }
        pos = idx + 4;
    }
    None
}

/// Look for a usable `CFNT` inside the prepared game's RomFS so players do not need to dump
/// the 3DS system shared font. Checks known RomFS font archives (e.g. `a/1/6/7` for ORAS).
pub fn find_romfs_fallback_font(
    romfs_dir: &std::path::Path,
) -> Option<(std::path::PathBuf, SharedFontBlock)> {
    const CANDIDATES: &[&str] = &["a/1/6/7"];
    for rel in CANDIDATES {
        let path = romfs_dir.join(rel);
        if let Ok(data) = std::fs::read(&path) {
            if let Some(built) = extract_embedded_cfnt(&data) {
                return Some((path, built));
            }
        }
    }
    None
}

/// Validate the player's font file and store the built block (header + font, offsets not
/// relocated) as `<data_dir>/system/shared_font.bin`. Returns the written path.
pub fn install_shared_font(
    font_path: &std::path::Path,
    data_dir: &std::path::Path,
) -> Result<(std::path::PathBuf, SharedFontBlock), String> {
    let input = std::fs::read(font_path)
        .map_err(|e| format!("cannot read {}: {e}", font_path.display()))?;
    let built = build_shared_font_block(&input)?;
    let out = prepared_font_path(data_dir);
    let dir = out.parent().expect("system dir");
    std::fs::create_dir_all(dir).map_err(|e| format!("cannot create {}: {e}", dir.display()))?;
    std::fs::write(
        &out,
        &built.block[..SHARED_FONT_FONT_OFFSET + built.font_size],
    )
    .map_err(|e| format!("cannot write {}: {e}", out.display()))?;
    Ok((out, built))
}

#[cfg(test)]
mod install_tests {
    #[test]
    fn installs_and_reloads() {
        let tmp = std::env::temp_dir().join(format!("eonrs-font-{}", std::process::id()));
        let game = tmp.join("data").join("as-v1.4");
        std::fs::create_dir_all(&game).unwrap();
        let src = tmp.join("cbf_std.bcfnt");
        let font = super::sample_font();
        std::fs::write(&src, &font).unwrap();
        let (out, built) = super::install_shared_font(&src, &tmp.join("data")).unwrap();
        assert_eq!(super::find_prepared_font(&game), Some(out.clone()));
        let again = super::build_shared_font_block(&std::fs::read(&out).unwrap()).unwrap();
        assert_eq!(again.source, super::FontSource::BlockDump);
        assert_eq!(again.block, built.block);
        std::fs::write(&src, b"junk").unwrap();
        assert!(super::install_shared_font(&src, &tmp.join("data")).is_err());
        std::fs::remove_dir_all(tmp).ok();
    }

    #[test]
    fn extracts_romfs_fallback_cfnt() {
        let tmp = std::env::temp_dir().join(format!("eonrs-romfs-font-{}", std::process::id()));
        let romfs = tmp.join("romfs");
        let archive = romfs.join("a").join("1").join("6").join("7");
        std::fs::create_dir_all(archive.parent().unwrap()).unwrap();
        let mut blob = vec![0xAAu8; 0xEC];
        blob.extend_from_slice(&super::sample_font());
        blob.extend_from_slice(&[0x55u8; 0x40]);
        std::fs::write(&archive, &blob).unwrap();

        let (path, built) = super::find_romfs_fallback_font(&romfs).expect("fallback font found");
        assert_eq!(path, archive);
        assert_eq!(built.source, super::FontSource::RomfsFallback);
        let mut relocated = built.block.clone();
        super::relocate_shared_font(&mut relocated, 0x1800_0080).unwrap();
        super::check_pointers(&relocated, 0x1800_0080).unwrap();

        std::fs::remove_dir_all(tmp).ok();
    }
}
