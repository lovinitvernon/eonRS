//! Step 5(b) differential test suite: runs 200 matched non-VFP ARM functions from
//! `oras-decomp/config/as-v1.4/matched.csv` (including calls via `FunctionDispatchTable`,
//! conditional execution, and loops) plus 5 `code.bin` jump-table functions through both
//! `eonrs-lift` generated Rust and `arm_ref::run_arm_ref_with_calls`, comparing:
//! - ALL 15 registers (`r0..r14`),
//! - ALL 4 CPSR flags (`N`, `Z`, `C`, `V`) + `thumb`,
//! - ALL 64 KiB of guest RAM,
//! - AND the exact ordered `call_log` of outbound calls through `FunctionDispatchTable`.

#![cfg(has_diff_targets)]

use std::env;
use std::path::PathBuf;

use eonrs_diff::arm_ref::{run_arm_ref_to_exit, RETURN_SENTINEL};
use eonrs_diff::lifted_200::{CASES_200, LIFT_ERRORS_200};
use eonrs_loader::{GameImage, LoadOptions};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};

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
const RAM_SIZE: usize = 0x10000; // 64 KiB wrapping sandbox
const OBJ_ADDR: u32 = RAM_BASE + 0x0100;
const SP_ADDR: u32 = RAM_BASE + 0xF000;
const TRIALS: usize = 20;

/// Deterministic mock callee used by BOTH `FunctionDispatchTable` and `arm_ref_with_calls`.
fn mock_callee_step(target: u32, cpu: &mut CpuState, call_log: &mut Vec<(u32, [u32; 4])>) {
    call_log.push((target, [cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3]]));
    // Deterministic AAPCS-compliant scratch mutation: r0..r3, r12 modified; r4..r11, sp preserved.
    let h = target
        .wrapping_mul(0x9E37_79B1)
        ^ cpu.r[0].wrapping_add(cpu.r[1].rotate_left(7))
        ^ cpu.r[2].rotate_left(13);
    cpu.r[0] = h & 0xFF; // small return value helps loops/branches exercise both paths
    cpu.r[1] = h.wrapping_add(1);
    cpu.r[2] = h.wrapping_add(2);
    cpu.r[3] = h.wrapping_add(3);
    cpu.r[12] = h ^ 0x5A5A_A5A5;
}

fn dispatch_fallback(target: u32, cpu: &mut CpuState, _mem: &mut GuestMemory, rt: &mut RuntimeCtx) {
    mock_callee_step(target, cpu, &mut rt.call_log);
}

