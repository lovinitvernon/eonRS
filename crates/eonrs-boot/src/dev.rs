//! Developer recording (feature `dev`, never in player builds): `--dev-record` makes a
//! `--window` session write its input to a timestamped replay in `replays/auto/`, and the
//! F5 key marks checkpoints in it. `--verify-checkpoints FILE` replays such a file
//! headless and checks that each checkpoint shows the same frame.
//!
//! A replay is an `--input-record` file (button timings only). Checkpoints are appended
//! as comment lines, so the file stays a valid `--input-script`:
//!
//! ```text
//! # checkpoint <vblank> <frame hash, 16 hex digits>
//! ```
//!
//! The hash is the FNV-1a hash ([`ScreenSummary`]) of the last frame presented by that
//! VBlank (top screen over bottom, 400x480 RGBA, as the window shows it). The emulation
//! is deterministic for a given input, so the same input must give the same frame at the
//! same VBlank; a mismatch means a replay no longer reproduces the session (an HLE timing
//! change, or a renderer change that alters pixels).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use eonrs_runtime::hle::display::ScreenSummary;
use eonrs_runtime::hle::{Live, LiveInput};

/// Where auto recordings go, relative to the working directory (the repo root when
/// started by `dev-play.bat`).
pub const AUTO_DIR: &str = "replays/auto";

/// One marked point of a session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checkpoint {
    pub vblank: u64,
    pub hash: u64,
}

/// Checkpoints marked while a session runs, shared by the window and the emulation thread.
pub type Checkpoints = Arc<Mutex<Vec<Checkpoint>>>;

/// The hash of a presented frame (400x480 RGBA).
pub fn frame_hash(rgba: &[u8]) -> u64 {
    ScreenSummary::of(rgba).hash
}

/// `replays/auto/<UTC date>_<time>Z.txt` under `dir`, e.g. `2026-12-10_183005Z.txt`.
pub fn auto_path(dir: &Path, now: std::time::SystemTime) -> PathBuf {
    let secs = now.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let (y, m, d) = civil_from_days((secs / 86_400) as i64);
    let t = secs % 86_400;
    dir.join(format!("{y:04}-{m:02}-{d:02}_{:02}{:02}{:02}Z.txt", t / 3600, t / 60 % 60, t % 60))
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian (H. Hinnant's
/// `civil_from_days`).
fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// The checkpoint comment lines for `points`.
pub fn format_checkpoints(points: &[Checkpoint]) -> String {
    points.iter().map(|c| format!("# checkpoint {} {:016X}\n", c.vblank, c.hash)).collect()
}

/// Checkpoints in a replay file's text.
pub fn parse_checkpoints(text: &str) -> Result<Vec<Checkpoint>, String> {
    let mut out = Vec::new();
    for (n, line) in text.lines().enumerate() {
        let Some(rest) = line.trim().strip_prefix("# checkpoint ") else { continue };
        let mut t = rest.split_whitespace();
        let vblank = t.next().and_then(|v| v.parse().ok());
        let hash = t.next().and_then(|h| u64::from_str_radix(h, 16).ok());
        match (vblank, hash) {
            (Some(vblank), Some(hash)) => out.push(Checkpoint { vblank, hash }),
            _ => return Err(format!("line {}: expected `# checkpoint <vblank> <hex hash>`", n + 1)),
        }
    }
    Ok(out)
}

/// Append the checkpoints to the recorded replay (written by the boot when it stopped).
pub fn append_checkpoints(path: &Path, points: &[Checkpoint]) -> std::io::Result<()> {
    if points.is_empty() {
        return Ok(());
    }
    use std::io::Write;
    std::fs::OpenOptions::new().append(true).open(path)?.write_all(format_checkpoints(points).as_bytes())
}

/// Tracks the last presented frame and hashes it when a checkpoint is due.
#[derive(Default)]
pub struct FrameTracker {
    last: Option<Vec<u8>>,
}

impl FrameTracker {
    pub fn present(&mut self, frame: &Option<Vec<u8>>) {
        if let Some(f) = frame {
            self.last = Some(f.clone());
        }
    }

    /// Hash of the last presented frame (0 before the first one).
    pub fn hash(&self) -> u64 {
        self.last.as_deref().map_or(0, frame_hash)
    }
}

/// The result of checking one checkpoint.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Checked {
    pub expected: Checkpoint,
    /// The hash the replay showed at that VBlank; `None` if the run stopped before it.
    pub got: Option<u64>,
}

/// A headless [`Live`] front end for `--verify-checkpoints`: no pacing and no input of
/// its own (the replay is the input script), it hashes the frame at each checkpoint.
pub struct Verifier {
    pending: Vec<Checkpoint>,
    frames: FrameTracker,
    results: Arc<Mutex<Vec<Checked>>>,
}

impl Verifier {
    pub fn new(points: Vec<Checkpoint>, results: Arc<Mutex<Vec<Checked>>>) -> Self {
        let mut pending = points;
        pending.sort_by_key(|c| std::cmp::Reverse(c.vblank));
        Self { pending, frames: FrameTracker::default(), results }
    }
}

impl Live for Verifier {
    fn vblank(&mut self, vblank: u64, frame: Option<Vec<u8>>) -> LiveInput {
        self.frames.present(&frame);
        while self.pending.last().is_some_and(|c| c.vblank == vblank) {
            let expected = self.pending.pop().expect("pending");
            self.results.lock().unwrap().push(Checked { expected, got: Some(self.frames.hash()) });
        }
        LiveInput::default()
    }
}

/// Every checkpoint with its result: those the run never reached are `got: None`.
pub fn verify_results(points: &[Checkpoint], results: &[Checked]) -> Vec<Checked> {
    points
        .iter()
        .map(|&expected| results.iter().find(|r| r.expected == expected).copied().unwrap_or(Checked { expected, got: None }))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_names_are_utc_timestamps() {
        let t = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_796_927_405); // 2026-12-10 18:30:05 UTC
        assert_eq!(auto_path(Path::new("replays/auto"), t), Path::new("replays/auto").join("2026-12-10_183005Z.txt"));
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(11_016), (2000, 2, 29));
    }

    #[test]
    fn checkpoints_round_trip_and_leave_the_script_valid() {
        let points = [Checkpoint { vblank: 120, hash: 0xDEAD_BEEF_0000_0001 }, Checkpoint { vblank: 900, hash: 7 }];
        let text = format!("# eonrs-boot --input-record\n180 A\n190 none\n{}", format_checkpoints(&points));
        assert_eq!(parse_checkpoints(&text).unwrap(), points);
        let script = eonrs_runtime::hle::hid::parse_input_script(&text).unwrap();
        assert_eq!(script.len(), 2);
        assert!(parse_checkpoints("# checkpoint x y\n").is_err());
    }

    #[test]
    fn verifier_hashes_the_last_presented_frame() {
        let results = Arc::new(Mutex::new(Vec::new()));
        let a = vec![1u8; 16];
        let points = vec![Checkpoint { vblank: 3, hash: frame_hash(&a) }, Checkpoint { vblank: 9, hash: 1 }];
        let mut v = Verifier::new(points.clone(), results.clone());
        v.vblank(1, Some(a.clone()));
        v.vblank(2, None);
        v.vblank(3, None);
        v.vblank(4, Some(vec![2u8; 16]));
        let checked = verify_results(&points, &results.lock().unwrap());
        assert_eq!(checked[0].got, Some(frame_hash(&a)));
        assert_eq!(checked[1].got, None, "VBlank 9 was never reached");
    }
}
