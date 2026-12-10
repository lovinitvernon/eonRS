//! Render targets and the per-fragment operations: alpha test, stencil and depth tests,
//! blending or logic op, and the colour/depth write masks.
//!
//! Colour and depth buffers are 8x8-tiled like textures (32x32 blocks are not handled),
//! and like textures their first stored row is the top one (window y = height - 1). A draw loads the buffers it touches from
//! guest memory once per command list; they are written back at a flush, at the end of
//! the list, or when the target changes. Colour formats (`COLORBUFFER_FORMAT` 16-18):
//! 0 RGBA8, 1 RGB8, 2 RGB5A1, 3 RGB565, 4 RGBA4. Depth formats: 0 D16, 2 D24, 3 D24S8.

use crate::regs::{id, FramebufferConfig};
use crate::texture::morton;
use crate::GpuMem;

pub type Rgba = [u8; 4];

struct Buffer {
    addr: u32,
    bytes: Vec<u8>,
    dirty: bool,
}

/// The colour and depth buffers loaded for the current command list.
#[derive(Default)]
pub struct Targets {
    color: Option<Buffer>,
    depth: Option<Buffer>,
    /// Ranges written back to memory since the last `take_written`: decoded textures
    /// that overlap them are stale.
    written: Vec<(u32, u32)>,
}

fn color_bpp(format: u32) -> u32 {
    match format {
        0 => 4,
        1 => 3,
        _ => 2,
    }
}

fn depth_bpp(format: u32) -> u32 {
    match format {
        0 => 2,
        2 => 3,
        _ => 4,
    }
}

pub fn overlaps(a: u32, alen: u32, b: u32, blen: u32) -> bool {
    u64::from(a) < u64::from(b) + u64::from(blen) && u64::from(b) < u64::from(a) + u64::from(alen)
}

fn write_back(b: &mut Buffer, mem: &mut dyn GpuMem, written: &mut Vec<(u32, u32)>) {
    if b.dirty {
        mem.write(b.addr, &b.bytes);
        written.push((b.addr, b.bytes.len() as u32));
        b.dirty = false;
    }
}

fn load(slot: &mut Option<Buffer>, mem: &mut dyn GpuMem, addr: u32, size: usize, written: &mut Vec<(u32, u32)>) -> bool {
    if slot.as_ref().is_some_and(|b| b.addr == addr && b.bytes.len() == size) {
        return true;
    }
    if let Some(mut old) = slot.take() {
        write_back(&mut old, mem, written);
    }
    let mut bytes = vec![0u8; size];
    if addr == 0 || !mem.read(addr, &mut bytes) {
        return false;
    }
    *slot = Some(Buffer { addr, bytes, dirty: false });
    true
}

impl Targets {
    /// Write dirty buffers back and forget them.
    pub fn flush(&mut self, mem: &mut dyn GpuMem) {
        for mut b in [self.color.take(), self.depth.take()].into_iter().flatten() {
            write_back(&mut b, mem, &mut self.written);
        }
    }

    /// A draw is about to read `[addr, addr + len)` as a texture: write back a dirty
    /// target that overlaps it, so the texture sees what earlier draws rendered (a game
    /// sampling its depth buffer or an offscreen colour target).
    pub fn sync_for_read(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        for b in [&mut self.color, &mut self.depth].into_iter().flatten() {
            if overlaps(b.addr, b.bytes.len() as u32, addr, len) {
                write_back(b, mem, &mut self.written);
            }
        }
    }

    /// Ranges written back since the last call.
    pub fn take_written(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.written)
    }

    /// Make sure the buffers `fb` names are loaded. Returns (colour, depth) availability.
    pub fn bind(&mut self, fb: &FramebufferConfig, mem: &mut dyn GpuMem) -> (bool, bool) {
        let pixels = (fb.width * fb.height) as usize;
        let c = load(&mut self.color, mem, fb.color_addr, pixels * color_bpp(fb.color_format) as usize, &mut self.written);
        let d = load(&mut self.depth, mem, fb.depth_addr, pixels * depth_bpp(fb.depth_format) as usize, &mut self.written);
        (c, d)
    }
}

/// One render-target buffer's bytes for a band of window rows: `base` is the offset of
/// `bytes[0]` in the whole buffer.
pub struct BandBuf<'a> {
    bytes: &'a mut [u8],
    base: usize,
    dirty: bool,
}

