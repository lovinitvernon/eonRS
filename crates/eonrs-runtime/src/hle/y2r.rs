//! `y2r:u`: the YUV-to-RGB converter.
//!
//! Sources (read 2026-12-17):
//! - Command ids, request and reply words, the enums and the `CoefficientParams` /
//!   `PackageParameter` layouts: 3dbrew, <https://www.3dbrew.org/wiki/Camera_Services#y2r:u>
//!   and its per-command pages (`Y2R:<name>`). Register bits (bit 30 = transfer end
//!   interrupt, bit 31 = busy): <https://www.3dbrew.org/wiki/Y2R_Registers>.
//! - The conversion formula and the coefficient fixed-point formats (coefficients 0-4
//!   unsigned 2.8, 5-7 signed 11.5, `+ 0.75` before truncating), the 16-bit input sample
//!   layout (value in bits 7-0), the YUYV byte order (Y0 U Y1 V), the 90/270 output shape
//!   (`lines / 8` images of 8 x width) and "the interrupt is enabled by default": libctru
//!   `include/3ds/services/y2r.h` (zlib),
//!   <https://github.com/devkitPro/libctru/blob/master/libctru/include/3ds/services/y2r.h>.
//! - The four standard coefficient sets (numbers only), the transfer-unit / gap walk of
//!   the sending and receiving buffers, the 8-line strip and tile order of the rotations,
//!   the Morton order of `BLOCK_8_BY_8`, the output pixel byte layouts, the
//!   `SetInputLineWidth` / `SetInputLines` / `SetStandardCoefficient` range checks and their
//!   result codes, and what `DriverInitialize` resets: Azahar (GPLv2; read for behaviour,
//!   no code copied), `src/core/hw/y2r.cpp`, `src/core/hle/service/cam/y2r_u.cpp` and
//!   `src/common/color.h`, <https://github.com/azahar-emu/azahar>.
//!
//! Uncertainty:
//! - Timing: the conversion runs to completion inside `StartConversion`, so the end event
//!   is signalled before the reply and `IsBusyConversion` answers 0. Azahar instead keeps
//!   the converter busy for 50000 cycles; nothing in this title has been seen to need that.
//! - The end event is signalled only while the transfer end interrupt is enabled (3dbrew's
//!   register bit 30; libctru: enabled by default). Azahar signals it regardless. The title
//!   enables it (`SetTransferEndInterrupt(1)`) before asking for the event.
//! - Spatial and temporal dithering and the dithering weights are stored but not applied
//!   (as in Azahar).

use super::{KObj, Os};
use crate::GuestMemory;

/// `InputFormat` (3dbrew).
pub const INPUT_YUV422_INDIV_8: u8 = 0;
pub const INPUT_YUV420_INDIV_8: u8 = 1;
pub const INPUT_YUV422_INDIV_16: u8 = 2;
pub const INPUT_YUV420_INDIV_16: u8 = 3;
pub const INPUT_YUV422_BATCH: u8 = 4;
/// `OutputFormat` (3dbrew).
pub const OUTPUT_RGB_32: u8 = 0;
pub const OUTPUT_RGB_24: u8 = 1;
pub const OUTPUT_RGB_16_555: u8 = 2;
pub const OUTPUT_RGB_16_565: u8 = 3;
/// `BlockAlignment` (3dbrew): 0 = linear, 1 = 8x8 Morton-swizzled tiles.
pub const BLOCK_8_BY_8: u8 = 1;

/// Result `OutOfRange` / `InvalidEnumValue` (module CAM, summary InvalidArgument, level
/// Usage), as Azahar's y2r_u.cpp returns them.
pub const RESULT_OUT_OF_RANGE: u32 = 0xE0E0_53FD;
pub const RESULT_INVALID_ENUM: u32 = 0xE0E0_53ED;

/// `StandardCoefficient` 0-3 (BT.601, BT.709, BT.601 scaling, BT.709 scaling) as
/// `CoefficientParams` (Y_A, R_V, G_V, G_U, B_U, R_Offset, G_Offset, B_Offset); numbers from
/// Azahar's y2r_u.cpp.
pub const STANDARD_COEFFICIENTS: [[i16; 8]; 4] = [
    [0x100, 0x166, 0xB6, 0x58, 0x1C5, -0x166F, 0x10EE, -0x1C5B],
    [0x100, 0x193, 0x77, 0x2F, 0x1DB, -0x1933, 0xA7C, -0x1D51],
    [0x12A, 0x198, 0xD0, 0x64, 0x204, -0x1BDE, 0x10F2, -0x229B],
    [0x12A, 0x1CA, 0x88, 0x36, 0x21C, -0x1F04, 0x99C, -0x2421],
];

