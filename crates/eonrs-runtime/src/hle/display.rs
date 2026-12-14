//! What the two LCDs show, and the `--dump-frames` debugging aid.
//!
//! The title tells the GSP which buffer each screen scans out in three ways, all of which
//! land in [`Display::set`]:
//! - `WriteHWRegs` to the LCD framebuffer registers (initial setup: physical addresses);
//! - `SetBufferSwap` (GSP command 0x5: virtual addresses);
//! - the framebuffer-info block in GSP shared memory (`0x200 + 0x80 * thread`, one 0x40
//!   entry per screen: `u8 index`, `u8 dirty`, then two 0x1C-byte infos), which the GSP
//!   applies at VBlank and then clears `dirty` (Azahar `GSP_GPU::SignalInterrupt`).
//!
//! Framebuffers are linear and stored in the LCD's native orientation: 240-pixel rows,
//! one per display column (400 rows on top, 320 on the bottom), `stride` bytes apart.
//! A display transfer whose destination is a known framebuffer is decoded with the
//! transfer's own output format and tiling flags.
//!
//! Frame dumps are opt-in (`eonrs-boot --dump-frames N`) and only read guest memory.

use std::path::PathBuf;

use super::gsp::{bytes_per_pixel, decode_pixel, tiled_offset};
use super::Os;
use crate::GuestMemory;

pub const TOP_WIDTH: u32 = 400;
pub const BOTTOM_WIDTH: u32 = 320;
pub const SCREEN_HEIGHT: u32 = 240;
/// Offset of the framebuffer-info blocks in GSP shared memory (thread index 0).
const FB_INFO: u32 = 0x200;
/// LCD register blocks (offsets from the GPU register base 0x1EB00000): top, bottom.
const LCD_REGS: [u32; 2] = [0x0040_0400, 0x0040_0500];

/// One screen's scan-out buffer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Surface {
    /// Process virtual address.
    pub addr: u32,
    /// Bytes between native rows (0 = packed).
    pub stride: u32,
    /// Colour format (RGBA8, RGB8, RGB565, RGB5A1, RGBA4).
    pub format: u32,
    /// 8x8-tiled (only for buffers described by a display transfer).
    pub tiled: bool,
}

/// Decode a screen to RGBA8 rows in display orientation (`width` x 240).
pub fn decode_screen(mem: &mut GuestMemory, s: &Surface, width: u32) -> Option<Vec<u8>> {
    let fmt = s.format & 7;
    if fmt > 4 {
        return None;
    }
    let bpp = bytes_per_pixel(fmt);
    let stride = if s.stride == 0 { SCREEN_HEIGHT * bpp } else { s.stride };
    let size = stride * (width - 1) + SCREEN_HEIGHT * bpp;
    if !mem.pages().is_range_mapped(s.addr, size) {
        return None;
    }
    let mut src = vec![0u8; size as usize];
    mem.read_bytes(s.addr, &mut src);
    let mut out = vec![0u8; (width * SCREEN_HEIGHT * 4) as usize];
    for y in 0..SCREEN_HEIGHT {
        // Native row x holds display column x, bottom of the screen first.
        let ny = SCREEN_HEIGHT - 1 - y;
        for x in 0..width {
            let o = if s.tiled { tiled_offset(ny, x, SCREEN_HEIGHT, bpp) } else { x * stride + ny * bpp } as usize;
            let p = decode_pixel(fmt, &src[o..o + bpp as usize]);
            let d = ((y * width + x) * 4) as usize;
            out[d..d + 4].copy_from_slice(&[p[0], p[1], p[2], 0xFF]);
        }
    }
    Some(out)
}

/// What a decoded screen shows, in two numbers: an FNV-1a hash of its RGBA rows and how
/// many distinct colours it holds (counting stops at `MAX_COLOURS`). A screen with one
/// colour shows nothing (all black, all white, one fill).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ScreenSummary {
    pub hash: u64,
    pub colours: u32,
}

impl ScreenSummary {
    pub const MAX_COLOURS: u32 = 4096;

