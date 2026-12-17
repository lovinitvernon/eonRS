//! Texture units 0-2: formats, 8x8 Morton tiling, ETC1/ETC1A4, wrapping and filtering.
//!
//! Texels are stored in 8x8 tiles, tiles row by row, Morton (Z) order inside a tile (x in
//! the even bits, y in the odd bits). The first stored row is the top of the image
//! (t = 1), as in render targets: text rendered with the opposite order came out with every
//! glyph upside down while the layout was right. Multi-byte texels are
//! little-endian words with the first named channel in the high bits (RGBA8 is stored as
//! the bytes A, B, G, R). ETC1 tiles hold four 4x4 blocks in Z order; a block is a
//! little-endian u64 (ETC1A4: a u64 of 4-bit alphas first), with pixel index `x * 4 + y`.
//! Formats from GBATEK "3DS GPU Texture Formats".

use std::collections::HashMap;
use std::sync::Arc;

use crate::regs::id;
use crate::GpuMem;

pub type Rgba = [u8; 4];

/// A decoded texture, rows top (t = 1) to bottom (t = 0).
pub struct Texture {
    pub width: u32,
    pub height: u32,
    pub texels: Vec<Rgba>,
}

/// Decoded textures kept across command lists. Guest code can rewrite a texture between
/// lists, so the first use of an entry in each list reads the raw bytes again and
/// compares them with the bytes it was decoded from: a match reuses the decode (a read and
/// a compare instead of a full decode), a change decodes anew. Inside a list the GPU is
/// the only writer, and render-target write-backs that overlap an entry ([`evict`]) make
/// it check again.
///
/// [`evict`]: TextureCache::evict
#[derive(Default)]
pub struct TextureCache {
    entries: HashMap<(u32, u32, u32, u32), CacheEntry>,
    /// Bumped per command list (and by [`TextureCache::clear`]): an entry checked in an
    /// older epoch is verified against memory before use.
    epoch: u64,
    raw_bytes: usize,
    /// Uses served without decoding, and decodes (first use or changed bytes).
    pub reuses: u64,
    pub decodes: u64,
}

struct CacheEntry {
    raw: Vec<u8>,
    texture: Option<Arc<Texture>>,
    checked: u64,
    /// Write-tracking epoch when `raw` was last verified against guest memory.
    synced_epoch: Option<u64>,
}

/// Drop every entry once the raw copies exceed this.
const CACHE_LIMIT: usize = 256 << 20;

impl TextureCache {
    /// A new command list starts: memory may have changed since the last one.
    pub fn begin_list(&mut self) {
        self.epoch += 1;
    }

    /// Check every entry against memory at its next use (`RENDERBUFFER_FLUSH`/`INVALIDATE`).
    pub fn clear(&mut self) {
        self.epoch += 1;
    }

    /// Entries that overlap `[addr, addr + len)` (just written back by the GPU) are
    /// checked against memory at their next use.
    pub fn evict(&mut self, addr: u32, len: u32) {
        for (&(a, w, h, f), e) in self.entries.iter_mut() {
            if crate::fragment::overlaps(a, w * h * bits_per_texel(f) / 8, addr, len) {
                e.checked = 0;
                e.synced_epoch = None;
            }
        }
    }

    pub fn get(&mut self, mem: &mut dyn GpuMem, addr: u32, width: u32, height: u32, format: u32) -> Option<Arc<Texture>> {
        let key = (addr, width, height, format);
        let epoch = self.epoch;
        if width == 0 || height == 0 || width > 1024 || height > 1024 || format > 0xD {
            return None;
        }
        let raw_len = width * height * bits_per_texel(format) / 8;
        if let Some(e) = self.entries.get_mut(&key) {
            if e.checked == epoch {
                self.reuses += 1;
                return e.texture.clone();
            }
            if let Some(since) = e.synced_epoch {
                if !mem.range_written_since(addr, raw_len, since) {
                    e.checked = epoch;
                    self.reuses += 1;
                    return e.texture.clone();
                }
            }
        }
        let mut raw = vec![0u8; raw_len as usize];
        if !mem.read(addr, &mut raw) {
            return None;
        }
        let synced_epoch = mem.advance_write_epoch();
        if let Some(e) = self.entries.get_mut(&key) {
            if e.raw == raw {
                e.checked = epoch;
                e.synced_epoch = synced_epoch;
                self.reuses += 1;
                return e.texture.clone();
            }
        }
        self.decodes += 1;
        let texture = decode_bytes(&raw, width, height, format).map(Arc::new);
        if self.raw_bytes + raw.len() > CACHE_LIMIT {
            self.entries.clear();
            self.raw_bytes = 0;
        }
        self.raw_bytes += raw.len();
        if let Some(old) = self.entries.insert(key, CacheEntry { raw, texture: texture.clone(), checked: epoch, synced_epoch }) {
            self.raw_bytes -= old.raw.len();
        }
        texture
    }
}

