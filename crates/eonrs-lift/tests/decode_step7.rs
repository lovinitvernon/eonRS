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
    for w in [0xE100_0090u32, 0xE120_0070, 0xE14F_0000] {
        // swp, bkpt, mrs spsr: still not lifted
        assert!(matches!(decode_arm(0, w), ArmInsn::Unknown(_)), "{w:08X}");
    }
}

#[test]
fn boot_mode_turns_unknown_into_gap_trap_and_relocates_cro_addresses() {
    // bl +0 ; swp r0, r0, [r0] ; bx lr   at module offset 0x200 of a CRO in slot 3.
    let words = [0xEBFF_FFFEu32, 0xE100_0090, 0xE12F_FF1E];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "DllTest", symbol: "t", entry_addr: 0x200, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { base_slot: Some(3), boot: true, ..Default::default() }).unwrap();
    assert_eq!(f.gaps, vec![(0x204, 0xE100_0090)]);
    assert!(f.rust_source.contains("let base: u32 = rt.module_base(3);"));
    assert!(f.rust_source.contains("rt.call_vaddr(base.wrapping_add(0x00000200)"));
    assert!(f.rust_source.contains("cpu.r[14] = base.wrapping_add(0x00000204)"));
    assert!(f.rust_source.contains("rt.lift_gap(\"DllTest\", 0x00000204, 0xE1000090)"));
    // Non-boot mode still rejects it.
    assert!(lift_with_options(&input, &LiftOptions::default()).is_err());
}

#[test]
fn pld_is_a_hint() {
    // pld [r1, #0x40]
    assert!(matches!(decode_arm(0x1000, 0xF5D1_F040), ArmInsn::Hint { cond: 14 }));
    // pld [r0, -r2]
    assert!(matches!(decode_arm(0x1000, 0xF750_F002), ArmInsn::Hint { cond: 14 }));
    // mcr p15, 0, r4, c7, c10, 5 (DMB) / c7, c10, 4 (DSB) / c7, c5, 4 (ISB)
    for w in [0xEE07_4FBA, 0xEE07_0F9A, 0xEE07_0F95] {
        assert!(matches!(decode_arm(0x1000, w), ArmInsn::Hint { cond: 14 }), "{w:08X}");
    }
}

