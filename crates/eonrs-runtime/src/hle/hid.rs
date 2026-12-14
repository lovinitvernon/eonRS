//! `hid:USER` shared memory: the pad and touch-screen rings the title reads input from.
//!
//! Layout (3dbrew "HID Shared Memory", matching Azahar's `SharedMem`):
//! - pad, at 0x00: `s64` tick of the last wrap to index 0, `s64` the previous one,
//!   `u32` index of the newest entry, padding, `u32` current buttons at 0x1C, raw circle
//!   pad at 0x20, then 8 entries of 0x10 bytes from 0x28: `u32` held, `u32` newly
//!   pressed, `u32` newly released, `s16` circle x, `s16` circle y.
//! - touch, at 0xA8: the same two ticks and index, then 8 entries of 8 bytes from 0xC8:
//!   `u16` x, `u16` y, `u32` valid (bit 0).
//!
//! Each update writes the next ring entry, refreshes the ticks when the index wraps to 0
//! and signals the two pad/touch events. The HLE updates once per VBlank (real HID updates
//! faster, ~234 Hz in Azahar; once per frame is enough for a title that polls per frame).
//!
//! Input comes from an `--input-script` (testing aid, off by default) and, in
//! `eonrs-boot --window`, from the live window (see [`super::Live`]); the two are merged.
//! Without either every update reports nothing pressed, which is what an idle console
//! reports. `--input-record` keeps every change of the merged state ([`Hid::record`]) and
//! [`format_input_script`] writes it back in the script format, so a live session replays.

use super::{KObj, Os};
use crate::GuestMemory;

pub const PAD_OFFSET: u32 = 0x00;
pub const TOUCH_OFFSET: u32 = 0xA8;
const RING: u32 = 8;

/// Button bits of the HID pad state.
pub mod button {
    pub const A: u32 = 1 << 0;
    pub const B: u32 = 1 << 1;
    pub const SELECT: u32 = 1 << 2;
    pub const START: u32 = 1 << 3;
    pub const RIGHT: u32 = 1 << 4;
    pub const LEFT: u32 = 1 << 5;
    pub const UP: u32 = 1 << 6;
    pub const DOWN: u32 = 1 << 7;
    pub const R: u32 = 1 << 8;
    pub const L: u32 = 1 << 9;
    pub const X: u32 = 1 << 10;
    pub const Y: u32 = 1 << 11;
    /// Circle pad directions, set from its position (3dbrew "HID Shared Memory").
    pub const CPAD_RIGHT: u32 = 1 << 28;
    pub const CPAD_LEFT: u32 = 1 << 29;
    pub const CPAD_UP: u32 = 1 << 30;
    pub const CPAD_DOWN: u32 = 1 << 31;
}

/// Full circle pad deflection (Azahar `MAX_CIRCLEPAD_POS`).
pub const CIRCLE_MAX: i16 = 0x9C;
/// Deflection past which the CPAD direction bits are set (40% of full).
const CIRCLE_THRESHOLD: i16 = CIRCLE_MAX * 2 / 5;

/// Input state from one frame of the script on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct InputState {
    pub buttons: u32,
    /// Touch point in screen pixels (bottom screen, 320x240).
    pub touch: Option<(u16, u16)>,
    /// Circle pad position, x right and y up, each in `-CIRCLE_MAX..=CIRCLE_MAX`.
    pub circle: (i16, i16),
}

impl InputState {
    /// Combine two sources: buttons are or-ed; `self`'s touch and circle pad win when set.
    pub fn merge(self, other: InputState) -> InputState {
        InputState {
            buttons: self.buttons | other.buttons,
            touch: self.touch.or(other.touch),
            circle: if self.circle != (0, 0) { self.circle } else { other.circle },
        }
    }

