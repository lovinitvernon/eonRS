//! `eonrs-boot --window`: play the boot live (feature `window`, which turns on `pica-sw`).
//!
//! The run goes on a worker thread as in a batch boot; the window runs the winit event
//! loop on the main thread. Once per VBlank the HLE calls [`Pacer`] (the
//! [`eonrs_runtime::hle::Live`] hook): it hands over a newly presented frame, takes the
//! input the window holds and sleeps until that VBlank is due in real time (60 Hz). A run
//! slower than real time is not caught up: after 250 ms behind, pacing starts afresh.
//!
//! The window shows the top screen over the bottom one (400x480), scaled by the largest
//! factor that fits and centred, so the letterbox bars on either side are equal. The title
//! shows presented frames per second, emulated speed (VBlanks per second against 60) and
//! the VBlank count.
//!
//! Input (keyboard layout as in Citra's defaults):
//! - keyboard: A = A, S = B, Z = X, X = Y, Q = L, W = R, M or Enter = Start,
//!   N or Backspace = Select, T/F/G/H = D-pad, arrow keys = circle pad;
//! - gamepad (positional, Nintendo layout): East = A, South = B, North = X, West = Y,
//!   LB = L, RB = R, Start, Select/Back, D-pad, left stick = circle pad;
//! - mouse: left button held on the bottom screen = touch.
//! - F11: toggle borderless fullscreen.
//!
//! Developer builds (feature `dev`) with `--dev-record` show "REC" and the replay file in
//! the title, and F5 marks a checkpoint (see [`crate::dev`]).

use std::num::NonZeroU32;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use eonrs_runtime::hle::hid::{button, InputState, CIRCLE_MAX};
use eonrs_runtime::hle::{Live, LiveInput};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition};
use winit::event::{ElementState, MouseButton, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Window, WindowId};

/// The composed frame: top screen over the bottom one.
pub const FRAME_W: u32 = 400;
pub const FRAME_H: u32 = 480;
const VBLANK: Duration = Duration::from_nanos(1_000_000_000 / 60);
const MAX_BEHIND: Duration = Duration::from_millis(250);
const POLL: Duration = Duration::from_millis(8);

enum UiEvent {
    Frame,
    Stopped(Result<String, String>),
}

/// What the window shows besides the game.
#[derive(Default)]
pub struct Options {
    /// Put in front of the statistics in the title (e.g. "REC 2026-12-10_183005Z.txt").
    pub title_prefix: String,
    /// Disable host audio output (`--mute`).
    pub mute: bool,
    pub window_scale: Option<u32>,
    pub fullscreen: bool,
    pub screen_layout: ScreenLayout,
    /// `--dev-record`: F5 adds a checkpoint here (feature `dev`).
    #[cfg(feature = "dev")]
    pub checkpoints: Option<crate::dev::Checkpoints>,
}

/// State shared by the emulation thread and the window.
#[derive(Default)]
struct Shared {
    /// 400x480 pixels, `0x00RRGGBB`.
    frame: Vec<u32>,
    frame_vblank: u64,
    /// Frames handed off by the guest so far.
    frames: u64,
    vblank: u64,
    input: InputState,
    quit: bool,
    /// F5 was pressed: mark a checkpoint at the next VBlank (feature `dev`).
    #[cfg(feature = "dev")]
    checkpoint_due: bool,
}

/// The per-VBlank hook: frame hand-over, input and real-time pacing.
pub struct Pacer {
    shared: Arc<Mutex<Shared>>,
    proxy: EventLoopProxy<UiEvent>,
    audio: Option<crate::audio::AudioSink>,
    /// Real time at which VBlank `base_vblank` was due.
    base: Option<(Instant, u64)>,
    #[cfg(feature = "dev")]
    checkpoints: Option<(crate::dev::Checkpoints, crate::dev::FrameTracker)>,
}

impl Live for Pacer {
    fn audio(&mut self, samples: &[[i16; 2]]) {
        if let Some(sink) = &self.audio {
            sink.push(samples);
        }
    }

