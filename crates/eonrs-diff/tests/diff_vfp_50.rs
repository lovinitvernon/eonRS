//! Step 6A differential test: every matched VFP ARM function from
//! `oras-decomp/config/as-v1.4/matched.csv` plus op-diverse unmatched atlas VFP functions,
//! run through both `eonrs-lift` generated Rust and `arm_ref::run_arm_ref_with_calls`.
//! Compares r0..r14, NZCV + thumb, all 32 VFP single registers and FPSCR bit-for-bit,
//! 64 KiB of guest RAM, and the ordered outbound call log.
//!
//! The cases come from the checked-in `cases/vfp50.csv` (see `build/harness.rs`), and
//! each case seeds its own random stream from its address, so a case's trials do not
//! depend on which cases come before it.

#![cfg(has_diff_targets)]

use std::env;
use std::path::PathBuf;

use eonrs_diff::arm_ref::{run_arm_ref_with_calls, RETURN_SENTINEL};
use eonrs_diff::lifted_vfp50::{CASES_VFP, LIFT_ERRORS_VFP};
use eonrs_loader::{GameImage, LoadOptions};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};

struct Rng(u64);
impl Rng {
    fn next_u32(&mut self) -> u32 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 32) as u32
    }
    fn next_bool(&mut self) -> bool {
        (self.next_u32() & 1) != 0
    }
    /// Mostly ordinary floats, with NaN / infinity / denormal / signed zero mixed in.
    fn float_bits(&mut self) -> u32 {
        let sign = self.next_u32() & 0x8000_0000;
        match self.next_u32() % 16 {
            0 => sign,
            1 => sign | 0x7F80_0000,
            2 => sign | 0x7FC0_0000 | (self.next_u32() & 0x3F_FFFF),
            3 => sign | 0x7F80_0001 | (self.next_u32() & 0x1F_FFFF),
            4 => sign | (self.next_u32() & 0x7F_FFFF),
            5..=9 => ((self.next_u32() % 2000) as f32 / 8.0 - 125.0).to_bits(),
            _ => sign | ((self.next_u32() % 60 + 97) << 23) | (self.next_u32() & 0x7F_FFFF),
        }
    }
}

const RAM_BASE: u32 = 0x0800_0000;
const RAM_SIZE: usize = 0x10000;
const OBJ_ADDR: u32 = RAM_BASE + 0x0100;
const SP_ADDR: u32 = RAM_BASE + 0xF000;
const TRIALS: usize = 20;

type CallLog = Vec<(u32, [u32; 4], u32)>;

/// Deterministic AAPCS-VFP mock callee shared by both engines: clobbers r0-r3, r12 and
/// s0 (the hard-float return register), and returns to the caller's instruction set.
fn mock_callee_step(target: u32, cpu: &mut CpuState, log: &mut CallLog) {
    log.push((target, [cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3]], cpu.vfp[0]));
    let h = target.wrapping_mul(0x9E37_79B1)
        ^ cpu.r[0].wrapping_add(cpu.r[1].rotate_left(7))
        ^ cpu.r[2].rotate_left(13)
        ^ cpu.vfp[0].rotate_left(3);
    cpu.r[0] = h & 0xFF;
    cpu.r[1] = h.wrapping_add(1);
    cpu.r[2] = h.wrapping_add(2);
    cpu.r[3] = h.wrapping_add(3);
    cpu.r[12] = h ^ 0x5A5A_A5A5;
    cpu.vfp[0] = (h & 0x7F_FFFF) | 0x3F80_0000;
    cpu.thumb = (cpu.r[14] & 1) != 0;
}

thread_local! {
    static LIFTED_LOG: std::cell::RefCell<CallLog> = const { std::cell::RefCell::new(Vec::new()) };
}

fn dispatch_fallback(target: u32, cpu: &mut CpuState, _mem: &mut GuestMemory, _rt: &mut RuntimeCtx) {
    LIFTED_LOG.with(|l| mock_callee_step(target, cpu, &mut l.borrow_mut()));
}

