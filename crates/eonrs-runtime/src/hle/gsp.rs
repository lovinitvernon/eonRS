//! The GSP as a title sees it: the interrupt relay queue and the GX command queue in the
//! GSP shared memory block. GX commands carry process virtual addresses (the GSP converts
//! them to physical ones for the hardware). Memory operations are carried out: DMA, memory
//! fills, display transfers (tiled <-> linear, pixel format conversion, flip and
//! downscale) and texture copies. PICA200 command lists are rendered by the software
//! renderer with feature `pica-sw` (`gpu.rs`); without it they are only acknowledged with
//! their completion interrupt. VBlank (PDC0/PDC1)
//! comes from emulated time ([`Os::run_hardware`]), never from command submission.
//!
//! Shared memory layout (per thread index; this HLE gives the title index 0):
//! - `0x000 + 0x40 * i`: interrupt relay queue: `u8 start`, `u8 count`, `u8 missed`,
//!   `u8 flags`, then 0x34 one-byte interrupt ids from offset 0xC.
//! - `0x800 + 0x200 * i`: GX command queue: `u8 index`, `u8 count`, then from offset 0x20
//!   up to 15 commands of 0x20 bytes, consumed from `index`.

use super::{KObj, Os};
use crate::GuestMemory;

/// GSP interrupt ids.
pub mod irq {
    pub const PSC0: u8 = 0;
    pub const PSC1: u8 = 1;
    pub const PDC0: u8 = 2;
    pub const PDC1: u8 = 3;
    pub const PPF: u8 = 4;
    pub const P3D: u8 = 5;
    pub const DMA: u8 = 6;
}

const QUEUE_SLOTS: u32 = 0x34;
const CMD_BUFFER: u32 = 0x800;
const CMD_SLOTS: u32 = 15;

/// Bytes per pixel of a display-transfer colour format (RGBA8, RGB8, RGB565, RGB5A1, RGBA4).
pub(crate) fn bytes_per_pixel(format: u32) -> u32 {
    match format {
        0 => 4,
        1 => 3,
        _ => 2,
    }
}

/// Decode one pixel to RGBA8.
pub(crate) fn decode_pixel(format: u32, b: &[u8]) -> [u8; 4] {
    let x5 = |v: u16| ((v << 3) | (v >> 2)) as u8;
    let x6 = |v: u16| ((v << 2) | (v >> 4)) as u8;
    match format {
        0 => [b[3], b[2], b[1], b[0]],
        1 => [b[2], b[1], b[0], 0xFF],
        2 => {
            let v = u16::from_le_bytes([b[0], b[1]]);
            [x5(v >> 11), x6((v >> 5) & 0x3F), x5(v & 0x1F), 0xFF]
        }
        3 => {
            let v = u16::from_le_bytes([b[0], b[1]]);
            [x5(v >> 11), x5((v >> 6) & 0x1F), x5((v >> 1) & 0x1F), if v & 1 != 0 { 0xFF } else { 0 }]
        }
        _ => {
            let v = u16::from_le_bytes([b[0], b[1]]);
            let n = |s: u16| (((v >> s) & 0xF) as u8) * 0x11;
            [n(12), n(8), n(4), n(0)]
        }
    }
}

/// Encode an RGBA8 pixel.
fn encode_pixel(format: u32, p: [u8; 4], out: &mut [u8]) {
    let [r, g, b, a] = p.map(u16::from);
    match format {
        0 => out[..4].copy_from_slice(&[a as u8, b as u8, g as u8, r as u8]),
        1 => out[..3].copy_from_slice(&[b as u8, g as u8, r as u8]),
        2 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 2) << 5) | (b >> 3)).to_le_bytes()),
        3 => out[..2].copy_from_slice(&(((r >> 3) << 11) | ((g >> 3) << 6) | ((b >> 3) << 1) | (a >> 7)).to_le_bytes()),
        _ => out[..2].copy_from_slice(&(((r >> 4) << 12) | ((g >> 4) << 8) | ((b >> 4) << 4) | (a >> 4)).to_le_bytes()),
    }
}

/// Precomputed Morton index inside an 8x8 tile: `MORTON_LUT[(y & 7) * 8 + (x & 7)]`.
const MORTON_LUT: [u32; 64] = {
    let mut lut = [0u32; 64];
    let mut y = 0u32;
    while y < 8 {
        let mut x = 0u32;
        while x < 8 {
            lut[(y * 8 + x) as usize] = ((x & 1) | ((y & 1) << 1))
                | (((x & 2) << 1) | ((y & 2) << 2))
                | (((x & 4) << 2) | ((y & 4) << 3));
            x += 1;
        }
        y += 1;
    }
    lut
};

