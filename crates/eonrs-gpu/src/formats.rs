//! Render targets between guest memory and the GPU. No GPU needed.
//!
//! Guest render targets are 8x8-tiled (Morton order inside a tile), first stored row the
//! top one, in the PICA colour formats (`COLORBUFFER_FORMAT`: 0 RGBA8, 1 RGB8, 2 RGB5A1,
//! 3 RGB565, 4 RGBA4) and depth formats (`DEPTHBUFFER_FORMAT`: 0 D16, 2 D24, 3 D24S8),
//! the layouts `eonrs_pica::fragment` reads and writes. GPU targets are linear RGBA8 and
//! integer depth plus 8-bit stencil, rows top first, so these functions only tile and
//! convert pixels.

use eonrs_pica::texture::morton;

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

/// Byte offset of pixel (x, row) in a tiled buffer, `row` counted from the top.
fn tiled(x: u32, row: u32, width: u32, bpp: u32) -> usize {
    (((row & !7) * width + (x & !7) * 8 + morton(x & 7, row & 7)) * bpp) as usize
}

/// One stored colour pixel to RGBA8.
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
    let bpp = color_bpp(format);
    let mut out = vec![0u8; (width * height * bpp) as usize];
    for row in 0..height {
        for x in 0..width {
            let o = tiled(x, row, width, bpp);
            encode_pixel(format, pixels[(row * width + x) as usize], &mut out[o..o + bpp as usize]);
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
}