#[test]
fn media_and_dsp_decode() {
    use eonrs_lift::arm_decode::ArmInsn as I;
    // uqsub8 r1, r2, r1
    assert!(matches!(decode_arm(0, 0xE662_1FF1), I::Parallel { kind: 6, op: 7, rd: 1, rn: 2, rm: 1, .. }));
    // sel r0, r1, r2
    assert!(matches!(decode_arm(0, 0xE681_0FB2), I::Sel { rd: 0, rn: 1, rm: 2, .. }));
    // ssat r0, #16, r1, asr #3 / usat16 r2, #8, r3
    assert!(matches!(decode_arm(0, 0xE6AF_01D1), I::Saturate { unsigned: false, bits: 16, rd: 0, rn: 1, asr: true, imm: 3, .. }));
    assert!(matches!(decode_arm(0, 0xE6E8_2F33), I::Saturate16 { unsigned: true, bits: 8, rd: 2, rn: 3, .. }));
    // uxtab16 r0, r1, r2, ror #8
    assert!(matches!(decode_arm(0, 0xE6C1_0472), I::Extend { signed: false, dual: true, rn: 1, rm: 2, rot: 8, .. }));
    // rev r0, r1 (conditional form)
    assert!(matches!(decode_arm(0, 0x06BF_0F31), I::Reverse { cond: 0, kind: 0, .. }));
    // pkhtb r0, r1, r2, asr #16
    assert!(matches!(decode_arm(0, 0xE681_0852), I::Pack { top: true, imm: 16, .. }));
    // usada8 r0, r1, r2, r3
    assert!(matches!(decode_arm(0, 0xE780_3211), I::Usad { rd: 0, ra: 3, rm: 2, rn: 1, .. }));
    // smulbt r0, r1, r2 / smlawb r0, r1, r2, r3 / smlalbb r0, r1, r2, r3
    assert!(matches!(decode_arm(0, 0xE160_02C1), I::HalfMul { op: 3, n_top: false, m_top: true, rd: 0, .. }));
    assert!(matches!(decode_arm(0, 0xE120_3281), I::HalfMul { op: 1, n_top: false, .. }));
    assert!(matches!(decode_arm(0, 0xE141_0382), I::HalfMul { op: 2, rd: 1, ra: 0, .. }));
    // smuadx r0, r1, r2 / smlsld r0, r1, r2, r3 / smmulr r0, r1, r2
    assert!(matches!(decode_arm(0, 0xE700_F231), I::DualMul { sub: false, swap: true, long: false, ra: 15, .. }));
    assert!(matches!(decode_arm(0, 0xE741_0352), I::DualMul { sub: true, long: true, .. }));
    assert!(matches!(decode_arm(0, 0xE750_F231), I::MostSigMul { sub: false, round: true, ra: 15, .. }));
    // qdsub r0, r1, r2 / umaal r0, r1, r2, r3
    assert!(matches!(decode_arm(0, 0xE162_0051), I::SatArith { op: 3, rd: 0, rn: 2, rm: 1, .. }));
    assert!(matches!(decode_arm(0, 0xE041_0392), I::Umaal { rd_lo: 0, rd_hi: 1, .. }));
    // mrs r0, apsr / msr apsr_nzcvqg, r1 / msr apsr_g, #0xF0000
    assert!(matches!(decode_arm(0, 0xE10F_0000), I::Mrs { rd: 0, .. }));
    assert!(matches!(decode_arm(0, 0xE12C_F001), I::Msr { flags: true, ge: true, rm: Some(1), .. }));
    assert!(matches!(decode_arm(0, 0xE324_F80F), I::Msr { flags: false, ge: true, rm: None, imm: 0x000F_0000, .. }));
}

#[test]
fn cro_literal_loads_after_a_store_still_use_the_module_base() {
    // DllLangSelect 0x1C80: str r1,[r0] ; ldr r1,[pc,#0x40] ; bx lr. The store's address
    // local used to be called `base`, shadowing the module base, so the literal load read
    // r0 + 0x1CD0 (0x10001B20 at first boot) instead of the module's literal pool.
    let words = [0xE580_1000u32, 0xE59F_1040, 0xE12F_FF1E];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "DllTest", symbol: "t", entry_addr: 0x1C84, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { base_slot: Some(1), boot: true, ..Default::default() }).unwrap();
    let src = &f.rust_source;
    assert_eq!(src.matches("let base").count(), 1, "{src}");
    assert!(src.contains("let ea_base = base.wrapping_add(0x00001C90);"), "{src}");
}

#[test]
fn indirect_branch_to_the_entry_return_address_returns() {
    // pop {r3} ; bx r3: an interworking return through a register other than LR.
    let words = [0xE49D_3004u32, 0xE12F_FF13];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "main", symbol: "t", entry_addr: 0x1000, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { boot: true, ..Default::default() }).unwrap();
    assert!(f.rust_source.contains("let entry_lr: u32 = cpu.r[14] & !1;"), "{}", f.rust_source);
    assert!(f.rust_source.contains("if tgt == entry_lr { return; }"), "{}", f.rust_source);
}

