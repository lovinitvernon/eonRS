//! JSON-lines stdio runner for `eonrs_diff::arm_ref::run_arm_ref`, used by
//! `scripts/verify_arm_ref_unicorn.py` to cross-check `arm_ref` against `unicorn-engine`.

use std::io::{self, BufRead, Write};

use eonrs_diff::arm_ref::{run_arm_ref, RETURN_SENTINEL};
use eonrs_runtime::{CpuState, GuestMemory};
use serde::{Deserialize, Serialize};

#[derive(Deserialize)]
struct CaseIn {
    entry_addr: u32,
    #[serde(default)]
    thumb: bool,
    code_hex: String,
    r: [u32; 15],
    n: bool,
    z: bool,
    c: bool,
    v: bool,
    #[serde(default)]
    q: bool,
    #[serde(default)]
    ge: u8,
    mem_base: u32,
    mem_hex: String,
    #[serde(default)]
    vfp: [u32; 32],
    #[serde(default)]
    fpscr: u32,
}

#[derive(Serialize)]
struct CaseOut {
    thumb: bool,
    ok: bool,
    error: Option<String>,
    r: [u32; 15],
    n: bool,
    z: bool,
    c: bool,
    v: bool,
    q: bool,
    ge: u8,
    mem_hex: String,
    vfp: [u32; 32],
    fpscr: u32,
}

fn decode_hex(s: &str) -> Vec<u8> {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks_exact(2) {
        let hi = (pair[0] as char).to_digit(16).unwrap_or(0) as u8;
        let lo = (pair[1] as char).to_digit(16).unwrap_or(0) as u8;
        out.push((hi << 4) | lo);
    }
    out
}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0xF) as usize] as char);
    }
    out
}

fn main() {
    let stdin = io::stdin();
    let mut stdout = io::stdout();

    for line in stdin.lock().lines() {
        let line = line.expect("read stdin");
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let inp: CaseIn = serde_json::from_str(trimmed).expect("parse CaseIn");
        let code = decode_hex(&inp.code_hex);
        let mem_bytes = decode_hex(&inp.mem_hex);

        let mut mem = GuestMemory {
            base_vaddr: inp.mem_base,
            data: mem_bytes,
            wrap_addresses: false, paged: None,
        };
        let mut cpu = CpuState::default();
        cpu.r[..15].copy_from_slice(&inp.r);
        cpu.r[14] = RETURN_SENTINEL;
        cpu.thumb = inp.thumb;
        cpu.n = inp.n;
        cpu.z = inp.z;
        cpu.c = inp.c;
        cpu.v = inp.v;
        cpu.q = inp.q;
        cpu.ge = inp.ge & 0xF;
        cpu.vfp = inp.vfp;
        cpu.fpscr = inp.fpscr;

        let res = run_arm_ref(inp.entry_addr, &code, &mut cpu, &mut mem, 4096);
        let mut r_out = [0u32; 15];
        r_out.copy_from_slice(&cpu.r[..15]);

        let out = CaseOut {
            thumb: cpu.thumb,
            ok: res.is_ok(),
            error: res.err(),
            r: r_out,
            n: cpu.n,
            z: cpu.z,
            c: cpu.c,
            v: cpu.v,
            q: cpu.q,
            ge: cpu.ge,
            mem_hex: encode_hex(&mem.data),
            vfp: cpu.vfp,
            fpscr: cpu.fpscr,
        };
        writeln!(stdout, "{}", serde_json::to_string(&out).unwrap()).unwrap();
        stdout.flush().unwrap();
    }
}
