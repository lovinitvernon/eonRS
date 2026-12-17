//! Render targets between guest memory and the GPU. No GPU needed.
//!
//! Guest render targets are 8x8-tiled (Morton order inside a tile), first stored row the
//! top one, in the PICA colour formats (`COLORBUFFER_FORMAT`: 0 RGBA8, 1 RGB8, 2 RGB5A1,
//! 3 RGB565, 4 RGBA4) and depth formats (`DEPTHBUFFER_FORMAT`: 0 D16, 2 D24, 3 D24S8),
//! the layouts `eonrs_pica::fragment` reads and writes. GPU targets are linear RGBA8 and
//! integer depth plus 8-bit stencil, rows top first, so these functions only tile and
//! convert pixels.


/// Bytes per pixel of a colour format.
pub fn color_bpp(format: u32) -> u32 {
    match format {
        0 => 4,
        1 => 3,
        _ => 2,
    }
}

/// Bytes per pixel of a depth format.
pub fn depth_bpp(format: u32) -> u32 {
    match format {
        0 => 2,
        2 => 3,
        _ => 4,
    }
}

/// Largest depth value of a depth format (D16: 16 bits, else 24).
pub fn depth_max(format: u32) -> u32 {
    if format == 0 {
        0xFFFF
    } else {
        0xFF_FFFF
    }
}

/// Precomputed Morton index inside an 8x8 tile: `MORTON_LUT[(y & 7) * 8 + (x & 7)]`.
const MORTON_LUT: [usize; 64] = {
    let mut lut = [0usize; 64];
    let mut y = 0usize;
    while y < 8 {
        let mut x = 0usize;
        while x < 8 {
            let m = ((x & 1) | ((y & 1) << 1))
                | (((x & 2) << 1) | ((y & 2) << 2))
                | (((x & 4) << 2) | ((y & 4) << 3));
            lut[y * 8 + x] = m;
            x += 1;
        }
        y += 1;
    }
    lut
};

/// Byte offset of pixel (x, row) in a tiled buffer, `row` counted from the top.
#[inline]
fn tiled(x: u32, row: u32, width: u32, bpp: u32) -> usize {
    (((row & !7) * width + (x & !7) * 8) as usize + MORTON_LUT[((row & 7) * 8 + (x & 7)) as usize]) * bpp as usize
}

/// If `bytes` is an exact repetition of one `bpp`-byte pixel (e.g. from `GX::MemoryFill`),
/// returns that pixel's raw bytes (padded with zeros to 4 bytes).
pub fn uniform_pixel(bytes: &[u8], bpp: u32) -> Option<[u8; 4]> {
    let bpp = bpp as usize;
    if bpp == 0 || bytes.len() < bpp || bytes.len() % bpp != 0 {
        return None;
    }
    let mut first = [0u8; 4];
    first[..bpp].copy_from_slice(&bytes[..bpp]);
    match bpp {
        4 => {
            let pat = u32::from_ne_bytes(first);
            let pat64 = (u64::from(pat) << 32) | u64::from(pat);
            let (chunks, rem) = bytes.as_chunks::<8>();
            if chunks.iter().all(|c| u64::from_ne_bytes(*c) == pat64) && (rem.is_empty() || rem == &first[..4]) {
                return Some(first);
            }
            None
        }
        2 => {
            let p16 = u16::from_ne_bytes([first[0], first[1]]);
            let p32 = (u32::from(p16) << 16) | u32::from(p16);
            let p64 = (u64::from(p32) << 32) | u64::from(p32);
            let (chunks, rem) = bytes.as_chunks::<8>();
            if chunks.iter().all(|c| u64::from_ne_bytes(*c) == p64) && rem.chunks_exact(2).all(|c| c == &first[..2]) {
                return Some(first);
            }
            None
        }
        _ => {
            if bytes.chunks_exact(bpp).all(|c| c == &first[..bpp]) {
                Some(first)
            } else {
                None
            }
        }
    }
}

