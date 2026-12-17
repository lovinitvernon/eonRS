//! Live host audio output for `eonrs-boot --window` (feature `window`).
//!
//! Receives 32,728 Hz stereo `i16` frames from the HLE DSP via [`AudioSink`] and streams
//! them to the system's default output device through `cpal`, linearly resampling to the
//! device's native sample rate. Uses a ~62 ms target buffer with hysteresis and smooth
//! dynamic rate control so brief GPU/VBlank stalls or sub-100% emulated speed stay smooth
//! instead of stuttering on empty-queue dropouts.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use eonrs_runtime::hle::dsp_codec::DSP_SAMPLE_RATE;

/// Target buffer depth (~73 ms at 32,728 Hz) to absorb per-VBlank render jitter.
const TARGET_FRAMES: usize = 2_400;
/// Minimum queued frames (~37 ms) required before starting or resuming after an underrun.
const RESUME_FRAMES: usize = 1_200;
/// Maximum queued frames (~200 ms); older frames are dropped if emulation runs far ahead.
const MAX_QUEUED_FRAMES: usize = 6_554;
/// Dynamic rate bounds (±0.3%, ~±5 cents): tracks host DAC / VBlank clock drift without
/// audible pitch bend or wow-and-flutter.
const MIN_RATE_SCALE: f64 = 0.997;
const MAX_RATE_SCALE: f64 = 1.003;

struct ResamplerState {
    #[cfg(test)]
    audible_host_frames: u64,
    queue: VecDeque<[i16; 2]>,
    /// Current and next input frames for linear interpolation.
    curr: [f32; 2],
    next: [f32; 2],
    /// Fractional position in `[0.0, 1.0)` between `curr` and `next`.
    frac: f64,
    /// Nominal `DSP_SAMPLE_RATE / device_sample_rate`.
    base_step: f64,
    /// Current dynamic multiplier applied to `base_step`.
    rate_scale: f64,
    /// Exponentially smoothed queue length used for rate control.
    smoothed_fill: f64,
    /// Waiting to accumulate `RESUME_FRAMES` before playing (avoids rapid underrun chatter).
    buffering: bool,
    /// Whether `curr`/`next` are primed from the queue.
    primed: bool,
    /// Smooth fade-in gain (`0.0..=1.0`) when resuming from `buffering`.
    fade_gain: f32,
}

#[cfg(test)]
#[test]
#[ignore = "requires a real host audio endpoint"]
fn host_audio_stream_starts_and_closes() {
    eprintln!("audio probe: opening default output");
    let output = AudioOut::open().expect("open host audio output");
    eprintln!("audio probe: feeding silence");
    output.sink().push(&[[0, 0]; TARGET_FRAMES]);
    std::thread::sleep(std::time::Duration::from_millis(200));
    eprintln!("audio probe: closing stream");
    drop(output);
    eprintln!("audio probe: stream closed");
}

#[cfg(test)]
#[test]
#[ignore = "requires a prepared title and a real host audio endpoint"]
fn game_audio_reaches_the_host_stream() {
    use eonrs_runtime::hle::{Live, LiveInput};
    use std::time::{Duration, Instant};

    struct AudioProbe {
        sink: AudioSink,
        start: Instant,
    }

    impl Live for AudioProbe {
        fn vblank(&mut self, vblank: u64, _: Option<Vec<u8>>) -> LiveInput {
            let due = self.start + Duration::from_nanos(vblank * 1_000_000_000 / 60);
            if let Some(wait) = due.checked_duration_since(Instant::now()) {
                std::thread::sleep(wait);
            }
            LiveInput::default()
        }

        fn audio(&mut self, samples: &[[i16; 2]]) {
            self.sink.push(samples);
        }
    }

    let orig_dir = std::env::var_os("EONRS_AUDIO_TEST_ORIG").expect("set EONRS_AUDIO_TEST_ORIG");
    let input_script = eonrs_runtime::hle::hid::parse_input_script("180 A\n190 none\n240 A\n250 none\n").unwrap();
    let options = crate::BootOptions {
        orig_dir: orig_dir.into(),
        player_save: None,
        romfs_overlay: None,
        max_blocks: 0,
        log_limit: 0,
        shared_font: None,
        debug: crate::DebugOptions {
            stop_at_vblank: 950,
            input_script,
            ..Default::default()
        },
        exec: if cfg!(feature = "lifted") {
            crate::ExecMode::Lifted
        } else {
            crate::ExecMode::Interp
        },
    };
    let output = AudioOut::open().expect("open host audio output");
    let probe = AudioProbe { sink: output.sink(), start: Instant::now() };
    let report = std::thread::Builder::new().stack_size(1 << 30)
        .spawn(move || crate::boot_with(&options, Some(Box::new(probe))))
        .unwrap().join().unwrap().unwrap();
    assert_eq!(report.vblanks, 950, "{}", report.stop_detail);
    let count = output.sink.state.lock().unwrap().audible_host_frames;
    assert!(count > 0, "host callback never received non-silent game audio");
    drop(output);
    eprintln!("host output rendered {count} non-silent frames and shut down cleanly");
}

