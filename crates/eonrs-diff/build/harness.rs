//! Build script body for `eonrs-diff` (feature `harness`, on by default):
//! 1. Locates sibling `oras-decomp` (via `ORAS_DECOMP_DIR` or `../../../oras-decomp`)
//!    and user's local `orig/as-v1.4` dump.
//! 2. Lifts the 20 matched leaf ARM functions into `OUT_DIR/lifted_20.rs` and compiles
//!    their unmodified `oras-decomp` C++ counterparts (`oras_matched_20`).
//! 3. Scales to 200 matched non-VFP ARM functions (prioritizing loops, calls, and
//!    conditionals) plus 5 small non-VFP `code.bin` jump-table functions from
//!    `.cache/jump_tables.json`, generating `OUT_DIR/lifted_200.rs`.

use std::collections::HashMap;
use std::env;
use std::fmt::Write as _;
use std::fs;
use std::path::PathBuf;

use eonrs_atlas::{load_jump_tables_json, JumpTable, JumpTableEncoding};
use eonrs_lift::{lift_arm_function, LiftInput};
use eonrs_loader::{GameImage, LoadOptions};

struct TargetFn {
    module: &'static str,
    addr: u32,
    size: usize,
    symbol: &'static str,
}

const TARGETS: &[TargetFn] = &[
    TargetFn { module: "DllBattle", addr: 0x000502EC, size: 12, symbol: "f_DllBattle_000502EC" },
    TargetFn { module: "DllBattle", addr: 0x000A748C, size: 12, symbol: "f_DllBattle_000A748C" },
    TargetFn { module: "DllBattle", addr: 0x00015D64, size: 20, symbol: "f_DllBattle_00015D64" },
    TargetFn { module: "DllBattle", addr: 0x000CDEFC, size: 24, symbol: "f_DllBattle_000CDEFC" },
    TargetFn { module: "DllField",  addr: 0x000D9E8C, size: 12, symbol: "f_DllField_000D9E8C" },
    TargetFn { module: "DllBattle", addr: 0x0004660C, size: 28, symbol: "f_DllBattle_0004660C" },
    TargetFn { module: "DllBattle", addr: 0x0004F578, size: 28, symbol: "f_DllBattle_0004F578" },
    TargetFn { module: "DllField",  addr: 0x000152A4, size: 28, symbol: "f_DllField_000152A4" },
    TargetFn { module: "DllField",  addr: 0x000271B0, size: 28, symbol: "f_DllField_000271B0" },
    TargetFn { module: "DllField",  addr: 0x000871F4, size: 28, symbol: "f_DllField_000871F4" },
    TargetFn { module: "DllField",  addr: 0x0008AED4, size: 28, symbol: "f_DllField_0008AED4" },
    TargetFn { module: "DllField",  addr: 0x000D8E40, size: 28, symbol: "f_DllField_000D8E40" },
    TargetFn { module: "DllBattle", addr: 0x00003ED0, size: 24, symbol: "f_DllBattle_00003ED0" },
    TargetFn { module: "DllBattle", addr: 0x0002BE58, size: 24, symbol: "f_DllBattle_0002BE58" },
    TargetFn { module: "DllField",  addr: 0x00026BCC, size: 24, symbol: "f_DllField_00026BCC" },
    TargetFn { module: "DllField",  addr: 0x00037B0C, size: 24, symbol: "f_DllField_00037B0C" },
    TargetFn { module: "DllField",  addr: 0x00039808, size: 24, symbol: "f_DllField_00039808" },
    TargetFn { module: "DllField",  addr: 0x0007F2E8, size: 24, symbol: "f_DllField_0007F2E8" },
    TargetFn { module: "DllBattle", addr: 0x000508A8, size: 20, symbol: "f_DllBattle_000508A8" },
    TargetFn { module: "DllField",  addr: 0x000E5E98, size: 12, symbol: "f_DllField_000E5E98" },
];

#[path = "../tests/thumb_cases.rs"]
mod thumb_cases;