#[test]
fn differential_vfp_matched_plus_atlas() {
    let manifest_dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    let decomp_dir = env::var("ORAS_DECOMP_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| manifest_dir.join("..").join("..").join("..").join("oras-decomp"));
    let orig_dir = env::var("ORAS_ORIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| decomp_dir.join("orig").join("as-v1.4"));
    let image = GameImage::load(&LoadOptions::from_orig_dir(&orig_dir).expect("orig dir")).expect("load image");

    let (mut matched_ok, mut matched_total, mut atlas_ok, mut atlas_total) = (0, 0, 0, 0);
    let mut loop_skips = 0usize;
    let mut clobbered_returns = 0usize;
    let mut mismatches: Vec<String> = Vec::new();
    let mut feature_union: std::collections::BTreeSet<&str> = std::collections::BTreeSet::new();

    for case in CASES_VFP {
        feature_union.extend(case.features.split(' '));
        if case.matched {
            matched_total += 1;
        } else {
            atlas_total += 1;
        }
        let code: &[u8] = if case.module == "code.bin" {
            let off = (case.addr - image.code_bin.text.vaddr) as usize;
            &image.code_bin.text_bytes()[off..off + case.size]
        } else {
            let cro = image.cros.get(case.module).expect("CRO present");
            &cro.raw_bytes[case.addr as usize..case.addr as usize + case.size]
        };

        let mut rng = Rng(0x0F9F_5EED_0006_A11C ^ (u64::from(case.addr) << 16) ^ case.module.bytes().fold(0u64, |h, b| h.rotate_left(5) ^ u64::from(b)));
        let mut case_ok = true;
        for t in 0..TRIALS {
            let mut mem_lifted = GuestMemory::new_wrapping(RAM_BASE, RAM_SIZE);
            for chunk in mem_lifted.data.chunks_mut(4) {
                let v = if t % 2 == 0 { rng.float_bits() & 0x0F0F_0F0F } else { rng.float_bits() };
                chunk.copy_from_slice(&v.to_le_bytes());
            }
            let mut mem_ref = mem_lifted.clone();

            let mut cpu_lifted = CpuState::default();
            for reg in 0..=12 {
                cpu_lifted.r[reg] = if t % 2 == 0 { rng.next_u32() & 0x1F } else { rng.next_u32() };
            }
            if t % 3 != 0 {
                cpu_lifted.r[0] = OBJ_ADDR;
            }
            for s in cpu_lifted.vfp.iter_mut() {
                *s = rng.float_bits();
            }
            // Trials alternate the 3DS-like default (round-to-nearest, no FZ/DN) and a random
            // RMode/FZ/DN/NZCV configuration.
            cpu_lifted.fpscr = if t % 4 == 3 { rng.next_u32() & 0xF3C0_009F } else { 0 };
            cpu_lifted.r[13] = SP_ADDR;
            cpu_lifted.r[14] = RETURN_SENTINEL;
            cpu_lifted.n = rng.next_bool();
            cpu_lifted.z = rng.next_bool();
            cpu_lifted.c = rng.next_bool();
            cpu_lifted.v = rng.next_bool();
            let mut cpu_ref = cpu_lifted.clone();

            let mut rt = RuntimeCtx::default();
            rt.dispatch.set_fallback(dispatch_fallback);
            // Each lifted block retires between 1 and `insns` guest instructions, so with a
            // lifted budget of BLOCKS and an arm_ref budget of BLOCKS*insns steps, a lifted
            // run that finishes always lets arm_ref finish too. A lifted timeout only counts
            // as a disagreement when arm_ref finished within BLOCKS steps.
            const BLOCKS: usize = 4096;
            let insns = (case.size / 4).max(1);
            rt.max_blocks = BLOCKS as u32;
            LIFTED_LOG.with(|l| l.borrow_mut().clear());
            (case.lifted)(&mut cpu_lifted, &mut mem_lifted, &mut rt);
            let lifted_log = LIFTED_LOG.with(|l| l.borrow().clone());

            let mut ref_log: CallLog = Vec::new();
            let ref_res = run_arm_ref_with_calls(case.addr, code, &mut cpu_ref, &mut mem_ref, BLOCKS * insns, &mut |tgt, c, _| {
                mock_callee_step(tgt, c, &mut ref_log)
            });

            if rt.timed_out && ref_res.as_ref().map_or(true, |&steps| steps > BLOCKS) {
                loop_skips += 1;
                continue;
            }
            let fail = |what: String, mismatches: &mut Vec<String>| {
                mismatches.push(format!("{} ({}:0x{:08X}) trial {t}: {what}", case.symbol, case.module, case.addr));
            };
            // Random pointers can store over the saved return address on the stack; the
            // final `pop {.., pc}` then loads that value. The lifted function returns to it
            // (r15 set), arm_ref stops on fetching it. When both landed on the same address,
            // arm_ref had finished the function: compare the full state as usual.
            let ref_res = match ref_res {
                Err(e) if e.starts_with("PC 0x") && cpu_ref.r[15] != RETURN_SENTINEL && cpu_ref.r[15] == cpu_lifted.r[15] => {
                    clobbered_returns += 1;
                    Ok(0)
                }
                other => other,
            };
            if let Err(e) = ref_res {
                fail(format!("arm_ref error: {e}"), &mut mismatches);
                case_ok = false;
                break;
            }
            if rt.timed_out {
                fail("lifted timed out while arm_ref terminated".into(), &mut mismatches);
                case_ok = false;
                break;
            }
            let regs = cpu_lifted.r[..15] == cpu_ref.r[..15];
            let flags = (cpu_lifted.n, cpu_lifted.z, cpu_lifted.c, cpu_lifted.v, cpu_lifted.thumb)
                == (cpu_ref.n, cpu_ref.z, cpu_ref.c, cpu_ref.v, cpu_ref.thumb);
            let vfp = cpu_lifted.vfp == cpu_ref.vfp;
            let fpscr = cpu_lifted.fpscr == cpu_ref.fpscr;
            let mem = mem_lifted.data == mem_ref.data;
            let calls = lifted_log == ref_log;
            if !(regs && flags && vfp && fpscr && mem && calls) {
                fail(format!("regs={regs} flags={flags} vfp={vfp} fpscr={fpscr} mem={mem} calls={calls}"), &mut mismatches);
                case_ok = false;
                break;
            }
        }
        if case_ok {
            if case.matched {
                matched_ok += 1;
            } else {
                atlas_ok += 1;
            }
        }
    }

    println!("=== Step 6A: VFP differential (lifted vs arm_ref) ===");
    println!("  Matched-function lift errors : {}", LIFT_ERRORS_VFP.len());
    for (sym, err) in LIFT_ERRORS_VFP {
        println!("    LIFT_ERR {sym}: {err}");
    }
    println!("  Matched VFP functions        : {matched_ok} / {matched_total} agreed");
    println!("  Atlas VFP functions          : {atlas_ok} / {atlas_total} agreed");
    println!("  Cyclic random loop skips     : {loop_skips}");
    println!("  Clobbered return addresses   : {clobbered_returns}");
    println!("  VFP forms covered ({})       : {}", feature_union.len(), feature_union.into_iter().collect::<Vec<_>>().join(" "));
    for m in mismatches.iter().take(20) {
        println!("    {m}");
    }
    assert!(LIFT_ERRORS_VFP.is_empty(), "lift errors: {LIFT_ERRORS_VFP:?}");
    assert!(CASES_VFP.len() >= 50, "only {} VFP cases", CASES_VFP.len());
    assert!(mismatches.is_empty(), "{} disagreements", mismatches.len());
}