/// A sending or receiving buffer: `size` bytes moved `unit` bytes at a time, with `gap`
/// bytes skipped after each unit (`SetSending*` / `SetReceiving` words 1-4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Transfer {
    pub address: u32,
    pub size: u32,
    pub unit: u16,
    pub gap: u16,
}

impl Transfer {
    fn from_words(w: &[u32]) -> Self {
        Self { address: w[0], size: w[1], unit: w[2] as u16, gap: w[3] as u16 }
    }

    /// Guest address of byte `k` of the stream.
    fn addr(&self, k: u32) -> u32 {
        if self.unit == 0 {
            return self.address.wrapping_add(k);
        }
        let unit = u32::from(self.unit);
        let step = unit + u32::from(self.gap);
        self.address.wrapping_add((k / unit) * step + k % unit)
    }

    /// Read `n` stream bytes, unit by unit.
    fn read(&self, mem: &mut GuestMemory, n: usize) -> Option<Vec<u8>> {
        let mut out = vec![0u8; n];
        let mut k = 0usize;
        while k < n {
            let chunk = self.chunk_len(k, n);
            let a = self.addr(k as u32);
            if !mapped(mem, a, chunk) {
                return None;
            }
            mem.read_bytes(a, &mut out[k..k + chunk]);
            k += chunk;
        }
        Some(out)
    }

    fn write(&self, mem: &mut GuestMemory, bytes: &[u8]) -> bool {
        let mut k = 0usize;
        while k < bytes.len() {
            let chunk = self.chunk_len(k, bytes.len());
            let a = self.addr(k as u32);
            if !mapped(mem, a, chunk) {
                return false;
            }
            mem.write_bytes(a, &bytes[k..k + chunk]);
            k += chunk;
        }
        true
    }

    fn chunk_len(&self, k: usize, n: usize) -> usize {
        let left = n - k;
        if self.unit == 0 { left } else { left.min(usize::from(self.unit) - k % usize::from(self.unit)) }
    }
}

fn mapped(mem: &mut GuestMemory, a: u32, len: usize) -> bool {
    let pages = mem.pages();
    pages.is_mapped(a) && pages.is_mapped(a.wrapping_add(len as u32 - 1))
}

/// `y2r:u` state for the process.
#[derive(Debug, Clone)]
pub struct Y2r {
    pub input_format: u8,
    pub output_format: u8,
    pub rotation: u8,
    pub block_alignment: u8,
    pub spatial_dithering: bool,
    pub temporal_dithering: bool,
    pub transfer_end_interrupt: bool,
    /// The transfer end event (`GetTransferEndEvent`), made on first request.
    pub event: Option<u32>,
    pub src_y: Transfer,
    pub src_u: Transfer,
    pub src_v: Transfer,
    pub src_yuyv: Transfer,
    pub dst: Transfer,
    pub line_width: u16,
    pub lines: u16,
    pub coefficients: [i16; 8],
    pub alpha: u16,
    pub dithering_weights: [u16; 16],
    pub package_padding: u8,
    pub conversions: u64,
}

impl Default for Y2r {
    fn default() -> Self {
        Self {
            input_format: 0,
            output_format: 0,
            rotation: 0,
            block_alignment: 0,
            spatial_dithering: false,
            temporal_dithering: false,
            transfer_end_interrupt: true,
            event: None,
            src_y: Transfer::default(),
            src_u: Transfer::default(),
            src_v: Transfer::default(),
            src_yuyv: Transfer::default(),
            dst: Transfer::default(),
            line_width: 1024,
            lines: 0,
            coefficients: [0; 8],
            alpha: 0,
            dithering_weights: [0; 16],
            package_padding: 0,
            conversions: 0,
        }
    }
}

/// One conversion's parameters, independent of guest memory.
#[derive(Debug, Clone, Copy)]
pub struct Params {
    pub input_format: u8,
    pub output_format: u8,
    pub rotation: u8,
    pub block_alignment: u8,
    pub width: usize,
    pub lines: usize,
    pub coefficients: [i16; 8],
    pub alpha: u8,
}

impl Params {
    fn wide(&self) -> bool {
        matches!(self.input_format, INPUT_YUV422_INDIV_16 | INPUT_YUV420_INDIV_16)
    }
    fn chroma_420(&self) -> bool {
        matches!(self.input_format, INPUT_YUV420_INDIV_8 | INPUT_YUV420_INDIV_16)
    }
    /// Bytes of the Y stream and of each of the U and V streams (planar formats).
    pub fn plane_bytes(&self) -> (usize, usize) {
        let sample = if self.wide() { 2 } else { 1 };
        let chroma_rows = if self.chroma_420() { self.lines.div_ceil(2) } else { self.lines };
        (self.width * self.lines * sample, self.width / 2 * chroma_rows * sample)
    }
    pub fn bytes_per_pixel(&self) -> usize {
        match self.output_format {
            OUTPUT_RGB_32 => 4,
            OUTPUT_RGB_24 => 3,
            _ => 2,
        }
    }
}

