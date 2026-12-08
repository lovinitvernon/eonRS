//! Differential test suite: runs all 20 lifted ARMv6K Rust functions against the
//! independent ARMv6K reference interpreter (`arm_ref::run_arm_ref`) on identical
//! randomized registers (r0..r14), randomized initial CPSR flags (N/Z/C/V), and
//! randomized 16 KiB guest memory, comparing ALL registers, ALL flags, and ALL memory.

#![cfg(has_diff_targets)]

use std::env;
use std::path::PathBuf;

use eonrs_diff::arm_ref::{run_arm_ref, RETURN_SENTINEL};
use eonrs_diff::lifted;
use eonrs_loader::{GameImage, LoadOptions};
use eonrs_runtime::{CpuState, GuestMemory, LiftedFn, RuntimeCtx};

struct Rng(u64);
impl Rng {
    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    fn next_u32(&mut self) -> u32 {
        (self.next_u64() >> 32) as u32
    }
    fn next_bool(&mut self) -> bool {
        (self.next_u32() & 1) != 0
    }
    fn fill_bytes(&mut self, buf: &mut [u8]) {
        for chunk in buf.chunks_mut(4) {
            let v = self.next_u32().to_le_bytes();
            for (dst, &src) in chunk.iter_mut().zip(v.iter()) {
                *dst = src;
            }
        }
    }
}

const RAM_BASE: u32 = 0x0800_0000;
const RAM_SIZE: usize = 0x4000;
const OBJ_ADDR: u32 = RAM_BASE + 0x0100;
const SP_ADDR: u32 = RAM_BASE + 0x3F00;
const TRIALS: usize = 200;

enum ArgKind {
    PureScalar,
    ThisOnly,
    ThisAndBool,
    ThisAndIndex4,
}

struct Case {
    module: &'static str,
    addr: u32,
    size: usize,
    symbol: &'static str,
    kind: ArgKind,
    lifted: LiftedFn,
}

const CASES: &[Case] = &[
    Case { module: "DllBattle", addr: 0x000502EC, size: 12, symbol: "f_DllBattle_000502EC", kind: ArgKind::PureScalar,    lifted: lifted::f_DllBattle_000502EC },
    Case { module: "DllBattle", addr: 0x000A748C, size: 12, symbol: "f_DllBattle_000A748C", kind: ArgKind::PureScalar,    lifted: lifted::f_DllBattle_000A748C },
    Case { module: "DllBattle", addr: 0x00015D64, size: 20, symbol: "f_DllBattle_00015D64", kind: ArgKind::PureScalar,    lifted: lifted::f_DllBattle_00015D64 },
    Case { module: "DllBattle", addr: 0x000CDEFC, size: 24, symbol: "f_DllBattle_000CDEFC", kind: ArgKind::PureScalar,    lifted: lifted::f_DllBattle_000CDEFC },
    Case { module: "DllField",  addr: 0x000D9E8C, size: 12, symbol: "f_DllField_000D9E8C",  kind: ArgKind::PureScalar,    lifted: lifted::f_DllField_000D9E8C },
    Case { module: "DllBattle", addr: 0x0004660C, size: 28, symbol: "f_DllBattle_0004660C", kind: ArgKind::ThisOnly,      lifted: lifted::f_DllBattle_0004660C },
    Case { module: "DllBattle", addr: 0x0004F578, size: 28, symbol: "f_DllBattle_0004F578", kind: ArgKind::ThisOnly,      lifted: lifted::f_DllBattle_0004F578 },
    Case { module: "DllField",  addr: 0x000152A4, size: 28, symbol: "f_DllField_000152A4",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_000152A4 },
    Case { module: "DllField",  addr: 0x000271B0, size: 28, symbol: "f_DllField_000271B0",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_000271B0 },
    Case { module: "DllField",  addr: 0x000871F4, size: 28, symbol: "f_DllField_000871F4",  kind: ArgKind::ThisAndBool,   lifted: lifted::f_DllField_000871F4 },
    Case { module: "DllField",  addr: 0x0008AED4, size: 28, symbol: "f_DllField_0008AED4",  kind: ArgKind::ThisAndIndex4, lifted: lifted::f_DllField_0008AED4 },
    Case { module: "DllField",  addr: 0x000D8E40, size: 28, symbol: "f_DllField_000D8E40",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_000D8E40 },
    Case { module: "DllBattle", addr: 0x00003ED0, size: 24, symbol: "f_DllBattle_00003ED0", kind: ArgKind::ThisOnly,      lifted: lifted::f_DllBattle_00003ED0 },
    Case { module: "DllBattle", addr: 0x0002BE58, size: 24, symbol: "f_DllBattle_0002BE58", kind: ArgKind::ThisOnly,      lifted: lifted::f_DllBattle_0002BE58 },
    Case { module: "DllField",  addr: 0x00026BCC, size: 24, symbol: "f_DllField_00026BCC",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_00026BCC },
    Case { module: "DllField",  addr: 0x00037B0C, size: 24, symbol: "f_DllField_00037B0C",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_00037B0C },
    Case { module: "DllField",  addr: 0x00039808, size: 24, symbol: "f_DllField_00039808",  kind: ArgKind::ThisAndBool,   lifted: lifted::f_DllField_00039808 },
    Case { module: "DllField",  addr: 0x0007F2E8, size: 24, symbol: "f_DllField_0007F2E8",  kind: ArgKind::ThisOnly,      lifted: lifted::f_DllField_0007F2E8 },
    Case { module: "DllBattle", addr: 0x000508A8, size: 20, symbol: "f_DllBattle_000508A8", kind: ArgKind::ThisOnly,      lifted: lifted::f_DllBattle_000508A8 },
    Case { module: "DllField",  addr: 0x000E5E98, size: 12, symbol: "f_DllField_000E5E98",  kind: ArgKind::ThisAndIndex4, lifted: lifted::f_DllField_000E5E98 },
];

