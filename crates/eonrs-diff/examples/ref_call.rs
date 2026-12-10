//! Run one guest function under the reference interpreter on memory dumps (debugging aid).
//!
//! `cargo run --release -p eonrs-diff --example ref_call -- --code FILE@0xBASE
//!  [--mem FILE@0xBASE]... --entry 0xADDR [--r0 X ..--r3 X] [--sp X] [--out 0xADDR:LEN:FILE]`
//!
//! `--code` is the executable range (main + loaded modules); `--mem` adds data regions
//! (stack, heap buffers). The function runs from `--entry` with `lr` set to the return
//! sentinel until it returns; `r0`/`r1` are printed and `--out` writes a memory range.

use eonrs_cpu::{CpuState, GuestMemory};
use eonrs_diff::arm_ref::{run_arm_ref_with_calls, RETURN_SENTINEL};

fn num(s: &str) -> u32 {
    let s = s.trim();
    s.strip_prefix("0x").map_or_else(|| s.parse().expect("number"), |h| u32::from_str_radix(h, 16).expect("hex"))
}

fn file_at(s: &str) -> (Vec<u8>, u32) {
    let (f, b) = s.rsplit_once('@').expect("FILE@0xBASE");
    (std::fs::read(f).unwrap_or_else(|e| panic!("{f}: {e}")), num(b))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut mem = GuestMemory::new_paged();
    let mut cpu = CpuState::default();
    let (mut code, mut code_base, mut entry, mut outs) = (Vec::new(), 0, 0, Vec::new());
    let mut i = 0;
    while i < args.len() {
        let v = &args[i + 1];
        match args[i].as_str() {
            "--code" | "--mem" => {
                let (bytes, base) = file_at(v);
                mem.pages().map_new(base & !0xFFF, ((base & 0xFFF) + bytes.len() as u32 + 0xFFF) & !0xFFF);
                mem.write_bytes(base, &bytes);
                if args[i] == "--code" {
                    (code, code_base) = (bytes, base);
                }
            }
            "--entry" => entry = num(v),
            "--sp" => cpu.r[13] = num(v),
            "--out" => outs.push(v.clone()),
            r if r.starts_with("--r") => cpu.r[r[3..].parse::<usize>().expect("register")] = num(v),
            other => panic!("unknown argument {other}"),
        }
        i += 2;
    }
    cpu.r[14] = RETURN_SENTINEL;
    // The code is addressed from `code_base`; the interpreter maps it at its entry.
    let code = &code[(entry & !1).checked_sub(code_base).expect("entry inside --code") as usize..];
    let mut externals = 0u32;
    let res = run_arm_ref_with_calls(entry, code, &mut cpu, &mut mem, 200_000_000, &mut |t, _, _| {
        externals += 1;
        eprintln!("external call to 0x{t:08X}");
    });
    println!("result {res:?} r0 0x{:08X} r1 0x{:08X} external calls {externals}", cpu.r[0], cpu.r[1]);
    for o in outs {
        let p: Vec<&str> = o.splitn(3, ':').collect();
        let (a, n) = (num(p[0]), num(p[1]));
        let mut b = vec![0u8; n as usize];
        mem.read_bytes(a, &mut b);
        std::fs::write(p[2], b).expect("write --out");
    }
}