/// YUV (raw 8-bit samples; the chroma bias lives in the offsets) to RGB with
/// `CoefficientParams` `c`: libctru's `R = trunc(Y_A*Y + R_V*V + 0.75 + R_Offset)`,
/// `G = trunc(Y_A*Y - G_V*V - G_U*U + 0.75 + G_Offset)`, `B = trunc(Y_A*Y + B_U*U + 0.75 +
/// B_Offset)` in fixed point: products at 2.8, sums and offsets at 11.5, clamped to 0..=255.
pub fn yuv_to_rgb(y: u8, u: u8, v: u8, c: &[i16; 8]) -> [u8; 3] {
    let k = |i: usize| i32::from(c[i]);
    let (y, u, v) = (i32::from(y), i32::from(u), i32::from(v));
    let base = k(0) * y;
    let r = base + k(1) * v;
    let g = base - k(2) * v - k(3) * u;
    let b = base + k(4) * u;
    let fix = |x: i32, off: i32| (((x >> 3) + off + 0x18) >> 5).clamp(0, 255) as u8;
    [fix(r, k(5)), fix(g, k(6)), fix(b, k(7))]
}

/// Encode one pixel in the output format (little-endian memory order).
fn encode(rgb: [u8; 3], alpha: u8, format: u8, out: &mut Vec<u8>) {
    let [r, g, b] = rgb;
    match format {
        OUTPUT_RGB_32 => out.extend_from_slice(&[alpha, b, g, r]),
        OUTPUT_RGB_24 => out.extend_from_slice(&[b, g, r]),
        OUTPUT_RGB_16_555 => {
            let v = (u16::from(r >> 3) << 11) | (u16::from(g >> 3) << 6) | (u16::from(b >> 3) << 1) | u16::from(alpha >> 7);
            out.extend_from_slice(&v.to_le_bytes());
        }
        _ => {
            let v = (u16::from(r >> 3) << 11) | (u16::from(g >> 2) << 5) | u16::from(b >> 3);
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// Morton (Z-order) index of (x, y) in an 8x8 tile: x bits on even positions.
fn morton(x: usize, y: usize) -> usize {
    let spread = |v: usize| (v & 1) | ((v & 2) << 1) | ((v & 4) << 2);
    spread(x) | (spread(y) << 1)
}

/// Convert a whole image. `y`, `u`, `v` are the planar streams (for
/// `INPUT_YUV422_BATCH`, `y` is the interleaved Y0 U Y1 V stream and `u`, `v` are unused).
/// Returns the output stream in the order the receiving buffer takes it.
pub fn convert(p: &Params, y: &[u8], u: &[u8], v: &[u8]) -> Vec<u8> {
    let w = p.width;
    let sample = if p.wide() { 2 } else { 1 };
    let at = |s: &[u8], i: usize| s.get(i * sample).copied().unwrap_or(0);
    let pixel = |x: usize, line: usize| -> [u8; 3] {
        let (ys, us, vs) = if p.input_format == INPUT_YUV422_BATCH {
            let pair = (line * w + x) / 2 * 4;
            (y.get((line * w + x) * 2).copied().unwrap_or(0), y.get(pair + 1).copied().unwrap_or(0), y.get(pair + 3).copied().unwrap_or(0))
        } else {
            let crow = if p.chroma_420() { line / 2 } else { line };
            let c = crow * (w / 2) + x / 2;
            (at(y, line * w + x), at(u, c), at(v, c))
        };
        yuv_to_rgb(ys, us, vs, &p.coefficients)
    };
    let mut out = Vec::with_capacity(w * p.lines * p.bytes_per_pixel());
    let tiles = w / 8;
    for y0 in (0..p.lines).step_by(8) {
        let h = (p.lines - y0).min(8);
        // Each 8-pixel-wide tile of the strip, rotated: (width, height, row-major pixels).
        let mut strip: Vec<(usize, usize, Vec<[u8; 3]>)> = (0..tiles)
            .map(|t| {
                let src = |x: usize, yy: usize| pixel(t * 8 + x, y0 + yy);
                let mut px = Vec::with_capacity(8 * h);
                match p.rotation {
                    1 => {
                        for x in 0..8 {
                            for yy in (0..h).rev() {
                                px.push(src(x, yy));
                            }
                        }
                        (h, 8, px)
                    }
                    2 => {
                        for yy in (0..h).rev() {
                            for x in (0..8).rev() {
                                px.push(src(x, yy));
                            }
                        }
                        (8, h, px)
                    }
                    3 => {
                        for x in (0..8).rev() {
                            for yy in 0..h {
                                px.push(src(x, yy));
                            }
                        }
                        (h, 8, px)
                    }
                    _ => {
                        for yy in 0..h {
                            for x in 0..8 {
                                px.push(src(x, yy));
                            }
                        }
                        (8, h, px)
                    }
                }
            })
            .collect();
        if matches!(p.rotation, 2 | 3) {
            strip.reverse();
        }
        let alpha = p.alpha;
        if p.block_alignment == BLOCK_8_BY_8 {
            for (tw, th, px) in &strip {
                let mut tile = [[0u8; 3]; 64];
                for ty in 0..*th {
                    for tx in 0..*tw {
                        tile[morton(tx, ty)] = px[ty * tw + tx];
                    }
                }
                for rgb in tile {
                    encode(rgb, alpha, p.output_format, &mut out);
                }
            }
        } else if matches!(p.rotation, 1 | 3) {
            // `lines / 8` images of 8 x width: the rotated tiles one after another.
            for (_, _, px) in &strip {
                for &rgb in px {
                    encode(rgb, alpha, p.output_format, &mut out);
                }
            }
        } else {
            for row in 0..h {
                for (_, _, px) in &strip {
                    for &rgb in &px[row * 8..row * 8 + 8] {
                        encode(rgb, alpha, p.output_format, &mut out);
                    }
                }
            }
        }
    }
    out
}

impl Os {
    fn y2r_signal(&mut self) {
        if let Some(KObj::Event { signaled, .. }) = self.y2r.event.and_then(|h| self.handles.get_mut(&h)) {
            *signaled = true;
        }
    }

    fn y2r_event(&mut self) -> u32 {
        match self.y2r.event {
            Some(h) => h,
            None => {
                let h = self.new_handle(KObj::Event { signaled: false, oneshot: true, name: "y2r transfer end".into() });
                self.y2r.event = Some(h);
                h
            }
        }
    }

    /// Run the conversion set up by the `Set*` commands on guest memory.
    fn y2r_start(&mut self, mem: &mut GuestMemory, note: &mut String) {
        let s = &self.y2r;
        let p = Params {
            input_format: s.input_format,
            output_format: s.output_format,
            rotation: s.rotation,
            block_alignment: s.block_alignment,
            width: usize::from(s.line_width),
            lines: usize::from(s.lines),
            coefficients: s.coefficients,
            alpha: s.alpha as u8,
        };
        let (src_y, src_u, src_v, src_yuyv, dst) = (s.src_y, s.src_u, s.src_v, s.src_yuyv, s.dst);
        let input = if p.input_format == INPUT_YUV422_BATCH {
            src_yuyv.read(mem, p.width * p.lines * 2).map(|yuyv| (yuyv, Vec::new(), Vec::new()))
        } else if p.input_format <= INPUT_YUV422_BATCH {
            let (yn, cn) = p.plane_bytes();
            match (src_y.read(mem, yn), src_u.read(mem, cn), src_v.read(mem, cn)) {
                (Some(y), Some(u), Some(v)) => Some((y, u, v)),
                _ => None,
            }
        } else {
            None
        };
        let Some((y, u, v)) = input else {
            *note = format!("input format {} {}x{}: source buffer unmapped or format unknown, nothing converted", p.input_format, p.width, p.lines);
            return;
        };
        let out = convert(&p, &y, &u, &v);
        let written = dst.write(mem, &out);
        self.y2r.conversions += 1;
        *note = format!(
            "#{} in {} out {} rot {} block {} {}x{} -> 0x{:08X} ({} bytes{})",
            self.y2r.conversions,
            p.input_format,
            p.output_format,
            p.rotation,
            p.block_alignment,
            p.width,
            p.lines,
            dst.address,
            out.len(),
            if written { "" } else { ", destination unmapped" }
        );
    }

    /// `y2r:u` command `cmd` with request words `w` (index 0 = header). Returns whether it
    /// is handled and the reply's normal and translate words.
    pub(super) fn y2r_call(&mut self, cmd: u32, w: &[u32], mem: &mut GuestMemory, note: &mut String) -> (super::CallStatus, Vec<u32>, Vec<u32>) {
        use super::CallStatus::{Handled, Unimplemented};
        let a = |i: usize| w.get(i).copied().unwrap_or(0);
        let ok = |extra: &[u32]| {
            let mut v = vec![0];
            v.extend_from_slice(extra);
            (Handled, v, Vec::new())
        };
        let s = &mut self.y2r;
        match cmd {
            0x01 => {
                s.input_format = a(1) as u8;
                ok(&[])
            }
            0x02 => ok(&[u32::from(s.input_format)]),
            0x03 => {
                s.output_format = a(1) as u8;
                ok(&[])
            }
            0x04 => ok(&[u32::from(s.output_format)]),
            0x05 => {
                s.rotation = a(1) as u8;
                ok(&[])
            }
            0x06 => ok(&[u32::from(s.rotation)]),
            0x07 => {
                s.block_alignment = a(1) as u8;
                ok(&[])
            }
            0x08 => ok(&[u32::from(s.block_alignment)]),
            0x09 => {
                s.spatial_dithering = a(1) & 0xFF != 0;
                ok(&[])
            }
            0x0A => ok(&[u32::from(s.spatial_dithering)]),
            0x0B => {
                s.temporal_dithering = a(1) & 0xFF != 0;
                ok(&[])
            }
            0x0C => ok(&[u32::from(s.temporal_dithering)]),
            0x0D => {
                s.transfer_end_interrupt = a(1) & 0xFF != 0;
                ok(&[])
            }
            0x0E => ok(&[u32::from(s.transfer_end_interrupt)]),
            0x0F => {
                let h = self.y2r_event();
                (Handled, vec![0], vec![super::services::copy_handles(1), h])
            }
            0x10..=0x13 | 0x18 => {
                let t = Transfer::from_words(&w[1..5]);
                *note = format!("0x{:08X} size 0x{:X} unit 0x{:X} gap 0x{:X}", t.address, t.size, t.unit, t.gap);
                match cmd {
                    0x10 => s.src_y = t,
                    0x11 => s.src_u = t,
                    0x12 => s.src_v = t,
                    0x13 => s.src_yuyv = t,
                    _ => s.dst = t,
                }
                ok(&[])
            }
            // IsFinishedSendingYuv/Y/U/V, IsFinishedReceiving: transfers end within
            // StartConversion.
            0x14..=0x17 | 0x19 => ok(&[1]),
            0x1A => {
                let width = a(1);
                if width == 0 || width > 1024 || width % 8 != 0 {
                    return (Handled, vec![RESULT_OUT_OF_RANGE], Vec::new());
                }
                s.line_width = width as u16;
                ok(&[])
            }
            0x1B => ok(&[u32::from(s.line_width)]),
            0x1C => {
                let lines = a(1);
                if lines == 0 || lines > 1024 {
                    return (Handled, vec![RESULT_OUT_OF_RANGE], Vec::new());
                }
                s.lines = lines as u16;
                ok(&[])
            }
            0x1D => ok(&[u32::from(s.lines)]),
            0x1E => {
                for i in 0..4 {
                    s.coefficients[2 * i] = a(1 + i) as i16;
                    s.coefficients[2 * i + 1] = (a(1 + i) >> 16) as i16;
                }
                ok(&[])
            }
            0x1F => ok(&coefficient_words(&s.coefficients)),
            0x20 | 0x21 => {
                let index = a(1) as usize;
                let Some(c) = STANDARD_COEFFICIENTS.get(index) else {
                    return (Handled, vec![RESULT_INVALID_ENUM], Vec::new());
                };
                if cmd == 0x20 {
                    s.coefficients = *c;
                    ok(&[])
                } else {
                    ok(&coefficient_words(c))
                }
            }
            0x22 => {
                s.alpha = a(1) as u16;
                ok(&[])
            }
            0x23 => ok(&[u32::from(s.alpha)]),
            0x24 => {
                for i in 0..8 {
                    s.dithering_weights[2 * i] = a(1 + i) as u16;
                    s.dithering_weights[2 * i + 1] = (a(1 + i) >> 16) as u16;
                }
                ok(&[])
            }
            0x25 => {
                let words: Vec<u32> = (0..8).map(|i| u32::from(s.dithering_weights[2 * i]) | (u32::from(s.dithering_weights[2 * i + 1]) << 16)).collect();
                ok(&words)
            }
            0x26 => {
                self.y2r_start(mem, note);
                if self.y2r.transfer_end_interrupt {
                    self.y2r_signal();
                }
                ok(&[])
            }
            // StopConversion: nothing is ever in flight.
            0x27 => ok(&[]),
            // IsBusyConversion
            0x28 => ok(&[0]),
            0x29 => {
                // PackageParameter: u8 input, output, rotation, block alignment; s16 line
                // width, lines; u8 standard coefficient, padding; s16 alpha.
                let (w0, w1, w2) = (a(1), a(2), a(3));
                s.input_format = w0 as u8;
                s.output_format = (w0 >> 8) as u8;
                s.rotation = (w0 >> 16) as u8;
                s.block_alignment = (w0 >> 24) as u8;
                let (width, lines, coefficient) = (w1 & 0xFFFF, w1 >> 16, (w2 & 0xFF) as usize);
                *note = format!("in {} out {} rot {} block {} {}x{} coefficient {}", s.input_format, s.output_format, s.rotation, s.block_alignment, width, lines, coefficient);
                if width == 0 || width > 1024 || width % 8 != 0 || lines == 0 || lines > 1024 {
                    return (Handled, vec![RESULT_OUT_OF_RANGE], Vec::new());
                }
                let Some(c) = STANDARD_COEFFICIENTS.get(coefficient) else {
                    return (Handled, vec![RESULT_INVALID_ENUM], Vec::new());
                };
                s.line_width = width as u16;
                s.lines = lines as u16;
                s.coefficients = *c;
                s.package_padding = (w2 >> 8) as u8;
                s.alpha = (w2 >> 16) as u16;
                ok(&[])
            }
            // PingProcess: no other process is using the converter.
            0x2A => ok(&[0]),
            0x2B => {
                // DriverInitialize: formats, rotation, alignment, coefficients, line width,
                // alpha and the buffers back to their defaults; the end event cleared.
                s.input_format = INPUT_YUV422_INDIV_8;
                s.output_format = OUTPUT_RGB_32;
                s.rotation = 0;
                s.block_alignment = 0;
                s.coefficients = [0; 8];
                s.line_width = 1024;
                s.alpha = 0;
                s.src_y = Transfer::default();
                s.src_u = Transfer::default();
                s.src_v = Transfer::default();
                s.dst = Transfer::default();
                if let Some(KObj::Event { signaled, .. }) = s.event.and_then(|h| self.handles.get_mut(&h)) {
                    *signaled = false;
                }
                ok(&[])
            }
            0x2C => ok(&[]),
            0x2D => {
                let w0 = u32::from(s.input_format) | (u32::from(s.output_format) << 8) | (u32::from(s.rotation) << 16) | (u32::from(s.block_alignment) << 24);
                let w1 = u32::from(s.line_width) | (u32::from(s.lines) << 16);
                let coefficient = STANDARD_COEFFICIENTS.iter().position(|c| *c == s.coefficients).unwrap_or(0) as u32;
                let w2 = coefficient | (u32::from(s.package_padding) << 8) | (u32::from(s.alpha) << 16);
                ok(&[w0, w1, w2])
            }
            _ => (Unimplemented, vec![0], Vec::new()),
        }
    }
}

fn coefficient_words(c: &[i16; 8]) -> [u32; 4] {
    std::array::from_fn(|i| u32::from(c[2 * i] as u16) | (u32::from(c[2 * i + 1] as u16) << 16))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn params(input_format: u8, output_format: u8, width: usize, lines: usize) -> Params {
        Params { input_format, output_format, rotation: 0, block_alignment: 0, width, lines, coefficients: STANDARD_COEFFICIENTS[0], alpha: 0xFF }
    }

    #[test]
    fn bt601_greys_and_primaries() {
        let c = &STANDARD_COEFFICIENTS[0];
        // Neutral chroma: R = G = B = Y (full-range BT.601).
        for y in [0u8, 16, 128, 235, 255] {
            let [r, g, b] = yuv_to_rgb(y, 128, 128, c);
            assert!(r.abs_diff(y) <= 1 && g.abs_diff(y) <= 1 && b.abs_diff(y) <= 1, "{y}: {r} {g} {b}");
        }
        // Full V pushes red to the top and leaves blue at Y.
        let [r, _, b] = yuv_to_rgb(128, 128, 255, c);
        assert_eq!(r, 255);
        assert!(b.abs_diff(128) <= 1);
        // Clamping at the bottom.
        assert_eq!(yuv_to_rgb(0, 128, 0, c)[0], 0);
    }

    #[test]
    fn bt601_scaling_maps_video_range() {
        let c = &STANDARD_COEFFICIENTS[2];
        assert_eq!(yuv_to_rgb(16, 128, 128, c), [0, 0, 0]);
        let [r, g, b] = yuv_to_rgb(235, 128, 128, c);
        assert!(r >= 254 && g >= 254 && b >= 254, "{r} {g} {b}");
    }

    #[test]
    fn rgb32_is_alpha_blue_green_red_in_memory() {
        let p = params(INPUT_YUV422_INDIV_8, OUTPUT_RGB_32, 8, 1);
        let out = convert(&p, &[255; 8], &[128; 4], &[128; 4]);
        assert_eq!(out.len(), 32);
        assert_eq!(&out[..4], &[0xFF, 255, 255, 255]);
        let p = Params { alpha: 0x12, ..p };
        let out = convert(&p, &[0; 8], &[128; 4], &[128; 4]);
        let [r, g, b] = yuv_to_rgb(0, 128, 128, &STANDARD_COEFFICIENTS[0]);
        assert_eq!(&out[..4], &[0x12, b, g, r]);
    }

    #[test]
    fn sixteen_bit_formats() {
        let mut p = params(INPUT_YUV422_INDIV_8, OUTPUT_RGB_16_565, 8, 1);
        let out = convert(&p, &[255; 8], &[128; 4], &[128; 4]);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0xFFFF);
        p.output_format = OUTPUT_RGB_16_555;
        p.alpha = 0x7F;
        let out = convert(&p, &[255; 8], &[128; 4], &[128; 4]);
        assert_eq!(u16::from_le_bytes([out[0], out[1]]), 0xFFFE);
        p.output_format = OUTPUT_RGB_24;
        assert_eq!(convert(&p, &[255; 8], &[128; 4], &[128; 4]).len(), 24);
    }

    #[test]
    fn chroma_subsampling_and_batch_layout() {
        // 8x2 image: left half of each line red-ish (V high), right half blue-ish (U high).
        let y = [128u8; 16];
        let u422: Vec<u8> = (0..8).map(|i| if i % 4 < 2 { 128 } else { 255 }).collect();
        let v422: Vec<u8> = (0..8).map(|i| if i % 4 < 2 { 255 } else { 128 }).collect();
        let planar = convert(&params(INPUT_YUV422_INDIV_8, OUTPUT_RGB_24, 8, 2), &y, &u422, &v422);
        // 4:2:0 shares one chroma row between the two lines.
        let planar420 = convert(&params(INPUT_YUV420_INDIV_8, OUTPUT_RGB_24, 8, 2), &y, &u422[..4], &v422[..4]);
        assert_eq!(planar, planar420);
        // 16-bit samples: the value in the low byte.
        let wide = |s: &[u8]| s.iter().flat_map(|&b| [b, 0xAA]).collect::<Vec<u8>>();
        let planar16 = convert(&params(INPUT_YUV422_INDIV_16, OUTPUT_RGB_24, 8, 2), &wide(&y), &wide(&u422), &wide(&v422));
        assert_eq!(planar, planar16);
        // Batch: Y0 U Y1 V per pixel pair.
        let yuyv: Vec<u8> = (0..8).flat_map(|i| [128, u422[i], 128, v422[i]]).collect();
        let batch = convert(&params(INPUT_YUV422_BATCH, OUTPUT_RGB_24, 8, 2), &yuyv, &[], &[]);
        assert_eq!(planar, batch);
        // Red on the left (bytes are B G R), blue on the right.
        assert!(planar[2] > 200 && planar[0] < 200);
        assert!(planar[3 * 7] > 200 && planar[3 * 7 + 2] < 200);
    }

    /// An image whose luma is unique per pixel, read back as Y from grey RGB.
    fn luma_image(width: usize, lines: usize) -> (Params, Vec<u8>, Vec<u8>) {
        let mut p = params(INPUT_YUV422_INDIV_8, OUTPUT_RGB_24, width, lines);
        // Identity luma: Y_A = 1.0, no chroma, no offset other than the rounding.
        p.coefficients = [0x100, 0, 0, 0, 0, 0, 0, 0];
        let y: Vec<u8> = (0..width * lines).map(|i| i as u8).collect();
        let c = vec![0u8; width / 2 * lines];
        (p, y, c)
    }

    fn lumas(out: &[u8]) -> Vec<u8> {
        out.chunks(3).map(|px| px[2]).collect()
    }

    #[test]
    fn block_8x8_is_morton_order() {
        let (mut p, y, c) = luma_image(16, 8);
        p.block_alignment = BLOCK_8_BY_8;
        let out = lumas(&convert(&p, &y, &c, &c));
        // First row of tile 0: x 0,1 then 0,1 of the next row, ...
        assert_eq!(&out[..8], &[0, 1, 16, 17, 2, 3, 18, 19]);
        // Tile 1 starts at x = 8.
        assert_eq!(out[64], 8);
        assert_eq!(morton(7, 7), 63);
        assert_eq!((0..8).map(|x| morton(x, 0)).collect::<Vec<_>>(), [0, 1, 4, 5, 16, 17, 20, 21]);
    }

    #[test]
    fn rotations() {
        let (mut p, y, c) = luma_image(8, 8);
        let at = |x: usize, yy: usize| (yy * 8 + x) as u8;
        p.rotation = 2;
        let out = lumas(&convert(&p, &y, &c, &c));
        assert_eq!(out[0], at(7, 7));
        assert_eq!(out[63], at(0, 0));
        p.rotation = 1;
        let out = lumas(&convert(&p, &y, &c, &c));
        // 90 clockwise: the first output row is the first source column, bottom to top.
        assert_eq!(&out[..8], &(0..8).rev().map(|yy| at(0, yy)).collect::<Vec<_>>()[..]);
        p.rotation = 3;
        let out = lumas(&convert(&p, &y, &c, &c));
        // 270 clockwise: the first output row is the last source column, top to bottom.
        assert_eq!(&out[..8], &(0..8).map(|yy| at(7, yy)).collect::<Vec<_>>()[..]);
    }

    #[test]
    fn transfer_units_skip_gaps() {
        let t = Transfer { address: 0x1000, size: 0x100, unit: 4, gap: 12 };
        assert_eq!(t.addr(0), 0x1000);
        assert_eq!(t.addr(3), 0x1003);
        assert_eq!(t.addr(4), 0x1010);
        assert_eq!(t.addr(9), 0x1021);
        assert_eq!(t.chunk_len(2, 100), 2);
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x1000, 0x1000);
        assert!(t.write(&mut mem, &[1, 2, 3, 4, 5, 6]));
        assert_eq!(mem.read_u8(0x1003), 4);
        assert_eq!(mem.read_u8(0x1004), 0);
        assert_eq!(mem.read_u8(0x1011), 6);
        assert_eq!(t.read(&mut mem, 6).unwrap(), [1, 2, 3, 4, 5, 6]);
    }

    #[test]
    fn service_converts_into_guest_memory_and_signals() {
        let mut os = Os::new(&Default::default(), &[]);
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x10000, 0x10000);
        let mut note = String::new();
        let call = |os: &mut Os, mem: &mut GuestMemory, words: &[u32]| os.y2r_call(words[0] >> 16, words, mem, &mut String::new());
        call(&mut os, &mut mem, &[0x002B_0000]);
        call(&mut os, &mut mem, &[0x000D_0040, 1]);
        let (_, normal, translate) = call(&mut os, &mut mem, &[0x000F_0000]);
        assert_eq!(normal, [0]);
        let event = translate[1];
        call(&mut os, &mut mem, &[0x0001_0040, u32::from(INPUT_YUV420_INDIV_8)]);
        call(&mut os, &mut mem, &[0x0003_0040, u32::from(OUTPUT_RGB_32)]);
        call(&mut os, &mut mem, &[0x001A_0040, 16]);
        call(&mut os, &mut mem, &[0x001C_0040, 8]);
        call(&mut os, &mut mem, &[0x0020_0040, 0]);
        call(&mut os, &mut mem, &[0x0022_0040, 0xFF]);
        assert_eq!(call(&mut os, &mut mem, &[0x001A_0040, 12]).1, [RESULT_OUT_OF_RANGE]);
        mem.write_bytes(0x10000, &[200; 128]);
        mem.write_bytes(0x11000, &[128; 32]);
        mem.write_bytes(0x12000, &[128; 32]);
        call(&mut os, &mut mem, &[0x0010_0102, 0x10000, 128, 16, 0, 0, 0xFFFF_8001]);
        call(&mut os, &mut mem, &[0x0011_0102, 0x11000, 32, 8, 0, 0, 0xFFFF_8001]);
        call(&mut os, &mut mem, &[0x0012_0102, 0x12000, 32, 8, 0, 0, 0xFFFF_8001]);
        call(&mut os, &mut mem, &[0x0018_0102, 0x13000, 512, 64, 0, 0, 0xFFFF_8001]);
        let _ = os.y2r_call(0x26, &[0x0026_0000], &mut mem, &mut note);
        assert!(note.contains("512 bytes"), "{note}");
        let [r, g, b] = yuv_to_rgb(200, 128, 128, &STANDARD_COEFFICIENTS[0]);
        let pixel = u32::from_le_bytes([0xFF, b, g, r]);
        assert!(r.abs_diff(200) <= 1 && g.abs_diff(200) <= 1 && b.abs_diff(200) <= 1);
        assert_eq!(mem.read_u32(0x13000), pixel);
        assert_eq!(mem.read_u32(0x13000 + 508), pixel);
        assert!(matches!(os.handles.get(&event), Some(KObj::Event { signaled: true, .. })));
        assert_eq!(call(&mut os, &mut mem, &[0x0028_0000]).1, [0, 0]);
    }
}