#[test]
fn differential_20_lifted_rust_vs_arm_interpreter() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decomp_dir = env::var("ORAS_DECOMP_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("..").join("..").join("..").join("oras-decomp"));
    let orig_dir = env::var("ORAS_ORIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| decomp_dir.join("orig").join("as-v1.4"));

    let opts = LoadOptions::from_orig_dir(&orig_dir).expect("load orig dir");
    let image = GameImage::load(&opts).expect("load ORAS binaries");

    let mut rng = Rng(0xA11C_E04E_5253_1234);
    let mut agreed = 0usize;
    let mut failures: Vec<String> = Vec::new();

    for case in CASES {
        let cro = image.cros.get(case.module).expect("CRO present");
        let code_bytes = &cro.raw_bytes[case.addr as usize..case.addr as usize + case.size];

        let mut case_ok = true;
        for t in 0..TRIALS {
            let mut mem_lifted = GuestMemory::new(RAM_BASE, RAM_SIZE);
            rng.fill_bytes(&mut mem_lifted.data);
            let mut mem_ref = mem_lifted.clone();

            let mut cpu_lifted = CpuState::default();
            for reg in 0..=12 {
                cpu_lifted.r[reg] = rng.next_u32();
            }
            match case.kind {
                ArgKind::PureScalar => {}
                ArgKind::ThisOnly => {
                    cpu_lifted.r[0] = OBJ_ADDR;
                }
                ArgKind::ThisAndBool => {
                    cpu_lifted.r[0] = OBJ_ADDR;
                    cpu_lifted.r[1] = (t & 1) as u32;
                }
                ArgKind::ThisAndIndex4 => {
                    cpu_lifted.r[0] = OBJ_ADDR;
                    cpu_lifted.r[1] = (t % 4) as u32;
                }
            }
            cpu_lifted.r[13] = SP_ADDR;
            cpu_lifted.r[14] = RETURN_SENTINEL;
            cpu_lifted.n = rng.next_bool();
            cpu_lifted.z = rng.next_bool();
            cpu_lifted.c = rng.next_bool();
            cpu_lifted.v = rng.next_bool();

            let mut cpu_ref = cpu_lifted.clone();
            let mut rt = RuntimeCtx::default();

            (case.lifted)(&mut cpu_lifted, &mut mem_lifted, &mut rt);
            run_arm_ref(case.addr, code_bytes, &mut cpu_ref, &mut mem_ref, 1024)
                .expect("reference ARM interpreter execution");

            // Compare ALL 15 registers r0..r14, ALL 4 CPSR flags (N/Z/C/V), thumb bit, and ALL 16 KiB guest memory!
            let regs_eq = cpu_lifted.r[0..15] == cpu_ref.r[0..15];
            let flags_eq = cpu_lifted.n == cpu_ref.n
                && cpu_lifted.z == cpu_ref.z
                && cpu_lifted.c == cpu_ref.c
                && cpu_lifted.v == cpu_ref.v
                && cpu_lifted.thumb == cpu_ref.thumb;
            let mem_eq = mem_lifted.data == mem_ref.data;

            if !(regs_eq && flags_eq && mem_eq) {
                case_ok = false;
                failures.push(format!(
                    "{} trial {t}: regs_eq={regs_eq} flags_eq={flags_eq} mem_eq={mem_eq}",
                    case.symbol
                ));
                break;
            }
        }

        if case_ok {
            agreed += 1;
        }
    }

    println!(
        "=== Lifted Rust vs Reference ARMv6K Interpreter: {agreed} / {} agreed on ALL r0..r14, N/Z/C/V flags, and 16 KiB guest memory ({} trials each = {} runs) ===",
        CASES.len(),
        TRIALS,
        agreed * TRIALS
    );
    if !failures.is_empty() {
        for f in &failures {
            println!("  MISMATCH: {f}");
        }
    }
    assert_eq!(agreed, CASES.len(), "disagreements: {failures:?}");
}