/// One stored colour pixel to RGBA8.
#[inline]
pub fn decode_pixel(format: u32, b: &[u8]) -> [u8; 4] {
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    let x6 = |v: u16| ((v << 2) | (v >> 4)) as u8;
    let h = || u16::from_le_bytes([b[0], b[1]]);
    match format {
        0 => [b[3], b[2], b[1], b[0]],
        1 => [b[2], b[1], b[0], 0xFF],
        2 => {
            let h = h();
            [x5(h >> 11), x5((h >> 6) & 0x1F), x5((h >> 1) & 0x1F), if h & 1 != 0 { 0xFF } else { 0 }]
        }
        3 => {
            let h = h();
            [x5(h >> 11), x6((h >> 5) & 0x3F), x5(h & 0x1F), 0xFF]
        }
        _ => {
            let h = h();
            let n = |s: u16| (((h >> s) & 0xF) as u8) * 0x11;
            [n(12), n(8), n(4), n(0)]
        }
    }
}

#[inline]
fn encode_pixel(format: u32, p: [u8; 4], out: &mut [u8]) {
    let [r, g, b, a] = p.map(u16::from);
    match format {
        0 => out[..4].copy_from_slice(&[a as u8, b as u8, g as u8, r as u8]),
        1 => out[..3].copy_from_slice(&[b as u8, g as u8, r as u8]),
        2 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 3) << 6) | ((b >> 3) << 1) | (a >> 7)).to_le_bytes()),
        3 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)).to_le_bytes()),
        _ => out[..2].copy_from_slice(&(((r >> 4) << 12) | ((g >> 4) << 8) | ((b >> 4) << 4) | (a >> 4)).to_le_bytes()),
    }
}

/// A tiled guest colour buffer to RGBA8 rows, top row first.
pub fn untile_color(bytes: &[u8], width: u32, height: u32, format: u32) -> Vec<[u8; 4]> {
    let bpp = color_bpp(format);
    let mut out = vec![[0u8; 4]; (width * height) as usize];
    if format == 0 && width % 8 == 0 && height % 8 == 0 && bytes.len() >= (width * height * 4) as usize {
        let w = width as usize;
        for ty in (0..height as usize).step_by(8) {
            for tx in (0..w).step_by(8) {
                let tile_base = (ty * w + tx * 8) * 4;
                for dy in 0..8 {
                    let dst_row = (ty + dy) * w + tx;
                    let lut_row = dy * 8;
                    for dx in 0..8 {
                        let o = tile_base + MORTON_LUT[lut_row + dx] * 4;
                        out[dst_row + dx] = [bytes[o + 3], bytes[o + 2], bytes[o + 1], bytes[o]];
                    }
                }
            }
        }
        return out;
    }
    for row in 0..height {
        for x in 0..width {
            let o = tiled(x, row, width, bpp);
            if let Some(b) = bytes.get(o..o + bpp as usize) {
                out[(row * width + x) as usize] = decode_pixel(format, b);
            }
        }
    }
    out
}

/// RGBA8 rows (top first) to a tiled guest colour buffer.
pub fn tile_color(pixels: &[[u8; 4]], width: u32, height: u32, format: u32) -> Vec<u8> {
    let flat: &[u8] = pixels.as_flattened();
    tile_color_strided(flat, width * 4, width, height, format)
}

/// Strided RGBA8 rows (top first, `row_stride` bytes per row) directly to a tiled guest colour buffer.
pub fn tile_color_strided(src: &[u8], row_stride: u32, width: u32, height: u32, format: u32) -> Vec<u8> {
    let bpp = color_bpp(format);
    let mut out = vec![0u8; (width * height * bpp) as usize];
    let stride = row_stride as usize;
    if format == 0 && width % 8 == 0 && height % 8 == 0 {
        let w = width as usize;
        for ty in (0..height as usize).step_by(8) {
            for tx in (0..w).step_by(8) {
                let tile_base = (ty * w + tx * 8) * 4;
                for dy in 0..8 {
                    let src_row = (ty + dy) * stride + tx * 4;
                    let lut_row = dy * 8;
                    for dx in 0..8 {
                        let s = src_row + dx * 4;
                        let o = tile_base + MORTON_LUT[lut_row + dx] * 4;
                        out[o] = src[s + 3];
                        out[o + 1] = src[s + 2];
                        out[o + 2] = src[s + 1];
                        out[o + 3] = src[s];
                    }
                }
            }
        }
        return out;
    }
    for row in 0..height {
        let src_row = row as usize * stride;
        for x in 0..width {
            let s = src_row + x as usize * 4;
            let px = [src[s], src[s + 1], src[s + 2], src[s + 3]];
            let o = tiled(x, row, width, bpp);
            encode_pixel(format, px, &mut out[o..o + bpp as usize]);
        }
    }
    out
}