/// Byte offset of pixel (x, y) in an 8x8-tiled (Morton order inside each tile) image.
#[inline]
pub fn tiled_offset(x: u32, y: u32, width: u32, bpp: u32) -> u32 {
    ((y & !7) * width + (x & !7) * 8 + MORTON_LUT[((y & 7) * 8 + (x & 7)) as usize]) * bpp
}

/// Display transfer parameters (GX command 3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DisplayTransfer {
    pub src: u32,
    pub dst: u32,
    pub in_w: u32,
    pub in_h: u32,
    pub out_w: u32,
    pub out_h: u32,
    pub flags: u32,
}

impl DisplayTransfer {
    pub fn from_words(p: &[u32; 7]) -> Self {
        Self { src: p[0], dst: p[1], in_w: p[2] & 0xFFFF, in_h: p[2] >> 16, out_w: p[3] & 0xFFFF, out_h: p[3] >> 16, flags: p[4] }
    }
    fn flip(&self) -> bool {
        self.flags & 1 != 0
    }
    /// Input linear, output tiled (otherwise input tiled, output linear).
    fn linear_to_tiled(&self) -> bool {
        self.flags & 2 != 0
    }
    fn raw_copy(&self) -> bool {
        self.flags & 0x20 != 0
    }
    fn in_format(&self) -> u32 {
        (self.flags >> 8) & 7
    }
    fn out_format(&self) -> u32 {
        (self.flags >> 12) & 7
    }
    /// Horizontal and vertical downscale shifts (none, 2x1, 2x2).
    fn scale(&self) -> (u32, u32) {
        match (self.flags >> 24) & 3 {
            1 => (1, 0),
            2 => (1, 1),
            _ => (0, 0),
        }
    }

    /// The (virtual address, length) ranges the transfer reads and writes.
    pub fn ranges(&self) -> [(u32, u32); 2] {
        let (fi, fo) = (self.in_format(), self.out_format());
        [(self.src, self.in_w * self.in_h * bytes_per_pixel(fi)), (self.dst, self.out_w * self.out_h * bytes_per_pixel(fo))]
    }

    /// Run the transfer on guest memory. `false` if a buffer is not mapped or the
    /// parameters are invalid.
    pub fn run(&self, mem: &mut GuestMemory) -> bool {
        let (fi, fo) = (self.in_format(), self.out_format());
        if fi > 4 || fo > 4 || self.out_w == 0 || self.out_h == 0 || self.in_w == 0 || self.in_h == 0 {
            return false;
        }
        let (bi, bo) = (bytes_per_pixel(fi), bytes_per_pixel(fo));
        let in_size = self.in_w * self.in_h * bi;
        let out_size = self.out_w * self.out_h * bo;
        if !mem.pages().is_range_mapped(self.src, in_size) || !mem.pages().is_range_mapped(self.dst, out_size) {
            return false;
        }
        let mut src = vec![0u8; in_size as usize];
        mem.read_bytes(self.src, &mut src);
        let (sx, sy) = self.scale();
        let full_overwrite = ((self.out_w - 1) << sx) < self.in_w && ((self.out_h - 1) << sy) < self.in_h;
        let mut dst = vec![0u8; out_size as usize];
        if !full_overwrite {
            mem.read_bytes(self.dst, &mut dst);
        }
        // Fast path for the hot LCD scan-out transfer: tiled RGBA8 -> linear RGB8, 1x1, no flip.
        if !self.raw_copy() && !self.linear_to_tiled() && !self.flip() && sx == 0 && sy == 0 && fi == 0 && fo == 1 && full_overwrite {
            let (in_w, out_w) = (self.in_w as usize, self.out_w as usize);
            for y in 0..self.out_h as usize {
                let tile_row = (y & !7) * in_w;
                let lut_row = (y & 7) * 8;
                let dst_row = y * out_w * 3;
                for x in 0..out_w {
                    let o = (tile_row + (x & !7) * 8 + MORTON_LUT[lut_row + (x & 7)] as usize) * 4;
                    let d = dst_row + x * 3;
                    dst[d] = src[o + 1];
                    dst[d + 1] = src[o + 2];
                    dst[d + 2] = src[o + 3];
                }
            }
            mem.write_bytes(self.dst, &dst);
            return true;
        }
        for y in 0..self.out_h {
            let oy = if self.flip() { self.out_h - 1 - y } else { y };
            for x in 0..self.out_w {
                let (ix, iy) = (x << sx, y << sy);
                if ix >= self.in_w || iy >= self.in_h {
                    continue;
                }
                let in_off = |px: u32, py: u32| -> usize {
                    if self.raw_copy() || self.linear_to_tiled() {
                        ((py * self.in_w + px) * bi) as usize
                    } else {
                        tiled_offset(px, py, self.in_w, bi) as usize
                    }
                };
                let out_off = if self.raw_copy() || !self.linear_to_tiled() {
                    ((oy * self.out_w + x) * bo) as usize
                } else {
                    tiled_offset(x, oy, self.out_w, bo) as usize
                };
                // Average the 1, 2 or 4 source pixels the output pixel covers.
                let mut acc = [0u32; 4];
                let mut n = 0;
                for dy in 0..=sy {
                    for dx in 0..=sx {
                        let (px, py) = ((ix + dx).min(self.in_w - 1), (iy + dy).min(self.in_h - 1));
                        let o = in_off(px, py);
                        let p = decode_pixel(fi, &src[o..o + bi as usize]);
                        for c in 0..4 {
                            acc[c] += u32::from(p[c]);
                        }
                        n += 1;
                    }
                }
                let px = acc.map(|v| (v / n) as u8);
                encode_pixel(fo, px, &mut dst[out_off..out_off + bo as usize]);
            }
        }
        mem.write_bytes(self.dst, &dst);
        true
    }
}