impl ResamplerState {
    fn new(out_rate: u32) -> Self {
        Self {
            #[cfg(test)]
            audible_host_frames: 0,
            queue: VecDeque::with_capacity(MAX_QUEUED_FRAMES),
            curr: [0.0, 0.0],
            next: [0.0, 0.0],
            frac: 0.0,
            base_step: f64::from(DSP_SAMPLE_RATE) / f64::from(out_rate.max(1)),
            rate_scale: 1.0,
            smoothed_fill: TARGET_FRAMES as f64,
            buffering: true,
            primed: false,
            fade_gain: 0.0,
        }
    }

    fn push(&mut self, samples: &[[i16; 2]]) {
        self.queue.extend(samples.iter().copied());
        if self.queue.len() > MAX_QUEUED_FRAMES {
            let excess = self.queue.len() - MAX_QUEUED_FRAMES;
            self.queue.drain(..excess);
        }
    }

    /// Update dynamic playback rate once per host audio callback based on queue fullness.
    fn update_rate(&mut self) {
        let fill = self.queue.len() as f64;
        self.smoothed_fill += (fill - self.smoothed_fill) * 0.05;
        let err = (self.smoothed_fill - TARGET_FRAMES as f64) / TARGET_FRAMES as f64;
        // Sub-5-cent drift trim keeps pitch rock-solid even when frames drop.
        let target_scale = (1.0 + err * 0.003).clamp(MIN_RATE_SCALE, MAX_RATE_SCALE);
        self.rate_scale += (target_scale - self.rate_scale) * 0.02;
    }

    /// Produce the next stereo sample in `[-1.0, 1.0]`.
    fn next_sample(&mut self) -> [f32; 2] {
        const SCALE: f32 = 1.0 / 32768.0;
        if self.buffering {
            if self.queue.len() < RESUME_FRAMES {
                // Smooth ~4 ms decay to silence on underrun to avoid clicks.
                self.curr[0] *= 0.992;
                self.curr[1] *= 0.992;
                return self.curr;
            }
            self.buffering = false;
            self.fade_gain = 0.0;
        }

        if !self.primed {
            if self.queue.len() < 2 {
                self.buffering = true;
                self.curr[0] *= 0.992;
                self.curr[1] *= 0.992;
                return self.curr;
            }
            let a = self.queue.pop_front().unwrap();
            let b = self.queue.pop_front().unwrap();
            self.curr = [f32::from(a[0]) * SCALE, f32::from(a[1]) * SCALE];
            self.next = [f32::from(b[0]) * SCALE, f32::from(b[1]) * SCALE];
            self.frac = 0.0;
            self.primed = true;
        }

        let t = self.frac as f32;
        let mut out = [
            self.curr[0] + (self.next[0] - self.curr[0]) * t,
            self.curr[1] + (self.next[1] - self.curr[1]) * t,
        ];
        if self.fade_gain < 1.0 {
            self.fade_gain = (self.fade_gain + 0.01).min(1.0);
            out[0] *= self.fade_gain;
            out[1] *= self.fade_gain;
        }

        self.frac += self.base_step * self.rate_scale;
        while self.frac >= 1.0 {
            self.frac -= 1.0;
            self.curr = self.next;
            if let Some(s) = self.queue.pop_front() {
                self.next = [f32::from(s[0]) * SCALE, f32::from(s[1]) * SCALE];
            } else {
                self.primed = false;
                self.buffering = true;
                self.frac = 0.0;
                break;
            }
        }
        out
    }
}

/// Thread-safe handle the emulation thread pushes DSP frames into.
#[derive(Clone)]
pub struct AudioSink {
    state: Arc<Mutex<ResamplerState>>,
}

impl AudioSink {
    pub fn push(&self, samples: &[[i16; 2]]) {
        if let Ok(mut s) = self.state.lock() {
            s.push(samples);
        }
    }
}