    /// The pad word: buttons, touch bit 20, and the CPAD bits from the circle pad.
    pub fn pad_word(&self) -> u32 {
        use button::*;
        let (x, y) = self.circle;
        let mut w = self.buttons & 0xFFF;
        if self.touch.is_some() {
            w |= 1 << 20;
        }
        if x >= CIRCLE_THRESHOLD {
            w |= CPAD_RIGHT;
        }
        if x <= -CIRCLE_THRESHOLD {
            w |= CPAD_LEFT;
        }
        if y >= CIRCLE_THRESHOLD {
            w |= CPAD_UP;
        }
        if y <= -CIRCLE_THRESHOLD {
            w |= CPAD_DOWN;
        }
        w
    }
}

/// One `--input-script` line: the state that holds from VBlank `frame` until the next line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InputEvent {
    pub frame: u64,
    pub state: InputState,
}

fn button_bit(name: &str) -> Option<u32> {
    BUTTON_NAMES.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|&(_, b)| b)
}

const BUTTON_NAMES: [(&str, u32); 12] = [
    ("A", button::A),
    ("B", button::B),
    ("X", button::X),
    ("Y", button::Y),
    ("L", button::L),
    ("R", button::R),
    ("START", button::START),
    ("SELECT", button::SELECT),
    ("UP", button::UP),
    ("DOWN", button::DOWN),
    ("LEFT", button::LEFT),
    ("RIGHT", button::RIGHT),
];

/// Parse an input script. One event per line:
/// `<frame> <buttons> [touch <x> <y>] [circle <x> <y>]`, where `<frame>` is the VBlank
/// count the state starts at, `<buttons>` is `none` or names joined with `+` (`A`, `B`,
/// `X`, `Y`, `L`, `R`, `START`, `SELECT`, `UP`, `DOWN`, `LEFT`, `RIGHT`), `touch` is a
/// bottom-screen pixel (320x240) and `circle` the circle pad (x right, y up, each within
/// ±156). `#` starts a comment. Events must be in frame order.
pub fn parse_input_script(text: &str) -> Result<Vec<InputEvent>, String> {
    let mut out: Vec<InputEvent> = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let line = line.split('#').next().unwrap_or("").trim();
        if line.is_empty() {
            continue;
        }
        let err = |m: &str| format!("input script line {}: {m}: `{line}`", n + 1);
        let t: Vec<&str> = line.split_whitespace().collect();
        let frame: u64 = t[0].parse().map_err(|_| err("bad frame number"))?;
        let buttons_tok = t.get(1).ok_or_else(|| err("missing buttons"))?;
        let mut buttons = 0;
        if !buttons_tok.eq_ignore_ascii_case("none") {
            for b in buttons_tok.split('+') {
                buttons |= button_bit(b).ok_or_else(|| err(&format!("unknown button {b}")))?;
            }
        }
        let (mut touch, mut circle) = (None, (0, 0));
        let mut rest = &t[2..];
        while let [k, x, y, tail @ ..] = rest {
            if k.eq_ignore_ascii_case("touch") {
                let x: u16 = x.parse().map_err(|_| err("bad touch x"))?;
                let y: u16 = y.parse().map_err(|_| err("bad touch y"))?;
                if x >= 320 || y >= 240 {
                    return Err(err("touch point outside 320x240"));
                }
                touch = Some((x, y));
            } else if k.eq_ignore_ascii_case("circle") {
                let x: i16 = x.parse().map_err(|_| err("bad circle x"))?;
                let y: i16 = y.parse().map_err(|_| err("bad circle y"))?;
                if x.abs() > CIRCLE_MAX || y.abs() > CIRCLE_MAX {
                    return Err(err("circle pad outside ±156"));
                }
                circle = (x, y);
            } else {
                return Err(err("expected `touch <x> <y>` or `circle <x> <y>`"));
            }
            rest = tail;
        }
        if !rest.is_empty() {
            return Err(err("expected `touch <x> <y>` or `circle <x> <y>`"));
        }
        if out.last().is_some_and(|e| e.frame > frame) {
            return Err(err("frames must be in order"));
        }
        out.push(InputEvent { frame, state: InputState { buttons, touch, circle } });
    }
    Ok(out)
}