/// The (virtual address, length) spans a texture copy reads and writes (gaps included).
pub fn texture_copy_ranges(src: u32, dst: u32, size: u32, in_line: u32, out_line: u32) -> [(u32, u32); 2] {
    let span = |line: u32| {
        let (w, gap) = ((line & 0xFFFF) * 16, (line >> 16) * 16);
        if w == 0 {
            size
        } else {
            size.div_ceil(w).saturating_mul(w + gap)
        }
    };
    [(src, span(in_line).min(0x0200_0000)), (dst, span(out_line).min(0x0200_0000))]
}

/// Texture copy (GX command 4): `size` bytes from `src` to `dst`, each side copying
/// `width` bytes and then skipping `gap` bytes (both in 16-byte units; width 0 = one run).
pub fn texture_copy(mem: &mut GuestMemory, src: u32, dst: u32, size: u32, in_line: u32, out_line: u32) -> bool {
    let line = |l: u32| ((l & 0xFFFF) * 16, (l >> 16) * 16);
    let ((iw, ig), (ow, og)) = (line(in_line), line(out_line));
    let (iw, ow) = (if iw == 0 { size } else { iw }, if ow == 0 { size } else { ow });
    if size == 0 || size > 0x0100_0000 {
        return false;
    }
    let mut data = Vec::with_capacity(size as usize);
    let (mut a, mut left) = (src, size);
    while left > 0 {
        let n = iw.min(left);
        if !mem.pages().is_range_mapped(a, n) {
            return false;
        }
        let mut chunk = vec![0u8; n as usize];
        mem.read_bytes(a, &mut chunk);
        data.extend_from_slice(&chunk);
        a = a.wrapping_add(n + ig);
        left -= n;
    }
    let (mut a, mut rest) = (dst, &data[..]);
    while !rest.is_empty() {
        let n = (ow as usize).min(rest.len());
        if !mem.pages().is_range_mapped(a, n as u32) {
            return false;
        }
        mem.write_bytes(a, &rest[..n]);
        rest = &rest[n..];
        a = a.wrapping_add(n as u32 + og);
    }
    true
}

impl Os {
    /// Physical address (as GPU registers hold them) to the title's virtual address.
    pub fn gsp_phys_to_virt(&self, paddr: u32) -> Option<u32> {
        self.paddr_to_vaddr(paddr)
    }

