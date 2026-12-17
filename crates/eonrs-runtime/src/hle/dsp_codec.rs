//! Audio sample decoding (PCM8, PCM16, Nintendo DSP-ADPCM) and per-voice IIR filters
//! (single-pole and biquad) for the HLE 3DS DSP (`dsp::DSP`).
//!
//! Hardware / firmware format references (facts only, no code taken):
//! - 3dbrew `DSP_Memory_Region`: https://www.3dbrew.org/wiki/DSP_Memory_Region
//! - devkitPro `libctru` `ndsp` headers (zlib): https://github.com/devkitPro/libctru/blob/master/libctru/include/3ds/ndsp/channel.h

use crate::GuestMemory;

/// Hardware sample rate of the 3DS DSP audio firmware (Hz).
pub const DSP_SAMPLE_RATE: u32 = 32_728;

/// Sample encoding in `SourceConfiguration::format` (bits 2..4).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SampleFormat {
    Pcm8,
    #[default]
    Pcm16,
    Adpcm,
}

impl SampleFormat {
    /// Parse `(format, is_stereo)` from `SourceConfiguration::format` (`u16` at offset `0xB4`).
    pub fn from_raw(raw: u16) -> (Self, bool) {
        let channels = raw & 0x3;
        let encoding = (raw >> 2) & 0x3;
        let fmt = match encoding {
            0 => Self::Pcm8,
            1 => Self::Pcm16,
            2 => Self::Adpcm,
            _ => Self::Pcm16,
        };
        // ADPCM on 3DS DSP is always mono; PCM8/PCM16 are stereo when channels == 2.
        let stereo = channels == 2 && fmt != Self::Adpcm;
        (fmt, stereo)
    }
}

/// Interpolation mode in `SourceConfiguration::interpolation_mode` (`u8` at offset `0x38`).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InterpMode {
    #[default]
    Polyphase,
    Linear,
    None,
}

impl InterpMode {
    pub fn from_raw(raw: u8) -> Self {
        match raw {
            0 => Self::Polyphase,
            1 => Self::Linear,
            _ => Self::None,
        }
    }
}

/// Rolling decoder for Nintendo GC/3DS DSP-ADPCM (8-byte frames -> 14 mono `i16` samples).
#[derive(Debug, Clone, Default)]
pub struct AdpcmDecoder {
    /// 8 predictor pairs `(c0, c1)` in `s5.11` fixed-point (from `STRUCT_ADDRESSES[3]`).
    pub coefs: [i16; 16],
    /// History samples `y[n-1]` and `y[n-2]`.
    pub yn1: i16,
    pub yn2: i16,
    /// Index of the next 14-sample ADPCM frame to decode from the current buffer.
    next_frame: u32,
    /// Two-frame rolling cache so linear interpolation across a 14-sample frame boundary
    /// never triggers a backward seek when `rate < 1.0`.
    prev_frame: Option<(u32, [i16; 14])>,
    curr_frame: Option<(u32, [i16; 14])>,
}

impl AdpcmDecoder {
    /// Reset frame cursor when a new buffer starts or a looping buffer wraps.
    /// When `load_history` is true, loads `(yn1, yn2)` from the buffer's ADPCM header.
    pub fn reset_buffer(&mut self, load_history: bool, yn1: i16, yn2: i16) {
        if load_history {
            self.yn1 = yn1;
            self.yn2 = yn2;
        }
        self.next_frame = 0;
        self.prev_frame = None;
        self.curr_frame = None;
    }

    /// Decode a single 8-byte DSP-ADPCM frame into 14 `i16` samples, updating `yn1`/`yn2`.
    pub fn decode_frame(&mut self, frame: [u8; 8]) -> [i16; 14] {
        let header = frame[0];
        let predictor = usize::from((header >> 4) & 0x7);
        let scale = 1i32 << (header & 0xF);
        let c0 = i32::from(self.coefs[predictor * 2]);
        let c1 = i32::from(self.coefs[predictor * 2 + 1]);

        let mut out = [0i16; 14];
        let mut yn1 = i32::from(self.yn1);
        let mut yn2 = i32::from(self.yn2);

        for (i, &byte) in frame[1..].iter().enumerate() {
            let hi = (i32::from((byte as i8) >> 4)) * scale;
            let lo = (i32::from(((byte << 4) as i8) >> 4)) * scale;
            for (sub, scaled) in [hi, lo].into_iter().enumerate() {
                let val = ((scaled << 11) + 1024 + c0 * yn1 + c1 * yn2) >> 11;
                let clamped = val.clamp(i32::from(i16::MIN), i32::from(i16::MAX));
                yn2 = yn1;
                yn1 = clamped;
                out[i * 2 + sub] = clamped as i16;
            }
        }

        self.yn1 = yn1 as i16;
        self.yn2 = yn2 as i16;
        out
    }

