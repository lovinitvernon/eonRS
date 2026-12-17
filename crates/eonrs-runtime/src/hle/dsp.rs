//! `dsp::DSP`: the DSP sysmodule's interface, high-level emulated. No DSP firmware runs;
//! instead the HLE does what the audio firmware does from the title's point of view:
//!
//! - `LoadComponent` accepts the firmware and reports it loaded.
//! - Writing a state change to the audio pipe (pipe 2) turns the "DSP" on or off; the
//!   firmware answers on pipe 2 with the DSP addresses of its shared-memory structures
//!   and raises the pipe interrupt.
//! - While on, every audio frame (160 samples at 32728 Hz, ~4.9 ms of emulated time) it
//!   picks the newer of the two shared-memory regions the title fills, applies the source
//!   and master configurations the title marked dirty, decodes PCM8/PCM16/DSP-ADPCM samples
//!   for each active voice ([`Voice`]), applies interpolation and per-voice IIR filters,
//!   mixes all 24 voices with their gain matrices and master volume, writes every source
//!   status and the 160-sample stereo output buffer, forwards the frame to the live audio
//!   sink if attached, and signals the events the title registered for the audio pipe
//!   interrupt and the semaphore event.
//! - DSP RAM addresses convert to the title's view (`ConvertProcessAddressFromDspDram`).
//!
//! The shared memory layout below is the one the firmware's structure-address reply
//! describes (DSP word addresses, two regions of 0x10000 words).

use std::collections::{BTreeMap, VecDeque};

use super::dsp_codec::{read_pcm_sample, AdpcmDecoder, InterpMode, SampleFormat, VoiceFilters};
use super::{phys_to_virt, KObj, Os};
use crate::GuestMemory;

/// Where `ConvertProcessAddressFromDspDram` maps DSP data memory word 0: the title sees
/// DSP RAM at 0x1FF00000 and data memory starts 0x40000 bytes in; addresses are in
/// 16-bit words.
pub const DSP_DRAM_VADDR: u32 = 0x1FF4_0000;
/// The two shared-memory regions (DSP words 0x8000 and 0x18000).
pub const REGIONS: [u32; 2] = [0x1FF5_0000, 0x1FF7_0000];
pub const REGION_SIZE: u32 = 0x8000;

/// DSP word addresses of the firmware's shared structures, in the order the firmware
/// reports them on the audio pipe.
pub const STRUCT_ADDRESSES: [u16; 15] = [
    0xBFF0, // frame counter
    0x9E92, // source configurations
    0x8680, // source statuses
    0xA792, // ADPCM coefficients
    0x9430, // DSP configuration
    0x8400, // DSP status
    0x8540, // final samples
    0x9492, // intermediate mix samples
    0x8710, // compressor
    0x8410, // debug
    0xA912, 0xAA12, 0xAAD2, // unknown
    0xAC52, 0xAC5C, // surround filters
];

/// Byte offset of a structure inside its region.
pub const fn region_offset(dsp_word: u16) -> u32 {
    ((dsp_word as u32) << 1) + DSP_DRAM_VADDR - REGIONS[0]
}

pub const SOURCES: u32 = 24;
/// Output samples per audio frame (32728 Hz).
pub const SAMPLES_PER_FRAME: u32 = 160;
const SOURCE_CONFIG_SIZE: u32 = 0xC0;
const SOURCE_STATUS_SIZE: u32 = 0x0C;
const ADPCM_COEFS_SIZE: u32 = 0x20;
/// One frame of stereo 16-bit output samples.
const FINAL_SAMPLES_SIZE: u32 = 160 * 2 * 2;

/// Pipe interrupt type (`RegisterInterruptEvents` interrupt 2) and the audio pipe.
pub const INTERRUPT_PIPE: u32 = 2;
pub const PIPE_AUDIO: u32 = 2;

/// A buffer a voice plays: `length` in sample frames.
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct VoiceBuffer {
    pub paddr: u32,
    pub length: u32,
    pub id: u16,
    pub looping: bool,
    /// Start offset (embedded buffer with a play position).
    pub start: u32,
    pub adpcm_yn1: i16,
    pub adpcm_yn2: i16,
    pub adpcm_dirty: bool,
}

/// One of the 24 voices as the audio firmware keeps it between frames. Semantics follow
/// the firmware's documented behaviour as Azahar and libctru model it (facts only, no code
/// taken):
/// - https://github.com/azahar-emu/azahar/blob/master/src/audio_core/hle/source.cpp
/// - https://github.com/devkitPro/libctru/blob/master/libctru/source/ndsp/ndsp-channel.c
#[derive(Debug, Clone, Default)]
pub struct Voice {
    pub enabled: bool,
    pub sync: u16,
    pub rate: f32,
    pub format: SampleFormat,
    pub stereo: bool,
    pub interp: InterpMode,
    /// 3 mixes (main, aux 0, aux 1) × 4 channels (FL, FR, BL, BR).
    pub gain: [[f32; 4]; 3],
    pub adpcm: AdpcmDecoder,
    pub filters: VoiceFilters,
    /// Buffer being played and the position in it (sample frames, fractional).
    pub current: Option<VoiceBuffer>,
    pub position: f64,
    pub current_id: u16,
    pub last_id: u16,
    /// The embedded buffer waiting to start (it replaces the queue).
    pub embedded: Option<VoiceBuffer>,
    pub queue: [Option<VoiceBuffer>; 4],
    pub queue_next: usize,
    /// `current_buffer_id_dirty` for the next status (a queued buffer started, or the
    /// queue ran dry).
    pub buffer_update: bool,
}