/// Bits per texel.
pub fn bits_per_texel(format: u32) -> u32 {
    match format {
        0 => 32,
        1 => 24,
        2..=6 => 16,
        7..=9 => 8,
        0xA | 0xB => 4,
        0xC => 4,
        _ => 8,
    }
}

pub fn morton(x: u32, y: u32) -> u32 {
    let mut m = 0;
    for i in 0..3 {
        m |= ((x >> i) & 1) << (2 * i);
        m |= ((y >> i) & 1) << (2 * i + 1);
    }
    m
}

fn x4(v: u8) -> u8 {
    v * 0x11
}

fn decode_texel(format: u32, b: &[u8], nibble_high: bool) -> Rgba {
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    let x6 = |v: u16| ((v << 2) | (v >> 4)) as u8;
    let h = || u16::from_le_bytes([b[0], b[1]]);
    match format {
        0 => [b[3], b[2], b[1], b[0]],
        1 => [b[2], b[1], b[0], 0xFF],
        2 => {
            let v = h();
            [x5(v >> 11), x5((v >> 6) & 0x1F), x5((v >> 1) & 0x1F), if v & 1 != 0 { 0xFF } else { 0 }]
        }
        3 => {
            let v = h();
            [x5(v >> 11), x6((v >> 5) & 0x3F), x5(v & 0x1F), 0xFF]
        }
        4 => {
            let v = h();
            [x4((v >> 12) as u8 & 0xF), x4((v >> 8) as u8 & 0xF), x4((v >> 4) as u8 & 0xF), x4(v as u8 & 0xF)]
        }
        5 => [b[1], b[1], b[1], b[0]],
        6 => [b[1], b[0], 0, 0xFF],
        7 => [b[0], b[0], b[0], 0xFF],
        8 => [0, 0, 0, b[0]],
        9 => {
            let (l, a) = (x4(b[0] >> 4), x4(b[0] & 0xF));
            [l, l, l, a]
        }
        0xA | 0xB => {
            let n = x4(if nibble_high { b[0] >> 4 } else { b[0] & 0xF });
            if format == 0xA {
                [n, n, n, 0xFF]
            } else {
                [0, 0, 0, n]
            }
        }
        _ => [0, 0, 0, 0xFF],
    }
}

const ETC_MODIFIERS: [[i32; 2]; 8] = [[2, 8], [5, 17], [9, 29], [13, 42], [18, 60], [24, 80], [33, 106], [47, 183]];