impl BandBuf<'_> {
    fn pixel(&mut self, off: usize, bpp: u32) -> Option<&mut [u8]> {
        let off = off.checked_sub(self.base)?;
        self.bytes.get_mut(off..off + bpp as usize)
    }
}

/// The part of the colour and depth buffers that window rows `y0..y1` live in. Bands
/// cover disjoint byte ranges, so threads can shade different bands at once.
pub struct Band<'a> {
    pub y0: u32,
    pub y1: u32,
    color: Option<BandBuf<'a>>,
    depth: Option<BandBuf<'a>>,
}

impl Band<'_> {
    /// (colour written, depth/stencil written).
    pub fn dirty(&self) -> (bool, bool) {
        (self.color.as_ref().is_some_and(|b| b.dirty), self.depth.as_ref().is_some_and(|b| b.dirty))
    }
}

/// Split `bytes` (a buffer of `fb`'s size) at the byte offsets of stored tile rows.
fn split_rows<'a>(bytes: Option<&'a mut [u8]>, row_bytes: usize, cuts: &[u32]) -> Vec<Option<BandBuf<'a>>> {
    let Some(mut rest) = bytes else { return cuts.windows(2).map(|_| None).collect() };
    let mut out = Vec::with_capacity(cuts.len());
    let mut base = 0;
    for w in cuts.windows(2) {
        let len = ((w[1] - w[0]) as usize * row_bytes).min(rest.len());
        let (head, tail) = std::mem::take(&mut rest).split_at_mut(len);
        out.push(Some(BandBuf { bytes: head, base, dirty: false }));
        base += len;
        rest = tail;
    }
    out
}

impl Targets {
    /// The loaded buffers as bands of `tile_rows` stored 8-pixel tile rows each (the last
    /// band may be shorter). Stored rows run top-down, so the first band holds the top
    /// window rows. Call [`Targets::mark_dirty`] with what the bands wrote.
    pub fn bands(&mut self, fb: &FramebufferConfig, tile_rows: u32) -> Vec<Band<'_>> {
        let total = fb.height.div_ceil(8);
        let mut cuts: Vec<u32> = (0..total).step_by(tile_rows.max(1) as usize).collect();
        cuts.push(total);
        let cb = split_rows(self.color.as_mut().map(|b| &mut b.bytes[..]), (8 * fb.width * color_bpp(fb.color_format)) as usize, &cuts);
        let db = split_rows(self.depth.as_mut().map(|b| &mut b.bytes[..]), (8 * fb.width * depth_bpp(fb.depth_format)) as usize, &cuts);
        cuts.windows(2)
            .zip(cb.into_iter().zip(db))
            .map(|(w, (color, depth))| Band { y0: fb.height.saturating_sub(8 * w[1]), y1: fb.height - 8 * w[0], color, depth })
            .collect()
    }

    /// Record that band shading changed the colour and/or depth buffer.
    pub fn mark_dirty(&mut self, color: bool, depth: bool) {
        if let (true, Some(b)) = (color, self.color.as_mut()) {
            b.dirty = true;
        }
        if let (true, Some(b)) = (depth, self.depth.as_mut()) {
            b.dirty = true;
        }
    }
}

/// Byte offset of window pixel (x, y). Window y grows upwards, but like textures the
/// buffer is stored from the top row down, so the stored row is `height - 1 - y`.
fn pixel_offset(fb: &FramebufferConfig, x: u32, y: u32, bpp: u32) -> usize {
    let y = fb.height - 1 - y;
    (((y & !7) * fb.width + (x & !7) * 8 + morton(x & 7, y & 7)) * bpp) as usize
}

fn decode_color(format: u32, b: &[u8]) -> Rgba {
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    let x6 = |v: u16| ((v << 2) | (v >> 4)) as u8;
    let h = u16::from_le_bytes([b[0], b[1]]);
    match format {
        0 => [b[3], b[2], b[1], b[0]],
        1 => [b[2], b[1], b[0], 0xFF],
        2 => [x5(h >> 11), x5((h >> 6) & 0x1F), x5((h >> 1) & 0x1F), if h & 1 != 0 { 0xFF } else { 0 }],
        3 => [x5(h >> 11), x6((h >> 5) & 0x3F), x5(h & 0x1F), 0xFF],
        _ => {
            let n = |s: u16| (((h >> s) & 0xF) as u8) * 0x11;
            [n(12), n(8), n(4), n(0)]
        }
    }
}