/// A tiled guest depth buffer to (depth, stencil) rows, top row first. Depth is the
/// stored integer; stencil is 0 unless the format is D24S8.
pub fn untile_depth(bytes: &[u8], width: u32, height: u32, format: u32) -> (Vec<u32>, Vec<u8>) {
    let bpp = depth_bpp(format);
    let n = (width * height) as usize;
    let (mut depth, mut stencil) = (vec![0u32; n], vec![0u8; n]);
    if format == 3 && width % 8 == 0 && height % 8 == 0 && bytes.len() >= n * 4 {
        let w = width as usize;
        for ty in (0..height as usize).step_by(8) {
            for tx in (0..w).step_by(8) {
                let tile_base = (ty * w + tx * 8) * 4;
                for dy in 0..8 {
                    let dst_row = (ty + dy) * w + tx;
                    let lut_row = dy * 8;
                    for dx in 0..8 {
                        let o = tile_base + MORTON_LUT[lut_row + dx] * 4;
                        let word = u32::from_le_bytes([bytes[o], bytes[o + 1], bytes[o + 2], bytes[o + 3]]);
                        depth[dst_row + dx] = word & 0xFF_FFFF;
                        stencil[dst_row + dx] = (word >> 24) as u8;
                    }
                }
            }
        }
        return (depth, stencil);
    }
    for row in 0..height {
        for x in 0..width {
            let o = tiled(x, row, width, bpp);
            let Some(b) = bytes.get(o..o + bpp as usize) else { continue };
            let mut w = [0u8; 4];
            w[..bpp as usize].copy_from_slice(b);
            let word = u32::from_le_bytes(w);
            let i = (row * width + x) as usize;
            depth[i] = word & depth_max(format);
            if format == 3 {
                stencil[i] = (word >> 24) as u8;
            }
        }
    }
    (depth, stencil)
}