    /// Queue interrupt `id` for the title's interrupt thread and signal its event.
    pub fn gsp_interrupt(&mut self, mem: &mut GuestMemory, id: u8) {
        let Some((event, q)) = self.gsp else { return };
        let count = u32::from(mem.read_u8(q + 1));
        if count >= QUEUE_SLOTS {
            mem.write_u8(q + 2, 1); // missed
        } else {
            let start = u32::from(mem.read_u8(q));
            mem.write_u8(q + 0xC + (start + count) % QUEUE_SLOTS, id);
            mem.write_u8(q + 1, (count + 1) as u8);
        }
        if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&event) {
            *signaled = true;
        }
        self.gsp_interrupts[usize::from(id.min(6))] += 1;
    }

    /// `TriggerCmdReqQueue`: run every queued GX command. Returns a log note.
    pub fn gsp_run_commands(&mut self, mem: &mut GuestMemory) -> String {
        let Some((_, shmem)) = self.gsp else { return "no interrupt queue registered".into() };
        let buf = shmem + CMD_BUFFER;
        let index = u32::from(mem.read_u8(buf));
        let count = u32::from(mem.read_u8(buf + 1));
        let mut done = Vec::new();
        for k in 0..count.min(CMD_SLOTS) {
            let c = buf + 0x20 + 0x20 * ((index + k) % CMD_SLOTS);
            let words: [u32; 8] = std::array::from_fn(|i| mem.read_u32(c + 4 * i as u32));
            let (id, p) = (words[0] & 0xFF, [words[1], words[2], words[3], words[4], words[5], words[6], words[7]]);
            self.gx_commands[(id as usize).min(6)] += 1;
            let t = super::profile::start();
            let what = match id {
                0 => {
                    // RequestDma(src, dst, size)
                    let (src, dst, size) = (p[0], p[1], p[2]);
                    self.sync_gpu_targets(mem, &[(src, size)]);
                    self.sync_gpu_overwrite(mem, dst, size);
                    let ok = size > 0 && size < 0x0400_0000 && mem.pages().is_range_mapped(src, size) && mem.pages().is_range_mapped(dst, size);
                    if ok {
                        let mut bytes = vec![0u8; size as usize];
                        mem.read_bytes(src, &mut bytes);
                        mem.write_bytes(dst, &bytes);
                    }
                    self.gsp_interrupt(mem, irq::DMA);
                    format!("DMA 0x{src:08X}->0x{dst:08X} 0x{size:X}{}", if ok { "" } else { " (unmapped)" })
                }
                1 => {
                    #[cfg(feature = "pica-sw")]
                    let note = self.gsp_render_command_list(mem, p[0], p[1]);
                    #[cfg(not(feature = "pica-sw"))]
                    let note = String::from("(not rendered)");
                    self.gsp_interrupt(mem, irq::P3D);
                    format!("CmdList 0x{:08X}+0x{:X} {note}", p[0], p[1])
                }
                2 => {
                    // MemoryFill: (start, value, end) x2, then the two 16-bit controls
                    // (bit 0 start, bits 8-9 width: 16/24/32 bits).
                    let mut parts = Vec::new();
                    for (n, (start, value, end, control)) in
                        [(p[0], p[1], p[2], p[6] & 0xFFFF), (p[3], p[4], p[5], p[6] >> 16)].into_iter().enumerate()
                    {
                        if start == 0 {
                            continue;
                        }
                        self.sync_gpu_overwrite(mem, start, end.wrapping_sub(start));
                        let ok = self.gsp_fill(mem, start, end, value, control);
                        self.gsp_interrupt(mem, if n == 0 { irq::PSC0 } else { irq::PSC1 });
                        parts.push(format!("Fill 0x{start:08X}..0x{end:08X}=0x{value:X}{}", if ok { "" } else { " (invalid/unmapped)" }));
                    }
                    parts.join("; ")
                }
                3 => {
                    let t = DisplayTransfer::from_words(&p);
                    self.sync_gpu_targets(mem, &t.ranges());
                    let ok = t.run(mem);
                    if ok {
                        self.display.on_transfer(t.dst, t.out_format(), t.linear_to_tiled() && !t.raw_copy());
                    }
                    self.gsp_interrupt(mem, irq::PPF);
                    format!(
                        "DisplayTransfer 0x{:08X} {}x{} fmt {} -> 0x{:08X} {}x{} fmt {} flags 0x{:X}{}",
                        t.src, t.in_w, t.in_h, t.in_format(), t.dst, t.out_w, t.out_h, t.out_format(), t.flags,
                        if ok { "" } else { " (invalid/unmapped)" }
                    )
                }
                4 => {
                    self.sync_gpu_targets(mem, &texture_copy_ranges(p[0], p[1], p[2], p[3], p[4]));
                    let ok = texture_copy(mem, p[0], p[1], p[2], p[3], p[4]);
                    self.gsp_interrupt(mem, irq::PPF);
                    format!("TextureCopy 0x{:08X}->0x{:08X} 0x{:X}{}", p[0], p[1], p[2], if ok { "" } else { " (invalid/unmapped)" })
                }
                5 => "FlushCacheRegions".into(),
                other => format!("unknown GX command {other}"),
            };
            if let Some(t) = t {
                super::profile::add_ipc(format!("GX{id}"), t.elapsed());
            }
            if self.trace_gx {
                eprintln!("gx vblank {} cmd {words:08X?}: {what}", self.vblanks);
            }
            if !what.is_empty() {
                done.push(what);
            }
        }
        mem.write_u8(buf, ((index + count) % CMD_SLOTS) as u8);
        mem.write_u8(buf + 1, 0);
        if done.is_empty() {
            "queue empty".into()
        } else {
            done.join("; ")
        }
    }

    /// Before a GX command touches guest memory: write back render targets the GPU
    /// renderer keeps over these (virtual address, length) ranges.
    fn sync_gpu_targets(&mut self, mem: &mut GuestMemory, ranges: &[(u32, u32)]) {
        #[cfg(feature = "pica-sw")]
        for &(va, len) in ranges {
            if len > 0 && len <= 0x0400_0000 {
                self.gpu_sync(mem, va, len);
            }
        }
        #[cfg(not(feature = "pica-sw"))]
        let _ = (mem, ranges);
    }

    /// Before a GX command completely overwrites `[va, va + len)`: discard fully-covered
    /// GPU targets without a read-back, and sync only partially-overlapping ones.
    fn sync_gpu_overwrite(&mut self, mem: &mut GuestMemory, va: u32, len: u32) {
        #[cfg(feature = "pica-sw")]
        if len > 0 && len <= 0x0400_0000 {
            self.gpu_sync_overwrite(mem, va, len);
        }
        #[cfg(not(feature = "pica-sw"))]
        let _ = (mem, va, len);
    }

    /// Fill `[start, end)` (virtual addresses) with the 16/24/32-bit `value`.
    fn gsp_fill(&self, mem: &mut GuestMemory, start: u32, end: u32, value: u32, control: u32) -> bool {
        if end <= start || end - start > 0x0100_0000 || self.vaddr_to_paddr(start).is_none() || !mem.pages().is_range_mapped(start, end - start) {
            return false;
        }
        let width = match (control >> 8) & 3 {
            0 => 2,
            1 | 3 => 3,
            _ => 4,
        };
        fill_pattern(mem, start, end, &value.to_le_bytes()[..width]);
        true
    }
}