fn encode_color(format: u32, p: Rgba, out: &mut [u8]) {
    let [r, g, b, a] = p.map(u16::from);
    match format {
        0 => out[..4].copy_from_slice(&[a as u8, b as u8, g as u8, r as u8]),
        1 => out[..3].copy_from_slice(&[b as u8, g as u8, r as u8]),
        2 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 3) << 6) | ((b >> 3) << 1) | (a >> 7)).to_le_bytes()),
        3 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)).to_le_bytes()),
        _ => out[..2].copy_from_slice(&(((r >> 4) << 12) | ((g >> 4) << 8) | ((b >> 4) << 4) | (a >> 4)).to_le_bytes()),
    }
}

fn test(func: u32, value: u32, reference: u32) -> bool {
    match func {
        0 => false,
        1 => true,
        2 => value == reference,
        3 => value != reference,
        4 => value < reference,
        5 => value <= reference,
        6 => value > reference,
        _ => value >= reference,
    }
}

fn stencil_op(op: u32, old: u8, reference: u8) -> u8 {
    match op {
        0 => old,
        1 => 0,
        2 => reference,
        3 => old.saturating_add(1),
        4 => old.saturating_sub(1),
        5 => !old,
        6 => old.wrapping_add(1),
        _ => old.wrapping_sub(1),
    }
}

fn blend_factor(f: u32, src: Rgba, dst: Rgba, constant: Rgba, c: usize) -> u32 {
    let v = match f {
        0 => 0,
        1 => 255,
        2 => src[c],
        3 => 255 - src[c],
        4 => dst[c],
        5 => 255 - dst[c],
        6 => src[3],
        7 => 255 - src[3],
        8 => dst[3],
        9 => 255 - dst[3],
        10 => constant[c],
        11 => 255 - constant[c],
        12 => constant[3],
        13 => 255 - constant[3],
        14 => {
            if c == 3 {
                255
            } else {
                src[3].min(255 - dst[3])
            }
        }
        _ => 255,
    };
    u32::from(v)
}

fn blend(regs: &[u32], src: Rgba, dst: Rgba) -> Rgba {
    let f = regs[id::BLEND_FUNC as usize];
    let constant = regs[id::BLEND_COLOR as usize].to_le_bytes();
    std::array::from_fn(|c| {
        let (eq, sf, df) = if c == 3 { ((f >> 8) & 7, (f >> 24) & 0xF, (f >> 28) & 0xF) } else { (f & 7, (f >> 16) & 0xF, (f >> 20) & 0xF) };
        let s = u32::from(src[c]) * blend_factor(sf, src, dst, constant, c);
        let d = u32::from(dst[c]) * blend_factor(df, src, dst, constant, c);
        let v = match eq {
            1 => s.saturating_sub(d),
            2 => d.saturating_sub(s),
            3 => return src[c].min(dst[c]),
            4 => return src[c].max(dst[c]),
            _ => s + d,
        };
        (v / 255).min(255) as u8
    })
}

fn logic_op(op: u32, s: u8, d: u8) -> u8 {
    match op {
        0 => 0,
        1 => s & d,
        2 => s & !d,
        3 => s,
        4 => 0xFF,
        5 => !s,
        6 => d,
        7 => !d,
        8 => !(s & d),
        9 => s | d,
        0xA => !(s | d),
        0xB => s ^ d,
        0xC => !(s ^ d),
        0xD => !s & d,
        0xE => s | !d,
        _ => !s | d,
    }
}

/// What became of a fragment.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fate {
    Written,
    AlphaTest,
    StencilTest,
    DepthTest,
    /// Colour writes disabled, or the colour buffer is missing.
    Masked,
}

