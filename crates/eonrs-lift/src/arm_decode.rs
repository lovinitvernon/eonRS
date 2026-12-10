//! ARMv6K 32-bit instruction decoder (integer / load-store / branch subset and VFPv2).

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DataOp {
    And,
    Eor,
    Sub,
    Rsb,
    Add,
    Adc,
    Sbc,
    Rsc,
    Tst,
    Teq,
    Cmp,
    Cmn,
    Orr,
    Mov,
    Bic,
    Mvn,
}

impl DataOp {
    pub fn from_bits(op: u32) -> Self {
        match op & 0xF {
            0x0 => Self::And,
            0x1 => Self::Eor,
            0x2 => Self::Sub,
            0x3 => Self::Rsb,
            0x4 => Self::Add,
            0x5 => Self::Adc,
            0x6 => Self::Sbc,
            0x7 => Self::Rsc,
            0x8 => Self::Tst,
            0x9 => Self::Teq,
            0xA => Self::Cmp,
            0xB => Self::Cmn,
            0xC => Self::Orr,
            0xD => Self::Mov,
            0xE => Self::Bic,
            _ => Self::Mvn,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShiftedOperand {
    Imm { value: u32, rot: u8 },
    RegImm { rm: u8, shift_type: u8, imm5: u8 },
    RegReg { rm: u8, shift_type: u8, rs: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AddrOffset {
    Imm(u32),
    Reg { rm: u8, shift_type: u8, imm5: u8 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HalfOffset {
    Imm(u32),
    Reg(u8),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArmInsn {
    DataProc {
        cond: u8,
        op: DataOp,
        s: bool,
        rn: u8,
        rd: u8,
        rhs: ShiftedOperand,
    },
    Mul {
        cond: u8,
        accumulate: bool,
        s: bool,
        rd: u8,
        rn: u8,
        rs: u8,
        rm: u8,
    },
    SingleTransfer {
        cond: u8,
        load: bool,
        byte: bool,
        pre_index: bool,
        add: bool,
        writeback: bool,
        rn: u8,
        rd: u8,
        offset: AddrOffset,
    },
    HalfwordTransfer {
        cond: u8,
        load: bool,
        signed: bool,
        halfword: bool,
        pre_index: bool,
        add: bool,
        writeback: bool,
        rn: u8,
        rd: u8,
        offset: HalfOffset,
    },
    BlockTransfer {
        cond: u8,
        load: bool,
        inc: bool,
        before: bool,
        writeback: bool,
        rn: u8,
        reg_mask: u16,
    },
    Branch {
        cond: u8,
        link: bool,
        target: u32,
    },
    Bx {
        cond: u8,
        link: bool,
        rm: u8,
    },
    /// `SXTB/SXTH/UXTB/UXTH` (+`A` when `rn != 15`, `B16` forms when `dual`).
    Extend {
        cond: u8,
        signed: bool,
        half: bool,
        dual: bool,
        rd: u8,
        rn: u8,
        rm: u8,
        rot: u8,
    },
    /// `REV` (kind 0), `REV16` (1), `REVSH` (3).
    Reverse { cond: u8, rd: u8, rm: u8, kind: u8 },
    /// ARMv6 parallel add/subtract; `kind`/`op` are the encoding fields (see
    /// `eonrs_runtime::media::{kind, op}`).
    Parallel { cond: u8, kind: u8, op: u8, rd: u8, rn: u8, rm: u8 },
    /// `SEL Rd, Rn, Rm`.
    Sel { cond: u8, rd: u8, rn: u8, rm: u8 },
    /// `SSAT`/`USAT Rd, #bits, Rn {, LSL/ASR #imm}` (`imm == 0` with `asr` means 32).
    Saturate { cond: u8, unsigned: bool, bits: u8, rd: u8, rn: u8, asr: bool, imm: u8 },
    /// `SSAT16`/`USAT16 Rd, #bits, Rn`.
    Saturate16 { cond: u8, unsigned: bool, bits: u8, rd: u8, rn: u8 },
    /// `PKHBT` (`top == false`: `Rn[15:0] | (Rm LSL imm)[31:16]`) / `PKHTB`
    /// (`Rn[31:16] | (Rm ASR imm)[15:0]`, `imm == 0` means 32).
    Pack { cond: u8, top: bool, rd: u8, rn: u8, rm: u8, imm: u8 },
    /// `USAD8 Rd, Rn, Rm` / `USADA8 Rd, Rn, Rm, Ra` (`ra == 15`: no accumulate).
    Usad { cond: u8, rd: u8, rn: u8, rm: u8, ra: u8 },
    /// Signed halfword multiplies (fields by position: `rd` = bits 19:16, `ra` = 15:12,
    /// `rm` = 11:8, `rn` = 3:0). `op` 0 = SMLAxy, 1 = SMLAWy/SMULWy (`n_top` = the
    /// SMULW bit), 2 = SMLALxy (`rd`:`ra` = hi:lo), 3 = SMULxy.
    HalfMul { cond: u8, op: u8, n_top: bool, m_top: bool, rd: u8, ra: u8, rm: u8, rn: u8 },
    /// `SMLAD/SMUAD/SMLSD/SMUSD` (`ra == 15`: no accumulate) and, with `long`,
    /// `SMLALD/SMLSLD` (`rd`:`ra` = hi:lo).
    DualMul { cond: u8, sub: bool, swap: bool, long: bool, rd: u8, ra: u8, rm: u8, rn: u8 },
    /// `SMMUL/SMMLA/SMMLS{R}` (`ra == 15` and `!sub`: SMMUL).
    MostSigMul { cond: u8, sub: bool, round: bool, rd: u8, ra: u8, rm: u8, rn: u8 },
    /// `QADD/QSUB/QDADD/QDSUB Rd, Rm, Rn` (`op` = bits 22:21).
    SatArith { cond: u8, op: u8, rd: u8, rn: u8, rm: u8 },
    /// `UMAAL RdLo, RdHi, Rn, Rm`.
    Umaal { cond: u8, rd_hi: u8, rd_lo: u8, rm: u8, rn: u8 },
    /// `MRS Rd, APSR`.
    Mrs { cond: u8, rd: u8 },
    /// `MSR APSR_<f|g>, Rm / #imm` (`rm == None`: immediate). Only the user-writable
    /// fields have an effect: `flags` (NZCVQ, mask bit 3) and `ge` (mask bit 2).
    Msr { cond: u8, flags: bool, ge: bool, rm: Option<u8>, imm: u32 },
    Clz {
        cond: u8,
        rd: u8,
        rm: u8,
    },
    Svc {
        cond: u8,
        imm: u32,
    },
    /// `BLX <imm>` (ARM -> Thumb call; unconditional space `1111 101H`).
    BlxImm {
        target: u32,
    },
    Vfp {
        cond: u8,
        op: VfpInsn,
    },
    /// `MRC p15, 0, Rd, c13, c0, 3` (read TPIDRURO, the 3DS thread-local storage pointer).
    ReadTls { cond: u8, rd: u8 },
    /// `UMULL`/`UMLAL`/`SMULL`/`SMLAL` (`RdHi:RdLo = Rm * Rs [+ RdHi:RdLo]`).
    LongMul { cond: u8, signed: bool, accumulate: bool, s: bool, rd_hi: u8, rd_lo: u8, rs: u8, rm: u8 },
    /// `LDREX{B,H,D}` (`size` = 1, 2, 4 or 8 bytes; `D` loads `rt`, `rt+1`).
    LoadExclusive { cond: u8, size: u8, rt: u8, rn: u8 },
    /// `STREX{B,H,D}`: `rd` receives 0 on success, 1 on failure.
    StoreExclusive { cond: u8, size: u8, rd: u8, rt: u8, rn: u8 },
    /// `CLREX`.
    ClearExclusive,
    /// `LDRD`/`STRD` (`rt` must be even; transfers `rt`, `rt+1`).
    DoubleTransfer {
        cond: u8,
        load: bool,
        pre_index: bool,
        add: bool,
        writeback: bool,
        rn: u8,
        rt: u8,
        offset: HalfOffset,
    },
    /// `NOP`/`YIELD`/`WFE`/`WFI`/`SEV` (no architectural effect for a single thread).
    Hint { cond: u8 },
    Unknown(u32),
}

/// VFP three-operand arithmetic (`VMLA` family uses two roundings, matching VFP11).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfpArith {
    Mla,
    Mls,
    Nmla,
    Nmls,
    Mul,
    Nmul,
    Add,
    Sub,
    Div,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfpUnary {
    Mov,
    Abs,
    Neg,
    Sqrt,
}

/// Decoded VFPv2 instruction. Register fields are indices into `s0..s31` when the
/// operand is single precision and into `d0..d15` when it is double precision.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VfpInsn {
    /// `VLDR` / `VSTR` (`imm` already scaled by 4).
    LoadStore { load: bool, double: bool, add: bool, rn: u8, vd: u8, imm: u32 },
    /// `VLDM` / `VSTM` / `VPUSH` / `VPOP` (incl. `FLDMX`/`FSTMX`); `words` = imm8.
    Block { load: bool, double: bool, inc: bool, writeback: bool, rn: u8, vd: u8, count: u8, words: u8 },
    Arith { op: VfpArith, double: bool, d: u8, n: u8, m: u8 },
    Unary { op: VfpUnary, double: bool, d: u8, m: u8 },
    /// `VCMP{E}`; `m == None` compares with `+0.0`.
    Cmp { double: bool, signalling: bool, d: u8, m: Option<u8> },
    /// `VCVT.F64.F32` (`to_double`) or `VCVT.F32.F64`.
    CvtFloat { to_double: bool, d: u8, m: u8 },
    /// `VCVT.F32/F64.S32/U32 <d>, Sm`.
    CvtFromInt { double: bool, signed: bool, d: u8, m: u8 },
    /// `VCVT{R}.S32/U32.F32/F64 Sd, <m>`.
    CvtToInt { double: bool, signed: bool, round_zero: bool, d: u8, m: u8 },
    /// `VMOV Rt, Sn` / `VMOV Sn, Rt`.
    CoreSingle { to_core: bool, rt: u8, sn: u8 },
    /// `VMOV Rt, Rt2, Sm, Sm1` / reverse.
    CorePairSingles { to_core: bool, rt: u8, rt2: u8, sm: u8 },
    /// `VMOV Rt, Rt2, Dm` / reverse (`Rt` = low word).
    CorePairDouble { to_core: bool, rt: u8, rt2: u8, dm: u8 },
    /// `VMOV Rt, Dn[x]` / `VMOV Dn[x], Rt`.
    CoreScalar { to_core: bool, rt: u8, dn: u8, high: bool },
    /// `VMRS Rt, FPSCR`; `rt == 15` is `VMRS APSR_nzcv, FPSCR`.
    Vmrs { rt: u8 },
    /// `VMSR FPSCR, Rt`.
    Vmsr { rt: u8 },
}

/// Decode the VFPv2 coprocessor-10/11 space; `None` for anything else (incl. VFPv3).
fn decode_vfp(w: u32) -> Option<VfpInsn> {
    if (w >> 9) & 7 != 0b101 {
        return None;
    }
    let double = (w >> 8) & 1 == 1;
    let bit = |n: u32| ((w >> n) & 1) as u8;
    let vd4 = ((w >> 12) & 0xF) as u8;
    let vn4 = ((w >> 16) & 0xF) as u8;
    let vm4 = (w & 0xF) as u8;
    let (d_bit, n_bit, m_bit) = (bit(22), bit(7), bit(5));
    let sreg = |v: u8, b: u8| (v << 1) | b;
    // VFPv2 has only d0..d15, so the extra register bit must be zero for doubles.
    let dreg = |v: u8, b: u8| if b == 0 { Some(v) } else { None };
    let reg = |dbl: bool, v: u8, b: u8| if dbl { dreg(v, b) } else { Some(sreg(v, b)) };
    let rt = ((w >> 12) & 0xF) as u8;

    match (w >> 25) & 7 {
        0b110 => {
            let (p, u, wb, l) = (bit(24) == 1, bit(23) == 1, bit(21) == 1, bit(20) == 1);
            let rn = vn4;
            if !p && !u && !wb {
                if d_bit == 0 || (w >> 6) & 3 != 0 || bit(4) != 1 {
                    return None;
                }
                let rt2 = vn4;
                if rt == 15 || rt2 == 15 || (l && rt == rt2) {
                    return None;
                }
                return if double {
                    Some(VfpInsn::CorePairDouble { to_core: l, rt, rt2, dm: dreg(vm4, m_bit)? })
                } else {
                    let sm = sreg(vm4, m_bit);
                    if sm == 31 {
                        return None;
                    }
                    Some(VfpInsn::CorePairSingles { to_core: l, rt, rt2, sm })
                };
            }
            let vd = reg(double, vd4, d_bit)?;
            let imm8 = (w & 0xFF) as u8;
            if p && !wb {
                return Some(VfpInsn::LoadStore { load: l, double, add: u, rn, vd, imm: u32::from(imm8) * 4 });
            }
            if (p && u) || (!p && !u) {
                return None;
            }
            let count = if double { imm8 / 2 } else { imm8 };
            let limit = if double { 16 } else { 32 };
            if count == 0 || u32::from(vd) + u32::from(count) > limit || (rn == 15 && wb) {
                return None;
            }
            Some(VfpInsn::Block { load: l, double, inc: u, writeback: wb, rn, vd, count, words: imm8 })
        }
        0b111 if (w >> 24) & 1 == 0 => {
            if bit(4) == 1 {
                let l = bit(20) == 1;
                let opc1 = (w >> 21) & 7;
                if !double {
                    if opc1 == 0 && (w >> 5) & 3 == 0 && vm4 == 0 {
                        if rt == 15 {
                            return None;
                        }
                        return Some(VfpInsn::CoreSingle { to_core: l, rt, sn: sreg(vn4, n_bit) });
                    }
                    if opc1 == 7 && (w & 0xFF) == 0x10 && vn4 == 1 {
                        return Some(if l { VfpInsn::Vmrs { rt } } else {
                            if rt == 15 {
                                return None;
                            }
                            VfpInsn::Vmsr { rt }
                        });
                    }
                    return None;
                }
                if opc1 & 0b110 == 0 && (w >> 5) & 3 == 0 && vm4 == 0 && rt != 15 {
                    return Some(VfpInsn::CoreScalar { to_core: l, rt, dn: dreg(vn4, n_bit)?, high: opc1 & 1 == 1 });
                }
                return None;
            }
            let opc1 = (bit(23) << 2) | (bit(21) << 1) | bit(20);
            let op = bit(6) == 1;
            if opc1 != 0b111 {
                let arith = match (opc1, op) {
                    (0b000, false) => VfpArith::Mla,
                    (0b000, true) => VfpArith::Mls,
                    (0b001, false) => VfpArith::Nmls,
                    (0b001, true) => VfpArith::Nmla,
                    (0b010, false) => VfpArith::Mul,
                    (0b010, true) => VfpArith::Nmul,
                    (0b011, false) => VfpArith::Add,
                    (0b011, true) => VfpArith::Sub,
                    (0b100, false) => VfpArith::Div,
                    _ => return None,
                };
                return Some(VfpInsn::Arith {
                    op: arith,
                    double,
                    d: reg(double, vd4, d_bit)?,
                    n: reg(double, vn4, n_bit)?,
                    m: reg(double, vm4, m_bit)?,
                });
            }
            // "Other" VFP data-processing: bit 6 clear is VMOV immediate (VFPv3 only).
            if !op {
                return None;
            }
            let top = bit(7) == 1;
            match vn4 {
                0b0000 | 0b0001 => {
                    let un = match (vn4, top) {
                        (0, false) => VfpUnary::Mov,
                        (0, true) => VfpUnary::Abs,
                        (_, false) => VfpUnary::Neg,
                        (_, true) => VfpUnary::Sqrt,
                    };
                    Some(VfpInsn::Unary { op: un, double, d: reg(double, vd4, d_bit)?, m: reg(double, vm4, m_bit)? })
                }
                0b0100 => Some(VfpInsn::Cmp {
                    double,
                    signalling: top,
                    d: reg(double, vd4, d_bit)?,
                    m: Some(reg(double, vm4, m_bit)?),
                }),
                0b0101 if vm4 == 0 && m_bit == 0 => Some(VfpInsn::Cmp {
                    double,
                    signalling: top,
                    d: reg(double, vd4, d_bit)?,
                    m: None,
                }),
                0b0111 if top => Some(if double {
                    VfpInsn::CvtFloat { to_double: false, d: sreg(vd4, d_bit), m: dreg(vm4, m_bit)? }
                } else {
                    VfpInsn::CvtFloat { to_double: true, d: dreg(vd4, d_bit)?, m: sreg(vm4, m_bit) }
                }),
                0b1000 => Some(VfpInsn::CvtFromInt {
                    double,
                    signed: top,
                    d: reg(double, vd4, d_bit)?,
                    m: sreg(vm4, m_bit),
                }),
                0b1100 | 0b1101 => Some(VfpInsn::CvtToInt {
                    double,
                    signed: vn4 & 1 == 1,
                    round_zero: top,
                    d: sreg(vd4, d_bit),
                    m: reg(double, vm4, m_bit)?,
                }),
                _ => None,
            }
        }
        _ => None,
    }
}

fn reg(w: u32, lsb: u32) -> u8 {
    ((w >> lsb) & 0xF) as u8
}

/// ARMv6 media space: `cond 011x xxxx ... xxx1 xxxx`.
fn decode_media(cond: u8, w: u32) -> ArmInsn {
    let (rd, rn, rm) = (reg(w, 12), reg(w, 16), reg(w, 0));
    match (w >> 23) & 3 {
        // Parallel add/subtract: cond 0110 0kkk Rn Rd 1111 ooo1 Rm.
        0b00 => {
            let kind = ((w >> 20) & 7) as u8;
            let op = ((w >> 5) & 7) as u8;
            if (w >> 8) & 0xF == 0xF && matches!(kind, 1 | 2 | 3 | 5 | 6 | 7) && matches!(op, 0 | 1 | 2 | 3 | 4 | 7) {
                return ArmInsn::Parallel { cond, kind, op, rd, rn, rm };
            }
            ArmInsn::Unknown(w)
        }
        0b01 => {
            if (w & 0x0FF0_0030) == 0x0680_0010 {
                return ArmInsn::Pack { cond, top: (w >> 6) & 1 == 1, rd, rn, rm, imm: ((w >> 7) & 0x1F) as u8 };
            }
            if (w & 0x0FF0_0FF0) == 0x0680_0FB0 {
                return ArmInsn::Sel { cond, rd, rn, rm };
            }
            if (w & 0x0FA0_0030) == 0x06A0_0010 {
                let unsigned = (w >> 22) & 1 == 1;
                let sat = ((w >> 16) & 0x1F) as u8;
                return ArmInsn::Saturate {
                    cond,
                    unsigned,
                    bits: if unsigned { sat } else { sat + 1 },
                    rd,
                    rn: rm,
                    asr: (w >> 6) & 1 == 1,
                    imm: ((w >> 7) & 0x1F) as u8,
                };
            }
            if (w & 0x0FB0_0FF0) == 0x06A0_0F30 {
                let unsigned = (w >> 22) & 1 == 1;
                let sat = ((w >> 16) & 0xF) as u8;
                return ArmInsn::Saturate16 { cond, unsigned, bits: if unsigned { sat } else { sat + 1 }, rd, rn: rm };
            }
            match w & 0x0FFF_0FF0 {
                0x06BF_0F30 => return ArmInsn::Reverse { cond, rd, rm, kind: 0 },
                0x06BF_0FB0 => return ArmInsn::Reverse { cond, rd, rm, kind: 1 },
                0x06FF_0FB0 => return ArmInsn::Reverse { cond, rd, rm, kind: 3 },
                _ => {}
            }
            // SXTAB16/SXTAB/SXTAH/UXTAB16/UXTAB/UXTAH: cond 0110 1ooo Rn Rd rot 00 0111 Rm.
            if (w & 0x0F80_03F0) == 0x0680_0070 {
                let op = (w >> 20) & 7;
                if matches!(op, 0 | 2 | 3 | 4 | 6 | 7) {
                    return ArmInsn::Extend {
                        cond,
                        signed: op & 4 == 0,
                        half: op & 3 == 3,
                        dual: op & 3 == 0,
                        rd,
                        rn,
                        rm,
                        rot: (((w >> 10) & 3) * 8) as u8,
                    };
                }
            }
            ArmInsn::Unknown(w)
        }
        // Signed multiplies: cond 0111 0ooo Rd Ra Rm op2 1 Rn (fields by position).
        0b10 => {
            let (d, a, m, n) = (reg(w, 16), reg(w, 12), reg(w, 8), reg(w, 0));
            let op2 = (w >> 5) & 7;
            match (w >> 20) & 7 {
                0b000 if op2 & 6 == 0 || op2 & 6 == 2 => {
                    ArmInsn::DualMul { cond, sub: op2 & 2 != 0, swap: op2 & 1 != 0, long: false, rd: d, ra: a, rm: m, rn: n }
                }
                0b100 if op2 & 6 == 0 || op2 & 6 == 2 => {
                    ArmInsn::DualMul { cond, sub: op2 & 2 != 0, swap: op2 & 1 != 0, long: true, rd: d, ra: a, rm: m, rn: n }
                }
                0b101 if op2 & 6 == 0 => ArmInsn::MostSigMul { cond, sub: false, round: op2 & 1 != 0, rd: d, ra: a, rm: m, rn: n },
                0b101 if op2 & 6 == 6 && a != 15 => {
                    ArmInsn::MostSigMul { cond, sub: true, round: op2 & 1 != 0, rd: d, ra: a, rm: m, rn: n }
                }
                _ => ArmInsn::Unknown(w),
            }
        }
        // USAD8 / USADA8: cond 0111 1000 Rd Ra Rm 0001 Rn.
        _ => {
            if (w & 0x0FF0_00F0) == 0x0780_0010 {
                return ArmInsn::Usad { cond, rd: reg(w, 16), ra: reg(w, 12), rm: reg(w, 8), rn: reg(w, 0) };
            }
            ArmInsn::Unknown(w)
        }
    }
}

/// Decode one 32-bit ARMv6K instruction at `pc_addr`.
pub fn decode_arm(pc_addr: u32, w: u32) -> ArmInsn {
    let cond = (w >> 28) as u8;
    if cond == 0xF {
        // BLX <imm>: 1111 101H imm24 (switches to Thumb; H supplies bit 1 of the target).
        if (w >> 25) & 7 == 0b101 {
            let imm24 = w & 0x00FF_FFFF;
            let signed = ((imm24 << 8) as i32) >> 6;
            let h = ((w >> 24) & 1) << 1;
            let target = pc_addr.wrapping_add(8).wrapping_add(signed as u32).wrapping_add(h);
            return ArmInsn::BlxImm { target };
        }
        if w == 0xF57F_F01F {
            return ArmInsn::ClearExclusive;
        }
        // PLD [rn, #+/-imm12] / PLD [rn, +/-rm, shift]: a cache hint, no architectural effect.
        // PLD immediate/literal (`1111 0101 U101 Rn 1111 imm12`) or register (`1111 0111
        // U101 Rn 1111 imm5 type 0 Rm`); each mask keeps bit 25 so the forms stay apart.
        if w & 0xFF70_F000 == 0xF550_F000 || w & 0xFF70_F010 == 0xF750_F000 {
            return ArmInsn::Hint { cond: 14 };
        }
        return ArmInsn::Unknown(w);
    }

    if let Some(op) = decode_vfp(w) {
        return ArmInsn::Vfp { cond, op };
    }
    if (w & 0x0FFF_0FFF) == 0x0E1D_0F70 {
        return ArmInsn::ReadTls { cond, rd: ((w >> 12) & 0xF) as u8 };
    }
    // ARMv6 CP15 barriers: MCR p15, 0, Rt, c7, c10, 4/5 (DSB/DMB) and c7, c5, 4 (flush
    // prefetch buffer = ISB). No effect for a single interpreter thread.
    if matches!(w & 0x0FFF_0FFF, 0x0E07_0F9A | 0x0E07_0FBA | 0x0E07_0F95) {
        return ArmInsn::Hint { cond };
    }
    if (w >> 26) & 3 == 0b11 && (w >> 24) & 0xF != 0xF {
        // Any other coprocessor instruction (incl. MRC p15 and unsupported VFP forms).
        return ArmInsn::Unknown(w);
    }

    // BX / BLX Rm: 0x012F_FF1x / 0x012F_FF3x
    if (w & 0x0FFF_FFD0) == 0x012F_FF10 {
        let link = ((w >> 5) & 1) == 1;
        return ArmInsn::Bx {
            cond,
            link,
            rm: (w & 0xF) as u8,
        };
    }

    // CLZ: 0x016F_xF1x
    if (w & 0x0FFF_0FF0) == 0x016F_0F10 {
        return ArmInsn::Clz {
            cond,
            rd: ((w >> 12) & 0xF) as u8,
            rm: (w & 0xF) as u8,
        };
    }

    // SVC / SWI: cond 1111 imm24
    if ((w >> 24) & 0xF) == 0xF {
        return ArmInsn::Svc {
            cond,
            imm: w & 0x00FF_FFFF,
        };
    }

    let op27_25 = (w >> 25) & 0x7;

    // B / BL: 101 L imm24
    if op27_25 == 0b101 {
        let link = ((w >> 24) & 1) == 1;
        let imm24 = w & 0x00FF_FFFF;
        let signed = if (imm24 & 0x0080_0000) != 0 {
            (imm24 | 0xFF00_0000) as i32
        } else {
            imm24 as i32
        };
        let target = ((pc_addr as i64) + 8 + ((signed as i64) << 2)) as u32;
        return ArmInsn::Branch { cond, link, target };
    }

    // LDM / STM: 100 P U S W L Rn reg_list
    if op27_25 == 0b100 {
        return ArmInsn::BlockTransfer {
            cond,
            before: ((w >> 24) & 1) == 1,
            inc: ((w >> 23) & 1) == 1,
            writeback: ((w >> 21) & 1) == 1,
            load: ((w >> 20) & 1) == 1,
            rn: ((w >> 16) & 0xF) as u8,
            reg_mask: (w & 0xFFFF) as u16,
        };
    }

    // Single Data Transfer (LDR / STR / LDRB / STRB): 01 I P U B W L Rn Rd offset12
    if op27_25 == 0b010 || op27_25 == 0b011 {
        let is_reg = op27_25 == 0b011;
        // Check for ARMv6 media instructions (op27_25 == 0b011 && bit 4 == 1)
        if is_reg && ((w >> 4) & 1) == 1 {
            return decode_media(cond, w);
        }

        let offset = if is_reg {
            AddrOffset::Reg {
                rm: (w & 0xF) as u8,
                shift_type: ((w >> 5) & 3) as u8,
                imm5: ((w >> 7) & 0x1F) as u8,
            }
        } else {
            AddrOffset::Imm(w & 0xFFF)
        };

        return ArmInsn::SingleTransfer {
            cond,
            pre_index: ((w >> 24) & 1) == 1,
            add: ((w >> 23) & 1) == 1,
            byte: ((w >> 22) & 1) == 1,
            writeback: ((w >> 21) & 1) == 1,
            load: ((w >> 20) & 1) == 1,
            rn: ((w >> 16) & 0xF) as u8,
            rd: ((w >> 12) & 0xF) as u8,
            offset,
        };
    }

    // op27_25 == 0b000: Multiply, Extra Load/Store (LDRH/STRH/LDRSB/LDRSH), or DataProc Reg
    if op27_25 == 0b000 {
        let bits7_4 = (w >> 4) & 0xF;
        // MUL / MLA: 0000 00AS Rd Rn Rs 1001 Rm
        if (w & 0x0FC0_00F0) == 0x0000_0090 {
            return ArmInsn::Mul {
                cond,
                accumulate: ((w >> 21) & 1) == 1,
                s: ((w >> 20) & 1) == 1,
                rd: ((w >> 16) & 0xF) as u8,
                rn: ((w >> 12) & 0xF) as u8,
                rs: ((w >> 8) & 0xF) as u8,
                rm: (w & 0xF) as u8,
            };
        }

        // Extra Load/Store: bit 7 == 1 && bit 4 == 1 && bits 6..5 != 00
        if (bits7_4 & 0b1001) == 0b1001 && (bits7_4 & 0b0110) != 0 {
            let sh = (bits7_4 >> 1) & 3; // 01=H, 10=SB, 11=SH
            let load = ((w >> 20) & 1) == 1;
            if !load && sh != 1 {
                // L = 0 with SB/SH encodings is LDRD (10) / STRD (11). Odd Rt (or the
                // r14/r15 pair) is UNPREDICTABLE: treat as not code.
                let rt = (w >> 12) & 0xF;
                if rt & 1 == 1 || rt == 14 {
                    return ArmInsn::Unknown(w);
                }
                let offset = if (w >> 22) & 1 == 1 {
                    HalfOffset::Imm((((w >> 8) & 0xF) << 4) | (w & 0xF))
                } else {
                    HalfOffset::Reg((w & 0xF) as u8)
                };
                return ArmInsn::DoubleTransfer {
                    cond,
                    load: sh == 2,
                    pre_index: ((w >> 24) & 1) == 1,
                    add: ((w >> 23) & 1) == 1,
                    writeback: ((w >> 21) & 1) == 1,
                    rn: ((w >> 16) & 0xF) as u8,
                    rt: ((w >> 12) & 0xF) as u8,
                    offset,
                };
            }
            let signed = (sh & 2) != 0;
            let halfword = (sh & 1) != 0;
            let is_imm = ((w >> 22) & 1) == 1;
            let offset = if is_imm {
                let hi = (w >> 8) & 0xF;
                let lo = w & 0xF;
                HalfOffset::Imm((hi << 4) | lo)
            } else {
                HalfOffset::Reg((w & 0xF) as u8)
            };
            return ArmInsn::HalfwordTransfer {
                cond,
                load,
                signed,
                halfword,
                pre_index: ((w >> 24) & 1) == 1,
                add: ((w >> 23) & 1) == 1,
                writeback: ((w >> 21) & 1) == 1,
                rn: ((w >> 16) & 0xF) as u8,
                rd: ((w >> 12) & 0xF) as u8,
                offset,
            };
        }

        // Rest of the multiply / synchronisation space (bits 7..4 == 1001).
        if bits7_4 == 0b1001 {
            if (w & 0x0F80_00F0) == 0x0080_0090 {
                return ArmInsn::LongMul {
                    cond,
                    signed: (w >> 22) & 1 == 1,
                    accumulate: (w >> 21) & 1 == 1,
                    s: (w >> 20) & 1 == 1,
                    rd_hi: ((w >> 16) & 0xF) as u8,
                    rd_lo: ((w >> 12) & 0xF) as u8,
                    rs: ((w >> 8) & 0xF) as u8,
                    rm: (w & 0xF) as u8,
                };
            }
            let size = match (w >> 21) & 3 {
                0 => 4,
                1 => 8,
                2 => 1,
                _ => 2,
            };
            if (w & 0x0F90_0FFF) == 0x0190_0F9F {
                return ArmInsn::LoadExclusive { cond, size, rt: ((w >> 12) & 0xF) as u8, rn: ((w >> 16) & 0xF) as u8 };
            }
            if (w & 0x0F90_0FF0) == 0x0180_0F90 {
                return ArmInsn::StoreExclusive {
                    cond,
                    size,
                    rd: ((w >> 12) & 0xF) as u8,
                    rt: (w & 0xF) as u8,
                    rn: ((w >> 16) & 0xF) as u8,
                };
            }
            if (w & 0x0FF0_00F0) == 0x0040_0090 {
                return ArmInsn::Umaal { cond, rd_hi: reg(w, 16), rd_lo: reg(w, 12), rm: reg(w, 8), rn: reg(w, 0) };
            }
            // SWP/SWPB and anything else here.
            return ArmInsn::Unknown(w);
        }

        // Miscellaneous space: TST/TEQ/CMP/CMN encodings with S = 0 are MRS/MSR,
        // saturating arithmetic, signed halfword multiplies, BKPT, ... (BX/BLX/CLZ were
        // matched above). Never lift these as data processing.
        if (w >> 23) & 3 == 0b10 && (w >> 20) & 1 == 0 {
            if (w & 0x0F90_0FF0) == 0x0100_0050 {
                return ArmInsn::SatArith { cond, op: ((w >> 21) & 3) as u8, rd: reg(w, 12), rn: reg(w, 16), rm: reg(w, 0) };
            }
            if (w & 0x0F90_0090) == 0x0100_0080 {
                return ArmInsn::HalfMul {
                    cond,
                    op: ((w >> 21) & 3) as u8,
                    n_top: (w >> 5) & 1 == 1,
                    m_top: (w >> 6) & 1 == 1,
                    rd: reg(w, 16),
                    ra: reg(w, 12),
                    rm: reg(w, 8),
                    rn: reg(w, 0),
                };
            }
            if (w & 0x0FFF_0FFF) == 0x010F_0000 {
                return ArmInsn::Mrs { cond, rd: reg(w, 12) };
            }
            if (w & 0x0FF0_FFF0) == 0x0120_F000 && (w >> 16) & 0xF != 0 {
                return ArmInsn::Msr { cond, flags: (w >> 19) & 1 == 1, ge: (w >> 18) & 1 == 1, rm: Some(reg(w, 0)), imm: 0 };
            }
            return ArmInsn::Unknown(w);
        }

        // Data processing (register)
        let op = DataOp::from_bits((w >> 21) & 0xF);
        let s = ((w >> 20) & 1) == 1;
        let rn = ((w >> 16) & 0xF) as u8;
        let rd = ((w >> 12) & 0xF) as u8;
        let shift_type = ((w >> 5) & 3) as u8;
        let rm = (w & 0xF) as u8;
        let rhs = if ((w >> 4) & 1) == 0 {
            ShiftedOperand::RegImm {
                rm,
                shift_type,
                imm5: ((w >> 7) & 0x1F) as u8,
            }
        } else {
            ShiftedOperand::RegReg {
                rm,
                shift_type,
                rs: ((w >> 8) & 0xF) as u8,
            }
        };
        return ArmInsn::DataProc {
            cond,
            op,
            s,
            rn,
            rd,
            rhs,
        };
    }

    // op27_25 == 0b001: Data processing (immediate)
    if op27_25 == 0b001 && (w >> 23) & 3 == 0b10 && (w >> 20) & 1 == 0 {
        // MSR (immediate) and hints share the TST/TEQ/CMP/CMN-without-S encodings.
        if (w & 0x0FFF_FF00) == 0x0320_F000 && (w & 0xFF) <= 4 {
            return ArmInsn::Hint { cond };
        }
        if (w & 0x0FF0_F000) == 0x0320_F000 && (w >> 16) & 0xF != 0 {
            let imm = (w & 0xFF).rotate_right(((w >> 8) & 0xF) * 2);
            return ArmInsn::Msr { cond, flags: (w >> 19) & 1 == 1, ge: (w >> 18) & 1 == 1, rm: None, imm };
        }
        return ArmInsn::Unknown(w);
    }
    if op27_25 == 0b001 {
        let op = DataOp::from_bits((w >> 21) & 0xF);
        let s = ((w >> 20) & 1) == 1;
        let rn = ((w >> 16) & 0xF) as u8;
        let rd = ((w >> 12) & 0xF) as u8;
        let rot = (((w >> 8) & 0xF) * 2) as u8;
        let imm8 = w & 0xFF;
        let value = imm8.rotate_right(rot as u32);
        return ArmInsn::DataProc {
            cond,
            op,
            s,
            rn,
            rd,
            rhs: ShiftedOperand::Imm { value, rot },
        };
    }

    ArmInsn::Unknown(w)
}