    fn vblank(&mut self, vblank: u64, frame: Option<Vec<u8>>) -> LiveInput {
        let new_frame = frame.is_some();
        #[cfg(feature = "dev")]
        if let Some((_, tracker)) = &mut self.checkpoints {
            tracker.present(&frame);
        }
        let (state, quit) = {
            let mut s = self.shared.lock().unwrap();
            #[cfg(feature = "dev")]
            if std::mem::take(&mut s.checkpoint_due) {
                if let Some((list, tracker)) = &self.checkpoints {
                    let c = crate::dev::Checkpoint { vblank, hash: tracker.hash() };
                    let mut list = list.lock().unwrap();
                    list.push(c);
                    eprintln!("dev-record: checkpoint {} at VBlank {vblank}, frame {:016X}", list.len(), c.hash);
                }
            }
            if let Some(f) = frame {
                s.frame = f.as_chunks::<4>().0.iter().map(|p| u32::from(p[0]) << 16 | u32::from(p[1]) << 8 | u32::from(p[2])).collect();
                s.frames += 1;
                s.frame_vblank = vblank;
            }
            s.vblank = vblank;
            (s.input, s.quit)
        };
        if new_frame {
            let _ = self.proxy.send_event(UiEvent::Frame);
        }
        let now = Instant::now();
        let (t0, v0) = *self.base.get_or_insert((now, vblank));
        let due = t0 + VBLANK * (vblank - v0) as u32;
        if due > now {
            let t = eonrs_runtime::hle::profile::start();
            std::thread::sleep(due - now);
            eonrs_runtime::hle::profile::end(eonrs_runtime::hle::profile::Cat::Pacing, t);
        } else if now - due > MAX_BEHIND {
            self.base = Some((now, vblank));
        }
        LiveInput { state, quit }
    }
}

