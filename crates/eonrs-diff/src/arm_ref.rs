//! Independent ARMv6K reference interpreter (ARM and Thumb-1) for differential testing
//! of `eonrs-lift` generated Rust code.
//!
//! Decodes raw 32-bit ARM words directly from the function's `.text` bytes using the
//! ARMv6 Architecture Reference Manual bit encodings, completely independent of
//! `eonrs-lift::arm_decode` and `eonrs-lift::codegen`.

use eonrs_cpu::{CpuState, GuestMemory};

/// Sentinel return address placed in `LR` (`r14`) before invoking a leaf function.
pub const RETURN_SENTINEL: u32 = 0xDEAD_0000;

/// Execute raw ARMv6K function bytes until `PC == RETURN_SENTINEL`.
/// `cpu.thumb` selects the initial ISA; BX/BLX and PC loads change it at runtime.
pub fn run_arm_ref(
    entry_addr: u32,
    code_bytes: &[u8],
    cpu: &mut CpuState,
    mem: &mut GuestMemory,
    max_steps: usize,
) -> Result<usize, String> {
    run_arm_ref_with_calls(entry_addr, code_bytes, cpu, mem, max_steps, &mut |tgt, _, _| {
        panic!("unexpected external call to 0x{tgt:08X} in leaf run_arm_ref");
    })
}

/// Execute raw ARMv6K function bytes mapped at `entry_addr` until `PC == RETURN_SENTINEL`,
/// routing external `BL`, `BLX Rm`, and external tail-call `B` through `on_external_call`.
pub fn run_arm_ref_with_calls<F>(
    entry_addr: u32,
    code_bytes: &[u8],
    cpu: &mut CpuState,
    mem: &mut GuestMemory,
    max_steps: usize,
    on_external_call: &mut F,
) -> Result<usize, String>
where
    F: FnMut(u32, &mut CpuState, &mut GuestMemory),
{
    run_arm_ref_with_switch8(entry_addr, code_bytes, cpu, mem, max_steps, &[], on_external_call)
}

/// As [`run_arm_ref_with_calls`], but an indirect branch out of the code (`pop {pc}`,
/// `bx rN`, `ldr pc, ..`) to anything other than [`RETURN_SENTINEL`] also ends the run:
/// it is the function's exit, wherever it lands (random test memory can overwrite the
/// saved return address). The caller compares `r15` to the lifted run's.
pub fn run_arm_ref_to_exit<F>(
    entry_addr: u32,
    code_bytes: &[u8],
    cpu: &mut CpuState,
    mem: &mut GuestMemory,
    max_steps: usize,
    on_external_call: &mut F,
) -> Result<usize, String>
where
    F: FnMut(u32, &mut CpuState, &mut GuestMemory),
{
    let entry = entry_addr & !1;
    let end = entry.wrapping_add(code_bytes.len() as u32);
    cpu.r[15] = entry;
    for step in 0..max_steps {
        let pc = cpu.r[15];
        if pc == RETURN_SENTINEL || pc < entry || pc >= end {
            return Ok(step);
        }
        step_arm_ref(entry, code_bytes, cpu, mem, &[], on_external_call)?;
    }
    Err(format!("exceeded {max_steps} steps without returning"))
}

/// As above, with verified ARM common-switch8 helper entry addresses.
/// The helper effects are interpreted independently from the lifter's table lowering.
#[allow(clippy::too_many_arguments)]
pub fn run_arm_ref_with_switch8<F>(entry_addr: u32, code_bytes: &[u8], cpu: &mut CpuState,
    mem: &mut GuestMemory, max_steps: usize, helpers: &[u32], on_external_call: &mut F) -> Result<usize, String>
where F: FnMut(u32, &mut CpuState, &mut GuestMemory) {
    let entry_addr = entry_addr & !1;
    cpu.r[15] = entry_addr;
    for step in 0..max_steps {
        if cpu.r[15] == RETURN_SENTINEL {
            return Ok(step);
        }
        step_arm_ref(entry_addr, code_bytes, cpu, mem, helpers, on_external_call)?;
    }

    Err(format!("exceeded {max_steps} steps without returning"))
}

/// Execute the one instruction at `cpu.r[15]` of the code `code_bytes` mapped at
/// `entry_addr` (ARM or Thumb per `cpu.thumb`). `BL`/`BLX`/`B` to targets outside the code
/// call `on_external_call` as in [`run_arm_ref_with_switch8`]; loads into PC just set `r15`.
#[allow(clippy::too_many_arguments)]
pub fn step_arm_ref<F>(entry_addr: u32, code_bytes: &[u8], cpu: &mut CpuState,
    mem: &mut GuestMemory, helpers: &[u32], on_external_call: &mut F) -> Result<(), String>
