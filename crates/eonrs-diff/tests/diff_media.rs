//! Lifted ARMv6 media/DSP sequences vs the independent `arm_ref` interpreter:
//! bit-exact r0..r14, NZCV, Q, GE and memory.

mod media_cases;
include!(concat!(env!("OUT_DIR"), "/media_tests.rs"));

use eonrs_diff::arm_ref::{run_arm_ref, RETURN_SENTINEL};
use eonrs_runtime::{CpuState, GuestMemory, RuntimeCtx};
use media_cases::{media_reg, media_sequences, Lcg};

#[test]
fn lifted_media_sequences_match_reference() {
    let seqs = media_sequences();
    assert_eq!(seqs.len(), MEDIA_FUNCTIONS.len());
    let mut rng = Lcg(0xD1FF_0008);
    let mut mismatches = Vec::new();
    for (i, (words, function)) in seqs.iter().zip(MEDIA_FUNCTIONS).enumerate() {
        let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        for trial in 0..10 {
            let mut cpu = CpuState::default();
            for r in 0..9 {
                cpu.r[r] = media_reg(&mut rng);
            }
            cpu.r[13] = 0x8F00;
            cpu.r[14] = RETURN_SENTINEL;
            let f = rng.next_u32();
            (cpu.n, cpu.z, cpu.c, cpu.v, cpu.q) = (f & 1 != 0, f & 2 != 0, f & 4 != 0, f & 8 != 0, f & 16 != 0);
            cpu.ge = ((f >> 8) & 0xF) as u8;
            let mut mem = GuestMemory { base_vaddr: 0x8000, data: vec![0x5A; 4096], wrap_addresses: false, paged: None };
            let mut expected = cpu.clone();
            let mut expected_mem = mem.clone();
            run_arm_ref(0x1000, &bytes, &mut expected, &mut expected_mem, 1000).unwrap_or_else(|e| panic!("media_{i:03}: {e}"));
            let mut rt = RuntimeCtx::default();
            function(&mut cpu, &mut mem, &mut rt);
            let got = (&cpu.r[..15], cpu.n, cpu.z, cpu.c, cpu.v, cpu.q, cpu.ge);
            let want = (&expected.r[..15], expected.n, expected.z, expected.c, expected.v, expected.q, expected.ge);
            if got != want || mem.data != expected_mem.data {
                mismatches.push(format!("media_{i:03} trial {trial}: lifted {got:08X?} ref {want:08X?} words {words:08X?}"));
                break;
            }
        }
    }
    assert!(mismatches.is_empty(), "{} of {} sequences disagree:\n{}", mismatches.len(), seqs.len(), mismatches[..mismatches.len().min(5)].join("\n"));
}
