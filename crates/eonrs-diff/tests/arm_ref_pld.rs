//! `arm_ref` treats PLD (immediate and register forms) as a no-op and rejects the
//! unconditional-space encodings next to them.

use eonrs_cpu::{CpuState, GuestMemory};
use eonrs_diff::arm_ref::step_arm_ref;

fn step(word: u32) -> Result<u32, String> {
    let entry = 0x0010_0000;
    let mut cpu = CpuState { r: { let mut r = [0; 16]; r[15] = entry; r }, ..Default::default() };
    let mut mem = GuestMemory::new_paged();
    step_arm_ref(entry, &word.to_le_bytes(), &mut cpu, &mut mem, &[], &mut |_, _, _| {})?;
    Ok(cpu.r[15])
}

#[test]
fn pld_forms_are_hints_and_neighbours_are_not() {
    // pld [r0, #0x20]; pld [r1, -r2]; pld [r3, r4, lsl #2]
    for w in [0xF5D0_F020, 0xF751_F002, 0xF7D3_F104] {
        assert_eq!(step(w), Ok(0x0010_0004), "0x{w:08X}");
    }
    // Register form with bit 4 set (a register-shifted register, not PLD).
    assert!(step(0xF7D3_F114).is_err());
}