/// Configuration dirty bits (`SourceConfiguration::Configuration::dirty_raw`).
mod dirty {
    pub const ADPCM_COEFFICIENTS: u32 = 1 << 2;
    pub const PARTIAL_EMBEDDED_BUFFER: u32 = 1 << 3;
    pub const PARTIAL_RESET: u32 = 1 << 4;
    pub const ENABLE: u32 = 1 << 16;
    pub const INTERPOLATION_MODE: u32 = 1 << 17;
    pub const RATE_MULTIPLIER: u32 = 1 << 18;
    pub const BUFFER_QUEUE: u32 = 1 << 19;
    pub const FORMAT: u32 = 1 << 20;
    pub const PLAY_POSITION: u32 = 1 << 21;
    pub const FILTER_ENABLE: u32 = 1 << 22;
    pub const SIMPLE_FILTER: u32 = 1 << 23;
    pub const BIQUAD_FILTER: u32 = 1 << 24;
    pub const GAIN_0: u32 = 1 << 25;
    pub const GAIN_1: u32 = 1 << 26;
    pub const GAIN_2: u32 = 1 << 27;
    pub const SYNC_COUNT: u32 = 1 << 28;
    pub const RESET: u32 = 1 << 29;
    pub const EMBEDDED_BUFFER: u32 = 1 << 30;
}

/// Master DSP configuration dirty bits (`DspConfiguration::dirty_raw`).
mod dsp_dirty {
    pub const AUX_BUS_ENABLE_0: u32 = 1 << 8;
    pub const AUX_BUS_ENABLE_1: u32 = 1 << 9;
    pub const MASTER_VOLUME: u32 = 1 << 16;
    pub const AUX_RETURN_VOLUME_0: u32 = 1 << 24;
    pub const AUX_RETURN_VOLUME_1: u32 = 1 << 25;
    pub const OUTPUT_MODE: u32 = 1 << 26;
}

/// A `u32_dsp`: two little-endian halves, the high half first.
fn read_u32_dsp(mem: &GuestMemory, a: u32) -> u32 {
    (u32::from(mem.read_u16(a)) << 16) | u32::from(mem.read_u16(a + 2))
}

fn write_u32_dsp(mem: &mut GuestMemory, a: u32, v: u32) {
    mem.write_u16(a, (v >> 16) as u16);
    mem.write_u16(a + 2, v as u16);
}

fn finite_or(v: f32, fallback: f32) -> f32 {
    if v.is_finite() { v } else { fallback }
}

impl Voice {
    /// Apply the configuration entry at `cfg` if the title marked it dirty, then clear it.
    fn apply_config(&mut self, mem: &mut GuestMemory, cfg: u32, adpcm_coefs_addr: u32) {
        let d = mem.read_u32(cfg);
        if d == 0 {
            return;
        }
        if d & dirty::RESET != 0 {
            self.enabled = false;
            self.rate = 1.0;
            self.format = SampleFormat::Pcm16;
            self.stereo = false;
            self.interp = InterpMode::Polyphase;
            self.gain = [[0.0; 4]; 3];
            self.current_id = 0;
            self.last_id = 0;
            self.current = None;
            self.embedded = None;
            self.queue = [None; 4];
            self.queue_next = 0;
            self.filters = VoiceFilters::default();
            self.adpcm.reset_buffer(true, 0, 0);
        }
        if d & dirty::PARTIAL_RESET != 0 {
            self.queue = [None; 4];
            self.queue_next = 0;
        }
        if d & dirty::ADPCM_COEFFICIENTS != 0 {
            for k in 0..16u32 {
                self.adpcm.coefs[k as usize] = mem.read_u16(adpcm_coefs_addr + k * 2) as i16;
            }
        }
        if d & dirty::GAIN_0 != 0 {
            for c in 0..4u32 {
                self.gain[0][c as usize] = finite_or(f32::from_bits(mem.read_u32(cfg + 0x04 + c * 4)), 0.0);
            }
        }
        if d & dirty::GAIN_1 != 0 {
            for c in 0..4u32 {
                self.gain[1][c as usize] = finite_or(f32::from_bits(mem.read_u32(cfg + 0x14 + c * 4)), 0.0);
            }
        }
        if d & dirty::GAIN_2 != 0 {
            for c in 0..4u32 {
                self.gain[2][c as usize] = finite_or(f32::from_bits(mem.read_u32(cfg + 0x24 + c * 4)), 0.0);
            }
        }
        if d & dirty::INTERPOLATION_MODE != 0 {
            self.interp = InterpMode::from_raw(mem.read_u8(cfg + 0x38));
        }
        if d & dirty::FILTER_ENABLE != 0 {
            let bits = mem.read_u16(cfg + 0x3A);
            self.filters.simple_enabled = bits & 1 != 0;
            self.filters.biquad_enabled = bits & 2 != 0;
        }
        if d & dirty::SIMPLE_FILTER != 0 {
            self.filters.simple_b0 = mem.read_u16(cfg + 0x3C) as i16;
            self.filters.simple_a1 = mem.read_u16(cfg + 0x3E) as i16;
        }
        if d & dirty::BIQUAD_FILTER != 0 {
            self.filters.biquad_a2 = mem.read_u16(cfg + 0x40) as i16;
            self.filters.biquad_a1 = mem.read_u16(cfg + 0x42) as i16;
            self.filters.biquad_b2 = mem.read_u16(cfg + 0x44) as i16;
            self.filters.biquad_b1 = mem.read_u16(cfg + 0x46) as i16;
            self.filters.biquad_b0 = mem.read_u16(cfg + 0x48) as i16;
        }
        if d & dirty::ENABLE != 0 {
            self.enabled = mem.read_u8(cfg + 0xA0) != 0;
        }
        if d & dirty::SYNC_COUNT != 0 {
            self.sync = mem.read_u16(cfg + 0xA2);
        }
        if d & dirty::RATE_MULTIPLIER != 0 {
            let r = f32::from_bits(mem.read_u32(cfg + 0x34));
            self.rate = if r > 0.0 && r.is_finite() { r } else { 1.0 };
        }
        if d & (dirty::FORMAT | dirty::EMBEDDED_BUFFER) != 0 {
            let (fmt, stereo) = SampleFormat::from_raw(mem.read_u16(cfg + 0xB4));
            self.format = fmt;
            self.stereo = stereo;
        }
        let play_position = (d & dirty::PLAY_POSITION != 0).then(|| read_u32_dsp(mem, cfg + 0xA4));
        let flags2 = mem.read_u16(cfg + 0xBC);
        let embedded = VoiceBuffer {
            paddr: read_u32_dsp(mem, cfg + 0xAC),
            length: read_u32_dsp(mem, cfg + 0xB0),
            id: mem.read_u16(cfg + 0xBE),
            looping: flags2 & 2 != 0,
            start: play_position.unwrap_or(0),
            adpcm_yn1: mem.read_u16(cfg + 0xB8) as i16,
            adpcm_yn2: mem.read_u16(cfg + 0xBA) as i16,
            adpcm_dirty: flags2 & 1 != 0,
        };
        if d & dirty::PARTIAL_EMBEDDED_BUFFER != 0 && embedded.id == self.current_id {
            if let Some(c) = &mut self.current {
                c.length = embedded.length.max(1);
                c.looping = embedded.looping;
            }
        }
        if d & dirty::EMBEDDED_BUFFER != 0 && (embedded.length as i32) >= 0 {
            self.embedded = Some(embedded);
            self.queue = [None; 4];
        }
        if d & dirty::BUFFER_QUEUE != 0 {
            let mask = mem.read_u16(cfg + 0x4A);
            for i in 0..4u32 {
                if mask & (1 << i) == 0 {
                    continue;
                }
                let b = cfg + 0x4C + 0x14 * i;
                let length = read_u32_dsp(mem, b + 4);
                if (length as i32) < 0 {
                    continue;
                }
                self.queue[i as usize] = Some(VoiceBuffer {
                    paddr: read_u32_dsp(mem, b),
                    length,
                    id: mem.read_u16(b + 0x10),
                    looping: mem.read_u8(b + 0xF) != 0,
                    start: 0,
                    adpcm_yn1: mem.read_u16(b + 0xA) as i16,
                    adpcm_yn2: mem.read_u16(b + 0xC) as i16,
                    adpcm_dirty: mem.read_u8(b + 0xE) != 0,
                });
            }
            mem.write_u16(cfg + 0x4A, 0);
        }
        mem.write_u32(cfg, 0);
    }