/// (depth, stencil) rows (top first) to a tiled guest depth buffer.
pub fn tile_depth(depth: &[u32], stencil: &[u8], width: u32, height: u32, format: u32) -> Vec<u8> {
    let bpp = depth_bpp(format);
    let mut out = vec![0u8; (width * height * bpp) as usize];
    if format == 3 && width % 8 == 0 && height % 8 == 0 {
        let w = width as usize;
        for ty in (0..height as usize).step_by(8) {
            for tx in (0..w).step_by(8) {
                let tile_base = (ty * w + tx * 8) * 4;
                for dy in 0..8 {
                    let src_row = (ty + dy) * w + tx;
                    let lut_row = dy * 8;
                    for dx in 0..8 {
                        let i = src_row + dx;
                        let word = depth[i].min(0xFF_FFFF) | (u32::from(stencil[i]) << 24);
                        let o = tile_base + MORTON_LUT[lut_row + dx] * 4;
                        out[o..o + 4].copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
        }
        return out;
    }
    for row in 0..height {
        for x in 0..width {
            let i = (row * width + x) as usize;
            let mut word = depth[i].min(depth_max(format));
            if format == 3 {
                word |= u32::from(stencil[i]) << 24;
            }
            let o = tiled(x, row, width, bpp);
            out[o..o + bpp as usize].copy_from_slice(&word.to_le_bytes()[..bpp as usize]);
        }
    }
    out
}

/// Strided GPU f32 depth + optional strided u8 stencil rows directly to a tiled guest depth buffer.
pub fn tile_depth_strided(
    depth_f32: &[u8],
    depth_stride: u32,
    stencil: Option<(&[u8], u32)>,
    fallback_stencil: &[u8],
    width: u32,
    height: u32,
    format: u32,
) -> Vec<u8> {
    let bpp = depth_bpp(format);
    let max_d = depth_max(format);
    let mut out = vec![0u8; (width * height * bpp) as usize];
    let d_stride = depth_stride as usize;
    if format == 3 && width % 8 == 0 && height % 8 == 0 {
        let w = width as usize;
        for ty in (0..height as usize).step_by(8) {
            for tx in (0..w).step_by(8) {
                let tile_base = (ty * w + tx * 8) * 4;
                for dy in 0..8 {
                    let y = ty + dy;
                    let d_row = y * d_stride + tx * 4;
                    let lut_row = dy * 8;
                    for dx in 0..8 {
                        let d_off = d_row + dx * 4;
                        let df = f32::from_le_bytes([depth_f32[d_off], depth_f32[d_off + 1], depth_f32[d_off + 2], depth_f32[d_off + 3]]);
                        let di = ((df / DEPTH_UNIT) as u32).min(0xFF_FFFF);
                        let st = match stencil {
                            Some((sb, s_stride)) => sb[y * s_stride as usize + tx + dx],
                            None => fallback_stencil[y * w + tx + dx],
                        };
                        let word = di | (u32::from(st) << 24);
                        let o = tile_base + MORTON_LUT[lut_row + dx] * 4;
                        out[o..o + 4].copy_from_slice(&word.to_le_bytes());
                    }
                }
            }
        }
        return out;
    }
    for row in 0..height {
        let d_row = row as usize * d_stride;
        for x in 0..width {
            let d_off = d_row + x as usize * 4;
            let df = f32::from_le_bytes([depth_f32[d_off], depth_f32[d_off + 1], depth_f32[d_off + 2], depth_f32[d_off + 3]]);
            let mut word = ((df / DEPTH_UNIT) as u32).min(max_d);
            if format == 3 {
                let st = match stencil {
                    Some((sb, s_stride)) => sb[row as usize * s_stride as usize + x as usize],
                    None => fallback_stencil[(row * width + x) as usize],
                };
                word |= u32::from(st) << 24;
            }
            let o = tiled(x, row, width, bpp);
            out[o..o + bpp as usize].copy_from_slice(&word.to_le_bytes()[..bpp as usize]);
        }
    }
    out
}

/// GPU depth values are stored integers times 2^-24: exact in f32 for 16 and 24 bits, so
/// the GPU's depth test compares what the PICA compares and write-back gives the integer
/// back unchanged.
pub const DEPTH_UNIT: f32 = 1.0 / 16_777_216.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_colour_format_round_trips_through_rgba8() {
        let (w, h) = (16, 8);
        for f in 0..5 {
            let raw: Vec<u8> = (0..w * h * color_bpp(f)).map(|i| (i * 37 + 11) as u8).collect();
            let px = untile_color(&raw, w, h, f);
            assert_eq!(tile_color(&px, w, h, f), raw, "format {f}");
        }
    }

    #[test]
    fn every_depth_format_round_trips() {
        let (w, h) = (8, 16);
        for f in [0, 2, 3] {
            let raw: Vec<u8> = (0..w * h * depth_bpp(f)).map(|i| (i * 53 + 7) as u8).collect();
            let (d, s) = untile_depth(&raw, w, h, f);
            assert_eq!(tile_depth(&d, &s, w, h, f), raw, "format {f}");
            for v in d {
                assert_eq!(((v as f32 * DEPTH_UNIT) / DEPTH_UNIT) as u32, v);
            }
        }
    }

    #[test]
    fn top_row_is_stored_first_in_morton_tiles() {
        let mut px = vec![[0u8; 4]; 16 * 8];
        px[1] = [1, 2, 3, 4]; // x = 1, top row
        px[16] = [5, 6, 7, 8]; // x = 0, second row
        let raw = tile_color(&px, 16, 8, 0);
        assert_eq!(&raw[4..8], &[4, 3, 2, 1]);
        assert_eq!(&raw[8..12], &[8, 7, 6, 5]);
    }

    #[test]
    fn uniform_pixel_detects_repeated_fills() {
        let filled: Vec<u8> = [0xFF, 0x00, 0x80, 0x80].into_iter().cycle().take(4 * 257).collect();
        assert_eq!(uniform_pixel(&filled, 4), Some([0xFF, 0x00, 0x80, 0x80]));
        let mut modified = filled.clone();
        modified[1001] ^= 1;
        assert_eq!(uniform_pixel(&modified, 4), None);

        let filled16: Vec<u8> = [0x34, 0x12].into_iter().cycle().take(2 * 33).collect();
        assert_eq!(uniform_pixel(&filled16, 2), Some([0x34, 0x12, 0, 0]));
    }
}