fn build_thumb_tests() {
    println!("cargo:rerun-if-changed=tests/thumb_cases.rs");
    let mut source = String::new();
    for &(name, hs) in thumb_cases::THUMB_CASES {
        let bytes: Vec<u8> = hs.iter().flat_map(|h| h.to_le_bytes()).collect();
        let lifted = eonrs_lift::lift_thumb_function(&LiftInput {
            module: "synthetic", symbol: name, entry_addr: 0x1000, bytes: &bytes, jump_tables: &[],
        }).unwrap();
        source.push_str(&lifted.rust_source);
    }
    for (name, words) in [
        ("arm_calls_thumb_imm", vec![0xe92d4000u32, 0xfa0003fd, 0xe8bd8000]),
        ("arm_calls_thumb_reg", vec![0xe92d4000u32, 0xe12fff35, 0xe8bd8000]),
        ("arm_bx_thumb", vec![0xe12fff15u32]),
    ] {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        source.push_str(&lift_arm_function(&LiftInput { module: "synthetic", symbol: name, entry_addr: 0x1000, bytes: &bytes, jump_tables: &[] }).unwrap().rust_source);
    }
    source.push_str(&eonrs_lift::lift_thumb_function(&LiftInput { module: "synthetic", symbol: "thumb_callee", entry_addr: 0x2000, bytes: &[1, 0x30, 0x70, 0x47], jump_tables: &[] }).unwrap().rust_source);
    source.push_str(&eonrs_lift::lift_thumb_function_with_switch8(&LiftInput { module: "synthetic", symbol: "thumb_switch8", entry_addr: 0x1000, bytes: &thumb_cases::switch8_bytes(), jump_tables: &[] }, &[0x1100]).unwrap().rust_source);
    source.push_str("pub const FUNCTIONS: &[eonrs_cpu::LiftedFn] = &[");
    for &(name, _) in thumb_cases::THUMB_CASES { write!(source, "{name},").unwrap(); }
    source.push_str("];\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("thumb_tests.rs"), source).unwrap();
}

#[path = "../tests/media_cases.rs"]
mod media_cases;

/// Lift the random ARMv6 media/DSP sequences for `tests/diff_media.rs`.
fn build_media_tests() {
    println!("cargo:rerun-if-changed=tests/media_cases.rs");
    let mut source = String::new();
    let seqs = media_cases::media_sequences();
    for (i, words) in seqs.iter().enumerate() {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let name = format!("media_{i:03}");
        let lifted = lift_arm_function(&LiftInput { module: "synthetic", symbol: &name, entry_addr: 0x1000, bytes: &bytes, jump_tables: &[] })
            .unwrap_or_else(|e| panic!("{name}: {e}"));
        source.push_str(&lifted.rust_source);
    }
    source.push_str("pub const MEDIA_FUNCTIONS: &[eonrs_cpu::LiftedFn] = &[");
    for i in 0..seqs.len() {
        write!(source, "media_{i:03},").unwrap();
    }
    source.push_str("];\n");
    fs::write(PathBuf::from(env::var("OUT_DIR").unwrap()).join("media_tests.rs"), source).unwrap();
}

#[path = "thumb_atlas.rs"]
mod thumb_atlas;

pub fn main() {
    build_thumb_tests();
    build_media_tests();
    println!("cargo:rerun-if-env-changed=ORAS_DECOMP_DIR");
    println!("cargo:rerun-if-env-changed=ORAS_ORIG_DIR");
    println!("cargo:rerun-if-changed=cpp/diff_shims.cpp");

    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let repo_root = manifest_dir.join("..").join("..");
    let decomp_dir = env::var("ORAS_DECOMP_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| repo_root.join("..").join("oras-decomp"));

    let orig_dir = env::var("ORAS_ORIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| decomp_dir.join("orig").join("as-v1.4"));

    if !decomp_dir.join("include").join("types.h").is_file() || !orig_dir.is_dir() {
        println!(
            "cargo:warning=Skipping live differential build (set ORAS_DECOMP_DIR and ORAS_ORIG_DIR to enable)."
        );
        return;
    }

    // The pinned case lists do not change with the decomp, but regenerating them
    // (EONRS_REGEN_*_CASES) and the matched-function shims read these.
    if let Ok(dirs) = fs::read_dir(decomp_dir.join("config")) {
        for d in dirs.flatten() {
            let matched = d.path().join("matched.csv");
            if matched.is_file() {
                println!("cargo:rerun-if-changed={}", matched.display());
            }
        }
    }

    let opts = LoadOptions::from_orig_dir(&orig_dir).expect("load orig dir");
    let image = GameImage::load(&opts).expect("load ORAS binaries");

    let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());

    // 1. Lift the 20 leaf functions for `diff_20` & `diff_arm_ref_20`.
    let mut lifted_rs = String::from("// AUTO-GENERATED by eonrs-diff/build.rs — DO NOT COMMIT.\n\n");
    for t in TARGETS {
        let cro = image
            .cros
            .get(t.module)
            .unwrap_or_else(|| panic!("missing CRO module {}", t.module));
        let start = t.addr as usize;
        let slice = &cro.raw_bytes[start..start + t.size];
        let lifted = lift_arm_function(&LiftInput {
            module: t.module,
            symbol: t.symbol,
            entry_addr: t.addr,
            bytes: slice,
            jump_tables: &[],
        })
        .unwrap_or_else(|e| panic!("failed to lift {}: {e}", t.symbol));
        lifted_rs.push_str(&lifted.rust_source);
        lifted_rs.push('\n');
    }
    fs::write(out_dir.join("lifted_20.rs"), lifted_rs).expect("write lifted_20.rs");

    // Compile the 20 unmodified matched C++ functions from `oras-decomp` behind extern "C" shims.
    cc::Build::new()
        .cpp(true)
        .file("cpp/diff_shims.cpp")
        .include(decomp_dir.join("include"))
        .include(&decomp_dir)
        .warnings(false)
        .compile("oras_matched_20");

    // 2. Lift 200 matched non-VFP ARM functions + 5 jump-table functions into `lifted_200.rs`.
    generate_lifted_200(&decomp_dir, &manifest_dir, &repo_root, &image, &out_dir);

    // 3. Lift every matched VFP function plus atlas VFP functions (op-diverse) into `lifted_vfp50.rs`.
    generate_lifted_vfp50(&decomp_dir, &manifest_dir, &image, &out_dir);
    thumb_atlas::generate(&decomp_dir, &image, &out_dir);

    println!("cargo:rustc-cfg=has_diff_targets");
}

/// Choose the cases from the live decomp: the 200 highest-scoring matched non-VFP ARM
/// functions in `matched.csv` (loops, calls, conditions; small first), plus up to 5 small
/// `code.bin` jump-table functions. Returns the CSV for [`ARM200_CASES_FILE`].
fn select_arm200_cases(decomp_dir: &PathBuf, all_jts: &[JumpTable], image: &GameImage) -> String {
    // Parse functions.csv for (module, start) -> (body, mode)
    let mut fn_meta: HashMap<(String, u32), (usize, String)> = HashMap::new();
    let fns_csv = fs::read_to_string(decomp_dir.join("config/as-v1.4/functions.csv"))
        .expect("read functions.csv");
    for line in fns_csv.lines().skip(1) {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 5 {
            continue;
        }
        let Ok(start) = u32::from_str_radix(parts[1], 16) else { continue };
        let Ok(body) = parts[3].parse::<usize>() else { continue };
        fn_meta.insert((parts[0].to_string(), start), (body, parts[4].to_string()));
    }

    // Parse matched.csv and score non-VFP ARM functions.
    let matched_csv = fs::read_to_string(decomp_dir.join("config/as-v1.4/matched.csv"))
        .expect("read matched.csv");
    struct Cand {
        score: u8,
        body: usize,
        module: String,
        addr: u32,
        symbol: String,
        has_call: bool,
        has_loop: bool,
        has_cond: bool,
        has_jt: bool,
    }
    let mut cands: Vec<Cand> = Vec::new();
    let mut seen_syms: std::collections::HashSet<String> = std::collections::HashSet::new();

    for line in matched_csv.lines().skip(1) {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 2 {
            continue;
        }
        let Some((mod_raw, hx)) = parts[0].split_once(':') else { continue };
        let Ok(addr) = u32::from_str_radix(hx.trim_start_matches("0x"), 16) else { continue };
        let Some((body, mode)) = fn_meta.get(&(mod_raw.to_string(), addr)) else { continue };
        if mode != "arm" || *body < 8 || (*body % 4) != 0 {
            continue;
        }
        let Some(slice) = get_fn_bytes(image, mod_raw, addr, *body) else { continue };
        let (has_vfp, has_call, has_loop, has_cond) = classify_arm_bytes(addr, slice);
        if has_vfp {
            continue;
        }
        let raw_sym = parts[1].trim();
        let sym = sanitize_ident(raw_sym, mod_raw, addr);
        if !seen_syms.insert(sym.clone()) {
            continue;
        }
        let score = (if has_loop { 4 } else { 0 })
            + (if has_call { 2 } else { 0 })
            + (if has_cond { 1 } else { 0 });
        cands.push(Cand {
            score,
            body: *body,
            module: mod_raw.to_string(),
            addr,
            symbol: sym,
            has_call,
            has_loop,
            has_cond,
            has_jt: false,
        });
    }

    cands.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then_with(|| a.body.cmp(&b.body))
            .then_with(|| a.module.cmp(&b.module))
            .then_with(|| a.addr.cmp(&b.addr))
    });
    cands.truncate(200);

    // Also pick up to 5 small non-VFP `code.bin` jump-table functions so jump-table lifting is tested!
    let mut jt_cands: Vec<(usize, u32, Vec<JumpTable>)> = Vec::new();
    let mut jt_by_fn: HashMap<u32, Vec<JumpTable>> = HashMap::new();
    for jt in all_jts {
        if jt.module == "main" && jt.encoding == JumpTableEncoding::ArmAbs32 {
            jt_by_fn.entry(jt.function_address).or_default().push(jt.clone());
        }
    }
    for (fn_addr, jts) in jt_by_fn {
        let Some((body, mode)) = fn_meta.get(&("code.bin".to_string(), fn_addr)) else { continue };
        if mode != "arm" || *body < 32 || *body > 256 || (*body % 4) != 0 {
            continue;
        }
        let Some(slice) = get_fn_bytes(image, "code.bin", fn_addr, *body) else { continue };
        let (has_vfp, _, _, _) = classify_arm_bytes(fn_addr, slice);
        if has_vfp {
            continue;
        }
        jt_cands.push((*body, fn_addr, jts));
    }
    jt_cands.sort_by_key(|(b, a, _)| (*b, *a));
    jt_cands.truncate(5);

    for (body, fn_addr, _) in jt_cands {
        let sym = format!("f_main_{fn_addr:08X}_jt");
        if seen_syms.insert(sym.clone()) {
            let slice = get_fn_bytes(image, "code.bin", fn_addr, body).unwrap();
            let (_, has_call, has_loop, has_cond) = classify_arm_bytes(fn_addr, slice);
            cands.push(Cand {
                score: 8,
                body,
                module: "code.bin".to_string(),
                addr: fn_addr,
                symbol: sym,
                has_call,
                has_loop,
                has_cond,
                has_jt: true,
            });
        }
    }
    let commit = std::process::Command::new("git")
        .arg("-C")
        .arg(decomp_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let mut csv = String::new();
    writeln!(csv, "# Pinned case list for tests/diff_arm_200.rs. GENERATED by crates/eonrs-diff/build/harness.rs").unwrap();
    writeln!(csv, "# (select_arm200_cases) from oras-decomp commit {commit}. DO NOT EDIT; regenerate with").unwrap();
    writeln!(csv, "# EONRS_REGEN_ARM200_CASES=1 cargo test -p eonrs-diff --test diff_arm_200").unwrap();
    writeln!(csv, "module,addr,size,symbol,has_call,has_loop,has_cond,has_jt").unwrap();
    for c in &cands {
        writeln!(
            csv,
            "{},0x{:08X},{},{},{},{},{},{}",
            c.module, c.addr, c.body, c.symbol, u8::from(c.has_call), u8::from(c.has_loop), u8::from(c.has_cond), u8::from(c.has_jt)
        )
        .unwrap();
    }
    csv
}

/// The checked-in case list for `tests/diff_arm_200.rs`, relative to the crate. Pinned so
/// that new matches in `oras-decomp` cannot change the cases. Regenerate it from the live
/// decomp with `EONRS_REGEN_ARM200_CASES=1 cargo test -p eonrs-diff --test diff_arm_200`.
const ARM200_CASES_FILE: &str = "cases/arm200.csv";

/// Lift the pinned cases into `lifted_200.rs`. Jump-table cases take their tables from
/// `.cache/jump_tables.json`.
fn generate_lifted_200(decomp_dir: &PathBuf, manifest_dir: &PathBuf, repo_root: &PathBuf, image: &GameImage, out_dir: &PathBuf) {
    println!("cargo:rerun-if-changed={ARM200_CASES_FILE}");
    println!("cargo:rerun-if-env-changed=EONRS_REGEN_ARM200_CASES");
    let jt_path = repo_root.join(".cache").join("jump_tables.json");
    println!("cargo:rerun-if-changed={}", jt_path.display());
    let all_jts: Vec<JumpTable> = if jt_path.is_file() { load_jump_tables_json(&jt_path).unwrap_or_default() } else { Vec::new() };
    let cases_path = manifest_dir.join(ARM200_CASES_FILE);
    if env::var_os("EONRS_REGEN_ARM200_CASES").is_some() {
        fs::write(&cases_path, select_arm200_cases(decomp_dir, &all_jts, image)).expect("write cases/arm200.csv");
        println!("cargo:warning=Regenerated {ARM200_CASES_FILE} from {}", decomp_dir.display());
    }
    let csv = fs::read_to_string(&cases_path)
        .unwrap_or_else(|e| panic!("read {}: {e} (regenerate with EONRS_REGEN_ARM200_CASES=1)", cases_path.display()));
    struct Case {
        module: String,
        addr: u32,
        body: usize,
        symbol: String,
        has_call: bool,
        has_loop: bool,
        has_cond: bool,
        has_jt: bool,
    }
    let cands: Vec<Case> = csv
        .lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("module,") && !l.trim().is_empty())
        .map(|line| {
            let p: Vec<&str> = line.split(',').collect();
            assert_eq!(p.len(), 8, "bad {ARM200_CASES_FILE} row: {line}");
            Case {
                module: p[0].to_string(),
                addr: u32::from_str_radix(p[1].trim_start_matches("0x"), 16).expect("case addr"),
                body: p[2].parse().expect("case size"),
                symbol: p[3].to_string(),
                has_call: p[4] == "1",
                has_loop: p[5] == "1",
                has_cond: p[6] == "1",
                has_jt: p[7] == "1",
            }
        })
        .collect();
    let mut jt_map: HashMap<(String, u32), Vec<JumpTable>> = HashMap::new();
    for c in cands.iter().filter(|c| c.has_jt) {
        let jts: Vec<JumpTable> = all_jts
            .iter()
            .filter(|jt| jt.module == "main" && jt.encoding == JumpTableEncoding::ArmAbs32 && jt.function_address == c.addr)
            .cloned()
            .collect();
        jt_map.insert((c.module.clone(), c.addr), jts);
    }

    let mut out = String::from("// AUTO-GENERATED by eonrs-diff/build.rs — DO NOT COMMIT.\n\n");
    out.push_str("pub struct DiffCase200 {\n");
    out.push_str("    pub module: &'static str,\n");
    out.push_str("    pub addr: u32,\n");
    out.push_str("    pub size: usize,\n");
    out.push_str("    pub symbol: &'static str,\n");
    out.push_str("    pub has_call: bool,\n");
    out.push_str("    pub has_loop: bool,\n");
    out.push_str("    pub has_cond: bool,\n");
    out.push_str("    pub has_jt: bool,\n");
    out.push_str("    pub lifted: eonrs_cpu::LiftedFn,\n");
    out.push_str("}\n\n");

    let mut ok_entries = String::new();
    let mut err_entries = String::new();

    for c in &cands {
        let slice = get_fn_bytes(image, &c.module, c.addr, c.body)
            .unwrap_or_else(|| panic!("{ARM200_CASES_FILE}: {}:0x{:08X} out of range", c.module, c.addr));
        let jts = jt_map
            .get(&(c.module.clone(), c.addr))
            .map(Vec::as_slice)
            .unwrap_or(&[]);
        match lift_arm_function(&LiftInput {
            module: &c.module,
            symbol: &c.symbol,
            entry_addr: c.addr,
            bytes: slice,
            jump_tables: jts,
        }) {
            Ok(lifted) => {
                out.push_str(&lifted.rust_source);
                out.push('\n');
                writeln!(
                    ok_entries,
                    "    DiffCase200 {{ module: {:?}, addr: 0x{:08X}, size: {}, symbol: {:?}, has_call: {}, has_loop: {}, has_cond: {}, has_jt: {}, lifted: {} }},",
                    c.module, c.addr, c.body, c.symbol, c.has_call, c.has_loop, c.has_cond, c.has_jt, c.symbol
                )
                .unwrap();
            }
            Err(e) => {
                writeln!(err_entries, "    ({:?}, {:?}),", c.symbol, e.to_string()).unwrap();
            }
        }
    }

    writeln!(out, "pub const CASES_200: &[DiffCase200] = &[\n{ok_entries}];\n").unwrap();
    writeln!(
        out,
        "pub const LIFT_ERRORS_200: &[(&'static str, &'static str)] = &[\n{err_entries}];"
    )
    .unwrap();

    fs::write(out_dir.join("lifted_200.rs"), out).expect("write lifted_200.rs");
}