/// Active host audio stream; keep alive on the main thread for the duration of `--window`.
pub struct AudioOut {
    _stream: cpal::Stream,
    sink: AudioSink,
}

impl AudioOut {
    pub fn open() -> Result<Self, String> {
        let host = cpal::default_host();
        let device = host.default_output_device().ok_or_else(|| "no default audio output device".to_string())?;
        let supported = device.default_output_config().map_err(|e| format!("default audio config: {e}"))?;
        let out_rate = supported.sample_rate().0;
        let channels = usize::from(supported.channels()).max(1);
        let format = supported.sample_format();
        let config: cpal::StreamConfig = supported.into();

        let state = Arc::new(Mutex::new(ResamplerState::new(out_rate)));
        let cb_state = state.clone();
        let err_fn = |err| eprintln!("live: audio stream error: {err}");

        let stream = match format {
            cpal::SampleFormat::F32 => device.build_output_stream(
                &config,
                move |data: &mut [f32], _| fill_buffer(data, channels, &cb_state, |s| s),
                err_fn,
                None,
            ),
            cpal::SampleFormat::I16 => device.build_output_stream(
                &config,
                move |data: &mut [i16], _| {
                    fill_buffer(data, channels, &cb_state, |s| (s.clamp(-1.0, 1.0) * 32767.0) as i16)
                },
                err_fn,
                None,
            ),
            cpal::SampleFormat::U16 => device.build_output_stream(
                &config,
                move |data: &mut [u16], _| {
                    fill_buffer(data, channels, &cb_state, |s| {
                        ((s.clamp(-1.0, 1.0) * 0.5 + 0.5) * 65535.0) as u16
                    })
                },
                err_fn,
                None,
            ),
            other => return Err(format!("unsupported audio sample format {other:?}")),
        }
        .map_err(|e| format!("open audio stream: {e}"))?;

        stream.play().map_err(|e| format!("start audio stream: {e}"))?;
        eprintln!("live: audio output opened ({out_rate} Hz, {channels} ch, {format:?})");
        Ok(Self { _stream: stream, sink: AudioSink { state } })
    }

    pub fn sink(&self) -> AudioSink {
        self.sink.clone()
    }
}

fn fill_buffer<T: Copy>(data: &mut [T], channels: usize, state: &Arc<Mutex<ResamplerState>>, conv: impl Fn(f32) -> T) {
    let Ok(mut st) = state.lock() else {
        let z = conv(0.0);
        data.fill(z);
        return;
    };
    st.update_rate();
    for frame in data.chunks_exact_mut(channels) {
        let [l, r] = st.next_sample();
        #[cfg(test)]
        if l != 0.0 || r != 0.0 {
            st.audible_host_frames += 1;
        }
        if channels == 1 {
            frame[0] = conv((l + r) * 0.5);
        } else {
            frame[0] = conv(l);
            frame[1] = conv(r);
            let z = conv(0.0);
            for extra in &mut frame[2..] {
                *extra = z;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resampler_prebuffers_interpolates_and_bounds_queue() {
        let mut r = ResamplerState::new(DSP_SAMPLE_RATE * 2);
        // Below RESUME_FRAMES: stays buffered (silent).
        r.push(&[[16384, -16384]; 10]);
        assert_eq!(r.next_sample(), [0.0, 0.0]);
        assert!(r.buffering);

        // Once RESUME_FRAMES is reached, unbuffers and outputs audio.
        r.push(&[[16384, -16384]; RESUME_FRAMES]);
        // Advance past the short fade-in ramp.
        let mut last = [0.0, 0.0];
        for _ in 0..120 {
            last = r.next_sample();
        }
        assert!(!r.buffering);
        assert!((last[0] - 0.5).abs() < 1e-3);
        assert!((last[1] + 0.5).abs() < 1e-3);

        // Overflow drops oldest samples cleanly.
        let big = vec![[1000i16, -1000i16]; MAX_QUEUED_FRAMES + 500];
        r.push(&big);
        assert_eq!(r.queue.len(), MAX_QUEUED_FRAMES);
    }

    #[test]
    fn dynamic_rate_stays_within_gentle_pitch_band() {
        let mut r = ResamplerState::new(48_000);
        // Simulate low fill (emulation running slower than real time).
        r.push(&[[0, 0]; 300]);
        for _ in 0..30 {
            r.update_rate();
        }
        assert!(r.rate_scale < 1.0, "expected gentle slowdown, got {}", r.rate_scale);
        assert!(r.rate_scale >= MIN_RATE_SCALE);
    }
}