    /// Start the next buffer: the embedded one if pending, else the queued buffer with the
    /// smallest wrapping `buffer_id` after `current_id` (matching the DSP firmware's
    /// `buffer_id`-ordered queue).
    fn dequeue(&mut self) -> bool {
        let next = if let Some(e) = self.embedded.take() {
            Some((e, false))
        } else {
            let base = self.current_id;
            let best = (0..4)
                .filter_map(|i| self.queue[i].map(|b| (i, b.id.wrapping_sub(base))))
                .min_by_key(|&(_, dist)| dist)
                .map(|(i, _)| i);
            best.map(|i| {
                self.queue_next = (i + 1) % 4;
                (self.queue[i].take().expect("filled"), true)
            })
        };
        let Some((b, from_queue)) = next else { return false };
        self.position = f64::from(b.start);
        self.current_id = b.id;
        self.current = Some(b);
        self.buffer_update |= from_queue;
        self.adpcm.reset_buffer(b.adpcm_dirty, b.adpcm_yn1, b.adpcm_yn2);
        true
    }

    fn finished(&self) -> bool {
        self.current.is_none_or(|c| self.position >= f64::from(c.length))
    }

    /// Read one stereo sample `[L, R]` at integer frame index `idx` from buffer `c`.
    fn sample_at(&mut self, mem: &mut GuestMemory, linear_base: u32, c: VoiceBuffer, idx: u32) -> [i16; 2] {
        let Some(vaddr) = phys_to_virt(linear_base, c.paddr) else {
            return [0, 0];
        };
        match self.format {
            SampleFormat::Adpcm => {
                let s = self.adpcm.sample_at(mem, vaddr, idx);
                [s, s]
            }
            SampleFormat::Pcm8 | SampleFormat::Pcm16 => read_pcm_sample(mem, vaddr, self.format, self.stereo, idx),
        }
    }