/// VFP feature tags of an ARM function (instruction form + precision, conditional VFP,
/// PC-relative VLDR, ARM->Thumb `BLX`), used to pick an op-diverse VFP test set.
fn vfp_features(entry: u32, bytes: &[u8]) -> std::collections::BTreeSet<String> {
    use eonrs_lift::{decode_arm, ArmInsn, VfpInsn};
    let mut set = std::collections::BTreeSet::new();
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let pc = entry + (idx as u32) * 4;
        let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        match decode_arm(pc, w) {
            ArmInsn::Vfp { cond, op } => {
                let p = |d: bool| if d { "f64" } else { "f32" };
                let tag = match op {
                    VfpInsn::LoadStore { load, double, rn, .. } => {
                        if load && rn == 15 {
                            set.insert("vldr_literal".to_string());
                        }
                        format!("{}.{}", if load { "vldr" } else { "vstr" }, p(double))
                    }
                    VfpInsn::Block { load, double, .. } => format!("{}.{}", if load { "vldm" } else { "vstm" }, p(double)),
                    VfpInsn::Arith { op, double, .. } => format!("{op:?}.{}", p(double)),
                    VfpInsn::Unary { op, double, .. } => format!("{op:?}.{}", p(double)),
                    VfpInsn::Cmp { double, signalling, m, .. } => {
                        format!("cmp{}{}.{}", if signalling { "e" } else { "" }, if m.is_none() { "z" } else { "" }, p(double))
                    }
                    VfpInsn::CvtFloat { to_double, .. } => format!("cvt.{}", if to_double { "f64.f32" } else { "f32.f64" }),
                    VfpInsn::CvtFromInt { double, signed, .. } => format!("cvt.{}.{}", p(double), if signed { "s32" } else { "u32" }),
                    VfpInsn::CvtToInt { double, signed, round_zero, .. } => format!(
                        "cvt{}.{}.{}",
                        if round_zero { "" } else { "r" },
                        if signed { "s32" } else { "u32" },
                        p(double)
                    ),
                    VfpInsn::CoreSingle { .. } => "vmov.core_s".to_string(),
                    VfpInsn::CorePairSingles { .. } => "vmov.core_ss".to_string(),
                    VfpInsn::CorePairDouble { .. } => "vmov.core_d".to_string(),
                    VfpInsn::CoreScalar { .. } => "vmov.core_scalar".to_string(),
                    VfpInsn::Vmrs { rt } => if rt == 15 { "vmrs.apsr".to_string() } else { "vmrs".to_string() },
                    VfpInsn::Vmsr { .. } => "vmsr".to_string(),
                };
                set.insert(tag);
                if cond != 0xE {
                    set.insert("vfp_conditional".to_string());
                }
            }
            ArmInsn::BlxImm { .. } => {
                set.insert("blx_imm".to_string());
            }
            _ => {}
        }
    }
    set
}