/// Write events in the input-script format [`parse_input_script`] reads.
pub fn format_input_script(events: &[InputEvent]) -> String {
    let mut out = String::from("# eonrs-boot --input-record: <vblank> <buttons> [touch x y] [circle x y]\n");
    for e in events {
        let names: Vec<&str> = BUTTON_NAMES.iter().filter(|(_, b)| e.state.buttons & b != 0).map(|(n, _)| *n).collect();
        out += &format!("{} {}", e.frame, if names.is_empty() { "none".to_string() } else { names.join("+") });
        if let Some((x, y)) = e.state.touch {
            out += &format!(" touch {x} {y}");
        }
        if e.state.circle != (0, 0) {
            out += &format!(" circle {} {}", e.state.circle.0, e.state.circle.1);
        }
        out.push('\n');
    }
    out
}

/// The state the script gives for VBlank `frame`.
pub fn state_at(script: &[InputEvent], frame: u64) -> InputState {
    script.iter().rev().find(|e| e.frame <= frame).map(|e| e.state).unwrap_or_default()
}

/// `hid:USER` state: where the shared memory lives and the events it signals.
#[derive(Debug, Clone, Default)]
pub struct Hid {
    /// Kernel backing of the shared memory block (0 = `GetIPCHandles` not called yet).
    pub shmem: u32,
    /// pad0/pad1 events (signalled on every pad/touch update).
    pub pad_events: [u32; 2],
    pub script: Vec<InputEvent>,
    /// `--input-record`: every change of the state written to the rings.
    pub record: Option<Vec<InputEvent>>,
    pub updates: u64,
    /// `--input-follow FILE` (testing aid): lines appended to the file while the run goes
    /// on join the script.
    pub follow: Option<Follow>,
    prev_buttons: u32,
    pad_index: u32,
    touch_index: u32,
}

/// An input script that grows while the run goes on (`--input-follow`). Every
/// [`Follow::EVERY`] VBlanks the new complete lines are parsed and added to the script
/// (an event whose VBlank has passed starts at the next one), and the current VBlank is
/// written to `<file>.vblank` so whoever appends knows where the run is. Creating
/// `<file>.stop` ends the run (so `--input-record` and the report are still written).
///
/// Stepping: while `<file>.until` holds a VBlank number the run has reached, the run
/// waits; on reaching it, it writes both screens to `<file>.png` and the VBlank to
/// `<file>.vblank`. Lines appended while it waits start at the next VBlank or later, as
/// written, so a driver that writes inputs before raising `until` gets them exactly.
#[derive(Debug, Clone)]
pub struct Follow {
    pub path: std::path::PathBuf,
    read: usize,
}

impl Follow {
    pub const EVERY: u64 = 30;

    pub fn new(path: std::path::PathBuf) -> Self {
        Self { path, read: 0 }
    }

    fn sibling(&self, ext: &str) -> std::path::PathBuf {
        let mut p = self.path.clone().into_os_string();
        p.push(ext);
        p.into()
    }

    pub fn stop_requested(&self) -> bool {
        self.sibling(".stop").exists()
    }

    /// The VBlank in `<file>.until`, if the file exists and holds a number.
    pub fn until(&self) -> Option<u64> {
        std::fs::read_to_string(self.sibling(".until")).ok()?.trim().parse().ok()
    }

    /// Paused at `vblank`: write the screens (when there are any) and where the run is.
    pub fn write_snapshot(&self, vblank: u64, png: Option<Vec<u8>>) {
        if let Some(png) = png {
            let tmp = self.sibling(".png.tmp");
            if std::fs::write(&tmp, png).is_ok() {
                let _ = std::fs::rename(&tmp, self.sibling(".png"));
            }
        }
        let _ = std::fs::write(self.sibling(".vblank"), format!("{vblank}\n"));
    }