    /// One audio frame of `samples` output samples, decoded and mixed into `mixes[0..3]`.
    fn play_frame(
        &mut self,
        mem: &mut GuestMemory,
        linear_base: u32,
        samples: u32,
        mixes: &mut [[[f32; 2]; SAMPLES_PER_FRAME as usize]; 3],
    ) {
        if !self.enabled {
            return;
        }
        let looping = self.current.is_some_and(|c| c.looping);
        if self.embedded.is_some() {
            // A newly submitted embedded buffer starts on this frame (1-frame startup latency).
            self.dequeue();
            return;
        }
        if self.finished() && !looping && !self.dequeue() {
            self.enabled = false;
            self.buffer_update = true;
            self.last_id = self.current_id;
            self.current_id = 0;
            self.current = None;
            return;
        }
        let step = f64::from(if self.rate > 0.0 { self.rate } else { 1.0 });
        let mix_gains: [[f32; 2]; 3] = [
            [self.gain[0][0] + self.gain[0][2], self.gain[0][1] + self.gain[0][3]],
            [self.gain[1][0] + self.gain[1][2], self.gain[1][1] + self.gain[1][3]],
            [self.gain[2][0] + self.gain[2][2], self.gain[2][1] + self.gain[2][3]],
        ];
        let any_gain = mix_gains.iter().any(|g| g[0] != 0.0 || g[1] != 0.0);

        for out_idx in 0..samples as usize {
            // Advance past finished buffers before sampling.
            let c = loop {
                let Some(c) = self.current else { return };
                if self.position < f64::from(c.length) {
                    break c;
                }
                if c.looping {
                    if c.length == 0 {
                        return;
                    }
                    self.position -= f64::from(c.length);
                    self.adpcm.reset_buffer(c.adpcm_dirty, c.adpcm_yn1, c.adpcm_yn2);
                    continue;
                }
                if !self.dequeue() {
                    // Clamp to buffer end so status reports exact length, matching timing contract.
                    self.position = f64::from(c.length);
                    return;
                }
            };

            if any_gain {
                let i0 = self.position as u32;
                let s0 = self.sample_at(mem, linear_base, c, i0);
                let interp = match self.interp {
                    InterpMode::None => [f64::from(s0[0]), f64::from(s0[1])],
                    InterpMode::Linear | InterpMode::Polyphase => {
                        let frac = self.position - f64::from(i0);
                        if frac > 0.0 && i0 + 1 < c.length {
                            let s1 = self.sample_at(mem, linear_base, c, i0 + 1);
                            [
                                f64::from(s0[0]) + (f64::from(s1[0]) - f64::from(s0[0])) * frac,
                                f64::from(s0[1]) + (f64::from(s1[1]) - f64::from(s0[1])) * frac,
                            ]
                        } else {
                            [f64::from(s0[0]), f64::from(s0[1])]
                        }
                    }
                };
                let filtered = self.filters.process(interp);
                let (l, r) = (filtered[0] as f32, filtered[1] as f32);
                for m in 0..3 {
                    let g = mix_gains[m];
                    if g[0] != 0.0 || g[1] != 0.0 {
                        mixes[m][out_idx][0] += l * g[0];
                        mixes[m][out_idx][1] += r * g[1];
                    }
                }
            }

            let left = f64::from(c.length) - self.position;
            if step <= left {
                self.position += step;
            } else {
                // Step crossed the end of `c`; advance remaining fraction into next buffer/loop.
                let mut rem = step - left;
                self.position = f64::from(c.length);
                while rem > 0.0 {
                    let Some(cur) = self.current else { break };
                    if cur.looping {
                        if cur.length == 0 {
                            break;
                        }
                        self.position = 0.0;
                        self.adpcm.reset_buffer(cur.adpcm_dirty, cur.adpcm_yn1, cur.adpcm_yn2);
                        let take = f64::from(cur.length).min(rem);
                        self.position += take;
                        rem -= take;
                    } else if self.dequeue() {
                        let Some(next) = self.current else { break };
                        let avail = (f64::from(next.length) - self.position).max(0.0);
                        let take = avail.min(rem);
                        self.position += take;
                        rem -= take;
                    } else {
                        break;
                    }
                }
            }
        }
    }

    /// `SourceStatus::Status` (12 bytes) at `st`.
    fn write_status(&mut self, mem: &mut GuestMemory, st: u32) {
        mem.write_u8(st, u8::from(self.enabled));
        mem.write_u8(st + 1, u8::from(std::mem::take(&mut self.buffer_update)));
        mem.write_u16(st + 2, self.sync);
        write_u32_dsp(mem, st + 4, self.position as u32);
        mem.write_u16(st + 8, self.current_id);
        mem.write_u16(st + 10, self.last_id);
    }
}

/// `dsp::DSP` state.
#[derive(Debug, Default)]
pub struct Dsp {
    pub component_loaded: bool,
    /// The audio firmware is on (initialised through the audio pipe and not asleep).
    pub running: bool,
    /// Events by `(interrupt, channel)`.
    pub interrupt_events: BTreeMap<(u32, u32), u32>,
    pub semaphore_event: Option<u32>,
    pub semaphore: u16,
    pub semaphore_mask: u16,
    /// DSP-to-ARM pipe contents, by channel.
    pub pipes: BTreeMap<u32, VecDeque<u8>>,
    /// Audio frames processed and source configurations acknowledged.
    pub frames: u64,
    pub address_conversions: u64,
    /// Region (0/1) processed last.
    pub last_region: Option<usize>,
    /// The 24 voices.
    pub voices: Vec<Voice>,
    /// Master output volume (`DspConfiguration::master_volume`, default 1.0).
    pub master_volume: f32,
    /// Aux return volumes (`DspConfiguration::aux_return_volume[0..2]`).
    pub aux_return_volume: [f32; 2],
    /// Aux bus enables (`DspConfiguration::aux_bus_enable[0..2]`).
    pub aux_bus_enable: [bool; 2],
    /// Output mode (`0` = Mono, `1` = Stereo, `2` = Surround).
    pub output_mode: u16,
}

impl Dsp {
    fn reset_master(&mut self) {
        self.master_volume = 1.0;
        self.aux_return_volume = [0.0, 0.0];
        self.aux_bus_enable = [false, false];
        self.output_mode = 1;
    }