/// The checked-in case list for `tests/diff_vfp_50.rs`, relative to the crate. Pinned so
/// that new matches in `oras-decomp` cannot change (or reorder) the cases. Regenerate it
/// from the live decomp with `EONRS_REGEN_VFP_CASES=1 cargo test -p eonrs-diff --test diff_vfp_50`.
const VFP_CASES_FILE: &str = "cases/vfp50.csv";

/// Lift the pinned VFP cases into `lifted_vfp50.rs`.
fn generate_lifted_vfp50(decomp_dir: &PathBuf, manifest_dir: &PathBuf, image: &GameImage, out_dir: &PathBuf) {
    println!("cargo:rerun-if-changed={VFP_CASES_FILE}");
    println!("cargo:rerun-if-env-changed=EONRS_REGEN_VFP_CASES");
    let cases_path = manifest_dir.join(VFP_CASES_FILE);
    if env::var_os("EONRS_REGEN_VFP_CASES").is_some() {
        let csv = select_vfp50_cases(decomp_dir, image);
        fs::write(&cases_path, csv).expect("write cases/vfp50.csv");
        println!("cargo:warning=Regenerated {VFP_CASES_FILE} from {}", decomp_dir.display());
    }
    let csv = fs::read_to_string(&cases_path)
        .unwrap_or_else(|e| panic!("read {}: {e} (regenerate with EONRS_REGEN_VFP_CASES=1)", cases_path.display()));

    let mut out = String::from("// AUTO-GENERATED by eonrs-diff/build.rs from cases/vfp50.csv — DO NOT COMMIT.\n\n");
    out.push_str("pub struct DiffCaseVfp {\n    pub module: &'static str,\n    pub addr: u32,\n    pub size: usize,\n");
    out.push_str("    pub symbol: &'static str,\n    pub matched: bool,\n    pub features: &'static str,\n");
    out.push_str("    pub lifted: eonrs_cpu::LiftedFn,\n}\n\n");
    let mut entries = String::new();
    let mut lift_errors = String::new();
    for line in csv.lines().filter(|l| !l.starts_with('#') && !l.starts_with("module,") && !l.trim().is_empty()) {
        let parts: Vec<&str> = line.split(',').collect();
        assert_eq!(parts.len(), 5, "bad {VFP_CASES_FILE} row: {line}");
        let (module, symbol, matched) = (parts[0], parts[3], parts[4] == "1");
        let addr = u32::from_str_radix(parts[1].trim_start_matches("0x"), 16).expect("case addr");
        let size: usize = parts[2].parse().expect("case size");
        let bytes = get_fn_bytes(image, module, addr, size)
            .unwrap_or_else(|| panic!("{VFP_CASES_FILE}: {module}:0x{addr:08X} out of range"));
        let features = vfp_features(addr, bytes).into_iter().collect::<Vec<_>>().join(" ");
        match lift_arm_function(&LiftInput { module, symbol, entry_addr: addr, bytes, jump_tables: &[] }) {
            Ok(l) => {
                out.push_str(&l.rust_source);
                out.push('\n');
                writeln!(
                    entries,
                    "    DiffCaseVfp {{ module: {module:?}, addr: 0x{addr:08X}, size: {size}, symbol: {symbol:?}, matched: {matched}, features: {features:?}, lifted: {symbol} }},"
                )
                .unwrap();
            }
            Err(e) => writeln!(lift_errors, "    ({symbol:?}, {:?}),", e.to_string()).unwrap(),
        }
    }
    writeln!(out, "pub const CASES_VFP: &[DiffCaseVfp] = &[\n{entries}];\n").unwrap();
    writeln!(out, "pub const LIFT_ERRORS_VFP: &[(&'static str, &'static str)] = &[\n{lift_errors}];").unwrap();
    fs::write(out_dir.join("lifted_vfp50.rs"), out).expect("write lifted_vfp50.rs");
}