    /// Read mono sample `sample_idx` from the ADPCM buffer mapped at `vaddr`.
    /// Decodes sequentially up to `sample_idx / 14` so `yn1`/`yn2` stay exact.
    pub fn sample_at(&mut self, mem: &mut GuestMemory, vaddr: u32, sample_idx: u32) -> i16 {
        let target_frame = sample_idx / 14;
        let offset = (sample_idx % 14) as usize;
        if let Some((f, samples)) = self.curr_frame {
            if f == target_frame {
                return samples[offset];
            }
        }
        if let Some((f, samples)) = self.prev_frame {
            if f == target_frame {
                return samples[offset];
            }
        }
        if target_frame < self.next_frame {
            self.next_frame = 0;
            self.prev_frame = None;
            self.curr_frame = None;
        }
        while self.next_frame <= target_frame {
            let addr = vaddr.wrapping_add(self.next_frame.wrapping_mul(8));
            let mut raw = [0u8; 8];
            if mem.pages().is_range_mapped(addr, 8) {
                mem.read_bytes(addr, &mut raw);
            }
            let decoded = self.decode_frame(raw);
            self.prev_frame = self.curr_frame;
            self.curr_frame = Some((self.next_frame, decoded));
            self.next_frame += 1;
        }
        self.curr_frame.map_or(0, |(_, s)| s[offset])
    }
}

/// Read one stereo sample `[L, R]` at integer frame index `idx` from a PCM8 or PCM16 buffer.
/// Mono buffers duplicate the sample to both channels.
pub fn read_pcm_sample(mem: &mut GuestMemory, vaddr: u32, fmt: SampleFormat, stereo: bool, idx: u32) -> [i16; 2] {
    match (fmt, stereo) {
        (SampleFormat::Pcm8, false) => {
            let addr = vaddr.wrapping_add(idx);
            if !mem.pages().is_range_mapped(addr, 1) {
                return [0, 0];
            }
            let s = (mem.read_u8(addr) as i8 as i16) << 8;
            [s, s]
        }
        (SampleFormat::Pcm8, true) => {
            let addr = vaddr.wrapping_add(idx.wrapping_mul(2));
            if !mem.pages().is_range_mapped(addr, 2) {
                return [0, 0];
            }
            let l = (mem.read_u8(addr) as i8 as i16) << 8;
            let r = (mem.read_u8(addr.wrapping_add(1)) as i8 as i16) << 8;
            [l, r]
        }
        (SampleFormat::Pcm16, false) => {
            let addr = vaddr.wrapping_add(idx.wrapping_mul(2));
            if !mem.pages().is_range_mapped(addr, 2) {
                return [0, 0];
            }
            let s = mem.read_u16(addr) as i16;
            [s, s]
        }
        (SampleFormat::Pcm16, true) => {
            let addr = vaddr.wrapping_add(idx.wrapping_mul(4));
            if !mem.pages().is_range_mapped(addr, 4) {
                return [0, 0];
            }
            let l = mem.read_u16(addr) as i16;
            let r = mem.read_u16(addr.wrapping_add(2)) as i16;
            [l, r]
        }
        (SampleFormat::Adpcm, _) => [0, 0],
    }
}

/// Per-voice IIR filters: single-pole (`simple_filter`, `s1.15`) and biquad (`biquad_filter`, `s2.14`).
#[derive(Debug, Clone, Default)]
pub struct VoiceFilters {
    pub simple_enabled: bool,
    pub biquad_enabled: bool,
    /// `b0`, `-a1` in `s1.15` fixed-point.
    pub simple_b0: i16,
    pub simple_a1: i16,
    simple_y1: [f64; 2],
    /// `-a2`, `-a1`, `b2`, `b1`, `b0` in `s2.14` fixed-point.
    pub biquad_a2: i16,
    pub biquad_a1: i16,
    pub biquad_b2: i16,
    pub biquad_b1: i16,
    pub biquad_b0: i16,
    biquad_x1: [f64; 2],
    biquad_x2: [f64; 2],
    biquad_y1: [f64; 2],
    biquad_y2: [f64; 2],
}