/// Decode one ETC1 block into `out[y][x]` (y = 0 is the block's top row).
pub fn decode_etc1_block(block: u64, alpha: Option<u64>, out: &mut [[Rgba; 4]; 4]) {
    let flip = block >> 32 & 1 != 0;
    let diff = block >> 33 & 1 != 0;
    let bits = |s: u32, n: u32| ((block >> s) & ((1 << n) - 1)) as i32;
    let (c1, c2): ([i32; 3], [i32; 3]) = if diff {
        let base = [bits(59, 5), bits(51, 5), bits(43, 5)];
        let delta = [bits(56, 3), bits(48, 3), bits(40, 3)].map(|d| (d << 29) >> 29);
        let x5 = |v: i32| (v << 3) | (v >> 2);
        (base.map(x5), std::array::from_fn(|i| x5((base[i] + delta[i]) & 0x1F)))
    } else {
        ([bits(60, 4) * 17, bits(52, 4) * 17, bits(44, 4) * 17], [bits(56, 4) * 17, bits(48, 4) * 17, bits(40, 4) * 17])
    };
    let (t1, t2) = (bits(37, 3) as usize, bits(34, 3) as usize);
    for x in 0..4 {
        for y in 0..4 {
            let i = x * 4 + y;
            let second = if flip { y >= 2 } else { x >= 2 };
            let (base, table) = if second { (c2, t2) } else { (c1, t1) };
            let large = block >> i & 1 != 0;
            let negative = block >> (16 + i) & 1 != 0;
            let m = ETC_MODIFIERS[table][usize::from(large)];
            let m = if negative { -m } else { m };
            let a = alpha.map_or(0xFF, |a| x4(((a >> (4 * i)) & 0xF) as u8));
            out[y][x] = [(base[0] + m).clamp(0, 255) as u8, (base[1] + m).clamp(0, 255) as u8, (base[2] + m).clamp(0, 255) as u8, a];
        }
    }
}

/// Decode a whole texture from guest memory.
pub fn decode(mem: &mut dyn GpuMem, addr: u32, width: u32, height: u32, format: u32) -> Option<Texture> {
    if width == 0 || height == 0 || width > 1024 || height > 1024 || format > 0xD {
        return None;
    }
    let size = (width * height * bits_per_texel(format) / 8) as usize;
    let mut data = vec![0u8; size];
    if !mem.read(addr, &mut data) {
        return None;
    }
    decode_bytes(&data, width, height, format)
}

/// Decode a texture from its raw bytes (`width * height * bits_per_texel / 8` of them).
pub fn decode_bytes(data: &[u8], width: u32, height: u32, format: u32) -> Option<Texture> {
    if width == 0 || height == 0 || width > 1024 || height > 1024 || format > 0xD {
        return None;
    }
    let mut texels = vec![[0u8; 4]; (width * height) as usize];
    // Stored rows and texels[] rows both run top-down.
    let mut put = |x: u32, mem_y: u32, c: Rgba| {
        if x < width && mem_y < height {
            texels[(mem_y * width + x) as usize] = c;
        }
    };
    if format >= 0xC {
        let block_bytes = if format == 0xD { 16 } else { 8 };
        let mut off = 0usize;
        for ty in (0..height).step_by(8) {
            for tx in (0..width).step_by(8) {
                for sub in 0..4u32 {
                    let (bx, by) = (tx + (sub & 1) * 4, ty + (sub >> 1) * 4);
                    let Some(chunk) = data.get(off..off + block_bytes) else { break };
                    off += block_bytes;
                    let word = |o: usize| u64::from_le_bytes(chunk[o..o + 8].try_into().unwrap());
                    let (alpha, block) = if format == 0xD { (Some(word(0)), word(8)) } else { (None, word(0)) };
                    let mut px = [[[0u8; 4]; 4]; 4];
                    decode_etc1_block(block, alpha, &mut px);
                    for (y, row) in px.iter().enumerate() {
                        for (x, c) in row.iter().enumerate() {
                            put(bx + x as u32, by + y as u32, *c);
                        }
                    }
                }
            }
        }
    } else {
        let bits = bits_per_texel(format);
        for y in 0..height {
            for x in 0..width {
                let texel = (y & !7) * width + (x & !7) * 8 + morton(x & 7, y & 7);
                let bit = texel * bits;
                let b = &data[(bit / 8) as usize..];
                put(x, y, decode_texel(format, b, bit % 8 != 0));
            }
        }
    }
    Some(Texture { width, height, texels })
}

/// One texture unit's sampling state.
#[derive(Debug, Clone, Copy)]
pub struct Unit {
    pub addr: u32,
    pub width: u32,
    pub height: u32,
    pub format: u32,
    pub border: Rgba,
    pub mag_linear: bool,
    pub min_linear: bool,
    pub wrap_s: u32,
    pub wrap_t: u32,
}