/// Choose the VFP cases from the live decomp: every matched VFP ARM function in
/// `matched.csv`, then op-diverse unmatched atlas VFP functions up to 50. Returns the
/// `cases/vfp50.csv` text, headed with the decomp commit it was taken from.
fn select_vfp50_cases(decomp_dir: &PathBuf, image: &GameImage) -> String {
    const TOTAL: usize = 50;
    const MAX_BODY: usize = 768;

    let mut arm_fns: Vec<(String, u32, usize)> = Vec::new();
    let fns_csv = fs::read_to_string(decomp_dir.join("config/as-v1.4/functions.csv"))
        .expect("read functions.csv");
    for line in fns_csv.lines().skip(1) {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 5 || parts[4] != "arm" {
            continue;
        }
        let (Ok(start), Ok(body)) = (u32::from_str_radix(parts[1], 16), parts[3].parse::<usize>()) else {
            continue;
        };
        if body >= 8 && body % 4 == 0 {
            arm_fns.push((parts[0].to_string(), start, body));
        }
    }

    let matched_csv = fs::read_to_string(decomp_dir.join("config/as-v1.4/matched.csv"))
        .expect("read matched.csv");
    let mut matched_names: HashMap<(String, u32), String> = HashMap::new();
    for line in matched_csv.lines().skip(1) {
        let parts: Vec<&str> = line.split(',').collect();
        if parts.len() < 2 {
            continue;
        }
        let Some((m, hx)) = parts[0].split_once(':') else { continue };
        let Ok(addr) = u32::from_str_radix(hx.trim_start_matches("0x"), 16) else { continue };
        matched_names.insert((m.to_string(), addr), parts[1].trim().to_string());
    }

    struct Pick {
        module: String,
        addr: u32,
        body: usize,
        symbol: String,
        matched: bool,
        features: Vec<String>,
    }
    let mut picks: Vec<Pick> = Vec::new();
    let mut seen: std::collections::HashSet<String> = std::collections::HashSet::new();
    let mut atlas_cands: Vec<(String, u32, usize, std::collections::BTreeSet<String>)> = Vec::new();

    let try_lift = |module: &str, addr: u32, body: usize, symbol: &str| -> Result<(), String> {
        let bytes = get_fn_bytes(image, module, addr, body).ok_or("bytes out of range")?;
        lift_arm_function(&LiftInput { module, symbol, entry_addr: addr, bytes, jump_tables: &[] })
            .map(|_| ())
            .map_err(|e| e.to_string())
    };

    for (module, addr, body) in &arm_fns {
        let Some(bytes) = get_fn_bytes(image, module, *addr, *body) else { continue };
        let feats = vfp_features(*addr, bytes);
        if !feats.iter().any(|f| f != "blx_imm") {
            continue;
        }
        if let Some(raw) = matched_names.get(&(module.clone(), *addr)) {
            let symbol = format!("{}_vfp", sanitize_ident(raw, module, *addr));
            if !seen.insert(symbol.clone()) {
                continue;
            }
            // Kept even when it fails to lift: the test reports it as a lift error.
            picks.push(Pick { module: module.clone(), addr: *addr, body: *body, symbol, matched: true, features: feats.into_iter().collect() });
        } else if *body <= MAX_BODY && !calls_without_saving_lr(bytes) {
            atlas_cands.push((module.clone(), *addr, *body, feats));
        }
    }

    // Greedy op-coverage selection over unmatched atlas VFP functions.
    let atlas_target = TOTAL.saturating_sub(picks.len());
    let mut covered: std::collections::BTreeSet<String> =
        picks.iter().flat_map(|p| p.features.iter().cloned()).collect();
    let mut atlas_picked = 0usize;
    while atlas_picked < atlas_target && !atlas_cands.is_empty() {
        let (best_idx, _) = atlas_cands
            .iter()
            .enumerate()
            .map(|(i, (m, a, b, f))| {
                let new = f.iter().filter(|x| !covered.contains(*x)).count() as i64;
                (i, (new * 1000 + f.len().min(12) as i64 * 10 - (*b as i64) / 64, std::cmp::Reverse((m.clone(), *a))))
            })
            .max_by(|x, y| x.1.cmp(&y.1))
            .unwrap();
        let (module, addr, body, feats) = atlas_cands.swap_remove(best_idx);
        let symbol = format!("f_{}_{addr:08X}_vfp", module.replace('.', "_"));
        if !seen.insert(symbol.clone()) {
            continue;
        }
        if try_lift(&module, addr, body, &symbol).is_ok() {
            covered.extend(feats.iter().cloned());
            picks.push(Pick { module, addr, body, symbol, matched: false, features: feats.into_iter().collect() });
            atlas_picked += 1;
        }
    }

    let commit = std::process::Command::new("git")
        .arg("-C")
        .arg(decomp_dir)
        .args(["rev-parse", "HEAD"])
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "unknown".into());
    let mut csv = String::new();
    writeln!(csv, "# Pinned case list for tests/diff_vfp_50.rs. GENERATED by crates/eonrs-diff/build/harness.rs").unwrap();
    writeln!(csv, "# (select_vfp50_cases) from oras-decomp commit {commit}. DO NOT EDIT; regenerate with").unwrap();
    writeln!(csv, "# EONRS_REGEN_VFP_CASES=1 cargo test -p eonrs-diff --test diff_vfp_50").unwrap();
    writeln!(csv, "module,addr,size,symbol,matched").unwrap();
    for p in &picks {
        writeln!(csv, "{},0x{:08X},{},{},{}", p.module, p.addr, p.body, p.symbol, u8::from(p.matched)).unwrap();
    }
    csv
}

