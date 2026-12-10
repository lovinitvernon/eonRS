//! Regression replays (opt-in: they boot the player's own game).
//!
//! `replays/manifest.txt` lists recorded input sessions (`--input-record` output, button
//! timings only) with the VBlank each must reach. Every replay boots the lifted build with
//! `--input-script <file> --stop-at-vblank <N>` and must end by reaching that VBlank, not
//! by a fault, a deadlock or an unimplemented call on the way.
//!
//! With the software renderer (`--features pica-sw`) each replay also renders its last
//! [`RENDER_TAIL`] VBlanks and the top screen at the stop must show a picture: more than
//! one colour (a black, white or single-fill screen fails). Without the feature the
//! picture is not checked and the test says so.
//!
//! Run with the game installed where `eonrs-boot` finds it (`--orig` default):
//! `$env:EONRS_REPLAYS = "1"; cargo test --release -p eonrs-boot --features pica-sw --test replays -- --nocapture`
//! (each replay takes minutes; `EONRS_REPLAYS=<name>` runs one).

use std::path::PathBuf;

/// VBlanks rendered before the stop when the picture is checked (the game presents
/// every other VBlank, so this spans several presented frames).
const RENDER_TAIL: u64 = 30;
const CHECK_PICTURE: bool = cfg!(feature = "pica-sw");
use std::process::Command;

fn repo() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `(script, stop VBlank, description)` from `replays/manifest.txt`.
fn manifest() -> Vec<(String, u64, String)> {
    let text = std::fs::read_to_string(repo().join("replays/manifest.txt")).expect("replays/manifest.txt");
    text.lines()
        .filter_map(|l| {
            let (body, note) = l.split_once('#').unwrap_or((l, ""));
            let mut t = body.split_whitespace();
            let file = t.next()?;
            let stop = t.next()?.parse().expect("stop VBlank");
            Some((file.to_string(), stop, note.trim().to_string()))
        })
        .collect()
}

#[test]
fn manifest_lists_existing_scripts() {
    let m = manifest();
    assert!(!m.is_empty());
    for (file, stop, _) in &m {
        let text = std::fs::read_to_string(repo().join("replays").join(file)).unwrap_or_else(|e| panic!("{file}: {e}"));
        let events = eonrs_runtime::hle::hid::parse_input_script(&text).unwrap_or_else(|e| panic!("{file}: {e}"));
        let last = events.last().map_or(0, |e| e.frame);
        assert!(*stop >= last, "{file}: stop VBlank {stop} is before its last input ({last})");
    }
}

#[test]
fn replays_reach_their_vblank() {
    let Ok(only) = std::env::var("EONRS_REPLAYS") else {
        return;
    };
    let out_root = std::env::temp_dir().join(format!("eonrs-replays-{}", std::process::id()));
    let mut failures = Vec::new();
    for (file, stop, note) in manifest() {
        if only != "1" && !file.starts_with(&only) {
            continue;
        }
        let out = out_root.join(file.trim_end_matches(".txt"));
        let mut cmd = Command::new(env!("CARGO_BIN_EXE_eonrs-boot"));
        cmd.args(["--max-blocks", "0", "--out"])
            .arg(&out)
            .arg("--input-script")
            .arg(repo().join("replays").join(&file))
            .args(["--stop-at-vblank", &stop.to_string()]);
        if CHECK_PICTURE {
            cmd.args(["--render-from-vblank", &stop.saturating_sub(RENDER_TAIL).to_string()]);
        }
        let status = cmd.status().expect("run eonrs-boot");
        let report: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("boot_report.json")).unwrap_or_default()).unwrap_or_default();
        let mut detail = report["stop_detail"].as_str().unwrap_or("no report").to_string();
        let mut ok = detail.contains("reached --stop-at-vblank");
        if ok && CHECK_PICTURE {
            let top = &report["top_screen"];
            match top["colours"].as_u64() {
                Some(c) if c > 1 => detail += &format!("; top screen {c} colours, hash {}", top["hash"].as_str().unwrap_or("?")),
                Some(c) => {
                    ok = false;
                    detail += &format!("; top screen blank ({c} colour, hash {})", top["hash"].as_str().unwrap_or("?"));
                }
                None => {
                    ok = false;
                    detail += "; top screen not decoded at the stop";
                }
            }
        } else if ok {
            detail += "; picture not checked (build without pica-sw)";
        }
        eprintln!("{} {file} ({note}): {detail} [exit {status}]", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failures.push(format!("{file}: {detail}"));
        }
    }
    assert!(failures.is_empty(), "replays failed:\n{}", failures.join("\n"));
}