    pub fn of(rgba: &[u8]) -> Self {
        let hash = rgba.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
        let mut seen = std::collections::HashSet::new();
        for px in rgba.chunks_exact(4) {
            seen.insert([px[0], px[1], px[2]]);
            if seen.len() as u32 >= Self::MAX_COLOURS {
                break;
            }
        }
        Self { hash, colours: seen.len() as u32 }
    }
}

impl Os {
    /// Decode the screen `screen` (0 = top, 1 = bottom) scans out now and summarise it.
    pub fn screen_summary(&self, mem: &mut GuestMemory, screen: usize) -> Option<ScreenSummary> {
        let s = self.display.screens[screen & 1]?;
        let width = if screen & 1 == 0 { TOP_WIDTH } else { BOTTOM_WIDTH };
        decode_screen(mem, &s, width).map(|img| ScreenSummary::of(&img))
    }
}

/// Top screen above the bottom one (centred), 400x480, black where a screen is unknown.
pub fn compose(top: Option<&[u8]>, bottom: Option<&[u8]>) -> Vec<u8> {
    let w = TOP_WIDTH as usize;
    let mut img = vec![0u8; w * 480 * 4];
    for px in img.chunks_mut(4) {
        px[3] = 0xFF;
    }
    if let Some(t) = top {
        img[..t.len()].copy_from_slice(t);
    }
    if let Some(b) = bottom {
        let bw = BOTTOM_WIDTH as usize;
        let x0 = (w - bw) / 2;
        for y in 0..SCREEN_HEIGHT as usize {
            let d = ((240 + y) * w + x0) * 4;
            img[d..d + bw * 4].copy_from_slice(&b[y * bw * 4..(y + 1) * bw * 4]);
        }
    }
    img
}

/// `--dump-frames` settings and progress.
#[derive(Debug, Clone)]
pub struct FrameDump {
    pub dir: PathBuf,
    /// Most PNGs to write.
    pub limit: u32,
    /// Fewest VBlanks between two dumps.
    pub every: u64,
    pub written: Vec<String>,
    last_vblank: Option<u64>,
    last_hash: u64,
    /// GPU counters at the previous dump; each dump logs the change to `frames.tsv`.
    #[cfg(feature = "pica-sw")]
    counters: Vec<u64>,
}