impl VoiceFilters {
    pub fn reset_state(&mut self) {
        self.simple_y1 = [0.0; 2];
        self.biquad_x1 = [0.0; 2];
        self.biquad_x2 = [0.0; 2];
        self.biquad_y1 = [0.0; 2];
        self.biquad_y2 = [0.0; 2];
    }

    /// Filter one stereo sample `[L, R]` in `[-32768.0, 32767.0]`.
    pub fn process(&mut self, mut s: [f64; 2]) -> [f64; 2] {
        if self.simple_enabled {
            let b0 = f64::from(self.simple_b0) / 32768.0;
            let neg_a1 = f64::from(self.simple_a1) / 32768.0;
            for ch in 0..2 {
                let y = (b0 * s[ch] + neg_a1 * self.simple_y1[ch]).clamp(-32768.0, 32767.0);
                self.simple_y1[ch] = y;
                s[ch] = y;
            }
        }
        if self.biquad_enabled {
            let neg_a2 = f64::from(self.biquad_a2) / 16384.0;
            let neg_a1 = f64::from(self.biquad_a1) / 16384.0;
            let b2 = f64::from(self.biquad_b2) / 16384.0;
            let b1 = f64::from(self.biquad_b1) / 16384.0;
            let b0 = f64::from(self.biquad_b0) / 16384.0;
            for ch in 0..2 {
                let x0 = s[ch];
                let y = (b0 * x0
                    + b1 * self.biquad_x1[ch]
                    + b2 * self.biquad_x2[ch]
                    + neg_a1 * self.biquad_y1[ch]
                    + neg_a2 * self.biquad_y2[ch])
                    .clamp(-32768.0, 32767.0);
                self.biquad_x2[ch] = self.biquad_x1[ch];
                self.biquad_x1[ch] = x0;
                self.biquad_y2[ch] = self.biquad_y1[ch];
                self.biquad_y1[ch] = y;
                s[ch] = y;
            }
        }
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn adpcm_frame_decodes_predictor_and_scale() {
        let mut dec = AdpcmDecoder::default();
        // Predictor 1: c0 = 0.5 (1024), c1 = 0.0 (0).
        dec.coefs[2] = 1024;
        dec.coefs[3] = 0;
        // Header: predictor 1 (0x10), scale shift 4 (1 << 4 = 16).
        // First byte: hi nibble = +2 (0x2), lo nibble = -2 (0xE). Rest 0.
        let frame = [0x14, 0x2E, 0, 0, 0, 0, 0, 0];
        let out = dec.decode_frame(frame);
        // Sample 0: 2 * 16 + 0 = 32.
        // Sample 1: -2 * 16 + 0.5 * 32 = -32 + 16 = -16.
        // Sample 2: 0 + 0.5 * (-16) = -8.
        // Sample 3: 0 + 0.5 * (-8) = -4.
        assert_eq!(out[0], 32);
        assert_eq!(out[1], -16);
        assert_eq!(out[2], -8);
        assert_eq!(out[3], -4);
        assert_eq!(dec.yn1, out[13]);
        assert_eq!(dec.yn2, out[12]);
    }

    #[test]
    fn sample_format_parses_channels_and_encoding() {
        assert_eq!(SampleFormat::from_raw(0x01), (SampleFormat::Pcm8, false));
        assert_eq!(SampleFormat::from_raw(0x02), (SampleFormat::Pcm8, true));
        assert_eq!(SampleFormat::from_raw(0x05), (SampleFormat::Pcm16, false));
        assert_eq!(SampleFormat::from_raw(0x06), (SampleFormat::Pcm16, true));
        assert_eq!(SampleFormat::from_raw(0x09), (SampleFormat::Adpcm, false));
        // ADPCM is always mono even if channel bits say 2.
        assert_eq!(SampleFormat::from_raw(0x0A), (SampleFormat::Adpcm, false));
    }

    #[test]
    fn simple_filter_identity_passes_through() {
        let mut f = VoiceFilters {
            simple_enabled: true,
            simple_b0: 32767, // ~1.0
            simple_a1: 0,
            ..Default::default()
        };
        let out = f.process([1000.0, -2000.0]);
        assert!((out[0] - 1000.0).abs() < 0.1);
        assert!((out[1] + 2000.0).abs() < 0.1);
    }
}
