//! ARMv6K-to-Rust code generator (following `docs/translator.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use eonrs_atlas::JumpTable;

use crate::arm_decode::{
    decode_arm, AddrOffset, ArmInsn, DataOp, HalfOffset, ShiftedOperand,
};
use crate::{LiftError, Result};

/// Inputs required to lift a single ARM-mode function to Rust.
pub struct LiftInput<'a> {
    pub module: &'a str,
    pub symbol: &'a str,
    pub entry_addr: u32,
    pub bytes: &'a [u8],
    pub jump_tables: &'a [JumpTable],
}

/// Generated Rust source for one lifted ARM function.
#[derive(Debug, Clone)]
pub struct LiftedFunction {
    pub module: String,
    pub symbol: String,
    pub entry_addr: u32,
    pub rust_source: String,
    pub insn_count: usize,
}

/// Lift one ARM-mode function into a compilable Rust function taking
/// `(&mut CpuState, &mut GuestMemory, &mut RuntimeCtx)`.
pub fn lift_arm_function(input: &LiftInput<'_>) -> Result<LiftedFunction> {
    if input.bytes.is_empty() || (input.bytes.len() % 4) != 0 {
        return Err(LiftError::InvalidSlice {
            name: input.symbol.to_string(),
            len: input.bytes.len(),
        });
    }

    let entry = input.entry_addr;
    let end = entry.saturating_add(input.bytes.len() as u32);

    let read_word = |addr: u32| -> Option<u32> {
        if addr < entry || addr.saturating_add(4) > end {
            return None;
        }
        let off = (addr - entry) as usize;
        let b = &input.bytes[off..off + 4];
        Some(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };

    // Index any jump tables belonging to this function.
    let mut jt_by_dispatch: BTreeMap<u32, &JumpTable> = BTreeMap::new();
    let mut data_addrs: BTreeSet<u32> = BTreeSet::new();
    let mut internal_targets: BTreeSet<u32> = BTreeSet::new();

    for jt in input.jump_tables {
        if jt.dispatch_address >= entry && jt.dispatch_address < end {
            jt_by_dispatch.insert(jt.dispatch_address, jt);
            for i in 0..jt.entry_count {
                data_addrs.insert(jt.table_address.saturating_add(i * 4));
            }
            for &t in &jt.targets {
                let aligned = t & !1;
                if aligned >= entry && aligned < end {
                    internal_targets.insert(aligned);
                }
            }
        }
    }

    // Pass 1: decode instructions, find PC-relative literal pools and internal branch targets.
    let mut decoded: BTreeMap<u32, (u32, ArmInsn)> = BTreeMap::new();
    let mut lit_pool_values: BTreeMap<u32, u32> = BTreeMap::new();
    let mut pc = entry;

    while pc < end {
        if data_addrs.contains(&pc) {
            pc = pc.saturating_add(4);
            continue;
        }
        let w = read_word(pc).unwrap();
        let insn = decode_arm(pc, w);

        // Track PC-relative literal pool words so we fold them and don't decode them as code.
        if let ArmInsn::SingleTransfer {
            load: true,
            byte: false,
            pre_index: true,
            add,
            rn: 15,
            offset: AddrOffset::Imm(off),
            ..
        } = insn
        {
            let pc_val = pc.saturating_add(8);
            let lit_addr = if add {
                pc_val.saturating_add(off)
            } else {
                pc_val.saturating_sub(off)
            };
            if let Some(val) = read_word(lit_addr) {
                lit_pool_values.insert(lit_addr, val);
                data_addrs.insert(lit_addr);
            }
        }

        if let ArmInsn::Branch {
            link: false,
            target,
            ..
        } = insn
        {
            if target >= entry && target < end {
                internal_targets.insert(target);
            }
        }

        decoded.insert(pc, (w, insn));
        pc = pc.saturating_add(4);
    }

    // Remove any decoded entries that turned out to be literal-pool words.
    for &d in &data_addrs {
        decoded.remove(&d);
    }

    let needs_loop = !internal_targets.is_empty() || !jt_by_dispatch.is_empty();

    let mut out = String::new();
    writeln!(
        out,
        "// Auto-lifted from {}:0x{:08X} ({} bytes, ARMv6K)",
        input.module,
        entry,
        input.bytes.len()
    )
    .unwrap();
    writeln!(out, "#[allow(non_snake_case, unused_variables, unused_mut, unused_assignments, clippy::all)]").unwrap();
    writeln!(
        out,
        "pub fn {}(cpu: &mut eonrs_runtime::CpuState, mem: &mut eonrs_runtime::GuestMemory, rt: &mut eonrs_runtime::RuntimeCtx) {{",
        input.symbol
    )
    .unwrap();

    if needs_loop {
        // Group instructions into basic blocks starting at `entry` and every `internal_target`.
        let mut leaders: BTreeSet<u32> = BTreeSet::new();
        leaders.insert(entry);
        for &t in &internal_targets {
            leaders.insert(t);
        }
        // Also start a new block after any branch or switch dispatch.
        for (&addr, &(_, insn)) in &decoded {
            if matches!(insn, ArmInsn::Branch { link: false, .. } | ArmInsn::Bx { link: false, .. })
                || jt_by_dispatch.contains_key(&addr)
            {
                let next = addr.saturating_add(4);
                if decoded.contains_key(&next) {
                    leaders.insert(next);
                }
            }
        }

        writeln!(out, "    let mut pc: u32 = 0x{entry:08X};").unwrap();
        writeln!(out, "    loop {{").unwrap();
        writeln!(out, "        if rt.max_blocks != 0 {{").unwrap();
        writeln!(out, "            if rt.blocks_executed >= rt.max_blocks {{ rt.timed_out = true; return; }}").unwrap();
        writeln!(out, "            rt.blocks_executed += 1;").unwrap();
        writeln!(out, "        }}").unwrap();
        writeln!(out, "        match pc {{").unwrap();

        let leader_vec: Vec<u32> = leaders.into_iter().collect();
        for (idx, &blk_start) in leader_vec.iter().enumerate() {
            let blk_end = leader_vec.get(idx + 1).copied().unwrap_or(end);
            writeln!(out, "            0x{blk_start:08X} => {{").unwrap();
            let mut cur = blk_start;
            let mut terminated = false;
            while cur < blk_end {
                if let Some(&(w, insn)) = decoded.get(&cur) {
                    if let Some(jt) = jt_by_dispatch.get(&cur) {
                        emit_jump_table(&mut out, "                ", jt, w);
                    } else {
                        terminated = emit_insn(
                            &mut out,
                            "                ",
                            input.module,
                            cur,
                            w,
                            insn,
                            entry,
                            end,
                            &lit_pool_values,
                            true,
                        )?;
                    }
                    if terminated {
                        break;
                    }
                }
                cur = cur.saturating_add(4);
            }
            if !terminated {
                if blk_end < end && decoded.contains_key(&blk_end) {
                    writeln!(out, "                pc = 0x{blk_end:08X};").unwrap();
                } else {
                    writeln!(out, "                return;").unwrap();
                }
            }
            writeln!(out, "            }}").unwrap();
        }

        writeln!(
            out,
            "            other => panic!(\"unexpected pc 0x{{other:08X}} in {}\"),",
            input.symbol
        )
        .unwrap();
        writeln!(out, "        }}").unwrap();
        writeln!(out, "    }}").unwrap();
    } else {
        for (&addr, &(w, insn)) in &decoded {
            let terminated = emit_insn(
                &mut out,
                "    ",
                input.module,
                addr,
                w,
                insn,
                entry,
                end,
                &lit_pool_values,
                false,
            )?;
            if terminated {
                break;
            }
        }
    }

    writeln!(out, "}}").unwrap();

    Ok(LiftedFunction {
        module: input.module.to_string(),
        symbol: input.symbol.to_string(),
        entry_addr: entry,
        rust_source: out,
        insn_count: decoded.len(),
    })
}

fn emit_jump_table(out: &mut String, indent: &str, jt: &JumpTable, word: u32) {
    let cond = (word >> 28) as u8;
    let rm = (word & 0xF) as u8;
    if cond != 0xE {
        writeln!(out, "{indent}if cpu.cond(0x{cond:X}) {{").unwrap();
    }
    let inner = if cond != 0xE {
        format!("{indent}    ")
    } else {
        indent.to_string()
    };
    writeln!(out, "{inner}match cpu.r[{rm}] {{").unwrap();
    for (idx, &tgt) in jt.targets.iter().enumerate() {
        writeln!(out, "{inner}    {idx} => {{ pc = 0x{:08X}; continue; }}", tgt & !1).unwrap();
    }
    writeln!(
        out,
        "{inner}    idx => rt.trap_oob_switch({:?}, 0x{:08X}, idx),",
        jt.module, jt.dispatch_address
    )
    .unwrap();
    writeln!(out, "{inner}}}").unwrap();
    if cond != 0xE {
        writeln!(out, "{indent}}}").unwrap();
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_insn(
    out: &mut String,
    indent: &str,
    module: &str,
    pc_addr: u32,
    _raw_word: u32,
    insn: ArmInsn,
    fn_start: u32,
    fn_end: u32,
    lit_pool: &BTreeMap<u32, u32>,
    in_loop: bool,
) -> Result<bool> {
    let pc_val = pc_addr.saturating_add(8);

    let reg_read = |r: u8| -> String {
        if r == 15 {
            format!("0x{pc_val:08X}u32")
        } else {
            format!("cpu.r[{r}]")
        }
    };

    let wrap_cond = |out: &mut String, cond: u8| -> String {
        if cond != 0xE {
            writeln!(out, "{indent}if cpu.cond(0x{cond:X}) {{").unwrap();
            format!("{indent}    ")
        } else {
            indent.to_string()
        }
    };
    let close_cond = |out: &mut String, cond: u8| {
        if cond != 0xE {
            writeln!(out, "{indent}}}").unwrap();
        }
    };

    match insn {
        ArmInsn::Bx { cond, link, rm } => {
            let ind = wrap_cond(out, cond);
            if link {
                writeln!(out, "{ind}let tgt = {};", reg_read(rm)).unwrap();
                writeln!(out, "{ind}cpu.r[14] = 0x{:08X};", pc_addr.saturating_add(4)).unwrap();
                writeln!(out, "{ind}cpu.thumb = (tgt & 1) != 0;").unwrap();
                writeln!(out, "{ind}rt.call_vaddr(tgt & !1, cpu, mem);").unwrap();
                close_cond(out, cond);
                Ok(false)
            } else {
                if rm == 14 {
                    writeln!(out, "{ind}return;").unwrap();
                } else {
                    writeln!(out, "{ind}let tgt = {};", reg_read(rm)).unwrap();
                    writeln!(out, "{ind}cpu.thumb = (tgt & 1) != 0;").unwrap();
                    writeln!(out, "{ind}rt.call_vaddr(tgt & !1, cpu, mem);").unwrap();
                    writeln!(out, "{ind}return;").unwrap();
                }
                close_cond(out, cond);
                Ok(cond == 0xE)
            }
        }

        ArmInsn::Branch { cond, link, target } => {
            let ind = wrap_cond(out, cond);
            if link {
                writeln!(out, "{ind}cpu.r[14] = 0x{:08X};", pc_addr.saturating_add(4)).unwrap();
                writeln!(out, "{ind}rt.call_vaddr(0x{target:08X}, cpu, mem);").unwrap();
                close_cond(out, cond);
                Ok(false)
            } else if target >= fn_start && target < fn_end && in_loop {
                writeln!(out, "{ind}pc = 0x{target:08X}; continue;").unwrap();
                close_cond(out, cond);
                Ok(cond == 0xE)
            } else {
                writeln!(out, "{ind}rt.call_vaddr(0x{target:08X}, cpu, mem);").unwrap();
                writeln!(out, "{ind}return;").unwrap();
                close_cond(out, cond);
                Ok(cond == 0xE)
            }
        }

        ArmInsn::DataProc {
            cond,
            op,
            s,
            rn,
            rd,
            rhs,
        } => {
            let ind = wrap_cond(out, cond);
            let (rhs_val, rhs_carry) = match rhs {
                ShiftedOperand::Imm { value, rot } => {
                    let c_expr = if rot == 0 {
                        "cpu.c".to_string()
                    } else {
                        format!("{}", (value >> 31) != 0)
                    };
                    (format!("0x{value:08X}u32"), c_expr)
                }
                ShiftedOperand::RegImm {
                    rm,
                    shift_type,
                    imm5,
                } => {
                    writeln!(
                        out,
                        "{ind}let (rhs_v, rhs_c) = cpu.shift_imm({}, {shift_type}, {imm5});",
                        reg_read(rm)
                    )
                    .unwrap();
                    ("rhs_v".to_string(), "rhs_c".to_string())
                }
                ShiftedOperand::RegReg { rm, shift_type, rs } => {
                    writeln!(
                        out,
                        "{ind}let (rhs_v, rhs_c) = cpu.shift_reg({}, {shift_type}, {});",
                        reg_read(rm),
                        reg_read(rs)
                    )
                    .unwrap();
                    ("rhs_v".to_string(), "rhs_c".to_string())
                }
            };

            let rn_expr = reg_read(rn);
            let mut writes_rd = true;
            match op {
                DataOp::And => {
                    writeln!(out, "{ind}let res = {rn_expr} & {rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Eor => {
                    writeln!(out, "{ind}let res = {rn_expr} ^ {rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Orr => {
                    writeln!(out, "{ind}let res = {rn_expr} | {rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Bic => {
                    writeln!(out, "{ind}let res = {rn_expr} & !{rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Mov => {
                    writeln!(out, "{ind}let res = {rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Mvn => {
                    writeln!(out, "{ind}let res = !{rhs_val};").unwrap();
                    if s {
                        writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                    }
                }
                DataOp::Add => {
                    writeln!(out, "{ind}let res = cpu.add_flags({rn_expr}, {rhs_val}, {s});")
                        .unwrap();
                }
                DataOp::Adc => {
                    writeln!(out, "{ind}let res = cpu.adc_flags({rn_expr}, {rhs_val}, {s});")
                        .unwrap();
                }
                DataOp::Sub => {
                    writeln!(out, "{ind}let res = cpu.sub_flags({rn_expr}, {rhs_val}, {s});")
                        .unwrap();
                }
                DataOp::Rsb => {
                    writeln!(out, "{ind}let res = cpu.sub_flags({rhs_val}, {rn_expr}, {s});")
                        .unwrap();
                }
                DataOp::Sbc => {
                    writeln!(out, "{ind}let res = cpu.sbc_flags({rn_expr}, {rhs_val}, {s});")
                        .unwrap();
                }
                DataOp::Rsc => {
                    writeln!(out, "{ind}let res = cpu.sbc_flags({rhs_val}, {rn_expr}, {s});")
                        .unwrap();
                }
                DataOp::Tst => {
                    writes_rd = false;
                    writeln!(out, "{ind}let res = {rn_expr} & {rhs_val};").unwrap();
                    writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                }
                DataOp::Teq => {
                    writes_rd = false;
                    writeln!(out, "{ind}let res = {rn_expr} ^ {rhs_val};").unwrap();
                    writeln!(out, "{ind}cpu.set_nzc(res, {rhs_carry});").unwrap();
                }
                DataOp::Cmp => {
                    writes_rd = false;
                    writeln!(out, "{ind}let _ = cpu.sub_flags({rn_expr}, {rhs_val}, true);")
                        .unwrap();
                }
                DataOp::Cmn => {
                    writes_rd = false;
                    writeln!(out, "{ind}let _ = cpu.add_flags({rn_expr}, {rhs_val}, true);")
                        .unwrap();
                }
            }

            if writes_rd {
                if rd == 15 {
                    writeln!(out, "{ind}return;").unwrap();
                } else {
                    writeln!(out, "{ind}cpu.r[{rd}] = res;").unwrap();
                }
            }
            close_cond(out, cond);
            Ok(writes_rd && rd == 15 && cond == 0xE)
        }

        ArmInsn::Mul {
            cond,
            accumulate,
            s,
            rd,
            rn,
            rs,
            rm,
        } => {
            let ind = wrap_cond(out, cond);
            if accumulate {
                writeln!(
                    out,
                    "{ind}let res = {}.wrapping_mul({}).wrapping_add({});",
                    reg_read(rm),
                    reg_read(rs),
                    reg_read(rn)
                )
                .unwrap();
            } else {
                writeln!(
                    out,
                    "{ind}let res = {}.wrapping_mul({});",
                    reg_read(rm),
                    reg_read(rs)
                )
                .unwrap();
            }
            writeln!(out, "{ind}cpu.r[{rd}] = res;").unwrap();
            if s {
                writeln!(out, "{ind}cpu.set_nz(res);").unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::SingleTransfer {
            cond,
            load,
            byte,
            pre_index,
            add,
            writeback,
            rn,
            rd,
            offset,
        } => {
            let ind = wrap_cond(out, cond);
            // Constant-fold static PC-relative literal pool loads!
            if load && !byte && pre_index && rn == 15 {
                if let AddrOffset::Imm(off) = offset {
                    let lit_addr = if add {
                        pc_val.saturating_add(off)
                    } else {
                        pc_val.saturating_sub(off)
                    };
                    if let Some(&const_val) = lit_pool.get(&lit_addr) {
                        writeln!(out, "{ind}cpu.r[{rd}] = 0x{const_val:08X}; // literal pool @ 0x{lit_addr:08X}").unwrap();
                        close_cond(out, cond);
                        return Ok(false);
                    }
                }
            }

            let off_expr = match offset {
                AddrOffset::Imm(imm) => format!("0x{imm:X}u32"),
                AddrOffset::Reg {
                    rm,
                    shift_type,
                    imm5,
                } => {
                    writeln!(
                        out,
                        "{ind}let (off_v, _) = cpu.shift_imm({}, {shift_type}, {imm5});",
                        reg_read(rm)
                    )
                    .unwrap();
                    "off_v".to_string()
                }
            };

            let base_expr = reg_read(rn);
            let op_fn = if add { "wrapping_add" } else { "wrapping_sub" };
            writeln!(out, "{ind}let base = {base_expr};").unwrap();
            writeln!(out, "{ind}let indexed = base.{op_fn}({off_expr});").unwrap();
            let ea = if pre_index { "indexed" } else { "base" };

            if load {
                if byte {
                    writeln!(out, "{ind}let val = mem.read_u8({ea}) as u32;").unwrap();
                } else {
                    writeln!(out, "{ind}let val = mem.read_u32({ea});").unwrap();
                }
                if (!pre_index || writeback) && rn != 15 && rn != rd {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
                if rd == 15 {
                    writeln!(out, "{ind}return;").unwrap();
                } else {
                    writeln!(out, "{ind}cpu.r[{rd}] = val;").unwrap();
                }
            } else {
                let val_expr = if rd == 15 {
                    format!("0x{:08X}u32", pc_addr.saturating_add(12))
                } else {
                    format!("cpu.r[{rd}]")
                };
                if byte {
                    writeln!(out, "{ind}mem.write_u8({ea}, {val_expr} as u8);").unwrap();
                } else {
                    writeln!(out, "{ind}mem.write_u32({ea}, {val_expr});").unwrap();
                }
                if (!pre_index || writeback) && rn != 15 {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
            }
            close_cond(out, cond);
            Ok(load && rd == 15 && cond == 0xE)
        }

        ArmInsn::HalfwordTransfer {
            cond,
            load,
            signed,
            halfword,
            pre_index,
            add,
            writeback,
            rn,
            rd,
            offset,
        } => {
            let ind = wrap_cond(out, cond);
            let off_expr = match offset {
                HalfOffset::Imm(imm) => format!("0x{imm:X}u32"),
                HalfOffset::Reg(rm) => reg_read(rm),
            };
            let base_expr = reg_read(rn);
            let op_fn = if add { "wrapping_add" } else { "wrapping_sub" };
            writeln!(out, "{ind}let base = {base_expr};").unwrap();
            writeln!(out, "{ind}let indexed = base.{op_fn}({off_expr});").unwrap();
            let ea = if pre_index { "indexed" } else { "base" };

            if load {
                let read_expr = match (signed, halfword) {
                    (false, true) => format!("mem.read_u16({ea}) as u32"),
                    (true, true) => format!("(mem.read_u16({ea}) as i16) as i32 as u32"),
                    (true, false) => format!("(mem.read_u8({ea}) as i8) as i32 as u32"),
                    (false, false) => format!("mem.read_u8({ea}) as u32"),
                };
                writeln!(out, "{ind}let val = {read_expr};").unwrap();
                if (!pre_index || writeback) && rn != 15 && rn != rd {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
                writeln!(out, "{ind}cpu.r[{rd}] = val;").unwrap();
            } else {
                writeln!(out, "{ind}mem.write_u16({ea}, cpu.r[{rd}] as u16);").unwrap();
                if (!pre_index || writeback) && rn != 15 {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::BlockTransfer {
            cond,
            load,
            inc,
            before,
            writeback,
            rn,
            reg_mask,
        } => {
            let ind = wrap_cond(out, cond);
            let count = reg_mask.count_ones();
            let total_bytes = count * 4;
            writeln!(out, "{ind}let base = cpu.r[{rn}];").unwrap();
            let start_expr = match (inc, before) {
                (true, false) => "base".to_string(),
                (true, true) => "base.wrapping_add(4)".to_string(),
                (false, false) => format!("base.wrapping_sub({total_bytes}).wrapping_add(4)"),
                (false, true) => format!("base.wrapping_sub({total_bytes})"),
            };
            writeln!(out, "{ind}let mut ea = {start_expr};").unwrap();
            let mut loads_pc = false;
            for r in 0..16u8 {
                if (reg_mask & (1 << r)) != 0 {
                    if load {
                        if r == 15 {
                            loads_pc = true;
                            writeln!(out, "{ind}let popped_pc = mem.read_u32(ea);").unwrap();
                            writeln!(out, "{ind}cpu.thumb = (popped_pc & 1) != 0;").unwrap();
                        } else {
                            writeln!(out, "{ind}cpu.r[{r}] = mem.read_u32(ea);").unwrap();
                        }
                    } else {
                        writeln!(out, "{ind}mem.write_u32(ea, cpu.r[{r}]);").unwrap();
                    }
                    writeln!(out, "{ind}ea = ea.wrapping_add(4);").unwrap();
                }
            }
            if writeback && (!load || (reg_mask & (1 << rn)) == 0) {
                let wb_op = if inc { "wrapping_add" } else { "wrapping_sub" };
                writeln!(out, "{ind}cpu.r[{rn}] = base.{wb_op}({total_bytes});").unwrap();
            }
            if loads_pc {
                writeln!(out, "{ind}return;").unwrap();
            }
            close_cond(out, cond);
            Ok(loads_pc && cond == 0xE)
        }

        ArmInsn::Extend {
            cond,
            signed,
            half,
            rd,
            rm,
            rot,
        } => {
            let ind = wrap_cond(out, cond);
            let src = if rot == 0 {
                reg_read(rm)
            } else {
                format!("{}.rotate_right({rot})", reg_read(rm))
            };
            let expr = match (signed, half) {
                (true, true) => format!("(({src} as u16) as i16) as i32 as u32"),
                (false, true) => format!("{src} & 0xFFFF"),
                (true, false) => format!("(({src} as u8) as i8) as i32 as u32"),
                (false, false) => format!("{src} & 0xFF"),
            };
            writeln!(out, "{ind}cpu.r[{rd}] = {expr};").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Clz { cond, rd, rm } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = {}.leading_zeros();", reg_read(rm)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Svc { cond, imm } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}rt.hle_svc(0x{imm:X}, cpu, mem);").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Unknown(w) => Err(LiftError::UnsupportedInstruction {
            module: module.to_string(),
            addr: pc_addr,
            word: w,
        }),
    }
}