/// Write `pattern` repeated over `[start, end)`, the first copy at `start`. Builds one
/// page-sized run of the pattern and copies it a page at a time.
fn fill_pattern(mem: &mut GuestMemory, start: u32, end: u32, pattern: &[u8]) {
    const PAGE: usize = 0x1000;
    let w = pattern.len();
    // PAGE + w bytes, so any phase 0..w has a full page after it.
    let mut run = Vec::with_capacity(PAGE + w);
    while run.len() < PAGE + w {
        run.extend_from_slice(pattern);
    }
    let mut at = start;
    while at < end {
        let n = (PAGE - (at as usize & (PAGE - 1))).min((end - at) as usize);
        let phase = (at - start) as usize % w;
        mem.write_bytes(at, &run[phase..phase + n]);
        at += n as u32;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fill_matches_a_byte_by_byte_fill() {
        let mut mem = GuestMemory::new(0x1000_0000, 0x6000);
        for (width, start, end) in [(2usize, 0x1000_0000u32, 0x1000_6000u32), (3, 0x1000_0801, 0x1000_5003), (4, 0x1000_0FFE, 0x1000_1002), (3, 0x1000_2000, 0x1000_2001)] {
            mem.write_bytes(0x1000_0000, &[0xAA; 0x6000]);
            let pattern = [0x11u8, 0x22, 0x33, 0x44];
            fill_pattern(&mut mem, start, end, &pattern[..width]);
            for a in 0x1000_0000u32..0x1000_6000 {
                let want = if (start..end).contains(&a) { pattern[(a - start) as usize % width] } else { 0xAA };
                assert_eq!(mem.read_u8(a), want, "width {width}, 0x{start:08X}..0x{end:08X} at 0x{a:08X}");
            }
        }
    }

    #[test]
    fn pixel_formats_round_trip() {
        let px = [0xF8, 0xFC, 0x08, 0xFF];
        for f in 0..5 {
            let mut b = [0u8; 4];
            encode_pixel(f, px, &mut b);
            let back = decode_pixel(f, &b);
            let tol = if f == 4 { 0x11 } else { 8 };
            for c in 0..3 {
                assert!((i32::from(back[c]) - i32::from(px[c])).abs() < tol, "format {f}: {back:?}");
            }
        }
        assert_eq!(tiled_offset(1, 0, 8, 4), 4);
        assert_eq!(tiled_offset(0, 1, 8, 4), 8);
        assert_eq!(tiled_offset(8, 0, 16, 1), 64);
        assert_eq!(tiled_offset(0, 8, 16, 1), 128);
    }
}
