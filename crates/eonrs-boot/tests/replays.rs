//! Regression replays (opt-in: they boot the player's own game).
//!
//! `replays/manifest.txt` lists recorded input sessions (`--input-record` output, button
//! timings only) with the VBlank each must reach. Every replay boots the lifted build with
//! `--input-script <file> --stop-at-vblank <N>` and must end by reaching that VBlank, not
//! by a fault, a deadlock or an unimplemented call on the way.
//!
//! Run with the game installed where `eonrs-boot` finds it (`--orig` default):
//! `$env:EONRS_REPLAYS = "1"; cargo test --release -p eonrs-boot --test replays -- --nocapture`
//! (each replay takes minutes; `EONRS_REPLAYS=<name>` runs one).

use std::path::PathBuf;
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
        let status = Command::new(env!("CARGO_BIN_EXE_eonrs-boot"))
            .args(["--max-blocks", "0", "--out"])
            .arg(&out)
            .arg("--input-script")
            .arg(repo().join("replays").join(&file))
            .args(["--stop-at-vblank", &stop.to_string()])
            .status()
            .expect("run eonrs-boot");
        let report: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(out.join("boot_report.json")).unwrap_or_default()).unwrap_or_default();
        let detail = report["stop_detail"].as_str().unwrap_or("no report").to_string();
        let ok = detail.contains("reached --stop-at-vblank");
        eprintln!("{} {file} ({note}): {detail} [exit {status}]", if ok { "ok  " } else { "FAIL" });
        if !ok {
            failures.push(format!("{file}: {detail}"));
        }
    }
    assert!(failures.is_empty(), "replays failed:\n{}", failures.join("\n"));
}