    fn apply_master_config(&mut self, mem: &mut GuestMemory, cfg: u32) {
        let flags = mem.read_u32(cfg);
        if flags == 0 {
            return;
        }
        if flags & dsp_dirty::MASTER_VOLUME != 0 {
            self.master_volume = finite_or(f32::from_bits(mem.read_u32(cfg + 0x04)), 1.0);
        }
        if flags & dsp_dirty::AUX_RETURN_VOLUME_0 != 0 {
            self.aux_return_volume[0] = finite_or(f32::from_bits(mem.read_u32(cfg + 0x08)), 0.0);
        }
        if flags & dsp_dirty::AUX_RETURN_VOLUME_1 != 0 {
            self.aux_return_volume[1] = finite_or(f32::from_bits(mem.read_u32(cfg + 0x0C)), 0.0);
        }
        if flags & dsp_dirty::OUTPUT_MODE != 0 {
            self.output_mode = mem.read_u16(cfg + 0x16);
        }
        if flags & dsp_dirty::AUX_BUS_ENABLE_0 != 0 {
            self.aux_bus_enable[0] = mem.read_u16(cfg + 0x28) != 0;
        }
        if flags & dsp_dirty::AUX_BUS_ENABLE_1 != 0 {
            self.aux_bus_enable[1] = mem.read_u16(cfg + 0x2A) != 0;
        }
        mem.write_u32(cfg, 0);
    }
    /// Whether the DSP (rather than the title) signals event `h`.
    pub fn signals(&self, h: u32) -> bool {
        self.semaphore_event == Some(h) || self.interrupt_events.values().any(|&e| e == h)
    }

    fn push_u16(&mut self, channel: u32, v: u16) {
        self.pipes.entry(channel).or_default().extend(v.to_le_bytes());
    }

    pub fn readable(&self, channel: u32) -> u32 {
        self.pipes.get(&channel).map_or(0, |p| p.len() as u32)
    }

    pub fn read_pipe(&mut self, channel: u32, size: u32) -> Vec<u8> {
        let Some(p) = self.pipes.get_mut(&channel) else { return Vec::new() };
        let n = (size as usize).min(p.len());
        p.drain(..n).collect()
    }
}

/// `u16` frame counter of a region.
fn frame_counter(mem: &GuestMemory, region: u32) -> u16 {
    mem.read_u16(region + region_offset(STRUCT_ADDRESSES[0]))
}

/// The region the title wrote last: the one with the newer frame counter (wrapping).
pub fn current_region(mem: &GuestMemory) -> usize {
    let (a, b) = (frame_counter(mem, REGIONS[0]), frame_counter(mem, REGIONS[1]));
    if a == 0xFFFF && b == 0 {
        1
    } else if b == 0xFFFF && a == 0 {
        0
    } else if b > a {
        1
    } else {
        0
    }
}