impl FrameDump {
    pub fn new(dir: PathBuf, limit: u32, every: u64) -> Self {
        Self {
            dir,
            limit,
            every: every.max(1),
            written: Vec::new(),
            last_vblank: None,
            last_hash: 0,
            #[cfg(feature = "pica-sw")]
            counters: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Display {
    pub screens: [Option<Surface>; 2],
    /// Something new was presented (swap or a transfer into a framebuffer) since the last dump.
    pub presented: bool,
    pub swaps: u64,
    pub dump: Option<FrameDump>,
    /// Something new was presented since the live window last got a frame.
    pub live_dirty: bool,
}

impl Display {
    pub fn set(&mut self, screen: usize, s: Surface) {
        self.screens[screen & 1] = Some(s);
        self.presented = true;
        self.live_dirty = true;
        self.swaps += 1;
    }

    /// A display transfer wrote `dst`: if it is a screen's buffer, that screen changed and
    /// the transfer's output format and tiling describe it.
    pub fn on_transfer(&mut self, dst: u32, out_format: u32, tiled: bool) {
        for s in self.screens.iter_mut().flatten() {
            if s.addr == dst {
                s.format = out_format;
                s.tiled = tiled;
                self.presented = true;
                self.live_dirty = true;
            }
        }
    }
}

/// Parse a framebuffer info (`active_fb, left, right, stride, format, select, _`).
fn info_surface(words: &[u32]) -> Surface {
    Surface { addr: words[1], stride: words[3], format: words[4] & 7, tiled: false }
}

impl Os {
    /// `SetBufferSwap(screen, info)`.
    pub fn gsp_set_buffer_swap(&mut self, screen: u32, info: &[u32]) {
        self.display.set(screen as usize, info_surface(info));
    }

    /// `WriteHWRegs`: track the LCD framebuffer registers (other registers are ignored).
    pub fn gsp_write_regs(&mut self, offset: u32, values: &[u32]) {
        for (i, &v) in values.iter().enumerate() {
            let reg = offset + 4 * i as u32;
            self.gpu_regs.insert(reg, v);
        }
        for (screen, &base) in LCD_REGS.iter().enumerate() {
            let touched = (0..values.len() as u32).any(|i| (base..base + 0x100).contains(&(offset + 4 * i)));
            if !touched {
                continue;
            }
            let reg = |o: u32| self.gpu_regs.get(&(base + o)).copied();
            let select = reg(0x78).unwrap_or(0) & 1;
            let Some(paddr) = reg(if select == 0 { 0x68 } else { 0x6C }) else { continue };
            let Some(addr) = self.paddr_to_vaddr(paddr) else { continue };
            let s = Surface { addr, stride: reg(0x90).unwrap_or(0), format: reg(0x70).unwrap_or(0) & 7, tiled: false };
            self.display.set(screen, s);
        }
    }

    /// VBlank: apply framebuffer infos the title marked dirty in GSP shared memory, then
    /// dump a frame if one is due.
    pub(super) fn display_vblank(&mut self, mem: &mut GuestMemory) {
        if let Some((_, shmem)) = self.gsp {
            for screen in 0..2u32 {
                let e = shmem + FB_INFO + 0x40 * screen;
                if mem.read_u8(e + 1) & 1 == 0 {
                    continue;
                }
                let index = u32::from(mem.read_u8(e) & 1);
                let words: Vec<u32> = (0..7).map(|i| mem.read_u32(e + 4 + 0x1C * index + 4 * i)).collect();
                self.display.set(screen as usize, info_surface(&words));
                mem.write_u8(e + 1, 0);
            }
        }
        self.dump_frame(mem);
    }

    /// Hand the live front end its frame and take its input for this VBlank.
    pub(super) fn live_vblank(&mut self, mem: &mut GuestMemory) -> Option<super::hid::InputState> {
        let mut live = self.live.take()?;
        let t = super::profile::start();
        let frame = if std::mem::take(&mut self.display.live_dirty) {
            let screens = self.display.screens;
            let top = screens[0].and_then(|s| decode_screen(mem, &s, TOP_WIDTH));
            let bottom = screens[1].and_then(|s| decode_screen(mem, &s, BOTTOM_WIDTH));
            (top.is_some() || bottom.is_some()).then(|| compose(top.as_deref(), bottom.as_deref()))
        } else {
            None
        };
        super::profile::end(super::profile::Cat::ScreenDecode, t);
        let t = super::profile::start();
        let reply = live.vblank(self.vblanks, frame);
        super::profile::end(super::profile::Cat::LiveHook, t);
        self.live = Some(live);
        if reply.quit {
            self.halt("live window closed".into());
        }
        Some(reply.state)
    }

    fn dump_frame(&mut self, mem: &mut GuestMemory) {
        let vblank = self.vblanks;
        let Some(d) = &self.display.dump else { return };
        if vblank < self.render_from_vblank {
            return;
        }
        if !self.display.presented || d.written.len() as u32 >= d.limit || d.last_vblank.is_some_and(|v| vblank < v + d.every) {
            return;
        }
        self.display.presented = false;
        let screens = self.display.screens;
        let top = screens[0].and_then(|s| decode_screen(mem, &s, TOP_WIDTH));
        let bottom = screens[1].and_then(|s| decode_screen(mem, &s, BOTTOM_WIDTH));
        if top.is_none() && bottom.is_none() {
            return;
        }
        let img = compose(top.as_deref(), bottom.as_deref());
        let hash = img.iter().fold(0xCBF2_9CE4_8422_2325u64, |h, &b| (h ^ u64::from(b)).wrapping_mul(0x100_0000_01B3));
        let d = self.display.dump.as_mut().expect("dump");
        if hash == d.last_hash {
            return;
        }
        d.last_hash = hash;
        d.last_vblank = Some(vblank);
        let name = format!("frame_{:04}_vblank{vblank:06}.png", d.written.len());
        let path = d.dir.join(&name);
        let ok = std::fs::create_dir_all(&d.dir).and_then(|_| std::fs::write(&path, crate::png::encode_rgba(TOP_WIDTH, 480, &img)));
        match ok {
            Ok(()) => {
                #[cfg(feature = "pica-sw")]
                {
                    let (names, now) = gpu_counters(&self.pica.stats);
                    let first = d.counters.is_empty();
                    let prev = if first { vec![0; now.len()] } else { std::mem::take(&mut d.counters) };
                    let mut line = String::new();
                    if first {
                        line = format!("frame	{}
", names.join("	"));
                    }
                    line += &name;
                    for (a, b) in now.iter().zip(&prev) {
                        line += &format!("	{}", a - b);
                    }
                    line.push('\n');
                    use std::io::Write;
                    let tsv = std::fs::OpenOptions::new().create(true).append(true).open(d.dir.join("frames.tsv"));
                    if let Ok(mut f) = tsv {
                        let _ = f.write_all(line.as_bytes());
                    }
                    d.counters = now;
                }
                d.written.push(name)
            }
            Err(e) => {
                eprintln!("frame dump {}: {e}", path.display());
                d.limit = 0;
            }
        }
    }
}

/// GPU counters logged per dumped frame (since the previous dump).
#[cfg(feature = "pica-sw")]
fn gpu_counters(st: &eonrs_pica::PicaStats) -> (Vec<&'static str>, Vec<u64>) {
    let d = &st.dropped;
    let render_us = st.time.total.as_micros() as u64;
    let unsupported: u64 = st.unsupported.values().sum();
    let pairs = [
        ("lists", st.command_lists),
        ("draws", st.draws),
        ("triangles", st.triangles),
        ("fragments", st.fragments),
        ("gs_triangles", st.gs_triangles),
        ("clipped", d.clipped_triangles),
        ("culled", d.culled_triangles),
        ("scissor", d.scissor),
        ("alpha", d.alpha_test),
        ("stencil", d.stencil_test),
        ("depth", d.depth_test),
        ("masked", d.masked),
        ("unsupported", unsupported),
        ("render_us", render_us),
    ];
    (pairs.iter().map(|p| p.0).collect(), pairs.iter().map(|p| p.1).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_orientation_is_rotated_to_display() {
        let mut mem = GuestMemory::new_paged();
        let addr = 0x1F00_0000;
        mem.pages().map_new(addr, 0x10_0000);
        // RGB8, packed: native row x = display column x; native column 0 = display bottom.
        let s = Surface { addr, stride: 240 * 3, format: 1, tiled: false };
        // Display (x=5, y=0) = native row 5, column 239: make it red.
        mem.write_bytes(addr + 5 * 720 + 239 * 3, &[0, 0, 0xFF]);
        // Display (x=0, y=239) = native row 0, column 0: green.
        mem.write_bytes(addr, &[0, 0xFF, 0]);
        let img = decode_screen(&mut mem, &s, TOP_WIDTH).unwrap();
        assert_eq!(&img[5 * 4..5 * 4 + 4], &[0xFF, 0, 0, 0xFF]);
        let o = (239 * 400) * 4;
        assert_eq!(&img[o..o + 4], &[0, 0xFF, 0, 0xFF]);
        let both = compose(Some(&img), None);
        assert_eq!(both.len(), 400 * 480 * 4);
        // Unmapped buffers decode to nothing.
        assert!(decode_screen(&mut mem, &Surface { addr: 0x4000_0000, ..s }, TOP_WIDTH).is_none());
    }

    #[test]
    fn screen_summary_counts_colours() {
        let black = vec![0, 0, 0, 0xFF].repeat(16);
        assert_eq!(ScreenSummary::of(&black).colours, 1);
        let mut two = black.clone();
        two[4..8].copy_from_slice(&[9, 8, 7, 0xFF]);
        let s = ScreenSummary::of(&two);
        assert_eq!(s.colours, 2);
        assert_ne!(s.hash, ScreenSummary::of(&black).hash);
    }

    #[test]
    fn transfer_into_a_framebuffer_marks_it_presented() {
        let mut d = Display::default();
        d.set(0, Surface { addr: 0x1F00_0000, stride: 0, format: 0, tiled: false });
        d.presented = false;
        d.on_transfer(0x1F10_0000, 2, false);
        assert!(!d.presented);
        d.on_transfer(0x1F00_0000, 2, false);
        assert!(d.presented && d.screens[0].unwrap().format == 2);
    }
}
