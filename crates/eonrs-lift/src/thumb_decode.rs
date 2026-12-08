//! Thumb-1 decoding into the integer IR shared with the ARM code generator.
use crate::arm_decode::{AddrOffset, ArmInsn, DataOp, HalfOffset, ShiftedOperand};

/// Decode one instruction. Long BL/BLX consumes two halfwords; an absent or
/// invalid suffix is rejected instead of reading beyond the function slice.
pub fn decode_thumb(pc: u32, h: u16, suffix: Option<u16>) -> (ArmInsn, u32) {
    use ArmInsn::*;
    use DataOp::*;
    let w = u32::from(h);
    let rd = (h & 7) as u8;
    let rn = ((h >> 3) & 7) as u8;
    let rm = ((h >> 6) & 7) as u8;
    let imm = |value| ShiftedOperand::Imm { value, rot: 0 };
    let reg = |rm| ShiftedOperand::RegImm {
        rm,
        shift_type: 0,
        imm5: 0,
    };
    let dp = |op, s, rn, rd, rhs| DataProc {
        cond: 14,
        op,
        s,
        rn,
        rd,
        rhs,
    };
    let single = |load, byte, rn, rd, offset| SingleTransfer {
        cond: 14,
        load,
        byte,
        pre_index: true,
        add: true,
        writeback: false,
        rn,
        rd,
        offset,
    };
    let half = |load, signed, halfword, offset| HalfwordTransfer {
        cond: 14,
        load,
        signed,
        halfword,
        pre_index: true,
        add: true,
        writeback: false,
        rn,
        rd,
        offset,
    };
    let insn = match h {
        0x0000..=0x17ff => dp(
            Mov,
            true,
            0,
            rd,
            ShiftedOperand::RegImm {
                rm: rn,
                shift_type: (h >> 11) as u8,
                imm5: ((h >> 6) & 31) as u8,
            },
        ),
        0x1800..=0x1fff => dp(
            if h & 0x200 == 0 { Add } else { Sub },
            true,
            rn,
            rd,
            if h & 0x400 == 0 {
                reg(rm)
            } else {
                imm(u32::from(rm))
            },
        ),
        0x2000..=0x3fff => {
            let r = ((h >> 8) & 7) as u8;
            dp(
                [Mov, Cmp, Add, Sub][((h >> 11) & 3) as usize],
                true,
                r,
                r,
                imm(w & 255),
            )
        }
        0x4000..=0x43ff => {
            let op = (h >> 6) & 15;
            match op {
                2 | 3 | 4 | 7 => dp(
                    Mov,
                    true,
                    0,
                    rd,
                    ShiftedOperand::RegReg {
                        rm: rd,
                        rs: rn,
                        shift_type: match op {
                            2 => 0,
                            3 => 1,
                            4 => 2,
                            _ => 3,
                        },
                    },
                ),
                9 => dp(Rsb, true, rn, rd, imm(0)),
                13 => Mul {
                    cond: 14,
                    accumulate: false,
                    s: true,
                    rd,
                    rn: 0,
                    rs: rn,
                    rm: rd,
                },
                _ => dp(
                    [
                        And, Eor, Mov, Mov, Mov, Adc, Sbc, Mov, Tst, Rsb, Cmp, Cmn, Orr, Mov, Bic,
                        Mvn,
                    ][op as usize],
                    true,
                    rd,
                    rd,
                    reg(rn),
                ),
            }
        }
        0x4400..=0x47ff => {
            let d = rd | ((h >> 4) & 8) as u8;
            let m = ((h >> 3) & 15) as u8;
            match (h >> 8) & 3 {
                0 => dp(Add, false, d, d, reg(m)),
                1 => dp(Cmp, true, d, d, reg(m)),
                2 => dp(Mov, false, 0, d, reg(m)),
                _ if h & 7 == 0 => Bx {
                    cond: 14,
                    link: h & 0x80 != 0,
                    rm: m,
                },
                _ => Unknown(w),
            }
        }
        0x4800..=0x4fff => single(
            true,
            false,
            15,
            ((h >> 8) & 7) as u8,
            AddrOffset::Imm((w & 255) * 4),
        ),
        0x5000..=0x5fff => {
            let op = (h >> 9) & 7;
            match op {
                0 | 2 | 4 | 6 => single(
                    op & 4 != 0,
                    op & 2 != 0,
                    rn,
                    rd,
                    AddrOffset::Reg {
                        rm,
                        shift_type: 0,
                        imm5: 0,
                    },
                ),
                _ => half(op != 1, op == 3 || op == 7, op != 3, HalfOffset::Reg(rm)),
            }
        }
        0x6000..=0x7fff => {
            let byte = h & 0x1000 != 0;
            single(
                h & 0x800 != 0,
                byte,
                rn,
                rd,
                AddrOffset::Imm(((w >> 6) & 31) * if byte { 1 } else { 4 }),
            )
        }
        0x8000..=0x8fff => half(
            h & 0x800 != 0,
            false,
            true,
            HalfOffset::Imm(((w >> 6) & 31) * 2),
        ),
        0x9000..=0x9fff => single(
            h & 0x800 != 0,
            false,
            13,
            ((h >> 8) & 7) as u8,
            AddrOffset::Imm((w & 255) * 4),
        ),
        0xa000..=0xafff => {
            let d = ((h >> 8) & 7) as u8;
            if h & 0x800 == 0 {
                dp(
                    Mov,
                    false,
                    0,
                    d,
                    imm((pc.wrapping_add(4) & !3).wrapping_add((w & 255) * 4)),
                )
            } else {
                dp(Add, false, 13, d, imm((w & 255) * 4))
            }
        }
        0xb000..=0xb0ff => dp(
            if h & 0x80 == 0 { Add } else { Sub },
            false,
            13,
            13,
            imm((w & 127) * 4),
        ),
        0xb200..=0xb2ff => Extend {
            cond: 14,
            signed: h & 0x80 == 0,
            half: h & 0x40 == 0,
            dual: false,
            rd,
            rn: 15,
            rm: rn,
            rot: 0,
        },
        0xba00..=0xbaff if h & 0xc0 != 0x80 => Reverse {
            cond: 14,
            rd,
            rm: rn,
            kind: ((h >> 6) & 3) as u8,
        },
        0xb400..=0xb5ff | 0xbc00..=0xbdff => {
            let load = h & 0x800 != 0;
            let mask = (h & 255)
                | if h & 0x100 != 0 {
                    1 << if load { 15 } else { 14 }
                } else {
                    0
                };
            if mask == 0 {
                Unknown(w)
            } else {
                BlockTransfer {
                    cond: 14,
                    load,
                    inc: load,
                    before: !load,
                    writeback: true,
                    rn: 13,
                    reg_mask: mask,
                }
            }
        }
        0xc000..=0xcfff if h & 255 != 0 => BlockTransfer {
            cond: 14,
            load: h & 0x800 != 0,
            inc: true,
            before: false,
            writeback: true,
            rn: ((h >> 8) & 7) as u8,
            reg_mask: h & 255,
        },
        0xd000..=0xddff => Branch {
            cond: ((h >> 8) & 15) as u8,
            link: false,
            target: pc
                .wrapping_add(4)
                .wrapping_add(((h as u8 as i8 as i32) * 2) as u32),
        },
        0xdf00..=0xdfff => Svc {
            cond: 14,
            imm: w & 255,
        },
        0xe000..=0xe7ff => Branch {
            cond: 14,
            link: false,
            target: pc
                .wrapping_add(4)
                .wrapping_add((((w << 21) as i32) >> 20) as u32),
        },
        0xf000..=0xf7ff => {
            if let Some(s) = suffix {
                if s & 0xf800 == 0xf800 || s & 0xf801 == 0xe800 {
                    let target = pc
                        .wrapping_add(4)
                        .wrapping_add((((w << 21) as i32) >> 9) as u32)
                        .wrapping_add(u32::from(s & 0x7ff) * 2);
                    return (
                        if s & 0x1000 != 0 {
                            Branch {
                                cond: 14,
                                link: true,
                                target,
                            }
                        } else {
                            BlxImm {
                                target: target & !3,
                            }
                        },
                        4,
                    );
                }
            }
            Unknown(w)
        }
        _ => Unknown(w),
    };
    (insn, 2)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{lift_thumb_function, LiftInput};

    #[test]
    fn long_branches_sign_extend_and_align() {
        assert_eq!(
            decode_thumb(0x1002, 0xf000, Some(0xf801)),
            (
                ArmInsn::Branch {
                    cond: 14,
                    link: true,
                    target: 0x1008
                },
                4
            )
        );
        assert_eq!(
            decode_thumb(0x1008, 0xf7ff, Some(0xfffc)),
            (
                ArmInsn::Branch {
                    cond: 14,
                    link: true,
                    target: 0x1004
                },
                4
            )
        );
        assert_eq!(
            decode_thumb(0x1002, 0xf000, Some(0xeffe)),
            (ArmInsn::BlxImm { target: 0x2000 }, 4)
        );
        for suffix in [None, Some(0x2000), Some(0xe801)] {
            assert!(matches!(
                decode_thumb(0x1000, 0xf000, suffix).0,
                ArmInsn::Unknown(_)
            ));
        }
        assert!(matches!(
            decode_thumb(0x1000, 0xf800, None).0,
            ArmInsn::Unknown(_)
        ));
    }

    #[test]
    fn malformed_slices_are_errors() {
        for bytes in [
            &[][..],
            &[0x00][..],
            &[0x00, 0xf0][..],
            &[0x00, 0xf0, 0x00, 0x20][..],
        ] {
            assert!(lift_thumb_function(&LiftInput {
                module: "test",
                symbol: "bad",
                entry_addr: 0x1000,
                bytes,
                jump_tables: &[]
            })
            .is_err());
        }
    }
}