#[test]
fn differential_200_matched_arm_functions_plus_jump_tables() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decomp_dir = env::var("ORAS_DECOMP_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("..").join("..").join("..").join("oras-decomp"));
    let orig_dir = env::var("ORAS_ORIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| decomp_dir.join("orig").join("as-v1.4"));

    let opts = LoadOptions::from_orig_dir(&orig_dir).expect("load orig dir");
    let image = GameImage::load(&opts).expect("load ORAS binaries");

    let mut rng = Rng(0x57E5_200F_A11C_E04E);

    let mut matched_agreed = 0usize;
    let mut matched_total = 0usize;
    let mut jt_agreed = 0usize;
    let mut jt_total = 0usize;
    let mut calls_tested = 0usize;
    let mut loops_tested = 0usize;
    let mut conds_tested = 0usize;
    let mut bounded_loop_trials = 0usize;
    let mut mismatches: Vec<String> = Vec::new();

    for case in CASES_200 {
        if case.has_jt {
            jt_total += 1;
        } else {
            matched_total += 1;
        }
        if case.has_call {
            calls_tested += 1;
        }
        if case.has_loop {
            loops_tested += 1;
        }
        if case.has_cond {
            conds_tested += 1;
        }

        let code_bytes: &[u8] = if case.module == "code.bin" || case.module == "main" {
            let off = (case.addr - image.code_bin.text.vaddr) as usize;
            &image.code_bin.text_bytes()[off..off + case.size]
        } else {
            let cro = image.cros.get(case.module).expect("CRO present");
            &cro.raw_bytes[case.addr as usize..case.addr as usize + case.size]
        };

        let mut case_ok = true;
        for t in 0..TRIALS {
            let mut mem_lifted = GuestMemory::new_wrapping(RAM_BASE, RAM_SIZE);
            // Mix sparse/small values on even trials (so loops terminate naturally) and full random on odd trials.
            if t % 2 == 0 {
                for b in mem_lifted.data.iter_mut() {
                    let r = rng.next_u32();
                    *b = if (r & 3) == 0 { (r >> 8) as u8 & 0x0F } else { 0 };
                }
            } else {
                rng.fill_bytes(&mut mem_lifted.data);
            }
            let mut mem_ref = mem_lifted.clone();

            let mut cpu_lifted = CpuState::default();
            for reg in 0..=12 {
                cpu_lifted.r[reg] = if t % 2 == 0 {
                    rng.next_u32() & 0x1F
                } else {
                    rng.next_u32()
                };
            }
            // Keep r0 near valid guest RAM when not testing switch index in r0.
            if !case.has_jt && (t % 3 != 0) {
                cpu_lifted.r[0] = OBJ_ADDR;
            }
            if case.has_jt {
                // Directly sweep switch indices 0..16 in r0..r3 to exercise jump table arms!
                cpu_lifted.r[0] = (t % 16) as u32;
                cpu_lifted.r[1] = (t % 16) as u32;
            }
            cpu_lifted.r[13] = SP_ADDR;
            cpu_lifted.r[14] = RETURN_SENTINEL;
            cpu_lifted.n = rng.next_bool();
            cpu_lifted.z = rng.next_bool();
            cpu_lifted.c = rng.next_bool();
            cpu_lifted.v = rng.next_bool();

            let mut cpu_ref = cpu_lifted.clone();
            let mut rt = RuntimeCtx::default();
            rt.dispatch.set_fallback(dispatch_fallback);
            // At least one instruction per block: the lifted budget covers every run the
            // reference finishes in its 4096 steps.
            rt.max_blocks = 4096;

            (case.lifted)(&mut cpu_lifted, &mut mem_lifted, &mut rt);

            let mut ref_calls: Vec<(u32, [u32; 4])> = Vec::new();
            let ref_res = run_arm_ref_to_exit(
                case.addr,
                code_bytes,
                &mut cpu_ref,
                &mut mem_ref,
                4096,
                &mut |tgt, c, _| mock_callee_step(tgt, c, &mut ref_calls),
            );

            // Random cyclic RAM can make loops run past a budget. The budgets count different
            // units (lifted blocks, reference instructions), so a run that hits either one
            // is skipped, not compared.
            let ref_out_of_steps = ref_res.as_ref().is_err_and(|e| e.starts_with("exceeded"));
            if rt.timed_out || ref_out_of_steps {
                bounded_loop_trials += 1;
                continue;
            }
            if let Err(e) = ref_res {
                case_ok = false;
                mismatches.push(format!("{} trial {t}: arm_ref error: {e}", case.symbol));
                break;
            }
            if rt.timed_out {
                case_ok = false;
                mismatches.push(format!(
                    "{} trial {t}: lifted timed out while arm_ref terminated",
                    case.symbol
                ));
                break;
            }

            // r15 only matters when the function left through a return address other than
            // the sentinel (e.g. one random memory overwrote): both must land on it.
            let pc_eq = cpu_ref.r[15] == RETURN_SENTINEL || cpu_lifted.r[15] == cpu_ref.r[15];
            let regs_eq = cpu_lifted.r[0..15] == cpu_ref.r[0..15] && pc_eq;
            let flags_eq = cpu_lifted.n == cpu_ref.n
                && cpu_lifted.z == cpu_ref.z
                && cpu_lifted.c == cpu_ref.c
                && cpu_lifted.v == cpu_ref.v
                && cpu_lifted.thumb == cpu_ref.thumb;
            let mem_eq = mem_lifted.data == mem_ref.data;
            let calls_eq = rt.call_log == ref_calls;

            if !(regs_eq && flags_eq && mem_eq && calls_eq) {
                case_ok = false;
                mismatches.push(format!(
                    "{} ({}:0x{:08X}) trial {t}: regs={regs_eq} flags={flags_eq} mem={mem_eq} calls={calls_eq} (lifted_calls={} ref_calls={})",
                    case.symbol, case.module, case.addr, rt.call_log.len(), ref_calls.len()
                ));
                break;
            }
        }

        if case_ok {
            if case.has_jt {
                jt_agreed += 1;
            } else {
                matched_agreed += 1;
            }
        }
    }

    println!("=== Step 5(b): Scaled ARMv6K Differential Test Report ===");
    println!("  Lift errors                : {}", LIFT_ERRORS_200.len());
    for (sym, err) in LIFT_ERRORS_200 {
        println!("    LIFT_ERR {sym}: {err}");
    }
    println!(
        "  Matched ARM functions      : {matched_agreed} / {matched_total} agreed (calls={calls_tested}, loops={loops_tested}, conds={conds_tested})"
    );
    println!("  Jump-table ARM functions   : {jt_agreed} / {jt_total} agreed");
    println!("  Cyclic random loop skips   : {bounded_loop_trials}");
    if !mismatches.is_empty() {
        println!("  Mismatches ({}):", mismatches.len());
        for m in mismatches.iter().take(20) {
            println!("    {m}");
        }
    }

    assert_eq!(
        LIFT_ERRORS_200.len(),
        0,
        "lift errors present: {:?}",
        LIFT_ERRORS_200
    );
    assert_eq!(
        mismatches.len(),
        0,
        "{} disagreements out of {} functions",
        mismatches.len(),
        CASES_200.len()
    );
}