impl Os {
    fn dsp_signal(&mut self, h: u32) {
        if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&h) {
            *signaled = true;
        }
    }

    fn dsp_signal_pipe(&mut self, channel: u32) {
        if let Some(&ev) = self.dsp.interrupt_events.get(&(INTERRUPT_PIPE, channel)) {
            self.dsp_signal(ev);
        }
    }

    /// The audio firmware's reply to a state change on the audio pipe.
    fn dsp_audio_state_change(&mut self, state: u32) {
        match state {
            0 => {
                // Initialise: the firmware starts with every voice idle.
                self.dsp.running = true;
                self.dsp.reset_master();
                self.dsp.voices = vec![Voice { rate: 1.0, ..Default::default() }; SOURCES as usize];
            }
            2 => self.dsp.running = true,   // wake up
            _ => self.dsp.running = false, // shut down / sleep
        }
        self.dsp.push_u16(PIPE_AUDIO, STRUCT_ADDRESSES.len() as u16);
        for a in STRUCT_ADDRESSES {
            self.dsp.push_u16(PIPE_AUDIO, a);
        }
        self.dsp_signal_pipe(PIPE_AUDIO);
        // The firmware's next frame starts one frame period from now.
        self.next_audio_frame = self.tick + super::TICKS_PER_AUDIO_FRAME;
    }

    /// One audio frame of the audio firmware: decode all active voices, mix, write back
    /// statuses and output samples, forward to the live audio sink, and signal events.
    pub fn dsp_audio_frame(&mut self, mem: &mut GuestMemory) {
        if !self.dsp.running || !REGIONS.iter().all(|&r| mem.pages().is_range_mapped(r, REGION_SIZE)) {
            return;
        }
        let ri = current_region(mem);
        let region = REGIONS[ri];
        let configs = region + region_offset(STRUCT_ADDRESSES[1]);
        let statuses = region + region_offset(STRUCT_ADDRESSES[2]);
        let adpcm_coefs = region + region_offset(STRUCT_ADDRESSES[3]);
        let dsp_cfg = region + region_offset(STRUCT_ADDRESSES[4]);
        if self.dsp.voices.len() != SOURCES as usize {
            self.dsp.reset_master();
            self.dsp.voices = vec![Voice { rate: 1.0, ..Default::default() }; SOURCES as usize];
        }
        self.dsp.apply_master_config(mem, dsp_cfg);

        let mut mixes = [[[0.0f32; 2]; SAMPLES_PER_FRAME as usize]; 3];
        let linear_base = self.linear_base;
        for i in 0..SOURCES {
            let v = &mut self.dsp.voices[i as usize];
            v.apply_config(mem, configs + i * SOURCE_CONFIG_SIZE, adpcm_coefs + i * ADPCM_COEFS_SIZE);
            v.play_frame(mem, linear_base, SAMPLES_PER_FRAME, &mut mixes);
            v.write_status(mem, statuses + i * SOURCE_STATUS_SIZE);
        }

        let master = self.dsp.master_volume;
        let aux0 = if self.dsp.aux_bus_enable[0] { self.dsp.aux_return_volume[0] } else { 0.0 };
        let aux1 = if self.dsp.aux_bus_enable[1] { self.dsp.aux_return_volume[1] } else { 0.0 };
        let mono_out = self.dsp.output_mode == 0;

        let mut final_samples = [[0i16; 2]; SAMPLES_PER_FRAME as usize];
        let mut raw_bytes = [0u8; FINAL_SAMPLES_SIZE as usize];
        for s in 0..SAMPLES_PER_FRAME as usize {
            let mut l = (mixes[0][s][0] + mixes[1][s][0] * aux0 + mixes[2][s][0] * aux1) * master;
            let mut r = (mixes[0][s][1] + mixes[1][s][1] * aux0 + mixes[2][s][1] * aux1) * master;
            if mono_out {
                let m = (l + r) * 0.5;
                l = m;
                r = m;
            }
            let li = l.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            let ri = r.round().clamp(f32::from(i16::MIN), f32::from(i16::MAX)) as i16;
            final_samples[s] = [li, ri];
            let off = s * 4;
            raw_bytes[off..off + 2].copy_from_slice(&li.to_le_bytes());
            raw_bytes[off + 2..off + 4].copy_from_slice(&ri.to_le_bytes());
        }

        let samples = region + region_offset(STRUCT_ADDRESSES[6]);
        mem.write_bytes(samples, &raw_bytes);
        if let Some(live) = &mut self.live {
            live.audio(&final_samples);
        }
        self.dsp.frames += 1;
        self.dsp.last_region = Some(ri);
        self.dsp_signal_pipe(PIPE_AUDIO);
        if let Some(ev) = self.dsp.semaphore_event {
            self.dsp_signal(ev);
        }
    }

    /// `dsp::DSP` command `cmd` with request words `words` (index 0 = header; index 0x41 =
    /// the caller's static buffer 0 address). Returns the status and the reply's normal
    /// and translate words; `note` describes the call.
    pub(super) fn dsp_call(&mut self, cmd: u32, words: &[u32], mem: &mut GuestMemory, note: &mut String) -> (super::CallStatus, Vec<u32>, Vec<u32>) {
        use super::CallStatus::{Handled, Unimplemented};
        let w = |i: u32| words.get(i as usize).copied().unwrap_or(0);
        let mut out = (Vec::new(), Vec::new());
        let mut reply = |n: &[u32], t: &[u32]| out = (n.to_vec(), t.to_vec());
        let status = match cmd {
            // RecvData(register): 0 while the firmware runs, 1 once it is off/asleep.
            0x01 => {
                reply(&[0, u32::from(!self.dsp.running)], &[]);
                Handled
            }
            0x02 | 0x04 => {
                reply(&[0, 1], &[]); // RecvDataIsReady / SendDataIsEmpty
                Handled
            }
            0x07 => {
                self.dsp.semaphore = w(1) as u16;
                *note = format!("semaphore 0x{:04X}", w(1) as u16);
                reply(&[0], &[]);
                Handled
            }
            0x0C => {
                let addr = w(1);
                let converted = (addr << 1).wrapping_add(DSP_DRAM_VADDR);
                self.dsp.address_conversions += 1;
                *note = format!("DSP 0x{addr:04X} -> 0x{converted:08X}");
                reply(&[0, converted], &[]);
                Handled
            }
            0x0D => {
                // WriteProcessPipe(channel, size, buffer descriptor, buffer)
                let (channel, size, ptr) = (w(1), w(2), w(4));
                let mut data = vec![0u8; size.min(0x1000) as usize];
                mem.read_bytes(ptr, &mut data);
                *note = format!("pipe {channel} <- {data:02X?}");
                if channel == PIPE_AUDIO && data.len() == 4 {
                    self.dsp_audio_state_change(u32::from_le_bytes(data[..4].try_into().unwrap()));
                }
                reply(&[0], &[]);
                Handled
            }
            0x0E | 0x10 => {
                // ReadPipe / ReadPipeIfPossible(channel, peer, size) -> static buffer 0
                let (channel, size) = (w(1), w(3) & 0xFFFF);
                let data = self.dsp.read_pipe(channel, size);
                let dst = w(0x41); // receiving static buffer 0 address (TLS+0x184)
                mem.write_bytes(dst, &data);
                let n = data.len() as u32;
                *note = format!("pipe {channel} -> {n} byte(s) {data:02X?}");
                let desc = (n << 14) | 2;
                if cmd == 0x10 {
                    reply(&[0, n], &[desc, dst]);
                } else {
                    reply(&[0], &[desc, dst]);
                }
                Handled
            }
            0x0F => {
                reply(&[0, self.dsp.readable(w(1))], &[]);
                Handled
            }
            0x11 => {
                // LoadComponent(size, prog mask, data mask, mapped buffer)
                self.dsp.component_loaded = true;
                *note = format!("component 0x{:X} bytes", w(1));
                reply(&[0, 1], &[w(4), w(5)]);
                Handled
            }
            0x12 => {
                self.dsp.component_loaded = false;
                self.dsp.running = false;
                reply(&[0], &[]);
                Handled
            }
            0x03 | 0x13 | 0x14 | 0x1A..=0x1E | 0x20 => {
                reply(&[0], &[]);
                Handled
            }
            0x15 => {
                // RegisterInterruptEvents(interrupt, channel, copy handle, event); event 0
                // unregisters.
                let (interrupt, channel, ev) = (w(1), w(2), w(4));
                if ev == 0 {
                    self.dsp.interrupt_events.remove(&(interrupt, channel));
                } else {
                    self.dsp.interrupt_events.insert((interrupt, channel), ev);
                    if let Some(KObj::Event { name, .. }) = self.handles.get_mut(&ev) {
                        *name = format!("dsp interrupt {interrupt}/{channel}");
                    }
                }
                *note = format!("interrupt {interrupt} channel {channel} -> 0x{ev:X}");
                reply(&[0], &[]);
                Handled
            }
            0x16 => {
                let h = match self.dsp.semaphore_event {
                    Some(h) => h,
                    None => {
                        let h = self.new_handle(KObj::Event { signaled: false, oneshot: true, name: "dsp semaphore".into() });
                        self.dsp.semaphore_event = Some(h);
                        h
                    }
                };
                *note = format!("0x{h:X}");
                reply(&[0], &[0, h]);
                Handled
            }
            0x17 => {
                self.dsp.semaphore_mask = w(1) as u16;
                reply(&[0], &[]);
                Handled
            }
            0x1F | 0x21 => {
                reply(&[0, 0], &[]); // headphones out / DSP not occupied
                Handled
            }
            _ => {
                reply(&[0], &[]);
                Unimplemented
            }
        };
        (status, out.0, out.1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CFG: u32 = 0x1000_0000;
    const ST: u32 = 0x1000_0100;
    const COEFS: u32 = 0x1000_0200;

    fn mem() -> GuestMemory {
        let mut m = GuestMemory::new_paged();
        m.pages().map_new(0x1000_0000, 0x1000);
        m.pages().map_new(super::super::LINEAR_BASE, 0x4000);
        m
    }

    /// Enable with an embedded buffer of `len` samples (id 1), rate 1, sync 9.
    fn start(m: &mut GuestMemory, len: u32, looping: bool) {
        m.write_u8(CFG + 0xA0, 1);
        m.write_u16(CFG + 0xA2, 9);
        m.write_u32(CFG + 0x34, 1.0f32.to_bits());
        write_u32_dsp(m, CFG + 0xB0, len);
        m.write_u16(CFG + 0xBC, if looping { 2 } else { 0 });
        m.write_u16(CFG + 0xBE, 1);
        m.write_u32(CFG, dirty::ENABLE | dirty::SYNC_COUNT | dirty::RATE_MULTIPLIER | dirty::EMBEDDED_BUFFER);
    }

    fn frame(v: &mut Voice, m: &mut GuestMemory) -> (u8, u8, u16, u32, u16, u16) {
        let mut mixes = [[[0.0f32; 2]; SAMPLES_PER_FRAME as usize]; 3];
        v.apply_config(m, CFG, COEFS);
        v.play_frame(m, super::super::LINEAR_BASE, SAMPLES_PER_FRAME, &mut mixes);
        v.write_status(m, ST);
        (m.read_u8(ST), m.read_u8(ST + 1), m.read_u16(ST + 2), read_u32_dsp(m, ST + 4), m.read_u16(ST + 8), m.read_u16(ST + 10))
    }

    #[test]
    fn a_one_shot_buffer_plays_out_and_the_voice_stops() {
        let mut m = mem();
        let mut v = Voice::default();
        start(&mut m, 320, false);
        // Frame 1 starts the buffer (silent), 2 and 3 play 160 samples each, 4 finds the
        // queue empty: the voice disables itself and reports the finished buffer.
        assert_eq!(frame(&mut v, &mut m), (1, 0, 9, 0, 1, 0));
        assert_eq!(m.read_u32(CFG), 0, "dirty bits consumed");
        assert_eq!(frame(&mut v, &mut m), (1, 0, 9, 160, 1, 0));
        assert_eq!(frame(&mut v, &mut m), (1, 0, 9, 320, 1, 0));
        assert_eq!(frame(&mut v, &mut m), (0, 1, 9, 320, 0, 1));
        assert_eq!(frame(&mut v, &mut m).1, 0, "buffer-changed flag lasts one status");
    }

    #[test]
    fn queued_buffers_follow_the_embedded_one_and_looping_never_ends() {
        let mut m = mem();
        let mut v = Voice::default();
        start(&mut m, 160, false);
        frame(&mut v, &mut m);
        // Queue slot 0: buffer 2, 200 samples, while buffer 1 plays.
        write_u32_dsp(&mut m, CFG + 0x4C + 4, 200);
        m.write_u16(CFG + 0x4C + 0x10, 2);
        m.write_u16(CFG + 0x4A, 1);
        m.write_u32(CFG, dirty::BUFFER_QUEUE);
        assert_eq!(frame(&mut v, &mut m), (1, 0, 9, 160, 1, 0));
        // Buffer 1 ended on a frame boundary: buffer 2 dequeues seamlessly on the next
        // frame (buffer-changed flag set, plays 160 samples immediately), then its last 40
        // samples, and the voice stops a frame later.
        assert_eq!(frame(&mut v, &mut m), (1, 1, 9, 160, 2, 0));
        assert_eq!(frame(&mut v, &mut m), (1, 0, 9, 200, 2, 0));
        assert_eq!(frame(&mut v, &mut m), (0, 1, 9, 200, 0, 2));

        // Out-of-order queue slots still dequeue in ascending buffer_id order.
        let mut v = Voice::default();
        start(&mut m, 160, false);
        frame(&mut v, &mut m);
        // Slot 0 gets id 4, slot 2 gets id 2, slot 3 gets id 3.
        for (slot, id) in [(0u32, 4u16), (2, 2), (3, 3)] {
            let b = CFG + 0x4C + 0x14 * slot;
            write_u32_dsp(&mut m, b + 4, 160);
            m.write_u16(b + 0x10, id);
        }
        m.write_u16(CFG + 0x4A, (1 << 0) | (1 << 2) | (1 << 3));
        m.write_u32(CFG, dirty::BUFFER_QUEUE);
        assert_eq!(frame(&mut v, &mut m).4, 1);
        assert_eq!(frame(&mut v, &mut m).4, 2);
        assert_eq!(frame(&mut v, &mut m).4, 3);
        assert_eq!(frame(&mut v, &mut m).4, 4);

        let mut v = Voice::default();
        start(&mut m, 100, true);
        for _ in 0..50 {
            assert_eq!(frame(&mut v, &mut m).0, 1, "a looping buffer keeps the voice on");
        }
    }

    #[test]
    fn rate_scales_the_advance_and_reset_stops_the_voice() {
        let mut m = mem();
        let mut v = Voice::default();
        start(&mut m, 10_000, false);
        m.write_u32(CFG + 0x34, 0.5f32.to_bits());
        frame(&mut v, &mut m);
        assert_eq!(frame(&mut v, &mut m).3, 80);
        m.write_u32(CFG, dirty::RESET);
        let s = frame(&mut v, &mut m);
        assert_eq!((s.0, s.4, s.5), (0, 0, 0));
    }

    #[test]
    fn pcm16_stereo_decodes_and_applies_gains() {
        let mut m = mem();
        let buf_vaddr = super::super::LINEAR_BASE + 0x100;
        let buf_paddr = super::super::FCRAM_PADDR + 0x100;
        for i in 0..SAMPLES_PER_FRAME {
            let l = (i as i16) * 100;
            let r = -(i as i16) * 50;
            m.write_u16(buf_vaddr + i * 4, l as u16);
            m.write_u16(buf_vaddr + i * 4 + 2, r as u16);
        }

        let mut v = Voice::default();
        start(&mut m, SAMPLES_PER_FRAME, false);
        write_u32_dsp(&mut m, CFG + 0xAC, buf_paddr);
        // Stereo PCM16: channels=2, encoding=1 -> 2 | (1 << 2) = 6.
        m.write_u16(CFG + 0xB4, 0x0006);
        // Main mix gain: L=0.5, R=0.25, rear=0.
        m.write_u32(CFG + 0x04, 0.5f32.to_bits());
        m.write_u32(CFG + 0x08, 0.25f32.to_bits());
        m.write_u32(CFG, dirty::ENABLE | dirty::RATE_MULTIPLIER | dirty::EMBEDDED_BUFFER | dirty::GAIN_0);

        // Frame 1 starts the buffer (silent).
        let mut mixes = [[[0.0f32; 2]; SAMPLES_PER_FRAME as usize]; 3];
        v.apply_config(&mut m, CFG, COEFS);
        v.play_frame(&mut m, super::super::LINEAR_BASE, SAMPLES_PER_FRAME, &mut mixes);
        assert_eq!(mixes[0][0], [0.0, 0.0]);

        // Frame 2 plays all 160 samples.
        v.play_frame(&mut m, super::super::LINEAR_BASE, SAMPLES_PER_FRAME, &mut mixes);
        assert!((mixes[0][10][0] - 500.0).abs() < 0.01);
        assert!((mixes[0][10][1] + 125.0).abs() < 0.01);
        assert!((mixes[0][159][0] - 7950.0).abs() < 0.01);
    }

    #[test]
    fn adpcm_voice_decodes_and_mixes() {
        let mut m = mem();
        let buf_vaddr = super::super::LINEAR_BASE + 0x200;
        let buf_paddr = super::super::FCRAM_PADDR + 0x200;
        // Predictor 0: c0 = 0, c1 = 0. Header: pred 0, scale shift 8 (256).
        // Nibbles: +1, -1, +2, -2, ...
        let adpcm_frame = [0x08u8, 0x1F, 0x2E, 0x00, 0x00, 0x00, 0x00, 0x00];
        for f in 0..12u32 {
            m.write_bytes(buf_vaddr + f * 8, &adpcm_frame);
        }

        let mut v = Voice::default();
        start(&mut m, 160, false);
        write_u32_dsp(&mut m, CFG + 0xAC, buf_paddr);
        // Mono ADPCM: channels=1, encoding=2 -> 1 | (2 << 2) = 9.
        m.write_u16(CFG + 0xB4, 0x0009);
        m.write_u32(CFG + 0x04, 1.0f32.to_bits());
        m.write_u32(CFG + 0x08, 0.5f32.to_bits());
        m.write_u32(
            CFG,
            dirty::ENABLE | dirty::RATE_MULTIPLIER | dirty::EMBEDDED_BUFFER | dirty::GAIN_0 | dirty::ADPCM_COEFFICIENTS,
        );

        let mut mixes = [[[0.0f32; 2]; SAMPLES_PER_FRAME as usize]; 3];
        v.apply_config(&mut m, CFG, COEFS);
        v.play_frame(&mut m, super::super::LINEAR_BASE, SAMPLES_PER_FRAME, &mut mixes); // start frame
        v.play_frame(&mut m, super::super::LINEAR_BASE, SAMPLES_PER_FRAME, &mut mixes); // audio frame
        assert_eq!(mixes[0][0], [256.0, 128.0]);
        assert_eq!(mixes[0][1], [-256.0, -128.0]);
        assert_eq!(mixes[0][2], [512.0, 256.0]);
        assert_eq!(mixes[0][3], [-512.0, -256.0]);
    }
}
