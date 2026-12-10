//! Tracked files must not contain absolute machine paths (drive-letter paths, user home
//! folders). Use `<repo>`, `<work>`, `%TEMP%`, relative paths or env vars instead, and
//! keep machine-local values in gitignored files (`.cargo/config.local.toml`).
//! A line that really needs one can carry the marker `abs-path-ok`.
//! `.githooks/pre-commit` runs the same check on staged files.

use std::path::Path;
use std::process::Command;

fn is_drive_path(b: &[u8], i: usize) -> bool {
    b[i].is_ascii_alphabetic()
        && (i == 0 || !b[i - 1].is_ascii_alphanumeric())
        && b.get(i + 1) == Some(&b':')
        && match b.get(i + 2) {
            Some(b'\\') => true,
            Some(b'/') => b.get(i + 3) != Some(&b'/'),
            _ => false,
        }
}

fn abs_path_in(line: &str) -> bool {
    if line.contains("abs-path-ok") {
        return false;
    }
    let b = line.as_bytes();
    (0..b.len()).any(|i| is_drive_path(b, i))
        || line.contains("\\Users\\") // abs-path-ok
        || line.contains("/Users/") // abs-path-ok
        || line.contains("/home/") // abs-path-ok
}

#[test]
fn matcher() {
    for bad in [r"x = 'D:\Temp\x'", "see Q:/stuff", r"C:\Users\someone", "/home/someone/x", "/Users/someone"] { // abs-path-ok
        assert!(abs_path_in(bad), "{bad}");
    }
    for ok in ["https://example.com/a", "USAGE:\\n\\", "b\"srv:\\0\"", "<work>\\gen", "%TEMP%\\eonRS", "a::b", "x = 'D:\\y' # abs-path-ok"] {
        assert!(!abs_path_in(ok), "{ok}");
    }
}

#[test]
fn no_absolute_paths_in_tracked_files() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let Ok(out) = Command::new("git").arg("-C").arg(&root).args(["ls-files", "-z"]).output() else {
        eprintln!("git not available; skipping");
        return;
    };
    if !out.status.success() {
        eprintln!("not a git checkout; skipping");
        return;
    }
    let mut hits = Vec::new();
    for name in out.stdout.split(|&c| c == 0).filter(|n| !n.is_empty()) {
        let name = String::from_utf8_lossy(name);
        let Ok(bytes) = std::fs::read(root.join(name.as_ref())) else { continue };
        if bytes.contains(&0) {
            continue; // binary
        }
        for (n, line) in String::from_utf8_lossy(&bytes).lines().enumerate() {
            if abs_path_in(line) {
                hits.push(format!("{name}:{}: {}", n + 1, line.trim()));
            }
        }
    }
    assert!(hits.is_empty(), "absolute paths in tracked files (use <repo>, <work>, %TEMP% or an env var):\n{}", hits.join("\n"));
}