impl Unit {
    /// Unit `n` (0-2) from the registers.
    pub fn from_regs(regs: &[u32], n: usize) -> Self {
        let b = [id::TEXUNIT0_BORDER_COLOR, id::TEXUNIT1_BORDER_COLOR, id::TEXUNIT2_BORDER_COLOR][n] as usize;
        let (border, dim, param) = (regs[b], regs[b + 1], regs[b + 2]);
        let addr = (regs[b + 4] & 0x0FFF_FFFF) * 8;
        let type_reg = if n == 0 { 0x08E } else { b + 5 };
        Self {
            addr,
            width: (dim >> 16) & 0x7FF,
            height: dim & 0x7FF,
            format: regs[type_reg] & 0xF,
            border: border.to_le_bytes(),
            mag_linear: param >> 1 & 1 != 0,
            min_linear: param >> 2 & 1 != 0,
            wrap_t: (param >> 8) & 7,
            wrap_s: (param >> 12) & 7,
        }
    }
}

/// Wrap an integer texel coordinate; `None` means "use the border colour".
fn wrap(mode: u32, v: i32, size: i32) -> Option<i32> {
    match mode {
        0 => Some(v.clamp(0, size - 1)),
        1 => (0..size).contains(&v).then_some(v),
        3 => {
            let period = v.rem_euclid(2 * size);
            Some(if period < size { period } else { 2 * size - 1 - period })
        }
        _ => Some(v.rem_euclid(size)),
    }
}

/// Sample at (u, v) in [0, 1] texture space (v = 0 at the bottom).
pub fn sample(unit: &Unit, tex: &Texture, u: f32, v: f32) -> Rgba {
    let (w, h) = (tex.width as i32, tex.height as i32);
    let fetch = |s: i32, t: i32| -> Rgba {
        match (wrap(unit.wrap_s, s, w), wrap(unit.wrap_t, t, h)) {
            (Some(s), Some(t)) => tex.texels[((h - 1 - t) * w + s) as usize],
            _ => unit.border,
        }
    };
    let (fs, ft) = (u * w as f32, v * h as f32);
    if !(unit.mag_linear || unit.min_linear) {
        return fetch(fs.floor() as i32, ft.floor() as i32);
    }
    let (fs, ft) = (fs - 0.5, ft - 0.5);
    let (s0, t0) = (fs.floor(), ft.floor());
    let (ds, dt) = (fs - s0, ft - t0);
    let (s0, t0) = (s0 as i32, t0 as i32);
    let c = [fetch(s0, t0), fetch(s0 + 1, t0), fetch(s0, t0 + 1), fetch(s0 + 1, t0 + 1)];
    std::array::from_fn(|i| {
        let top = f32::from(c[0][i]) * (1.0 - ds) + f32::from(c[1][i]) * ds;
        let bottom = f32::from(c[2][i]) * (1.0 - ds) + f32::from(c[3][i]) * ds;
        (top * (1.0 - dt) + bottom * dt + 0.5) as u8
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn morton_order() {
        assert_eq!(morton(1, 0), 1);
        assert_eq!(morton(0, 1), 2);
        assert_eq!(morton(2, 0), 4);
        assert_eq!(morton(7, 7), 63);
    }

    #[test]
    fn etc1_individual_mode_solid_block() {
        // Individual mode, both base colours 0xF (white-ish), table 0, all pixels "small +".
        let block: u64 = (0xFu64 << 60) | (0xF << 56) | (0xF << 52) | (0xF << 48) | (0xF << 44) | (0xF << 40);
        let mut out = [[[0u8; 4]; 4]; 4];
        decode_etc1_block(block, None, &mut out);
        assert_eq!(out[0][0], [255, 255, 255, 255]);
        // Pixel 5 (x=1, y=1) large and negative: 255 - 8.
        let block = block | (1 << 5) | (1 << 21);
        decode_etc1_block(block, Some(0), &mut out);
        assert_eq!(out[1][1], [247, 247, 247, 0]);
    }

    #[test]
    fn wrap_modes() {
        assert_eq!(wrap(2, -1, 8), Some(7));
        assert_eq!(wrap(0, 9, 8), Some(7));
        assert_eq!(wrap(1, 9, 8), None);
        assert_eq!(wrap(3, 8, 8), Some(7));
    }
}