    /// Events from lines appended since the last poll, none starting before `next` or
    /// before `last` (the script's last event).
    pub fn poll(&mut self, vblank: u64, last: u64) -> Result<Vec<InputEvent>, String> {
        let _ = std::fs::write(self.sibling(".vblank"), format!("{vblank}\n"));
        let Ok(text) = std::fs::read_to_string(&self.path) else { return Ok(Vec::new()) };
        let Some(end) = text.rfind('\n').map(|e| e + 1) else { return Ok(Vec::new()) };
        if end <= self.read {
            return Ok(Vec::new());
        }
        let new = &text[self.read..end];
        self.read = end;
        let mut events = Vec::new();
        let mut floor = last.max(vblank + 1);
        for line in new.lines() {
            let mut e = parse_input_script(line)?;
            if let Some(mut e) = e.pop() {
                e.frame = e.frame.max(floor);
                floor = e.frame;
                events.push(e);
            }
        }
        Ok(events)
    }
}

impl Hid {
    pub fn new(script: Vec<InputEvent>, record: bool) -> Self {
        Self { script, record: record.then(Vec::new), ..Default::default() }
    }

    /// Write one ring entry for `state` at system tick `tick`.
    pub fn write_update(&mut self, mem: &mut GuestMemory, tick: u64, state: InputState) {
        let base = self.shmem;
        let buttons = state.pad_word();
        let old = self.prev_buttons;
        // Pad ring.
        let p = base + PAD_OFFSET;
        self.pad_index = (self.pad_index + 1) % RING;
        let e = p + 0x28 + 0x10 * self.pad_index;
        mem.write_u32(e, buttons);
        mem.write_u32(e + 4, (buttons ^ old) & buttons);
        mem.write_u32(e + 8, (buttons ^ old) & old);
        mem.write_u16(e + 12, state.circle.0 as u16);
        mem.write_u16(e + 14, state.circle.1 as u16);
        mem.write_u32(p + 0x10, self.pad_index);
        mem.write_u32(p + 0x1C, buttons);
        mem.write_u32(p + 0x20, 0);
        if self.pad_index == 0 {
            Self::stamp(mem, p, tick);
        }
        // Touch ring.
        let t = base + TOUCH_OFFSET;
        self.touch_index = (self.touch_index + 1) % RING;
        let e = t + 0x20 + 8 * self.touch_index;
        let (x, y) = state.touch.unwrap_or((0, 0));
        mem.write_u16(e, x);
        mem.write_u16(e + 2, y);
        mem.write_u32(e + 4, u32::from(state.touch.is_some()));
        mem.write_u32(t + 0x10, self.touch_index);
        if self.touch_index == 0 {
            Self::stamp(mem, t, tick);
        }
        self.prev_buttons = buttons;
        self.updates += 1;
    }

    fn stamp(mem: &mut GuestMemory, section: u32, tick: u64) {
        let (lo, hi) = (mem.read_u32(section), mem.read_u32(section + 4));
        mem.write_u32(section + 8, lo);
        mem.write_u32(section + 12, hi);
        mem.write_u32(section, tick as u32);
        mem.write_u32(section + 4, (tick >> 32) as u32);
    }
}

impl Os {
    /// `--input-follow` stepping: wait here while `<file>.until` says the run has gone far
    /// enough, taking appended lines as they come (see [`Follow`]).
    fn follow_wait(&mut self, mem: &mut GuestMemory) {
        let vblank = self.vblanks;
        let Some(f) = &self.hid.follow else { return };
        if f.until().is_none_or(|u| vblank < u) {
            return;
        }
        let png = {
            let screens = self.display.screens;
            let top = screens[0].and_then(|s| super::display::decode_screen(mem, &s, super::display::TOP_WIDTH));
            let bottom = screens[1].and_then(|s| super::display::decode_screen(mem, &s, super::display::BOTTOM_WIDTH));
            (top.is_some() || bottom.is_some())
                .then(|| crate::png::encode_rgba(super::display::TOP_WIDTH, 480, &super::display::compose(top.as_deref(), bottom.as_deref())))
        };
        f.write_snapshot(vblank, png);
        loop {
            std::thread::sleep(std::time::Duration::from_millis(50));
            let last = self.hid.script.last().map_or(0, |e| e.frame);
            let Some(f) = &mut self.hid.follow else { return };
            match f.poll(vblank, last) {
                Ok(events) => self.hid.script.extend(events),
                Err(e) => eprintln!("--input-follow: {e}"),
            }
            let f = self.hid.follow.as_ref().expect("follow");
            if f.stop_requested() {
                self.halt(format!("--input-follow stop file at VBlank {vblank}"));
            }
            if f.until().is_none_or(|u| vblank < u) {
                return;
            }
        }
    }