/// Run the fragment tests and write one fragment. `depth` is in [0, 1].
pub fn write_fragment(regs: &[u32], fb: &FramebufferConfig, targets: &mut Band, x: u32, y: u32, depth: f32, color: Rgba) -> Fate {
    let alpha = regs[id::ALPHA_TEST as usize];
    if alpha & 1 != 0 && !test((alpha >> 4) & 7, u32::from(color[3]), (alpha >> 8) & 0xFF) {
        return Fate::AlphaTest;
    }
    let dcm = regs[id::DEPTH_COLOR_MASK as usize];
    let depth_read = regs[id::DEPTHBUFFER_READ as usize] & 2 != 0;
    let depth_write = regs[id::DEPTHBUFFER_WRITE as usize] & 2 != 0 && dcm >> 12 & 1 != 0;
    let stencil_cfg = regs[id::STENCIL_TEST as usize];
    let stencil_on = stencil_cfg & 1 != 0 && fb.depth_format == 3;
    if let Some(db) = targets.depth.as_mut() {
        let bpp = depth_bpp(fb.depth_format);
        let off = pixel_offset(fb, x, y, bpp);
        let Some(px) = db.pixel(off, bpp) else { return Fate::Masked };
        let max = if fb.depth_format == 0 { 0xFFFF } else { 0xFF_FFFF };
        let z = (depth.clamp(0.0, 1.0) * max as f32) as u32;
        let mut raw = [0u8; 4];
        raw[..bpp as usize].copy_from_slice(px);
        let word = u32::from_le_bytes(raw);
        let old_z = word & max;
        let old_s = (word >> 24) as u8;
        let mut new_s = old_s;
        let mut fail = None;
        if stencil_on {
            let func = (stencil_cfg >> 4) & 7;
            let reference = ((stencil_cfg >> 16) & 0xFF) as u8;
            let mask = ((stencil_cfg >> 24) & 0xFF) as u8;
            let write_mask = ((stencil_cfg >> 8) & 0xFF) as u8;
            let ops = regs[id::STENCIL_OP as usize];
            let apply = |op: u32| (stencil_op(op, old_s, reference) & write_mask) | (old_s & !write_mask);
            if !test(func, u32::from(old_s & mask), u32::from(reference & mask)) {
                new_s = apply(ops & 7);
                fail = Some(Fate::StencilTest);
            } else if dcm & 1 != 0 && depth_read && !test((dcm >> 4) & 7, z, old_z) {
                new_s = apply((ops >> 4) & 7);
                fail = Some(Fate::DepthTest);
            } else {
                new_s = apply((ops >> 8) & 7);
            }
        } else if dcm & 1 != 0 && depth_read && !test((dcm >> 4) & 7, z, old_z) {
            fail = Some(Fate::DepthTest);
        }
        let new_z = if fail.is_none() && depth_write { z } else { old_z };
        if new_z != old_z || new_s != old_s {
            let word = if fb.depth_format == 3 { new_z | (u32::from(new_s) << 24) } else { new_z };
            px.copy_from_slice(&word.to_le_bytes()[..bpp as usize]);
            db.dirty = true;
        }
        if let Some(f) = fail {
            return f;
        }
    } else if dcm & 1 != 0 && (dcm >> 4) & 7 == 0 {
        return Fate::DepthTest;
    }
    let write_mask = (dcm >> 8) & 0xF;
    if regs[id::COLORBUFFER_WRITE as usize] & 0xF == 0 || write_mask == 0 {
        return Fate::Masked;
    }
    let Some(cb) = targets.color.as_mut() else { return Fate::Masked };
    let bpp = color_bpp(fb.color_format);
    let off = pixel_offset(fb, x, y, bpp);
    let Some(px) = cb.pixel(off, bpp) else { return Fate::Masked };
    let dst = decode_color(fb.color_format, px);
    let mut out = if regs[id::COLOR_OPERATION as usize] >> 8 & 1 != 0 {
        blend(regs, color, dst)
    } else {
        let op = regs[id::LOGIC_OP as usize] & 0xF;
        std::array::from_fn(|c| logic_op(op, color[c], dst[c]))
    };
    for (c, v) in out.iter_mut().enumerate() {
        if write_mask >> c & 1 == 0 {
            *v = dst[c];
        }
    }
    encode_color(fb.color_format, out, px);
    cb.dirty = true;
    Fate::Written
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn color_formats_round_trip() {
        for f in 0..5 {
            let mut b = [0u8; 4];
            encode_color(f, [0xF8, 0xF8, 0x08, 0xFF], &mut b);
            let back = decode_color(f, &b);
            assert!(back[0] >= 0xF0 && back[2] <= 0x11, "format {f}: {back:?}");
        }
    }

    #[test]
    fn alpha_blend_over() {
        let mut regs = vec![0u32; crate::regs::COUNT];
        // add, src alpha / one minus src alpha for both rgb and alpha
        regs[id::BLEND_FUNC as usize] = (6 << 16) | (7 << 20) | (6 << 24) | (7 << 28);
        let out = blend(&regs, [255, 0, 0, 128], [0, 0, 255, 255]);
        assert!(out[0] > 120 && out[0] < 135 && out[2] > 120 && out[2] < 135, "{out:?}");
    }
}