/// True when the function makes a call (`BL`/`BLX`) but never spills LR. Such code only
/// calls noreturn helpers (e.g. assert/abort thunks), which a returning mock callee cannot
/// model faithfully (the final `bx lr` would re-enter the function), so atlas picks skip it.
fn calls_without_saving_lr(bytes: &[u8]) -> bool {
    let mut calls = false;
    let mut saves_lr = false;
    for c in bytes.chunks_exact(4) {
        let w = u32::from_le_bytes([c[0], c[1], c[2], c[3]]);
        let cond = w >> 28;
        if (w >> 24) & 0xF == 0b1011 && cond != 0xF || (w >> 25) == 0b1111_101 || (w & 0x0FFF_FFF0) == 0x012F_FF30 {
            calls = true;
        }
        // STMDB SP!, {..., lr} or STR lr, [sp, #-imm]!
        if (w & 0x0FFF_4000) == 0x092D_4000 || (w & 0x0FFF_F000) == 0x052D_E000 {
            saves_lr = true;
        }
    }
    calls && !saves_lr
}

fn get_fn_bytes<'a>(image: &'a GameImage, module: &str, addr: u32, size: usize) -> Option<&'a [u8]> {
    if module == "code.bin" || module == "main" {
        let base = image.code_bin.text.vaddr;
        let off = addr.checked_sub(base)? as usize;
        image.code_bin.text_bytes().get(off..off + size)
    } else {
        let cro = image.cros.get(module)?;
        let off = addr as usize;
        cro.raw_bytes.get(off..off + size)
    }
}

