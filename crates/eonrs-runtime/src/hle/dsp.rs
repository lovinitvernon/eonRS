//! `dsp::DSP`: the DSP sysmodule's interface, high-level emulated. No DSP firmware runs;
//! instead the HLE does what the audio firmware does from the title's point of view:
//!
//! - `LoadComponent` accepts the firmware and reports it loaded.
//! - Writing a state change to the audio pipe (pipe 2) turns the "DSP" on or off; the
//!   firmware answers on pipe 2 with the DSP addresses of its shared-memory structures
//!   and raises the pipe interrupt.
//! - While on, every audio frame (160 samples at 32728 Hz, ~4.9 ms of emulated time) it
//!   picks the newer of the two shared-memory regions the title fills, acknowledges the
//!   source configurations (clears the dirty flags, echoes enable/sync/buffer id into the
//!   source statuses), writes a frame of silent output samples, and signals the events the
//!   title registered for the audio pipe interrupt and the semaphore event.
//! - DSP RAM addresses convert to the title's view (`ConvertProcessAddressFromDspDram`).
//!
//! The shared memory layout below is the one the firmware's structure-address reply
//! describes (DSP word addresses, two regions of 0x10000 words).

use std::collections::{BTreeMap, VecDeque};

use super::{KObj, Os};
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
const SOURCE_CONFIG_SIZE: u32 = 0xC0;
const SOURCE_STATUS_SIZE: u32 = 0x0C;
/// One frame of stereo 16-bit output samples.
const FINAL_SAMPLES_SIZE: u32 = 160 * 2 * 2;

/// Pipe interrupt type (`RegisterInterruptEvents` interrupt 2) and the audio pipe.
pub const INTERRUPT_PIPE: u32 = 2;
pub const PIPE_AUDIO: u32 = 2;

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
}

impl Dsp {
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
            0 | 2 => self.dsp.running = true, // initialise / wake up
            _ => self.dsp.running = false,    // shut down / sleep
        }
        self.dsp.push_u16(PIPE_AUDIO, STRUCT_ADDRESSES.len() as u16);
        for a in STRUCT_ADDRESSES {
            self.dsp.push_u16(PIPE_AUDIO, a);
        }
        self.dsp_signal_pipe(PIPE_AUDIO);
        // The firmware's next frame starts one frame period from now.
        self.next_audio_frame = self.tick + super::TICKS_PER_AUDIO_FRAME;
    }

    /// One audio frame of the (silent) audio firmware. See the module docs.
    pub fn dsp_audio_frame(&mut self, mem: &mut GuestMemory) {
        if !self.dsp.running || !REGIONS.iter().all(|&r| mem.pages().is_range_mapped(r, REGION_SIZE)) {
            return;
        }
        let ri = current_region(mem);
        let region = REGIONS[ri];
        let configs = region + region_offset(STRUCT_ADDRESSES[1]);
        let statuses = region + region_offset(STRUCT_ADDRESSES[2]);
        for i in 0..SOURCES {
            let cfg = configs + i * SOURCE_CONFIG_SIZE;
            let st = statuses + i * SOURCE_STATUS_SIZE;
            // SourceConfiguration (3dbrew DSP_Memory_Region): +0xA0 u16 is_active,
            // +0xA2 u16 sync_count, +0xA4 u32 play_position, +0xBE u16 embedded buffer id.
            let enable = u8::from(mem.read_u16(cfg + 0xA0) != 0);
            let sync = mem.read_u16(cfg + 0xA2);
            let buffer_id = mem.read_u16(cfg + 0xBE);
            let previous = mem.read_u16(st + 8);
            // Configuration acknowledged: the firmware clears the dirty flags it consumed.
            mem.write_u32(cfg, 0);
            mem.write_u8(st, enable);
            mem.write_u8(st + 1, u8::from(enable != 0 && buffer_id != previous));
            mem.write_u16(st + 2, sync);
            mem.write_u32(st + 4, 0); // play position
            mem.write_u16(st + 8, if enable != 0 { buffer_id } else { previous });
        }
        let samples = region + region_offset(STRUCT_ADDRESSES[6]);
        mem.write_bytes(samples, &[0u8; FINAL_SAMPLES_SIZE as usize]);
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
