//! Encodings added for first boot: exclusives, long multiplies, TLS reads, hints, and
//! the misc/multiply-space forms that must surface as gaps rather than be mis-lifted.

use eonrs_lift::{decode_arm, lift_with_options, ArmInsn, LiftInput, LiftOptions};

#[test]
fn exclusives_long_multiply_tls_and_hints() {
    assert_eq!(decode_arm(0, 0xE190_2F9F), ArmInsn::LoadExclusive { cond: 0xE, size: 4, rt: 2, rn: 0 }); // ldrex r2,[r0]
    assert_eq!(decode_arm(0, 0xE180_CF91), ArmInsn::StoreExclusive { cond: 0xE, size: 4, rd: 12, rt: 1, rn: 0 }); // strex ip,r1,[r0]
    assert_eq!(decode_arm(0, 0xE1D0_1F9F), ArmInsn::LoadExclusive { cond: 0xE, size: 1, rt: 1, rn: 0 }); // ldrexb
    assert_eq!(decode_arm(0, 0xE1B0_2F9F), ArmInsn::LoadExclusive { cond: 0xE, size: 8, rt: 2, rn: 0 }); // ldrexd
    assert_eq!(decode_arm(0, 0xF57F_F01F), ArmInsn::ClearExclusive);
    assert_eq!(
        decode_arm(0, 0xE083_2190), // umull r2, r3, r0, r1
        ArmInsn::LongMul { cond: 0xE, signed: false, accumulate: false, s: false, rd_hi: 3, rd_lo: 2, rs: 1, rm: 0 }
    );
    assert!(matches!(decode_arm(0, 0xE0E3_2190), ArmInsn::LongMul { signed: true, accumulate: true, .. })); // smlal
    assert_eq!(decode_arm(0, 0xEE1D_0F70), ArmInsn::ReadTls { cond: 0xE, rd: 0 }); // mrc p15,0,r0,c13,c0,3
    assert_eq!(decode_arm(0, 0xE320_F000), ArmInsn::Hint { cond: 0xE }); // nop
    // strd r2, r3, [r5, #0x18] / ldrd r0, r1, [sp], #8
    assert!(matches!(decode_arm(0, 0xE1C5_21F8), ArmInsn::DoubleTransfer { load: false, rt: 2, rn: 5, offset: eonrs_lift::arm_decode::HalfOffset::Imm(0x18), .. }));
    assert!(matches!(decode_arm(0, 0xE0CD_00D8), ArmInsn::DoubleTransfer { load: true, rt: 0, rn: 13, pre_index: false, .. }));
    for w in [0xE10F_0000u32, 0xE129_F000, 0xE161_0080, 0xE100_0090, 0xE101_0050, 0xE328_F001] {
        // mrs, msr, smulbb, swp, qadd, msr imm
        assert!(matches!(decode_arm(0, w), ArmInsn::Unknown(_)), "{w:08X}");
    }
}

#[test]
fn boot_mode_turns_unknown_into_gap_trap_and_relocates_cro_addresses() {
    // bl +0 ; mrs r0, cpsr ; bx lr   at module offset 0x200 of a CRO in slot 3.
    let words = [0xEBFF_FFFEu32, 0xE10F_0000, 0xE12F_FF1E];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "DllTest", symbol: "t", entry_addr: 0x200, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { base_slot: Some(3), boot: true, ..Default::default() }).unwrap();
    assert_eq!(f.gaps, vec![(0x204, 0xE10F_0000)]);
    assert!(f.rust_source.contains("let base: u32 = rt.module_base(3);"));
    assert!(f.rust_source.contains("rt.call_vaddr(base.wrapping_add(0x00000200)"));
    assert!(f.rust_source.contains("cpu.r[14] = base.wrapping_add(0x00000204)"));
    assert!(f.rust_source.contains("rt.lift_gap(\"DllTest\", 0x00000204, 0xE10F0000)"));
    // Non-boot mode still rejects it.
    assert!(lift_with_options(&input, &LiftOptions::default()).is_err());
}

#[test]
fn pld_is_a_hint() {
    // pld [r1, #0x40]
    assert!(matches!(decode_arm(0x1000, 0xF5D1_F040), ArmInsn::Hint { cond: 14 }));
    // pld [r0, -r2]
    assert!(matches!(decode_arm(0x1000, 0xF750_F002), ArmInsn::Hint { cond: 14 }));
}