/// Where the selected screen arrangement sits inside the window.
pub fn layout(w: u32, h: u32, layout: ScreenLayout) -> (f64, u32, u32, u32, u32) {
    let (fw, fh) = layout.size();
    let scale = (f64::from(w) / f64::from(fw)).min(f64::from(h) / f64::from(fh));
    let dw = ((f64::from(fw) * scale).round() as u32).clamp(1, w.max(1));
    let dh = ((f64::from(fh) * scale).round() as u32).clamp(1, h.max(1));
    (scale, (w - dw) / 2, (h - dh) / 2, dw, dh)
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ScreenLayout {
    #[default]
    Stacked,
    SideBySide,
    TopOnly,
    BottomOnly,
}

impl ScreenLayout {
    fn size(self) -> (u32, u32) {
        match self {
            Self::Stacked => (FRAME_W, FRAME_H),
            Self::SideBySide => (720, 240),
            Self::TopOnly => (400, 240),
            Self::BottomOnly => (320, 240),
        }
    }

    fn source(self, x: u32, y: u32) -> (u32, u32) {
        match self {
            Self::SideBySide if x >= 400 => (x - 400 + 40, y + 240),
            Self::BottomOnly => (x + 40, y + 240),
            _ => (x, y),
        }
    }
}

/// The bottom-screen pixel under window point `(x, y)`, if any.
pub fn touch_at(w: u32, h: u32, x: f64, y: f64, mode: ScreenLayout) -> Option<(u16, u16)> {
    if w == 0 || h == 0 {
        return None;
    }
    let (_, ox, oy, dw, dh) = layout(w, h, mode);
    let (fw, fh) = mode.size();
    let fx = (x - f64::from(ox)) * f64::from(fw) / f64::from(dw);
    let fy = (y - f64::from(oy)) * f64::from(fh) / f64::from(dh);
    if !(0.0..f64::from(fw)).contains(&fx) || !(0.0..f64::from(fh)).contains(&fy) {
        return None;
    }
    let (sx, sy) = mode.source(fx as u32, fy as u32);
    ((40..360).contains(&sx) && (240..480).contains(&sy)).then(|| ((sx - 40) as u16, (sy - 240) as u16))
}

fn key_button(k: KeyCode) -> u32 {
    match k {
        KeyCode::KeyA => button::A,
        KeyCode::KeyS => button::B,
        KeyCode::KeyZ => button::X,
        KeyCode::KeyX => button::Y,
        KeyCode::KeyQ => button::L,
        KeyCode::KeyW => button::R,
        KeyCode::KeyM | KeyCode::Enter => button::START,
        KeyCode::KeyN | KeyCode::Backspace => button::SELECT,
        KeyCode::KeyT => button::UP,
        KeyCode::KeyG => button::DOWN,
        KeyCode::KeyF => button::LEFT,
        KeyCode::KeyH => button::RIGHT,
        _ => 0,
    }
}

/// Arrow keys: circle pad directions, as bits right/left/up/down.
fn key_circle(k: KeyCode) -> u8 {
    match k {
        KeyCode::ArrowRight => 1,
        KeyCode::ArrowLeft => 2,
        KeyCode::ArrowUp => 4,
        KeyCode::ArrowDown => 8,
        _ => 0,
    }
}

struct App {
    shared: Arc<Mutex<Shared>>,
    title_prefix: String,
    window_scale: u32,
    fullscreen: bool,
    screen_layout: ScreenLayout,
    #[cfg(feature = "dev")]
    recording: bool,
    window: Option<Arc<Window>>,
    surface: Option<softbuffer::Surface<Arc<Window>, Arc<Window>>>,
    keys: u32,
    arrows: u8,
    cursor: Option<PhysicalPosition<f64>>,
    mouse_down: bool,
    gilrs: Option<gilrs::Gilrs>,
    stopped: Option<String>,
    /// Title statistics since `stat_at`.
    stat_at: Instant,
    last_present: Option<Instant>,
    stat_frames: u64,
    stat_vblank: u64,
}

impl App {
    fn update_input(&mut self) {
        let mut st = InputState { buttons: self.keys, ..Default::default() };
        let mut cx = f32::from(self.arrows & 1) - f32::from((self.arrows >> 1) & 1);
        let mut cy = f32::from((self.arrows >> 2) & 1) - f32::from((self.arrows >> 3) & 1);
        if let Some(g) = &mut self.gilrs {
            while g.next_event().is_some() {}
            use gilrs::{Axis, Button};
            const MAP: [(Button, u32); 12] = [
                (Button::East, button::A),
                (Button::South, button::B),
                (Button::North, button::X),
                (Button::West, button::Y),
                (Button::LeftTrigger, button::L),
                (Button::RightTrigger, button::R),
                (Button::Start, button::START),
                (Button::Select, button::SELECT),
                (Button::DPadUp, button::UP),
                (Button::DPadDown, button::DOWN),
                (Button::DPadLeft, button::LEFT),
                (Button::DPadRight, button::RIGHT),
            ];
            for (_, pad) in g.gamepads() {
                for (b, bit) in MAP {
                    if pad.is_pressed(b) {
                        st.buttons |= bit;
                    }
                }
                let (x, y) = (pad.value(Axis::LeftStickX), pad.value(Axis::LeftStickY));
                if x.hypot(y) > 0.15 {
                    (cx, cy) = (x, y);
                }
            }
        }
        let len = cx.hypot(cy).max(1.0);
        st.circle = ((cx / len * f32::from(CIRCLE_MAX)) as i16, (cy / len * f32::from(CIRCLE_MAX)) as i16);
        if self.mouse_down {
            if let (Some(w), Some(p)) = (&self.window, self.cursor) {
                let size = w.inner_size();
                st.touch = touch_at(size.width, size.height, p.x, p.y, self.screen_layout);
            }
        }
        self.shared.lock().unwrap().input = st;
    }

    fn redraw(&mut self) {
        let (Some(window), Some(surface)) = (&self.window, &mut self.surface) else { return };
        let size = window.inner_size();
        let (Some(w), Some(h)) = (NonZeroU32::new(size.width), NonZeroU32::new(size.height)) else { return };
        if surface.resize(w, h).is_err() {
            return;
        }
        let t = eonrs_runtime::hle::profile::start();
        let Ok(mut buf) = surface.buffer_mut() else { return };
        buf.fill(0);
        let (_, ox, oy, dw, dh) = layout(w.get(), h.get(), self.screen_layout);
        let (fw, fh) = self.screen_layout.size();
        let s = self.shared.lock().unwrap();
        if s.frame.len() == (FRAME_W * FRAME_H) as usize {
            let sx: Vec<u32> = (0..dw).map(|x| x * fw / dw).collect();
            for y in 0..dh {
                let sy = y * fh / dh;
                let row = ((oy + y) * w.get() + ox) as usize;
                for (d, &x) in buf[row..row + dw as usize].iter_mut().zip(&sx) {
                    let (source_x, source_y) = self.screen_layout.source(x, sy);
                    *d = s.frame[(source_y * FRAME_W + source_x) as usize];
                }
            }
        }
        let (sequence, frame_vblank, vblank) = (s.frames, s.frame_vblank, s.vblank);
        drop(s);
        if buf.present().is_ok() && t.is_some() {
            let now = Instant::now();
            let interval_us = self.last_present.replace(now)
                .map_or(0, |last| now.duration_since(last).as_micros());
            eprintln!("perf-present seq={sequence} source_vblank={frame_vblank} guest_vblank={vblank} interval_us={interval_us}");
        }
        eonrs_runtime::hle::profile::end(eonrs_runtime::hle::profile::Cat::Present, t);
    }

    fn update_title(&mut self) {
        let Some(window) = &self.window else { return };
        if let Some(why) = &self.stopped {
            let prefix = if self.title_prefix.is_empty() { String::new() } else { format!("{} | ", self.title_prefix) };
            window.set_title(&format!("eonRS: {prefix}stopped: {why}"));
            return;
        }
        let dt = self.stat_at.elapsed().as_secs_f64();
        if dt < 1.0 {
            return;
        }
        let (frames, vblank) = {
            let s = self.shared.lock().unwrap();
            (s.frames, s.vblank)
        };
        let fps = (frames - self.stat_frames) as f64 / dt;
        let speed = (vblank - self.stat_vblank) as f64 / dt / 60.0 * 100.0;
        let prefix = if self.title_prefix.is_empty() { String::new() } else { format!("{} | ", self.title_prefix) };
        window.set_title(&format!("eonRS: {prefix}{fps:.1} fps, {speed:.0}% speed, VBlank {vblank}"));
        eprintln!("live: {fps:.1} fps, {speed:.0}% speed, VBlank {vblank}");
        (self.stat_at, self.stat_frames, self.stat_vblank) = (Instant::now(), frames, vblank);
    }
}

impl ApplicationHandler<UiEvent> for App {
    fn resumed(&mut self, el: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let attrs = Window::default_attributes()
            .with_title("eonRS")
            .with_inner_size({
                let (w, h) = self.screen_layout.size();
                LogicalSize::new(w * self.window_scale, h * self.window_scale)
            })
            .with_fullscreen(self.fullscreen.then_some(Fullscreen::Borderless(None)));
        let window = Arc::new(el.create_window(attrs).expect("create window"));
        let context = softbuffer::Context::new(window.clone()).expect("softbuffer context");
        self.surface = Some(softbuffer::Surface::new(&context, window.clone()).expect("softbuffer surface"));
        self.window = Some(window);
    }

    fn user_event(&mut self, el: &ActiveEventLoop, ev: UiEvent) {
        match ev {
            UiEvent::Frame => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            UiEvent::Stopped(Ok(why)) => {
                eprintln!("live: run stopped: {why}");
                self.stopped = Some(why);
                self.update_title();
            }
            UiEvent::Stopped(Err(_)) => el.exit(),
        }
    }

    fn window_event(&mut self, el: &ActiveEventLoop, _id: WindowId, ev: WindowEvent) {
        match ev {
            WindowEvent::CloseRequested => {
                self.shared.lock().unwrap().quit = true;
                el.exit();
            }
            WindowEvent::RedrawRequested => self.redraw(),
            WindowEvent::Resized(_) => {
                if let Some(w) = &self.window {
                    w.request_redraw();
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if event.physical_key == PhysicalKey::Code(KeyCode::F11) {
                    if event.state == ElementState::Pressed && !event.repeat {
                        if let Some(window) = &self.window {
                            let fullscreen = window.fullscreen().is_none();
                            window.set_fullscreen(fullscreen.then_some(Fullscreen::Borderless(None)));
                        }
                    }
                    return;
                }
                #[cfg(feature = "dev")]
                {
                    let f5 = event.physical_key == PhysicalKey::Code(KeyCode::F5)
                        || event.logical_key == winit::keyboard::Key::Named(winit::keyboard::NamedKey::F5);
                    if self.recording && f5 && event.state == ElementState::Pressed && !event.repeat {
                        self.shared.lock().unwrap().checkpoint_due = true;
                    }
                }
                if let PhysicalKey::Code(k) = event.physical_key {
                    let down = event.state == ElementState::Pressed;
                    let (b, a) = (key_button(k), key_circle(k));
                    if down {
                        self.keys |= b;
                        self.arrows |= a;
                    } else {
                        self.keys &= !b;
                        self.arrows &= !a;
                    }
                    self.update_input();
                }
            }
            WindowEvent::CursorMoved { position, .. } => {
                self.cursor = Some(position);
                if self.mouse_down {
                    self.update_input();
                }
            }
            WindowEvent::CursorLeft { .. } => {
                self.cursor = None;
                self.update_input();
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => {
                self.mouse_down = state == ElementState::Pressed;
                self.update_input();
            }
            WindowEvent::Focused(false) => {
                (self.keys, self.arrows, self.mouse_down) = (0, 0, false);
                self.update_input();
            }
            _ => {}
        }
    }

    fn about_to_wait(&mut self, el: &ActiveEventLoop) {
        if self.gilrs.is_some() {
            self.update_input();
        }
        self.update_title();
        el.set_control_flow(ControlFlow::WaitUntil(Instant::now() + POLL));
    }
}

/// Run `boot` on a worker thread (1 GiB stack, as lifted code recurses natively) with a
/// [`Pacer`] hook, and the window on this thread until it is closed. `boot` returns a
/// one-line stop summary shown in the title. Closing the window stops the run at its next
/// VBlank; this returns once the worker has finished (reports written).
/// On Windows, the default `std::thread::sleep` resolution is 15.625 ms, which makes a
/// 3 ms VBlank sleep overshoot by up to 12 ms and drop a 60 FPS scene to ~35 FPS. Raise
/// the multimedia timer resolution to 1 ms for the duration of the live window.
#[cfg(windows)]
struct HighResTimer;

#[cfg(windows)]
impl HighResTimer {
    fn acquire() -> Self {
        #[link(name = "winmm")]
        extern "system" {
            fn timeBeginPeriod(uPeriod: u32) -> u32;
        }
        unsafe {
            timeBeginPeriod(1);
        }
        Self
    }
}

#[cfg(windows)]
impl Drop for HighResTimer {
    fn drop(&mut self) {
        #[link(name = "winmm")]
        extern "system" {
            fn timeEndPeriod(uPeriod: u32) -> u32;
        }
        unsafe {
            timeEndPeriod(1);
        }
    }
}

pub fn run<F>(boot: F, options: Options) -> Result<(), String>
where
    F: FnOnce(Box<dyn Live>) -> Result<String, String> + Send + 'static,
{
    #[cfg(windows)]
    let _timer_guard = HighResTimer::acquire();
    let event_loop = EventLoop::<UiEvent>::with_user_event().build().map_err(|e| e.to_string())?;
    let shared = Arc::new(Mutex::new(Shared::default()));
    let _audio_out = if options.mute {
        None
    } else {
        match crate::audio::AudioOut::open() {
            Ok(a) => Some(a),
            Err(e) => {
                eprintln!("live: audio disabled: {e}");
                None
            }
        }
    };
    let pacer = Pacer {
        shared: shared.clone(),
        proxy: event_loop.create_proxy(),
        audio: _audio_out.as_ref().map(crate::audio::AudioOut::sink),
        base: None,
        #[cfg(feature = "dev")]
        checkpoints: options.checkpoints.clone().map(|c| (c, crate::dev::FrameTracker::default())),
    };
    let done = event_loop.create_proxy();
    let worker = std::thread::Builder::new()
        .stack_size(1 << 30)
        .spawn(move || {
            let result = boot(Box::new(pacer));
            let _ = done.send_event(UiEvent::Stopped(result.clone()));
            result
        })
        .map_err(|e| e.to_string())?;
    let gilrs = match gilrs::Gilrs::new() {
        Ok(g) => Some(g),
        Err(e) => {
            eprintln!("live: no gamepad support: {e}");
            None
        }
    };
    let mut app = App {
        shared,
        title_prefix: options.title_prefix,
        window_scale: options.window_scale.unwrap_or(2),
        fullscreen: options.fullscreen,
        screen_layout: options.screen_layout,
        #[cfg(feature = "dev")]
        recording: options.checkpoints.is_some(),
        window: None,
        surface: None,
        keys: 0,
        arrows: 0,
        cursor: None,
        mouse_down: false,
        gilrs,
        stopped: None,
        stat_at: Instant::now(),
        last_present: None,
        stat_frames: 0,
        stat_vblank: 0,
    };
    let r = event_loop.run_app(&mut app).map_err(|e| e.to_string());
    let boot_result = worker.join().map_err(|_| "boot thread panicked".to_string())?;
    r.and(boot_result.map(|_| ()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frame_is_centred_with_equal_bars() {
        // Wide window: bars left and right.
        let (scale, ox, oy, dw, dh) = layout(1600, 960, ScreenLayout::Stacked);
        assert_eq!((scale, dw, dh, oy), (2.0, 800, 960, 0));
        assert_eq!(ox, (1600 - 800) / 2);
        // Tall window: bars top and bottom.
        let (_, ox, oy, dw, dh) = layout(400, 1000, ScreenLayout::Stacked);
        assert_eq!((ox, dw, dh), (0, 400, 480));
        assert_eq!(oy * 2 + dh, 1000);
    }

    #[test]
    fn mouse_maps_to_bottom_screen_pixels() {
        // 2x in an 800x960 window: the bottom screen spans x 80..720, y 480..960.
        let stacked = ScreenLayout::Stacked;
        assert_eq!(touch_at(800, 960, 80.0, 480.0, stacked), Some((0, 0)));
        assert_eq!(touch_at(800, 960, 719.0, 959.0, stacked), Some((319, 239)));
        assert_eq!(touch_at(800, 960, 79.0, 600.0, stacked), None);
        assert_eq!(touch_at(800, 960, 400.0, 479.0, stacked), None);
        // With bars: 1600x960 puts the frame at x 400..1200.
        assert_eq!(touch_at(1600, 960, 480.0, 480.0, stacked), Some((0, 0)));
    }

    #[test]
    fn alternate_layouts_keep_touch_on_the_bottom_screen() {
        let side = ScreenLayout::SideBySide;
        assert_eq!(side.source(399, 0), (399, 0));
        assert_eq!(side.source(400, 0), (40, 240));
        assert_eq!(touch_at(720, 480, 399.0, 120.0, side), None);
        assert_eq!(touch_at(720, 480, 400.0, 120.0, side), Some((0, 0)));
        assert_eq!(touch_at(720, 480, 719.0, 359.0, side), Some((319, 239)));
        assert_eq!(touch_at(640, 480, 639.0, 479.0, ScreenLayout::BottomOnly), Some((319, 239)));
        assert_eq!(touch_at(400, 240, 200.0, 120.0, ScreenLayout::TopOnly), None);
    }
}