#[test]
fn import_veneers_dispatch_and_patched_literals_are_read_at_run_time() {
    // code.bin import veneer: ldr pc, [pc, #-4] ; .word <unresolved handler>. ldr:ro
    // rewrites the word when the exporting CRO loads, so it must be read and dispatched.
    let words = [0xE51F_F004u32, 0x0050_DFA8];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "main", symbol: "t", entry_addr: 0x0019_C130, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { boot: true, ..Default::default() }).unwrap();
    assert!(!f.rust_source.contains("= 0x0050DFA8"), "veneer target folded:\n{}", f.rust_source);
    assert!(f.rust_source.contains("mem.read_u32("), "{}", f.rust_source);
    assert!(f.rust_source.contains("rt.call_vaddr(tgt, cpu, mem);"), "{}", f.rust_source);

    // ldr r0, [pc, #0] ; bx lr ; .word <CRO symbol>: folded unless listed as patched.
    let words = [0xE59F_0000u32, 0xE12F_FF1E, 0x0050_DFA8];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "main", symbol: "t", entry_addr: 0x1000, bytes: &bytes, jump_tables: &[] };
    let folded = lift_with_options(&input, &LiftOptions { boot: true, ..Default::default() }).unwrap();
    assert!(folded.rust_source.contains("cpu.r[0] = 0x0050DFA8;"), "{}", folded.rust_source);
    let patched = [0x1008u32];
    let live = lift_with_options(&input, &LiftOptions { boot: true, runtime_literals: &patched, ..Default::default() }).unwrap();
    assert!(!live.rust_source.contains("0x0050DFA8"), "{}", live.rust_source);
    assert!(live.rust_source.contains("mem.read_u32("), "{}", live.rust_source);
}

#[test]
fn switch_cases_outside_the_function_are_tail_calls() {
    // cmp r0, #1 ; ldrls pc, [pc, r0, lsl #2] ; bx lr. The atlas record ends here, but
    // the table sends case 1 past the end (DllStrInput 0xEF8: case bodies split off).
    let words = [0xE350_0001u32, 0x979F_F100, 0xE12F_FF1E];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let jt = eonrs_atlas::schema::JumpTable {
        module: "DllTest".into(),
        function_address: 0x1000,
        dispatch_address: 0x1004,
        table_address: 0x100C,
        entry_count: 2,
        encoding: eonrs_atlas::schema::JumpTableEncoding::ArmAbs32,
        targets: vec![0x1008, 0x15A4],
        verified: true,
        source: "test".into(),
    };
    let tables = [jt];
    let input = LiftInput { module: "DllTest", symbol: "t", entry_addr: 0x1000, bytes: &bytes, jump_tables: &tables };
    let f = lift_with_options(&input, &LiftOptions { base_slot: Some(2), boot: true, ..Default::default() }).unwrap();
    let src = &f.rust_source;
    assert!(src.contains("0 => { pc = 0x00001008; continue; }"), "{src}");
    assert!(src.contains("1 => { cpu.thumb = false; rt.call_vaddr(base.wrapping_add(0x000015A4), cpu, mem); return; }"), "{src}");
}

#[test]
fn boot_mode_pop_to_an_in_function_address_is_a_local_jump() {
    // push {lr}; add lr, pc, #4; b 0x18; mov r0,#99; add r0,r0,#1; ldr pc,[sp],#4;
    // push {lr}; mov r0,#7; pop {pc}   (a subroutine returning inside the function)
    let words = [0xE92D_4000u32, 0xE28F_E004, 0xEA00_0002, 0xE3A0_0063, 0xE280_0001, 0xE49D_F004, 0xE92D_4000, 0xE3A0_0007, 0xE8BD_8000];
    let bytes: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
    let input = LiftInput { module: "main", symbol: "t", entry_addr: 0x0010_0000, bytes: &bytes, jump_tables: &[] };
    let f = lift_with_options(&input, &LiftOptions { boot: true, ..Default::default() }).unwrap();
    let src = &f.rust_source;
    // pop {pc} and ldr pc, [sp]: a target other than the caller's return address, in this
    // function and mode, continues here; the caller's address still returns.
    assert!(src.contains("if cpu.r[15] != entry_lr && cpu.thumb == false && cpu.r[15] >= 0x100000 && cpu.r[15] < 0x100024 { pc = cpu.r[15]; continue; }"), "{src}");
    assert!(src.contains("if tgt != entry_lr && cpu.thumb == false && tgt >= 0x100000 && tgt < 0x100024 { pc = tgt; continue; }"), "{src}");
    // An unresolved in-range pc resumes with the caller's return address, not LR.
    assert!(src.contains("rt.resume_unlifted(0x00100000u32, 0x24, false, other, entry_lr, cpu, mem)"), "{src}");
}
