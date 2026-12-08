//! ARMv6K 32-bit instruction decoder (integer / load-store / branch subset; no Thumb or VFP).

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
    Extend {
        cond: u8,
        signed: bool,
        half: bool,
        rd: u8,
        rm: u8,
        rot: u8,
    },
    Clz {
        cond: u8,
        rd: u8,
        rm: u8,
    },
    Svc {
        cond: u8,
        imm: u32,
    },
    Unknown(u32),
}

/// Decode one 32-bit ARMv6K instruction at `pc_addr`.
pub fn decode_arm(pc_addr: u32, w: u32) -> ArmInsn {
    let cond = (w >> 28) as u8;
    if cond == 0xF {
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
            // SXTH / SXTB / UXTH / UXTB: cond 0110 1U1H 1111 Rd rot 00 0111 Rm
            if (w & 0x0FB0_F3F0) == 0x06A0_F070 {
                let signed = ((w >> 22) & 1) == 0;
                let half = ((w >> 20) & 1) == 1;
                return ArmInsn::Extend {
                    cond,
                    signed,
                    half,
                    rd: ((w >> 12) & 0xF) as u8,
                    rm: (w & 0xF) as u8,
                    rot: (((w >> 10) & 3) * 8) as u8,
                };
            }
            return ArmInsn::Unknown(w);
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