fn classify_arm_bytes(entry: u32, bytes: &[u8]) -> (bool, bool, bool, bool) {
    let end = entry.saturating_add(bytes.len() as u32);
    let mut has_vfp = false;
    let mut has_call = false;
    let mut has_loop = false;
    let mut has_cond = false;
    for (idx, chunk) in bytes.chunks_exact(4).enumerate() {
        let pc = entry.saturating_add((idx as u32) * 4);
        let w = u32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        let cond = w >> 28;
        let op27_25 = (w >> 25) & 7;
        if (op27_25 == 6 || op27_25 == 7) && ((w >> 8) & 0xE) == 0xA {
            has_vfp = true;
            break;
        }
        if cond == 0xF {
            has_vfp = true;
            break;
        }
        if cond != 0xE {
            has_cond = true;
        }
        if op27_25 == 5 {
            if ((w >> 24) & 1) != 0 {
                has_call = true;
            } else {
                let imm = w & 0x00FF_FFFF;
                let signed = if (imm & 0x0080_0000) != 0 {
                    (imm | 0xFF00_0000) as i32
                } else {
                    imm as i32
                };
                let tgt = ((pc as i64) + 8 + ((signed as i64) << 2)) as u32;
                if tgt >= entry && tgt <= pc {
                    has_loop = true;
                } else if tgt < entry || tgt >= end {
                    has_call = true;
                }
            }
        } else if (w & 0x0FFF_FFF0) == 0x012F_FF30 {
            // BLX (register): the old mask 0x0FFFFFD0 dropped bit 5, so this never matched.
            has_call = true;
        }
    }
    (has_vfp, has_call, has_loop, has_cond)
}

fn sanitize_ident(sym: &str, module: &str, addr: u32) -> String {
    let cleaned: String = sym
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' })
        .collect();
    if cleaned.is_empty() || cleaned.starts_with(|c: char| c.is_ascii_digit()) {
        format!("f_{module}_{addr:08X}")
    } else {
        cleaned
    }
}