    /// Per-VBlank HID update (after `GetIPCHandles` handed out the shared memory).
    /// `live` is the window's input for this VBlank, merged over the script's.
    pub(super) fn hid_update(&mut self, mem: &mut GuestMemory, live: Option<InputState>) {
        if self.hid.shmem == 0 {
            return;
        }
        if self.vblanks % Follow::EVERY == 0 {
            let last = self.hid.script.last().map_or(0, |e| e.frame);
            let vblank = self.vblanks;
            if let Some(f) = &mut self.hid.follow {
                match f.poll(vblank, last) {
                    Ok(events) => self.hid.script.extend(events),
                    Err(e) => eprintln!("--input-follow: {e}"),
                }
                if f.stop_requested() {
                    self.halt(format!("--input-follow stop file at VBlank {vblank}"));
                }
            }
        }
        self.follow_wait(mem);
        let scripted = state_at(&self.hid.script, self.vblanks);
        let state = live.map_or(scripted, |l| l.merge(scripted));
        if let Some(rec) = &mut self.hid.record {
            if rec.last().map_or(state != InputState::default(), |e| e.state != state) {
                rec.push(InputEvent { frame: self.vblanks, state });
            }
        }
        let tick = self.tick;
        self.hid.write_update(mem, tick, state);
        for h in self.hid.pad_events {
            if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&h) {
                *signaled = true;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn script_parses_and_holds_state() {
        let s = parse_input_script("# boot\n180 A\n186 none\n200 A+UP touch 10 20  # tap\n").unwrap();
        assert_eq!(s.len(), 3);
        assert_eq!(state_at(&s, 0), InputState::default());
        assert_eq!(state_at(&s, 183).buttons, button::A);
        assert_eq!(state_at(&s, 190).buttons, 0);
        assert_eq!(state_at(&s, 500), InputState { buttons: button::A | button::UP, touch: Some((10, 20)), circle: (0, 0) });
        assert!(parse_input_script("10 Q").is_err());
        assert!(parse_input_script("10 A\n5 B").is_err());
        assert!(parse_input_script("10 A touch 400 1").is_err());
    }

    #[test]
    fn ring_entries_track_presses_and_releases() {
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x1000_0000, 0x1000);
        let mut hid = Hid { shmem: 0x1000_0000, ..Default::default() };
        let a = InputState { buttons: button::A, ..Default::default() };
        for (i, st) in [InputState::default(), a, a, InputState::default()].into_iter().enumerate() {
            hid.write_update(&mut mem, 1000 * (i as u64 + 1), st);
        }
        // Four updates: entries 1..=4, newest index 4.
        assert_eq!(mem.read_u32(0x1000_0010), 4);
        let entry = |i: u32| 0x1000_0028 + 0x10 * i;
        assert_eq!(mem.read_u32(entry(2)), button::A);
        assert_eq!(mem.read_u32(entry(2) + 4), button::A); // pressed
        assert_eq!(mem.read_u32(entry(3) + 4), 0); // still held
        assert_eq!(mem.read_u32(entry(4) + 8), button::A); // released
        assert_eq!(mem.read_u32(0x1000_001C), 0);
        // Wrapping to index 0 stamps the tick and keeps the previous one.
        for i in 0..4 {
            hid.write_update(&mut mem, 9000 + i, InputState::default());
        }
        assert_eq!(mem.read_u32(0x1000_0010), 0);
        assert_eq!(mem.read_u32(0x1000_0000), 9003);
        // Touch ring advances in step.
        let t = InputState { touch: Some((100, 50)), ..Default::default() };
        hid.write_update(&mut mem, 10_000, t);
        let e = 0x1000_00A8 + 0x20 + 8;
        assert_eq!((mem.read_u16(e), mem.read_u16(e + 2), mem.read_u32(e + 4)), (100, 50, 1));
        assert_eq!(mem.read_u32(0x1000_001C), 1 << 20);
    }

    #[test]
    fn followed_script_lines_join_at_or_after_the_next_vblank() {
        let dir = std::env::temp_dir().join(format!("eonrs-follow-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("follow.txt");
        std::fs::write(&path, "100 A\n").unwrap();
        let mut f = Follow::new(path.clone());
        let e = f.poll(150, 0).unwrap();
        assert_eq!(e.iter().map(|e| e.frame).collect::<Vec<_>>(), [151], "a past VBlank starts next frame");
        assert_eq!(std::fs::read_to_string(dir.join("follow.txt.vblank")).unwrap(), "150\n");
        assert!(f.poll(180, 151).unwrap().is_empty(), "nothing new");
        // A partial line waits for its newline; later lines keep their own VBlanks.
        std::fs::write(&path, "100 A\n400 none\n500 UP").unwrap();
        assert_eq!(f.poll(210, 151).unwrap().iter().map(|e| e.frame).collect::<Vec<_>>(), [400]);
        std::fs::write(&path, "100 A\n400 none\n500 UP\n").unwrap();
        assert_eq!(f.poll(240, 400).unwrap()[0].state.buttons, button::UP);
        assert!(!f.stop_requested());
        std::fs::write(dir.join("follow.txt.stop"), "").unwrap();
        assert!(f.stop_requested());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn recorded_sessions_round_trip_through_the_script_format() {
        let events = vec![
            InputEvent { frame: 10, state: InputState { buttons: button::A | button::START, ..Default::default() } },
            InputEvent { frame: 12, state: InputState { touch: Some((319, 0)), circle: (-156, 80), ..Default::default() } },
            InputEvent { frame: 20, state: InputState::default() },
        ];
        let text = format_input_script(&events);
        assert!(text.contains("10 A+START\n12 none touch 319 0 circle -156 80\n20 none\n"), "{text}");
        assert_eq!(parse_input_script(&text).unwrap(), events);
        assert!(parse_input_script("1 none circle 200 0").is_err());
        assert!(parse_input_script("1 none circle 5").is_err());
    }

    #[test]
    fn circle_pad_sets_direction_bits_and_ring_position() {
        let st = InputState { circle: (CIRCLE_MAX, -CIRCLE_MAX), ..Default::default() };
        assert_eq!(st.pad_word(), button::CPAD_RIGHT | button::CPAD_DOWN);
        assert_eq!(InputState { circle: (10, -10), ..Default::default() }.pad_word(), 0);
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x1000_0000, 0x1000);
        let mut hid = Hid { shmem: 0x1000_0000, ..Default::default() };
        hid.write_update(&mut mem, 1, st);
        let e = 0x1000_0028 + 0x10;
        assert_eq!((mem.read_u16(e + 12) as i16, mem.read_u16(e + 14) as i16), (CIRCLE_MAX, -CIRCLE_MAX));
        // Live input merges over the script: buttons or-ed, live touch wins.
        let live = InputState { buttons: button::B, touch: Some((1, 2)), ..Default::default() };
        let script = InputState { buttons: button::A, touch: Some((9, 9)), circle: (5, 5) };
        assert_eq!(live.merge(script), InputState { buttons: button::A | button::B, touch: Some((1, 2)), circle: (5, 5) });
    }
}