where F: FnMut(u32, &mut CpuState, &mut GuestMemory) {
    let code_end = entry_addr.wrapping_add(code_bytes.len() as u32);
    let read_code_u32 = |addr: u32| -> Option<u32> {
        if addr >= entry_addr && addr.wrapping_add(4) <= code_end {
            let off = (addr - entry_addr) as usize;
            let b = &code_bytes[off..off + 4];
            Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
        } else {
            None
        }
    };
    let pc = cpu.r[15];
    if cpu.thumb {
        let off = pc.wrapping_sub(entry_addr) as usize;
        let bytes = code_bytes.get(off..off.saturating_add(2)).ok_or_else(|| format!("Thumb PC outside code: {pc:08X}"))?;
        let h = u16::from_le_bytes(bytes.try_into().unwrap());
        let suffix = code_bytes.get(off + 2..off + 4).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
        exec_thumb(h, suffix, pc, cpu, mem, &read_code_u32)?;
        let target = cpu.r[15];
        if !cpu.thumb && helpers.contains(&target) && h & 0xf800 == 0xf000 {
            let lr = cpu.r[14];
            let read = |addr: u32| code_bytes.get(addr.wrapping_sub(entry_addr) as usize).copied().ok_or_else(|| format!("switch8 table outside code at {addr:08X}"));
            cpu.r[12] = u32::from(read(lr.wrapping_sub(1))?);
            sub_with_flags(cpu.r[3], cpu.r[12], true, cpu);
            let index = if cpu.c { cpu.r[12] } else { cpu.r[3] };
            cpu.r[3] = u32::from(read(lr.wrapping_add(index))?);
            cpu.r[12] = lr.wrapping_add(cpu.r[3] << 1);
            cpu.thumb = cpu.r[12] & 1 != 0;
            cpu.r[15] = cpu.r[12] & !1;
            return Ok(());
        }
        if target != RETURN_SENTINEL && (target < entry_addr || target >= code_end) {
            on_external_call(target, cpu, mem);
            if (h & 0xff00 == 0x4700 && h & 0x80 != 0) || h & 0xf800 == 0xf000 {
                cpu.r[15] = pc.wrapping_add(if h & 0xf800 == 0xf000 { 4 } else { 2 });
                cpu.thumb = true;
            } else { cpu.r[15] = RETURN_SENTINEL; }
        }
        return Ok(());
    }
    let w = read_code_u32(pc)
        .ok_or_else(|| format!("PC 0x{pc:08X} outside code range [0x{entry_addr:08X}..0x{code_end:08X})"))?;
    let next_pc = pc.wrapping_add(4);
    let pc_plus_8 = pc.wrapping_add(8);

    let cond = ((w >> 28) & 0xF) as u8;
    if cond == 0xF {
        // BLX <imm>: 1111 101H imm24 -> call Thumb code at pc+8+(imm24<<2)+(H<<1).
        if (w >> 25) & 7 == 0b101 {
            let off = (((w & 0x00FF_FFFF) << 8) as i32 >> 6) as u32 | (((w >> 24) & 1) << 1);
            let target = pc_plus_8.wrapping_add(off);
            cpu.r[14] = next_pc;
            cpu.thumb = true;
            if target >= entry_addr && target < code_end { cpu.r[15] = target; }
            else { on_external_call(target, cpu, mem); cpu.thumb = false; cpu.r[15] = next_pc; }
            return Ok(());
        }
        // PLD: cache hint. Immediate/literal `1111 0101 U101 Rn 1111 imm12`; register
        // `1111 0111 U101 Rn 1111 imm5 type 0 Rm` (bit 4 clear). Each form keeps bit 25 in
        // its mask (the old shared mask dropped it, so the register test never matched
        // and the immediate test also took register forms with bit 4 set).
        if (w & 0xFF70_F000) == 0xF550_F000 || (w & 0xFF70_F010) == 0xF750_F000 {
            cpu.r[15] = next_pc;
            return Ok(());
        }
        return Err(format!("unconditional-space opcode 0x{w:08X} at 0x{pc:08X}"));
    }
    if !eval_cond(cond, cpu) {
        cpu.r[15] = next_pc;
        return Ok(());
    }

    // BX / BLX Rm: cond 0001 0010 1111 1111 1111 00L1 Rm
    if (w & 0x0FFF_FFD0) == 0x012F_FF10 {
        let link = ((w >> 5) & 1) != 0;
        let rm = (w & 0xF) as usize;
        let target = if rm == 15 { pc_plus_8 } else { cpu.r[rm] };
        cpu.thumb = (target & 1) != 0;
        let aligned = target & if cpu.thumb { !1 } else { !3 };
        if link {
            cpu.r[14] = next_pc;
            if aligned >= entry_addr && aligned < code_end { cpu.r[15] = aligned; }
            else { on_external_call(aligned, cpu, mem); cpu.thumb = false; cpu.r[15] = next_pc; }
        } else if aligned == RETURN_SENTINEL {
            cpu.r[15] = RETURN_SENTINEL;
        } else if aligned >= entry_addr && aligned < code_end {
            cpu.r[15] = aligned;
        } else {
            on_external_call(aligned, cpu, mem);
            cpu.r[15] = RETURN_SENTINEL;
        }
        return Ok(());
    }

    // CLZ: cond 0001 0110 1111 Rd 1111 0001 Rm
    if (w & 0x0FFF_0FF0) == 0x016F_0F10 {
        let rd = ((w >> 12) & 0xF) as usize;
        let rm = (w & 0xF) as usize;
        cpu.r[rd] = cpu.r[rm].leading_zeros();
        cpu.r[15] = next_pc;
        return Ok(());
    }

    // CP15 barriers (DSB/DMB c7,c10,4/5; prefetch flush c7,c5,4): no effect.
    if matches!(w & 0x0FFF_0FFF, 0x0E07_0F9A | 0x0E07_0FBA | 0x0E07_0F95) {
        cpu.r[15] = next_pc;
        return Ok(());
    }
    if exec_media(w, cpu) {
        cpu.r[15] = next_pc;
        return Ok(());
    }

    let op27_25 = (w >> 25) & 7;

    // VFPv2 (coprocessor 10/11): independent decode/execute in `exec_vfp`.
    if (op27_25 == 0b110 || (op27_25 == 0b111 && (w >> 24) & 1 == 0)) && (w >> 9) & 7 == 0b101 {
        exec_vfp(w, pc, cpu, mem, &read_code_u32)?;
        cpu.r[15] = next_pc;
        return Ok(());
    }
    // B / BL: cond 101 L imm24
    if op27_25 == 0b101 {
        let link = ((w >> 24) & 1) != 0;
        let imm24 = w & 0x00FF_FFFF;
        let signed = if (imm24 & 0x0080_0000) != 0 {
            (imm24 | 0xFF00_0000) as i32
        } else {
            imm24 as i32
        };
        let target = ((pc_plus_8 as i64) + ((signed as i64) << 2)) as u32;
        if link {
            // An ARM `BL` is a call even when it targets the function itself (recursion):
            // the callee goes through `on_external_call`, as the lifter emits it.
            // Following it inline would compare a real recursive body against a mocked
            // callee, and recursion over random memory need not terminate.
            cpu.r[14] = next_pc;
            on_external_call(target, cpu, mem);
            cpu.thumb = false;
            cpu.r[15] = next_pc;
        } else if target >= entry_addr && target < code_end {
            cpu.r[15] = target;
        } else {
            // External tail-call B
            on_external_call(target, cpu, mem);
            cpu.r[15] = RETURN_SENTINEL;
        }
        return Ok(());
    }

    // LDM / STM: cond 100 P U S W L Rn reg_mask
    if op27_25 == 0b100 {
        let p = ((w >> 24) & 1) != 0;
        let u = ((w >> 23) & 1) != 0;
        let wb = ((w >> 21) & 1) != 0;
        let load = ((w >> 20) & 1) != 0;
        let rn = ((w >> 16) & 0xF) as usize;
        let mask = (w & 0xFFFF) as u16;
        let count = mask.count_ones();
        let base = cpu.r[rn];
        let mut ea = match (u, p) {
            (true, false) => base,
            (true, true) => base.wrapping_add(4),
            (false, false) => base.wrapping_sub(count * 4).wrapping_add(4),
            (false, true) => base.wrapping_sub(count * 4),
        };
        let mut wrote_pc = false;
        for r in 0..16usize {
            if (mask & (1 << r)) != 0 {
                if load {
                    let v = mem.read_u32(ea);
                    if r == 15 {
                        cpu.thumb = (v & 1) != 0;
                        cpu.r[15] = v & !1;
                        wrote_pc = true;
                    } else {
                        cpu.r[r] = v;
                    }
                } else {
                    let v = if r == 15 { pc.wrapping_add(12) } else { cpu.r[r] };
                    mem.write_u32(ea, v);
                }
                ea = ea.wrapping_add(4);
            }
        }
        if wb && (!load || (mask & (1 << rn)) == 0) {
            cpu.r[rn] = if u {
                base.wrapping_add(count * 4)
            } else {
                base.wrapping_sub(count * 4)
            };
        }
        if !wrote_pc {
            cpu.r[15] = next_pc;
        }
        return Ok(());
    }

    // Single data transfer (LDR/STR/LDRB/STRB) & media extend
    if op27_25 == 0b010 || op27_25 == 0b011 {
        let is_reg = op27_25 == 0b011;
        if is_reg && ((w >> 4) & 1) != 0 {
            // SXTH/SXTB/UXTH/UXTB: cond 0110 1U1H 1111 Rd rot 00 0111 Rm
            if (w & 0x0FAF_03F0) == 0x06AF_0070 {
                let signed = ((w >> 22) & 1) == 0;
                let half = ((w >> 20) & 1) == 1;
                let rd = ((w >> 12) & 0xF) as usize;
                let rm = (w & 0xF) as usize;
                let rot = (((w >> 10) & 3) * 8) as u32;
                let src = cpu.r[rm].rotate_right(rot);
                cpu.r[rd] = match (signed, half) {
                    (true, true) => ((src as u16) as i16) as i32 as u32,
                    (false, true) => src & 0xFFFF,
                    (true, false) => ((src as u8) as i8) as i32 as u32,
                    (false, false) => src & 0xFF,
                };
                cpu.r[15] = next_pc;
                return Ok(());
            }
            return Err(format!("unsupported media opcode 0x{w:08X} at 0x{pc:08X}"));
        }

        let p = ((w >> 24) & 1) != 0;
        let u = ((w >> 23) & 1) != 0;
        let b = ((w >> 22) & 1) != 0;
        let wb = ((w >> 21) & 1) != 0;
        let load = ((w >> 20) & 1) != 0;
        let rn = ((w >> 16) & 0xF) as usize;
        let rd = ((w >> 12) & 0xF) as usize;

        let off = if is_reg {
            let rm = (w & 0xF) as usize;
            let stype = ((w >> 5) & 3) as u8;
            let imm5 = ((w >> 7) & 0x1F) as u8;
            shift_imm(cpu.r[rm], stype, imm5, cpu.c).0
        } else {
            w & 0xFFF
        };

        let base = if rn == 15 { pc_plus_8 } else { cpu.r[rn] };
        let indexed = if u {
            base.wrapping_add(off)
        } else {
            base.wrapping_sub(off)
        };
        let ea = if p { indexed } else { base };

        if load {
            let val = if b {
                if let Some(word) = read_code_u32(ea & !3) {
                    ((word >> ((ea & 3) * 8)) & 0xFF) as u32
                } else {
                    mem.read_u8(ea) as u32
                }
            } else if let Some(word) = read_code_u32(ea) {
                word
            } else {
                mem.read_u32(ea)
            };
            if (!p || wb) && rn != 15 && rn != rd {
                cpu.r[rn] = indexed;
            }
            if rd == 15 {
                cpu.thumb = (val & 1) != 0;
                cpu.r[15] = val & !1;
            } else {
                cpu.r[rd] = val;
                cpu.r[15] = next_pc;
            }
        } else {
            let val = if rd == 15 { pc.wrapping_add(12) } else { cpu.r[rd] };
            if b {
                mem.write_u8(ea, val as u8);
            } else {
                mem.write_u32(ea, val);
            }
            if (!p || wb) && rn != 15 {
                cpu.r[rn] = indexed;
            }
            cpu.r[15] = next_pc;
        }
        return Ok(());
    }

    // NOP / YIELD / WFE / WFI / SEV (MSR-immediate hint space): no architectural effect.
    if (w & 0x0FFF_FFF0) == 0x0320_F000 && (w & 0xF) <= 4 {
        cpu.r[15] = next_pc;
        return Ok(());
    }

    // MUL / MLA and Extra Load/Store (LDRH/STRH/LDRSB/LDRSH)
    if op27_25 == 0b000 {
        let bits7_4 = (w >> 4) & 0xF;
        if (w & 0x0FC0_00F0) == 0x0000_0090 {
            let acc = ((w >> 21) & 1) != 0;
            let s = ((w >> 20) & 1) != 0;
            let rd = ((w >> 16) & 0xF) as usize;
            let rn = ((w >> 12) & 0xF) as usize;
            let rs = ((w >> 8) & 0xF) as usize;
            let rm = (w & 0xF) as usize;
            let mut res = cpu.r[rm].wrapping_mul(cpu.r[rs]);
            if acc {
                res = res.wrapping_add(cpu.r[rn]);
            }
            cpu.r[rd] = res;
            if s {
                cpu.n = (res as i32) < 0;
                cpu.z = res == 0;
            }
            cpu.r[15] = next_pc;
            return Ok(());
        }

        // UMULL / UMLAL / SMULL / SMLAL
        if (w & 0x0F80_00F0) == 0x0080_0090 {
            let signed = ((w >> 22) & 1) != 0;
            let acc = ((w >> 21) & 1) != 0;
            let s = ((w >> 20) & 1) != 0;
            let hi = ((w >> 16) & 0xF) as usize;
            let lo = ((w >> 12) & 0xF) as usize;
            let rs = ((w >> 8) & 0xF) as usize;
            let rm = (w & 0xF) as usize;
            let mut res = if signed {
                (cpu.r[rm] as i32 as i64).wrapping_mul(cpu.r[rs] as i32 as i64) as u64
            } else {
                (cpu.r[rm] as u64).wrapping_mul(cpu.r[rs] as u64)
            };
            if acc {
                res = res.wrapping_add(((cpu.r[hi] as u64) << 32) | cpu.r[lo] as u64);
            }
            cpu.r[lo] = res as u32;
            cpu.r[hi] = (res >> 32) as u32;
            if s {
                cpu.n = (res as i64) < 0;
                cpu.z = res == 0;
            }
            cpu.r[15] = next_pc;
            return Ok(());
        }

        if (bits7_4 & 0b1001) == 0b1001 && (bits7_4 & 0b0110) != 0 {
            let sh = (bits7_4 >> 1) & 3;
            let p = ((w >> 24) & 1) != 0;
            let u = ((w >> 23) & 1) != 0;
            let is_imm = ((w >> 22) & 1) != 0;
            let wb = ((w >> 21) & 1) != 0;
            let load = ((w >> 20) & 1) != 0;
            let rn = ((w >> 16) & 0xF) as usize;
            let rd = ((w >> 12) & 0xF) as usize;
            let off = if is_imm {
                (((w >> 8) & 0xF) << 4) | (w & 0xF)
            } else {
                cpu.r[(w & 0xF) as usize]
            };
            let base = if rn == 15 { pc_plus_8 } else { cpu.r[rn] };
            let indexed = if u {
                base.wrapping_add(off)
            } else {
                base.wrapping_sub(off)
            };
            let ea = if p { indexed } else { base };

            if load {
                let val = match sh {
                    1 => mem.read_u16(ea) as u32,
                    2 => (mem.read_u8(ea) as i8) as i32 as u32,
                    3 => (mem.read_u16(ea) as i16) as i32 as u32,
                    _ => return Err(format!("invalid sh={sh} at 0x{pc:08X}")),
                };
                if (!p || wb) && rn != 15 && rn != rd {
                    cpu.r[rn] = indexed;
                }
                cpu.r[rd] = val;
            } else if sh == 2 {
                // LDRD (L=0, SH=10)
                if rd & 1 != 0 || rd == 14 {
                    return Err(format!("invalid LDRD rt={rd} at 0x{pc:08X}"));
                }
                let lo = mem.read_u32(ea);
                let hi = mem.read_u32(ea.wrapping_add(4));
                if (!p || wb) && rn != 15 {
                    cpu.r[rn] = indexed;
                }
                cpu.r[rd] = lo;
                cpu.r[rd + 1] = hi;
            } else if sh == 3 {
                // STRD (L=0, SH=11)
                if rd & 1 != 0 || rd == 14 {
                    return Err(format!("invalid STRD rt={rd} at 0x{pc:08X}"));
                }
                mem.write_u32(ea, cpu.r[rd]);
                mem.write_u32(ea.wrapping_add(4), cpu.r[rd + 1]);
                if (!p || wb) && rn != 15 {
                    cpu.r[rn] = indexed;
                }
            } else {
                mem.write_u16(ea, cpu.r[rd] as u16);
                if (!p || wb) && rn != 15 {
                    cpu.r[rn] = indexed;
                }
            }
            cpu.r[15] = next_pc;
            return Ok(());
        }
    }

    // Data processing (immediate or register)
    if op27_25 == 0b000 || op27_25 == 0b001 {
        let opcode = (w >> 21) & 0xF;
        let s = ((w >> 20) & 1) != 0;
        let rn = ((w >> 16) & 0xF) as usize;
        let rd = ((w >> 12) & 0xF) as usize;

        let (rhs, shifter_c) = if op27_25 == 0b001 {
            let rot = ((w >> 8) & 0xF) * 2;
            let val = (w & 0xFF).rotate_right(rot);
            let c_out = if rot == 0 { cpu.c } else { (val >> 31) != 0 };
            (val, c_out)
        } else {
            let rm = (w & 0xF) as usize;
            let stype = ((w >> 5) & 3) as u8;
            let rm_val = if rm == 15 { pc_plus_8 } else { cpu.r[rm] };
            if ((w >> 4) & 1) == 0 {
                let imm5 = ((w >> 7) & 0x1F) as u8;
                shift_imm(rm_val, stype, imm5, cpu.c)
            } else {
                let rs = ((w >> 8) & 0xF) as usize;
                shift_reg(rm_val, stype, cpu.r[rs], cpu.c)
            }
        };

        let rn_val = if rn == 15 { pc_plus_8 } else { cpu.r[rn] };
        let mut writes_rd = true;
        let res = match opcode {
            0x0 => {
                let r = rn_val & rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
            0x1 => {
                let r = rn_val ^ rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
            0x2 => sub_with_flags(rn_val, rhs, s, cpu),
            0x3 => sub_with_flags(rhs, rn_val, s, cpu),
            0x4 => add_with_flags(rn_val, rhs, s, cpu),
            0x5 => adc_with_flags(rn_val, rhs, s, cpu),
            0x6 => sbc_with_flags(rn_val, rhs, s, cpu),
            0x7 => sbc_with_flags(rhs, rn_val, s, cpu),
            0x8 => {
                writes_rd = false;
                let r = rn_val & rhs;
                cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c;
                r
            }
            0x9 => {
                writes_rd = false;
                let r = rn_val ^ rhs;
                cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c;
                r
            }
            0xA => {
                writes_rd = false;
                sub_with_flags(rn_val, rhs, true, cpu)
            }
            0xB => {
                writes_rd = false;
                add_with_flags(rn_val, rhs, true, cpu)
            }
            0xC => {
                let r = rn_val | rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
            0xD => {
                let r = rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
            0xE => {
                let r = rn_val & !rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
            _ => {
                let r = !rhs;
                if s { cpu.n = (r as i32) < 0; cpu.z = r == 0; cpu.c = shifter_c; }
                r
            }
        };

        if writes_rd {
            if rd == 15 {
                cpu.r[15] = res;
            } else {
                cpu.r[rd] = res;
                cpu.r[15] = next_pc;
            }
        } else {
            cpu.r[15] = next_pc;
        }
        return Ok(());
    }

    return Err(format!("unhandled ARM instruction 0x{w:08X} at 0x{pc:08X}"));
}

pub(crate) fn eval_cond(cond: u8, cpu: &CpuState) -> bool {
    match cond {
        0x0 => cpu.z,
        0x1 => !cpu.z,
        0x2 => cpu.c,
        0x3 => !cpu.c,
        0x4 => cpu.n,
        0x5 => !cpu.n,
        0x6 => cpu.v,
        0x7 => !cpu.v,
        0x8 => cpu.c && !cpu.z,
        0x9 => !cpu.c || cpu.z,
        0xA => cpu.n == cpu.v,
        0xB => cpu.n != cpu.v,
        0xC => !cpu.z && (cpu.n == cpu.v),
        0xD => cpu.z || (cpu.n != cpu.v),
        0xE => true,
        _ => true,
    }
}

fn add_with_flags(a: u32, b: u32, s: bool, cpu: &mut CpuState) -> u32 {
    let (res, carry) = a.overflowing_add(b);
    if s {
        cpu.n = (res as i32) < 0;
        cpu.z = res == 0;
        cpu.c = carry;
        cpu.v = ((!(a ^ b)) & (a ^ res)) >> 31 != 0;
    }
    res
}

fn adc_with_flags(a: u32, b: u32, s: bool, cpu: &mut CpuState) -> u32 {
    let full = (a as u64) + (b as u64) + u64::from(cpu.c);
    let res = full as u32;
    if s {
        cpu.n = (res as i32) < 0;
        cpu.z = res == 0;
        cpu.c = (full >> 32) != 0;
        cpu.v = ((!(a ^ b)) & (a ^ res)) >> 31 != 0;
    }
    res
}

fn sub_with_flags(a: u32, b: u32, s: bool, cpu: &mut CpuState) -> u32 {
    let (res, borrow) = a.overflowing_sub(b);
    if s {
        cpu.n = (res as i32) < 0;
        cpu.z = res == 0;
        cpu.c = !borrow;
        cpu.v = ((a ^ b) & (a ^ res)) >> 31 != 0;
    }
    res
}

fn sbc_with_flags(a: u32, b: u32, s: bool, cpu: &mut CpuState) -> u32 {
    let borrow_in = u64::from(!cpu.c);
    let full = (a as u64).wrapping_sub(b as u64).wrapping_sub(borrow_in);
    let res = full as u32;
    if s {
        cpu.n = (res as i32) < 0;
        cpu.z = res == 0;
        cpu.c = (a as u64) >= (b as u64) + borrow_in;
        cpu.v = ((a ^ b) & (a ^ res)) >> 31 != 0;
    }
    res
}

fn shift_imm(val: u32, stype: u8, imm5: u8, c_in: bool) -> (u32, bool) {
    match stype & 3 {
        0 => if imm5 == 0 { (val, c_in) } else { (val << imm5, ((val >> (32 - imm5)) & 1) != 0) },
        1 => if imm5 == 0 { (0, (val >> 31) != 0) } else { (val >> imm5, ((val >> (imm5 - 1)) & 1) != 0) },
        2 => if imm5 == 0 {
            let neg = (val as i32) < 0;
            (if neg { u32::MAX } else { 0 }, neg)
        } else {
            (((val as i32) >> imm5) as u32, ((val >> (imm5 - 1)) & 1) != 0)
        },
        _ => if imm5 == 0 {
            ((val >> 1) | (if c_in { 1 << 31 } else { 0 }), (val & 1) != 0)
        } else {
            let r = val.rotate_right(imm5 as u32);
            (r, (r >> 31) != 0)
        },
    }
}

fn shift_reg(val: u32, stype: u8, rs: u32, c_in: bool) -> (u32, bool) {
    let amt = rs & 0xFF;
    if amt == 0 { return (val, c_in); }
    match stype & 3 {
        0 => if amt < 32 { (val << amt, ((val >> (32 - amt)) & 1) != 0) }
             else if amt == 32 { (0, (val & 1) != 0) }
             else { (0, false) },
        1 => if amt < 32 { (val >> amt, ((val >> (amt - 1)) & 1) != 0) }
             else if amt == 32 { (0, (val >> 31) != 0) }
             else { (0, false) },
        2 => if amt < 32 { (((val as i32) >> amt) as u32, ((val >> (amt - 1)) & 1) != 0) }
             else { let neg = (val as i32) < 0; (if neg { u32::MAX } else { 0 }, neg) },
        _ => {
            let rot = amt & 31;
            if rot == 0 { (val, (val >> 31) != 0) }
            else { let r = val.rotate_right(rot); (r, (r >> 31) != 0) }
        }
    }
}

/// Read a VFP register as a raw bit pattern: `sz == 1` selects `d[idx]`, else `s[idx]`.
fn vget(cpu: &CpuState, sz: u32, idx: u32) -> u64 {
    if sz == 1 {
        let i = (idx * 2) as usize;
        (cpu.vfp[i] as u64) | ((cpu.vfp[i + 1] as u64) << 32)
    } else {
        cpu.vfp[idx as usize] as u64
    }
}

fn vset(cpu: &mut CpuState, sz: u32, idx: u32, val: u64) {
    if sz == 1 {
        let i = (idx * 2) as usize;
        cpu.vfp[i] = val as u32;
        cpu.vfp[i + 1] = (val >> 32) as u32;
    } else {
        cpu.vfp[idx as usize] = val as u32;
    }
}

/// Execute one VFPv2 instruction (ARM encoding, condition already passed).
/// Register numbering per ARM ARM: single = `Vx:X`, double = `X:Vx` (X must be 0 on VFPv2).
fn exec_vfp<R>(w: u32, pc: u32, cpu: &mut CpuState, mem: &mut GuestMemory, read_code: &R) -> Result<(), String>
where
    R: Fn(u32) -> Option<u32>,
{
    use eonrs_cpu::vfp as fp;
    let undef = || Err(format!("unsupported VFP opcode 0x{w:08X} at 0x{pc:08X}"));
    let sz = (w >> 8) & 1;
    let field = |hi: u32, lo: u32| (w >> lo) & ((1 << (hi - lo + 1)) - 1);
    let (vd, vn, vm) = (field(15, 12), field(19, 16), field(3, 0));
    let (bd, bn, bm) = (field(22, 22), field(7, 7), field(5, 5));
    let reg_num = |is_double: u32, v: u32, x: u32| -> Option<u32> {
        if is_double == 1 {
            if x != 0 { None } else { Some(v) }
        } else {
            Some(v * 2 + x)
        }
    };

    let op27_24 = field(27, 24);
    if op27_24 == 0b1100 || op27_24 == 0b1101 {
        let (p, u, wbit, l) = (field(24, 24), field(23, 23), field(21, 21), field(20, 20));
        let rn = field(19, 16) as usize;
        if field(24, 21) == 0b0010 {
            // VMOV between two core registers and two singles / one double (MCRR/MRRC 10/11).
            if field(7, 4) & 0b1101 != 0b0001 {
                return undef();
            }
            let (rt, rt2) = (vd as usize, vn as usize);
            if rt == 15 || rt2 == 15 || (l == 1 && rt == rt2) {
                return undef();
            }
            let first = if sz == 1 {
                if bm != 0 { return undef(); }
                vm * 2
            } else {
                let s = vm * 2 + bm;
                if s == 31 { return undef(); }
                s
            };
            if l == 1 {
                cpu.r[rt] = cpu.vfp[first as usize];
                cpu.r[rt2] = cpu.vfp[first as usize + 1];
            } else {
                cpu.vfp[first as usize] = cpu.r[rt];
                cpu.vfp[first as usize + 1] = cpu.r[rt2];
            }
            return Ok(());
        }
        let Some(first) = reg_num(sz, vd, bd) else { return undef(); };
        let imm8 = field(7, 0);
        let base = if rn == 15 { pc.wrapping_add(8) & !3 } else { cpu.r[rn] };
        let load_word = |mem: &mut GuestMemory, a: u32| read_code(a).unwrap_or_else(|| mem.read_u32(a));
        if p == 1 && wbit == 0 {
            // VLDR / VSTR
            let ea = if u == 1 { base.wrapping_add(imm8 << 2) } else { base.wrapping_sub(imm8 << 2) };
            let words = sz + 1;
            for k in 0..words {
                let slot = (if sz == 1 { first * 2 } else { first } + k) as usize;
                let a = ea.wrapping_add(4 * k);
                if l == 1 {
                    cpu.vfp[slot] = load_word(mem, a);
                } else {
                    mem.write_u32(a, cpu.vfp[slot]);
                }
            }
            return Ok(());
        }
        // VLDM / VSTM: IA (P=0,U=1) or DB with writeback (P=1,U=0,W=1).
        let ia = p == 0 && u == 1;
        let db = p == 1 && u == 0 && wbit == 1;
        if !(ia || db) {
            return undef();
        }
        let nregs = if sz == 1 { imm8 / 2 } else { imm8 };
        let bank = if sz == 1 { 16 } else { 32 };
        if nregs == 0 || first + nregs > bank || (rn == 15 && wbit == 1) {
            return undef();
        }
        let span = imm8 * 4;
        let mut addr = if ia { base } else { base.wrapping_sub(span) };
        let (slot0, nslots) = if sz == 1 { (first * 2, nregs * 2) } else { (first, nregs) };
        for slot in slot0..slot0 + nslots {
            if l == 1 {
                cpu.vfp[slot as usize] = load_word(mem, addr);
            } else {
                mem.write_u32(addr, cpu.vfp[slot as usize]);
            }
            addr = addr.wrapping_add(4);
        }
        if wbit == 1 {
            cpu.r[rn] = if ia { base.wrapping_add(span) } else { base.wrapping_sub(span) };
        }
        return Ok(());
    }

    if op27_24 != 0b1110 {
        return undef();
    }

    if field(4, 4) == 1 {
        // Core <-> extension register transfers (MCR/MRC cp10/cp11).
        let rt = vd as usize;
        let l = field(20, 20) == 1;
        let opc1 = field(23, 21);
        if field(6, 5) != 0 || vm != 0 {
            return undef();
        }
        if sz == 0 && opc1 == 0 {
            if rt == 15 { return undef(); }
            let s = (vn * 2 + bn) as usize;
            if l { cpu.r[rt] = cpu.vfp[s]; } else { cpu.vfp[s] = cpu.r[rt]; }
            return Ok(());
        }
        if sz == 0 && opc1 == 0b111 && vn == 0b0001 && bn == 0 {
            if l {
                if rt == 15 {
                    cpu.n = cpu.fpscr >> 31 & 1 == 1;
                    cpu.z = cpu.fpscr >> 30 & 1 == 1;
                    cpu.c = cpu.fpscr >> 29 & 1 == 1;
                    cpu.v = cpu.fpscr >> 28 & 1 == 1;
                } else {
                    cpu.r[rt] = cpu.fpscr;
                }
            } else {
                if rt == 15 { return undef(); }
                cpu.fpscr = cpu.r[rt] & fp::FPSCR_WRITE_MASK;
            }
            return Ok(());
        }
        if sz == 1 && opc1 >> 1 == 0 && bn == 0 && rt != 15 {
            let s = (vn * 2 + (opc1 & 1)) as usize;
            if l { cpu.r[rt] = cpu.vfp[s]; } else { cpu.vfp[s] = cpu.r[rt]; }
            return Ok(());
        }
        return undef();
    }

    // Data processing: opc1 = bits 23,21,20; opc3 bit 6.
    let opc1 = (field(23, 23) << 2) | field(21, 20);
    let o6 = field(6, 6);
    if opc1 != 0b111 {
        let (Some(d), Some(n), Some(m)) = (reg_num(sz, vd, bd), reg_num(sz, vn, bn), reg_num(sz, vm, bm)) else {
            return undef();
        };
        let a = vget(cpu, sz, n);
        let b = vget(cpu, sz, m);
        let acc = vget(cpu, sz, d);
        let neg = |x: u64| x ^ if sz == 1 { 1u64 << 63 } else { 1u64 << 31 };
        let f = &mut cpu.fpscr;
        let mul = |f: &mut u32| -> u64 {
            if sz == 1 { fp::mul64(a, b, f) } else { fp::mul32(a as u32, b as u32, f) as u64 }
        };
        let add = |x: u64, y: u64, f: &mut u32| -> u64 {
            if sz == 1 { fp::add64(x, y, f) } else { fp::add32(x as u32, y as u32, f) as u64 }
        };
        let r = match (opc1, o6) {
            (0b000, 0) => { let p = mul(f); add(acc, p, f) }
            (0b000, 1) => { let p = mul(f); add(acc, neg(p), f) }
            (0b001, 0) => { let p = mul(f); add(neg(acc), p, f) }
            (0b001, 1) => { let p = mul(f); add(neg(acc), neg(p), f) }
            (0b010, 0) => mul(f),
            (0b010, 1) => neg(mul(f)),
            (0b011, 0) => add(a, b, f),
            (0b011, 1) => if sz == 1 { fp::sub64(a, b, f) } else { fp::sub32(a as u32, b as u32, f) as u64 },
            (0b100, 0) => if sz == 1 { fp::div64(a, b, f) } else { fp::div32(a as u32, b as u32, f) as u64 },
            _ => return undef(),
        };
        vset(cpu, sz, d, r);
        return Ok(());
    }
    if o6 == 0 {
        return undef(); // VMOV immediate is VFPv3.
    }
    let o7 = field(7, 7);
    match vn {
        0b0000 | 0b0001 => {
            let (Some(d), Some(m)) = (reg_num(sz, vd, bd), reg_num(sz, vm, bm)) else { return undef(); };
            let x = vget(cpu, sz, m);
            let sign = if sz == 1 { 1u64 << 63 } else { 1u64 << 31 };
            let r = match (vn, o7) {
                (0, 0) => x,
                (0, _) => x & !sign,
                (_, 0) => x ^ sign,
                _ => {
                    let f = &mut cpu.fpscr;
                    if sz == 1 { fp::sqrt64(x, f) } else { fp::sqrt32(x as u32, f) as u64 }
                }
            };
            vset(cpu, sz, d, r);
        }
        0b0100 | 0b0101 => {
            let Some(d) = reg_num(sz, vd, bd) else { return undef(); };
            let b = if vn == 0b0101 {
                if vm != 0 || bm != 0 { return undef(); }
                0
            } else {
                let Some(m) = reg_num(sz, vm, bm) else { return undef(); };
                vget(cpu, sz, m)
            };
            let a = vget(cpu, sz, d);
            let e = o7 == 1;
            let f = &mut cpu.fpscr;
            let nzcv = if sz == 1 { fp::cmp64(a, b, e, f) } else { fp::cmp32(a as u32, b as u32, e, f) };
            cpu.fpscr = (cpu.fpscr & 0x0FFF_FFFF) | (nzcv << 28);
        }
        0b0111 if o7 == 1 => {
            if sz == 1 {
                if bm != 0 { return undef(); }
                let x = vget(cpu, 1, vm);
                cpu.vfp[(vd * 2 + bd) as usize] = fp::f64_to_f32(x, &mut cpu.fpscr);
            } else {
                if bd != 0 { return undef(); }
                let x = cpu.vfp[(vm * 2 + bm) as usize];
                let r = fp::f32_to_f64(x, &mut cpu.fpscr);
                vset(cpu, 1, vd, r);
            }
        }
        0b1000 => {
            let Some(d) = reg_num(sz, vd, bd) else { return undef(); };
            let x = cpu.vfp[(vm * 2 + bm) as usize];
            let signed = o7 == 1;
            let r = if sz == 1 {
                fp::f64_from_int(x, signed, &mut cpu.fpscr)
            } else {
                fp::f32_from_int(x, signed, &mut cpu.fpscr) as u64
            };
            vset(cpu, sz, d, r);
        }
        0b1100 | 0b1101 => {
            let Some(m) = reg_num(sz, vm, bm) else { return undef(); };
            let x = vget(cpu, sz, m);
            let signed = vn & 1 == 1;
            let rz = o7 == 1;
            let r = if sz == 1 {
                fp::to_int32_from_f64(x, signed, rz, &mut cpu.fpscr)
            } else {
                fp::to_int32_from_f32(x as u32, signed, rz, &mut cpu.fpscr)
            };
            cpu.vfp[(vd * 2 + bd) as usize] = r;
        }
        _ => return undef(),
    }
    Ok(())
}

// Independent Thumb execution: raw halfword fields, no dependency on the lifter IR.
fn exec_thumb<R: Fn(u32) -> Option<u32>>(
    h: u16,
    suffix: Option<u16>,
    pc: u32,
    cpu: &mut CpuState,
    mem: &mut GuestMemory,
    read_code: &R,
) -> Result<(), String> {
    let w = u32::from(h);
    let d = (h & 7) as usize;
    let n = ((h >> 3) & 7) as usize;
    let m = ((h >> 6) & 7) as usize;
    let next = pc.wrapping_add(2);
    cpu.r[15] = pc.wrapping_add(4);
    let mut dest = next;
    match h {
        0x0000..=0x17ff => {
            let (v, c) = shift_imm(cpu.r[n], (h >> 11) as u8, ((h >> 6) & 31) as u8, cpu.c);
            cpu.r[d] = v;
            cpu.n = v >> 31 != 0;
            cpu.z = v == 0;
            cpu.c = c;
        }
        0x1800..=0x1fff => {
            let b = if h & 0x400 != 0 { m as u32 } else { cpu.r[m] };
            cpu.r[d] = if h & 0x200 == 0 {
                add_with_flags(cpu.r[n], b, true, cpu)
            } else {
                sub_with_flags(cpu.r[n], b, true, cpu)
            };
        }
        0x2000..=0x3fff => {
            let r = ((h >> 8) & 7) as usize;
            let b = w & 255;
            match (h >> 11) & 3 {
                0 => {
                    cpu.r[r] = b;
                    cpu.n = false;
                    cpu.z = b == 0;
                }
                1 => {
                    sub_with_flags(cpu.r[r], b, true, cpu);
                }
                2 => cpu.r[r] = add_with_flags(cpu.r[r], b, true, cpu),
                _ => cpu.r[r] = sub_with_flags(cpu.r[r], b, true, cpu),
            }
        }
        0x4000..=0x43ff => {
            let a = cpu.r[d];
            let b = cpu.r[n];
            let op = (h >> 6) & 15;
            let v = match op {
                0 => a & b,
                1 => a ^ b,
                2 | 3 | 4 | 7 => {
                    let (v, c) = shift_reg(
                        a,
                        match op {
                            2 => 0,
                            3 => 1,
                            4 => 2,
                            _ => 3,
                        },
                        b,
                        cpu.c,
                    );
                    cpu.c = c;
                    v
                }
                5 => adc_with_flags(a, b, true, cpu),
                6 => sbc_with_flags(a, b, true, cpu),
                8 => a & b,
                9 => sub_with_flags(0, b, true, cpu),
                10 => sub_with_flags(a, b, true, cpu),
                11 => add_with_flags(a, b, true, cpu),
                12 => a | b,
                13 => a.wrapping_mul(b),
                14 => a & !b,
                _ => !b,
            };
            cpu.n = v >> 31 != 0;
            cpu.z = v == 0;
            if !matches!(op, 8 | 10 | 11) {
                cpu.r[d] = v;
            }
        }
        0x4400..=0x47ff => {
            let d = d | ((h >> 4) & 8) as usize;
            let m = ((h >> 3) & 15) as usize;
            let b = cpu.r[m];
            match (h >> 8) & 3 {
                0 | 2 => {
                    let v = if h & 0x200 == 0 {
                        cpu.r[d].wrapping_add(b)
                    } else {
                        b
                    };
                    if d == 15 {
                        dest = v & !1;
                    } else {
                        cpu.r[d] = v;
                    }
                }
                1 => {
                    sub_with_flags(cpu.r[d], b, true, cpu);
                }
                _ if h & 7 == 0 => {
                    if h & 0x80 != 0 {
                        cpu.r[14] = next | 1;
                    }
                    cpu.thumb = b & 1 != 0;
                    dest = b & if cpu.thumb { !1 } else { !3 };
                }
                _ => return Err(format!("invalid Thumb BX {h:04X}")),
            }
        }
        0x4800..=0x4fff => {
            let ea = (pc.wrapping_add(4) & !3).wrapping_add((w & 255) * 4);
            cpu.r[((h >> 8) & 7) as usize] = read_code(ea).unwrap_or_else(|| mem.read_u32(ea));
        }
        0x5000..=0x9fff => {
            let (r, ea, op) = if h < 0x6000 {
                (d, cpu.r[n].wrapping_add(cpu.r[m]), (h >> 9) & 7)
            } else if h < 0x8000 {
                let byte = h & 0x1000 != 0;
                (
                    d,
                    cpu.r[n].wrapping_add(((w >> 6) & 31) * if byte { 1 } else { 4 }),
                    if h & 0x800 != 0 { 4 } else { 0 } | if byte { 2 } else { 0 },
                )
            } else if h < 0x9000 {
                (
                    d,
                    cpu.r[n].wrapping_add(((w >> 6) & 31) * 2),
                    if h & 0x800 != 0 { 5 } else { 1 },
                )
            } else {
                (
                    ((h >> 8) & 7) as usize,
                    cpu.r[13].wrapping_add((w & 255) * 4),
                    if h & 0x800 != 0 { 4 } else { 0 },
                )
            };
            match op {
                0 => mem.write_u32(ea, cpu.r[r]),
                1 => mem.write_u16(ea, cpu.r[r] as u16),
                2 => mem.write_u8(ea, cpu.r[r] as u8),
                3 => cpu.r[r] = mem.read_u8(ea) as i8 as i32 as u32,
                4 => cpu.r[r] = read_code(ea).unwrap_or_else(|| mem.read_u32(ea)),
                5 => cpu.r[r] = mem.read_u16(ea) as u32,
                6 => cpu.r[r] = mem.read_u8(ea) as u32,
                _ => cpu.r[r] = mem.read_u16(ea) as i16 as i32 as u32,
            }
        }
        0xa000..=0xafff => {
            cpu.r[((h >> 8) & 7) as usize] = (if h & 0x800 == 0 {
                pc.wrapping_add(4) & !3
            } else {
                cpu.r[13]
            })
            .wrapping_add((w & 255) * 4)
        }
        0xb000..=0xb0ff => {
            cpu.r[13] = if h & 0x80 == 0 {
                cpu.r[13].wrapping_add((w & 127) * 4)
            } else {
                cpu.r[13].wrapping_sub((w & 127) * 4)
            }
        }
        0xb200..=0xb2ff => {
            cpu.r[d] = match (h >> 6) & 3 {
                0 => cpu.r[n] as i16 as i32 as u32,
                1 => cpu.r[n] as i8 as i32 as u32,
                2 => cpu.r[n] & 65535,
                _ => cpu.r[n] & 255,
            }
        }
        0xba00..=0xbaff if h & 0xc0 != 0x80 => {
            cpu.r[d] = match (h >> 6) & 3 {
                0 => cpu.r[n].swap_bytes(),
                1 => (cpu.r[n] & 0xff00ff00) >> 8 | (cpu.r[n] & 0x00ff00ff) << 8,
                _ => (cpu.r[n] as u16).swap_bytes() as i16 as i32 as u32,
            }
        }
        0xb400..=0xb5ff | 0xbc00..=0xbdff | 0xc000..=0xcfff => {
            let stack = h < 0xc000;
            let load = h & 0x800 != 0;
            let base_reg = if stack { 13 } else { ((h >> 8) & 7) as usize };
            let mask = (h & 255)
                | if stack && h & 0x100 != 0 {
                    1 << if load { 15 } else { 14 }
                } else {
                    0
                };
            if mask == 0 {
                return Err("empty Thumb register list".into());
            }
            let base = cpu.r[base_reg];
            let size = mask.count_ones() * 4;
            let mut ea = if stack && !load {
                base.wrapping_sub(size)
            } else {
                base
            };
            for r in 0..16 {
                if mask & (1 << r) != 0 {
                    if load {
                        let v = mem.read_u32(ea);
                        if r == 15 {
                            cpu.thumb = v & 1 != 0;
                            dest = v & if cpu.thumb { !1 } else { !3 };
                        } else {
                            cpu.r[r] = v;
                        }
                    } else {
                        mem.write_u32(ea, cpu.r[r]);
                    }
                    ea = ea.wrapping_add(4);
                }
            }
            if !load || mask & (1 << base_reg) == 0 {
                cpu.r[base_reg] = if stack && !load {
                    base.wrapping_sub(size)
                } else {
                    base.wrapping_add(size)
                };
            }
        }
        0xd000..=0xddff => {
            if eval_cond(((h >> 8) & 15) as u8, cpu) {
                dest = pc
                    .wrapping_add(4)
                    .wrapping_add((h as u8 as i8 as i32 * 2) as u32);
            }
        }
        0xe000..=0xe7ff => {
            dest = pc
                .wrapping_add(4)
                .wrapping_add((((w & 2047) as i32) << 21 >> 20) as u32)
        }
        0xf000..=0xf7ff => {
            let s = suffix.ok_or("truncated Thumb BL/BLX")?;
            if s & 0xf800 != 0xf800 && s & 0xf801 != 0xe800 {
                return Err("invalid Thumb BL/BLX suffix".into());
            }
            dest = pc
                .wrapping_add(4)
                .wrapping_add(((w as i32) << 21 >> 9) as u32)
                .wrapping_add(u32::from(s & 2047) * 2);
            cpu.r[14] = pc.wrapping_add(4) | 1;
            if s & 0x1000 == 0 {
                cpu.thumb = false;
                dest &= !3;
            }
        }
        _ => return Err(format!("unsupported Thumb {h:04X} at {pc:08X}")),
    }
    cpu.r[15] = dest;
    Ok(())
}


// ---------------------------------------------------------------------------
// ARMv6 media / DSP instructions, decoded from raw bits (ARM ARM A4/A5 tables).
// Written independently of `eonrs_runtime::media`.

fn bits(w: u32, hi: u32, lo: u32) -> u32 {
    (w >> lo) & ((1u32 << (hi - lo + 1)) - 1)
}

fn sat_signed(v: i64, n: u32, q: &mut bool) -> u32 {
    let max = (1i64 << (n - 1)) - 1;
    let min = -(1i64 << (n - 1));
    if v > max {
        *q = true;
        max as u32
    } else if v < min {
        *q = true;
        min as u32
    } else {
        v as u32
    }
}

fn sat_unsigned(v: i64, n: u32, q: &mut bool) -> u32 {
    let max = (1i64 << n) - 1;
    if v > max {
        *q = true;
        max as u32
    } else if v < 0 {
        *q = true;
        0
    } else {
        v as u32
    }
}

fn h16(x: u32, top: bool) -> i64 {
    (if top { (x >> 16) as i16 } else { x as i16 }) as i64
}

/// Execute an ARMv6 media/DSP, saturating, halfword-multiply, UMAAL or MRS/MSR (APSR)
/// instruction whose condition already passed. Returns `false` for anything else.
fn exec_media(w: u32, cpu: &mut CpuState) -> bool {
    let rd16 = bits(w, 19, 16) as usize;
    let rd12 = bits(w, 15, 12) as usize;
    let r8 = bits(w, 11, 8) as usize;
    let r0 = bits(w, 3, 0) as usize;

    // ---- misc space: cond 0001 0xx0 ----
    if bits(w, 27, 23) == 0b00010 && bits(w, 20, 20) == 0 {
        // QADD/QSUB/QDADD/QDSUB Rd, Rm, Rn
        if bits(w, 11, 4) == 0b0000_0101 {
            let op = bits(w, 22, 21);
            let mut q = cpu.q;
            let rm = cpu.r[r0] as i32 as i64;
            let mut rn = cpu.r[rd16] as i32 as i64;
            if op >= 2 {
                rn = sat_signed(rn * 2, 32, &mut q) as i32 as i64;
            }
            let v = if op & 1 == 0 { rm + rn } else { rm - rn };
            cpu.r[rd12] = sat_signed(v, 32, &mut q);
            cpu.q = q;
            return true;
        }
        // Signed halfword multiplies: 1 y x 0 in bits 7:4.
        if bits(w, 7, 7) == 1 && bits(w, 4, 4) == 0 {
            let x = bits(w, 5, 5) == 1;
            let y = bits(w, 6, 6) == 1;
            let rn = cpu.r[r0];
            let rm = cpu.r[r8];
            match bits(w, 22, 21) {
                0 => {
                    // SMLA<x><y> Rd, Rn, Rm, Ra
                    let v = h16(rn, x) * h16(rm, y) + cpu.r[rd12] as i32 as i64;
                    cpu.r[rd16] = v as u32;
                    if v != (v as i32) as i64 {
                        cpu.q = true;
                    }
                }
                1 => {
                    let p = ((rn as i32 as i64) * h16(rm, y)) >> 16;
                    if x {
                        // SMULW<y>
                        cpu.r[rd16] = p as u32;
                    } else {
                        // SMLAW<y>
                        let v = p + cpu.r[rd12] as i32 as i64;
                        cpu.r[rd16] = v as u32;
                        if v != (v as i32) as i64 {
                            cpu.q = true;
                        }
                    }
                }
                2 => {
                    // SMLAL<x><y> RdLo(15:12), RdHi(19:16)
                    let acc = ((cpu.r[rd16] as u64) << 32 | cpu.r[rd12] as u64) as i64;
                    let v = acc.wrapping_add(h16(rn, x) * h16(rm, y)) as u64;
                    cpu.r[rd12] = v as u32;
                    cpu.r[rd16] = (v >> 32) as u32;
                }
                _ => cpu.r[rd16] = (h16(rn, x) * h16(rm, y)) as u32,
            }
            return true;
        }
        // MRS Rd, CPSR
        if (w & 0x0FFF_0FFF) == 0x010F_0000 {
            cpu.r[rd12] = cpu.cpsr();
            return true;
        }
        // MSR CPSR_<fields>, Rm
        if (w & 0x0FF0_FFF0) == 0x0120_F000 && bits(w, 19, 16) != 0 {
            let v = cpu.r[r0];
            cpu.write_apsr(v, bits(w, 19, 19) == 1, bits(w, 18, 18) == 1);
            return true;
        }
        return false;
    }
    // MSR CPSR_<fields>, #imm
    if (w & 0x0FF0_F000) == 0x0320_F000 && bits(w, 19, 16) != 0 {
        let v = bits(w, 7, 0).rotate_right(bits(w, 11, 8) * 2);
        cpu.write_apsr(v, bits(w, 19, 19) == 1, bits(w, 18, 18) == 1);
        return true;
    }
    // UMAAL RdLo, RdHi, Rn, Rm
    if (w & 0x0FF0_00F0) == 0x0040_0090 {
        let v = cpu.r[r0] as u64 * cpu.r[r8] as u64 + cpu.r[rd16] as u64 + cpu.r[rd12] as u64;
        cpu.r[rd12] = v as u32;
        cpu.r[rd16] = (v >> 32) as u32;
        return true;
    }

    // ---- media space: cond 011x xxxx ... xxx1 xxxx ----
    if bits(w, 27, 25) != 0b011 || bits(w, 4, 4) != 1 {
        return false;
    }
    let op1 = bits(w, 24, 20);
    let op2 = bits(w, 7, 5);
    let rn = cpu.r[rd16];
    let rm = cpu.r[r0];

    if op1 >> 3 == 0b00 {
        // Parallel add/subtract.
        let prefix = op1 & 7;
        if !matches!(prefix, 1 | 2 | 3 | 5 | 6 | 7) || !matches!(op2, 0 | 1 | 2 | 3 | 4 | 7) || bits(w, 11, 8) != 0xF {
            return false;
        }
        let unsigned = prefix >= 5;
        let width = if op2 >= 4 { 8 } else { 16 };
        let n_lanes = 32 / width;
        let get = |x: u32, i: u32| -> i64 {
            let v = (x >> (i * width)) & ((1 << width) - 1);
            if unsigned {
                v as i64
            } else if width == 8 {
                v as u8 as i8 as i64
            } else {
                v as u16 as i16 as i64
            }
        };
        let mut out = 0u32;
        let mut ge = 0u8;
        let mut dummy_q = false;
        for i in 0..n_lanes {
            let (sum, is_add) = match op2 {
                0 | 4 => (get(rn, i) + get(rm, i), true),
                3 | 7 => (get(rn, i) - get(rm, i), false),
                1 => {
                    if i == 0 { (get(rn, 0) - get(rm, 1), false) } else { (get(rn, 1) + get(rm, 0), true) }
                }
                _ => {
                    if i == 0 { (get(rn, 0) + get(rm, 1), true) } else { (get(rn, 1) - get(rm, 0), false) }
                }
            };
            let lane_val: u32 = match prefix & 3 {
                1 => {
                    let ge_set = if unsigned && is_add { sum >= (1i64 << width) } else { sum >= 0 };
                    if ge_set {
                        let lane_ge = if width == 8 { 1u8 << i } else { 3u8 << (2 * i) };
                        ge |= lane_ge;
                    }
                    sum as u32
                }
                2 => {
                    if unsigned { sat_unsigned(sum, width, &mut dummy_q) } else { sat_signed(sum, width, &mut dummy_q) }
                }
                _ => (sum >> 1) as u32,
            };
            out |= (lane_val & ((1 << width) - 1)) << (i * width);
        }
        if prefix & 3 == 1 {
            cpu.ge = ge;
        }
        cpu.r[rd12] = out;
        return true;
    }

    if op1 >> 3 == 0b01 {
        // PKHBT / PKHTB
        if op1 == 0b01000 && op2 & 1 == 0 {
            let imm = bits(w, 11, 7);
            cpu.r[rd12] = if op2 & 2 == 0 {
                (rn & 0xFFFF) | (rm.wrapping_shl(imm) & 0xFFFF_0000)
            } else {
                let sh = if imm == 0 { 32 } else { imm };
                let t = ((rm as i32 as i64) >> sh) as u32;
                (rn & 0xFFFF_0000) | (t & 0xFFFF)
            };
            return true;
        }
        // SEL
        if op1 == 0b01000 && op2 == 0b101 && bits(w, 11, 8) == 0xF {
            let mut v = 0;
            for i in 0..4 {
                let src = if cpu.ge >> i & 1 == 1 { rn } else { rm };
                v |= src & (0xFF << (8 * i));
            }
            cpu.r[rd12] = v;
            return true;
        }
        // SSAT / USAT
        if op1 & 0b11010 == 0b01010 && op2 & 1 == 0 {
            let sat = bits(w, 20, 16);
            let imm = bits(w, 11, 7);
            let x = rm as i32 as i64;
            let operand = if op2 & 2 != 0 {
                x >> if imm == 0 { 32 } else { imm }
            } else {
                (rm << imm) as i32 as i64
            };
            let mut q = cpu.q;
            cpu.r[rd12] = if op1 & 0b100 != 0 { sat_unsigned(operand, sat, &mut q) } else { sat_signed(operand, sat + 1, &mut q) };
            cpu.q = q;
            return true;
        }
        // SSAT16 / USAT16
        if (op1 == 0b01010 || op1 == 0b01110) && op2 == 0b001 && bits(w, 11, 8) == 0xF {
            let sat = bits(w, 19, 16);
            let mut q = cpu.q;
            let lanes = [rm as i16 as i64, (rm >> 16) as i16 as i64];
            let r: Vec<u32> = lanes
                .iter()
                .map(|&l| if op1 == 0b01110 { sat_unsigned(l, sat, &mut q) } else { sat_signed(l, sat + 1, &mut q) } & 0xFFFF)
                .collect();
            cpu.r[rd12] = r[0] | (r[1] << 16);
            cpu.q = q;
            return true;
        }
        // REV / REV16 / REVSH
        if bits(w, 19, 16) == 0xF && bits(w, 11, 8) == 0xF {
            let b = rm.to_le_bytes();
            match (op1, op2) {
                (0b01011, 0b001) => {
                    cpu.r[rd12] = u32::from_be_bytes(b);
                    return true;
                }
                (0b01011, 0b101) => {
                    cpu.r[rd12] = u32::from_le_bytes([b[1], b[0], b[3], b[2]]);
                    return true;
                }
                (0b01111, 0b101) => {
                    cpu.r[rd12] = i16::from_le_bytes([b[1], b[0]]) as i32 as u32;
                    return true;
                }
                _ => {}
            }
        }
        // Extend (+add): op2 == 011, bits 9:8 == 00
        if op2 == 0b011 && bits(w, 9, 8) == 0 {
            let rotated = rm.rotate_right(bits(w, 11, 10) * 8);
            let base = if bits(w, 19, 16) == 0xF { 0 } else { rn };
            let v = match op1 & 7 {
                0b000 => {
                    // SXTAB16
                    let lo = (rotated as u8 as i8 as i32 as u32).wrapping_add(base) & 0xFFFF;
                    let hi = ((rotated >> 16) as u8 as i8 as i32 as u32).wrapping_add(base >> 16) & 0xFFFF;
                    lo | hi << 16
                }
                0b010 => base.wrapping_add(rotated as u8 as i8 as i32 as u32),
                0b011 => base.wrapping_add(rotated as u16 as i16 as i32 as u32),
                0b100 => {
                    let lo = (rotated & 0xFF).wrapping_add(base) & 0xFFFF;
                    let hi = ((rotated >> 16) & 0xFF).wrapping_add(base >> 16) & 0xFFFF;
                    lo | hi << 16
                }
                0b110 => base.wrapping_add(rotated & 0xFF),
                0b111 => base.wrapping_add(rotated & 0xFFFF),
                _ => return false,
            };
            cpu.r[rd12] = v;
            return true;
        }
        return false;
    }

    if op1 >> 3 == 0b10 {
        // Signed multiplies: Rd = bits 19:16, Ra = 15:12, Rm = 11:8, Rn = 3:0.
        let n = cpu.r[r0];
        let m0 = cpu.r[r8];
        let ra = rd12;
        let x = op2 & 1 == 1;
        let m = if x { m0.rotate_right(16) } else { m0 };
        let p1 = h16(n, false) * h16(m, false);
        let p2 = h16(n, true) * h16(m, true);
        match (op1 & 7, op2 >> 1) {
            (0b000, 0) | (0b000, 1) => {
                // SMLAD/SMUAD/SMLSD/SMUSD
                let mut v = if op2 >> 1 == 0 { p1 + p2 } else { p1 - p2 };
                if ra != 15 {
                    v += cpu.r[ra] as i32 as i64;
                }
                if v != v as i32 as i64 {
                    cpu.q = true;
                }
                cpu.r[rd16] = v as u32;
                true
            }
            (0b100, 0) | (0b100, 1) => {
                // SMLALD/SMLSLD: RdLo = 15:12, RdHi = 19:16
                let acc = ((cpu.r[rd16] as u64) << 32 | cpu.r[ra] as u64) as i64;
                let d = if op2 >> 1 == 0 { p1 + p2 } else { p1 - p2 };
                let v = acc.wrapping_add(d) as u64;
                cpu.r[ra] = v as u32;
                cpu.r[rd16] = (v >> 32) as u32;
                true
            }
            (0b101, 0) | (0b101, 3) => {
                // SMMLA/SMMUL (op2 00R), SMMLS (op2 11R)
                if op2 >> 1 == 3 && ra == 15 {
                    return false;
                }
                let prod = (n as i32 as i128) * (m0 as i32 as i128);
                let acc = if ra == 15 { 0i128 } else { (cpu.r[ra] as i32 as i128) << 32 };
                let mut v = if op2 >> 1 == 0 { acc + prod } else { acc - prod };
                if x {
                    v += 0x8000_0000;
                }
                cpu.r[rd16] = (v >> 32) as u32;
                true
            }
            _ => false,
        }
    } else {
        // USAD8 / USADA8
        if op1 == 0b11000 && op2 == 0 {
            let a = cpu.r[r0].to_le_bytes();
            let b = cpu.r[r8].to_le_bytes();
            let mut sum = 0u32;
            for i in 0..4 {
                sum += (a[i] as i32 - b[i] as i32).unsigned_abs();
            }
            if rd12 != 15 {
                sum = sum.wrapping_add(cpu.r[rd12]);
            }
            cpu.r[rd16] = sum;
            return true;
        }
        false
    }
}
