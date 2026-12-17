//! Atlas Thumb differential: deterministic selection, no discarded timeouts or failures.
#![cfg(has_diff_targets)]
use eonrs_diff::{
    arm_ref::{run_arm_ref_with_switch8, RETURN_SENTINEL},
    lifted_thumb::*,
};
use eonrs_loader::{GameImage, LoadOptions};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};
use std::path::PathBuf;
type Call = (u32, [u32; 4], bool);
thread_local! { static LOG: std::cell::RefCell<Vec<Call>> = const { std::cell::RefCell::new(Vec::new()) }; }
fn mock(target: u32, cpu: &mut CpuState, log: &mut Vec<Call>) {
    log.push((target, cpu.r[..4].try_into().unwrap(), cpu.thumb));
    cpu.r[0] = 0;
    cpu.r[1] = 1;
    cpu.r[2] = 2;
    cpu.r[3] = 3;
    cpu.thumb = cpu.r[14] & 1 != 0;
}
fn fallback(target: u32, cpu: &mut CpuState, _: &mut GuestMemory, _: &mut RuntimeCtx) {
    LOG.with(|l| mock(target, cpu, &mut l.borrow_mut()));
}
#[test]
fn atlas_thumb_50() {
    let orig = std::env::var_os("ORAS_ORIG_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../oras-decomp/orig/as-v1.4")
        });
    let image = GameImage::load(&LoadOptions::from_orig_dir(&orig).unwrap()).unwrap();
    assert_eq!(THUMB_DIFF_ADDRS.len(), 50);
    // oras-decomp 1296a3e removes 17 documented false Thumb starts and adds
    // four independently recovered starts to the 152fa68 inventory.
    assert_eq!(ATLAS_THUMB_COUNT, 1191 - 17 + 4);
    assert_eq!(
        CASES_THUMB.len() + ISA_CORRECTIONS + DATA_CORRECTIONS,
        ATLAS_THUMB_COUNT
    );
    assert!(THUMB_ERRORS.is_empty());
    let mut failures = Vec::new();
    let mut completed = 0;
    let mut bounded = 0;
    for &addr in THUMB_DIFF_ADDRS {
        let case = CASES_THUMB.iter().find(|c| c.addr == addr).unwrap();
        let off = (case.addr - image.code_bin.text.vaddr) as usize;
        let code = &image.code_bin.text_bytes()[off..off + case.size];
        let mut ok = true;
        for t in 0..20u32 {
            let mut cpu = CpuState::default();
            for i in 0..13 {
                cpu.r[i] = (t.wrapping_mul(13) + i as u32 * 7) & 15;
            }
            cpu.r[13] = 0x0800f000;
            cpu.r[14] = RETURN_SENTINEL;
            cpu.thumb = true;
            cpu.n = t & 1 != 0;
            cpu.z = t & 2 != 0;
            cpu.c = t & 4 != 0;
            cpu.v = t & 8 != 0;
            let mut mem = GuestMemory::new_wrapping(0x08000000, 0x10000);
            let mut expected = cpu.clone();
            let mut expected_mem = mem.clone();
            let mut rt = RuntimeCtx::default();
            rt.max_blocks = 10000;
            rt.dispatch.set_fallback(fallback);
            LOG.with(|l| l.borrow_mut().clear());
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                (case.lifted)(&mut cpu, &mut mem, &mut rt)
            }));
            let mut calls = Vec::new();
            let reference = run_arm_ref_with_switch8(
                addr,
                code,
                &mut expected,
                &mut expected_mem,
                10000,
                SWITCH8_HELPERS,
                &mut |target, cpu, _| mock(target, cpu, &mut calls),
            );
            let actual_calls = LOG.with(|l| l.borrow().clone());
            let regs = cpu.r[..15] == expected.r[..15];
            let flags = (cpu.n, cpu.z, cpu.c, cpu.v, cpu.thumb)
                == (
                    expected.n,
                    expected.z,
                    expected.c,
                    expected.v,
                    expected.thumb,
                );
            let both_bounded = rt.timed_out
                && reference
                    .as_ref()
                    .err()
                    .is_some_and(|e| e.starts_with("exceeded "));
            if both_bounded {
                bounded += 1;
            }
            if result.is_err()
                || (rt.timed_out != both_bounded)
                || (reference.is_err() && !both_bounded)
                || (both_bounded && cpu.r[15] != expected.r[15])
                || !regs
                || !flags
                || mem.data != expected_mem.data
                || calls != actual_calls
            {
                failures.push(format!("{addr:08X} trial {t}: panic={} timeout={} ref={reference:?} regs={regs} flags={flags} mem={} calls={} r={:?} expected={:?}",result.is_err(),rt.timed_out,mem.data==expected_mem.data,calls==actual_calls,&cpu.r[..4],&expected.r[..4]));
                ok = false;
                break;
            }
        }
        if ok {
            completed += 1;
        }
    }
    println!(
        "Atlas audit: {} Thumb lifted / {} original entries; errors: {}",
        CASES_THUMB.len(),
        ATLAS_THUMB_COUNT,
        THUMB_ERRORS.len()
    );
    println!("Thumb differential: {completed}/50 functions, 20 trials each; {bounded} trials compared at identical instruction budget");
    for f in &failures {
        println!("{f}");
    }
    assert!(failures.is_empty(), "{} failing functions", failures.len());
}
