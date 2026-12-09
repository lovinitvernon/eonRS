// Shared by the build scripts of `eonrs-gen`, `eonrs-game` and its shard crates
// (`#[path]`-included). No dependencies on purpose: a shard build script that depended on
// the lifter would re-run, and its crate recompile, whenever the lifter changed.
#![allow(dead_code)]

use std::path::{Path, PathBuf};

/// `eonrs_loader::paths::gen_dir()`, repeated here: `$EONRS_GEN_DIR`, else
/// `$EONRS_WORK_DIR/gen`, else `E:\Temp\eonRS\gen` (Windows with an E: drive), else
/// `<temp>/eonRS/gen`.
pub fn gen_dir() -> PathBuf {
    for v in ["EONRS_GEN_DIR", "EONRS_WORK_DIR"] {
        println!("cargo:rerun-if-env-changed={v}");
    }
    let env = |v: &str| std::env::var(v).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).map(PathBuf::from);
    if let Some(p) = env("EONRS_GEN_DIR") {
        return p;
    }
    if let Some(p) = env("EONRS_WORK_DIR") {
        return p.join("gen");
    }
    if cfg!(windows) && Path::new(r"E:\").is_dir() {
        return PathBuf::from(r"E:\Temp\eonRS\gen");
    }
    std::env::temp_dir().join("eonRS").join("gen")
}

/// Fingerprint of the code that decides what the lifted shards contain: every file under
/// `crates/eonrs-lift/src` and `crates/eonrs-gen/src` (paths and contents, line endings
/// normalised). `eonrs-gen` stores it with its output; `eonrs-game` compares it with the
/// current sources to warn about a stale lift.
pub fn lifter_fingerprint(crates_dir: &Path) -> String {
    let mut h = Fnv::new();
    for sub in ["eonrs-lift/src", "eonrs-gen/src"] {
        let root = crates_dir.join(sub);
        println!("cargo:rerun-if-changed={}", root.display());
        let mut files = Vec::new();
        collect(&root, &mut files);
        files.sort();
        for f in files {
            let rel = f.strip_prefix(crates_dir).unwrap().to_string_lossy().replace('\\', "/");
            h.write(rel.as_bytes());
            h.write(&[0]);
            let body = std::fs::read(&f).unwrap_or_default();
            let body: Vec<u8> = body.into_iter().filter(|&b| b != b'\r').collect();
            h.write(&(body.len() as u64).to_le_bytes());
            h.write(&body);
        }
    }
    format!("{:016x}", h.finish())
}

fn collect(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            collect(&p, out);
        } else {
            out.push(p);
        }
    }
}

/// FNV-1a, 64-bit.
pub struct Fnv(u64);

impl Fnv {
    pub fn new() -> Self {
        Fnv(0xcbf2_9ce4_8422_2325)
    }
    pub fn write(&mut self, bytes: &[u8]) {
        for &b in bytes {
            self.0 ^= u64::from(b);
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    pub fn finish(&self) -> u64 {
        self.0
    }
}

/// Point `env_var` at `<gen_dir>/<name>` when the generator produced it, else at a copy of
/// `stub` in `OUT_DIR`. Cargo re-runs this script when the generated file appears or changes.
pub fn generated_or_stub(name: &str, env_var: &str, stub: &[u8]) -> bool {
    let path = gen_dir().join(name);
    println!("cargo:rerun-if-changed={}", path.display());
    if path.is_file() {
        println!("cargo:rustc-env={env_var}={}", path.display());
        true
    } else {
        let out = PathBuf::from(std::env::var("OUT_DIR").unwrap()).join(name);
        if std::fs::read(&out).ok().as_deref() != Some(stub) {
            std::fs::write(&out, stub).unwrap();
        }
        println!("cargo:rustc-env={env_var}={}", out.display());
        false
    }
}

/// Empty shard tables (no generated lift).
pub const EMPTY_SHARD: &str = "pub static FUNCS: &[(&str, u32, bool, eonrs_cpu::LiftedFn)] = &[];\npub static GAPS: &[(&str, u32, u32, u32, bool, &str)] = &[];\npub static FAILED: &[(&str, u32, bool, &str)] = &[];\npub const ATTEMPTED: usize = 0;\npub const LIFTED: usize = 0;\npub const DERIVED: usize = 0;\npub const EXTENDED: usize = 0;\npub const LINEAR_GAP_SITES: usize = 0;\npub const LINEAR_GAP_FUNCS: usize = 0;\n";

/// Empty `eonrs-game` metadata (no generated lift).
pub const EMPTY_META: &str = "pub static MODULE_NAMES: &[&str] = &[];\npub static ORIG_DIR: Option<&str> = None;\npub const ATLAS_RECORDS: usize = 0;\npub static SKIPPED: &[(&str, u32, &str)] = &[];\npub static SWITCH8_HELPERS: &[u32] = &[];\npub const GEN_FINGERPRINT: &str = \"\";\n";
