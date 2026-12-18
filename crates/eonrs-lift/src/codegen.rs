//! ARMv6K-to-Rust code generator (following `docs/history/translator.md`).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;

use eonrs_atlas::JumpTable;

use crate::arm_decode::{
    decode_arm, AddrOffset, ArmInsn, DataOp, HalfOffset, ShiftedOperand, VfpArith, VfpInsn,
    VfpUnary,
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
    /// Instructions the lifter could not translate (`(address, word)`); only non-empty in
    /// lenient (`boot`) mode, where each becomes a `rt.lift_gap(..)` trap.
    pub gaps: Vec<(u32, u32)>,
}

/// Options for [`lift_with_options`].
#[derive(Debug, Clone, Copy, Default)]
pub struct LiftOptions<'a> {
    pub thumb: bool,
    pub switch8_helpers: &'a [u32],
    /// Lift as position-independent CRO code: `entry_addr` is a module offset and every
    /// materialised address is `rt.module_base(slot) + offset`. Literal-pool words are read
    /// from (relocated) guest memory instead of being folded.
    pub base_slot: Option<u32>,
    /// Sorted addresses of words the loader rewrites at run time (ldr:ro import patches
    /// into code.bin from `static.crs`). PC-relative loads from these read guest memory
    /// instead of being folded to the file value.
    pub runtime_literals: &'a [u32],
    /// Boot mode: unknown instructions become `rt.lift_gap` traps instead of errors, and
    /// ARM `LDR PC`/`MOV PC` jumps that are not returns dispatch to their target.
    pub boot: bool,
}

/// Per-function emission context.
struct Cx {
    reloc: bool,
    boot: bool,
    /// ARM PC writes that are calls returning to the next instruction (see
    /// `eonrs_cpu::idiom::lr_call_return`).
    lr_calls: BTreeMap<u32, u32>,
}

impl Cx {
    /// Expression for a (module-relative) code/data address.
    fn abs(&self, addr: u32) -> String {
        if self.reloc {
            format!("base.wrapping_add(0x{addr:08X})")
        } else {
            format!("0x{addr:08X}u32")
        }
    }
    /// Convert a runtime absolute address expression to the function's `pc` space.
    fn rel(&self, expr: &str) -> String {
        if self.reloc {
            format!("({expr}).wrapping_sub(base)")
        } else {
            expr.to_string()
        }
    }
}

/// Lift with explicit options (ISA, CRO relocation, boot-mode gap handling).
pub fn lift_with_options(input: &LiftInput<'_>, opts: &LiftOptions<'_>) -> Result<LiftedFunction> {
    lift_impl(input, opts)
}

/// Lift one ARM-mode function into a compilable Rust function taking
/// `(&mut CpuState, &mut GuestMemory, &mut RuntimeCtx)`.
pub fn lift_arm_function(input: &LiftInput<'_>) -> Result<LiftedFunction> {
    lift_function(input, false, &[])
}

/// Lift Thumb-1 code, including paired BL/BLX instructions.
pub fn lift_thumb_function(input: &LiftInput<'_>) -> Result<LiftedFunction> {
    lift_function(input, true, &[])
}

/// Lift Thumb code with verified ARM common-switch8 helper addresses.
pub fn lift_thumb_function_with_switch8(input: &LiftInput<'_>, helpers: &[u32]) -> Result<LiftedFunction> {
    lift_function(input, true, helpers)
}

fn lift_function(input: &LiftInput<'_>, thumb: bool, switch8_helpers: &[u32]) -> Result<LiftedFunction> {
    lift_impl(input, &LiftOptions { thumb, switch8_helpers, base_slot: None, boot: false, runtime_literals: &[] })
}

fn lift_impl(input: &LiftInput<'_>, opts: &LiftOptions<'_>) -> Result<LiftedFunction> {
    let thumb = opts.thumb;
    let switch8_helpers = opts.switch8_helpers;
    let mut cx = Cx { reloc: opts.base_slot.is_some(), boot: opts.boot, lr_calls: BTreeMap::new() };
    let mut lr_calls = BTreeMap::new();
    let stride = if thumb { 2 } else { 4 };
    if input.bytes.is_empty() || (input.bytes.len() % stride as usize) != 0 {
        return Err(LiftError::InvalidSlice {
            name: input.symbol.to_string(),
            len: input.bytes.len(),
        });
    }

    let entry = input.entry_addr & !1;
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
    let mut switches: BTreeMap<u32, Vec<u32>> = BTreeMap::new();
    let mut widths = BTreeMap::new();
    let mut pc = entry;
    let mut pending = BTreeSet::from([entry]);
    // Thumb always, and ARM in boot mode, decode only what is reachable from the entry
    // (fall-through, direct branches, jump-table targets), so literal pools and data
    // after the last return are never decoded as instructions.
    let worklist = thumb || opts.boot;
    pending.extend(internal_targets.iter().copied());

    loop {
        if worklist {
            let Some(next) = pending.pop_first() else { break };
            pc = next;
            if pc < entry || pc >= end || decoded.contains_key(&pc) { continue; }
        } else if pc >= end { break; }
        if data_addrs.contains(&pc) {
            pc = pc.saturating_add(4);
            continue;
        }
        let (w, insn, width) = if thumb {
            let off = (pc - entry) as usize;
            let h = u16::from_le_bytes(input.bytes[off..off + 2].try_into().unwrap());
            let suffix = input.bytes.get(off + 2..off + 4).map(|b| u16::from_le_bytes(b.try_into().unwrap()));
            let (insn, width) = crate::decode_thumb(pc, h, suffix);
            (u32::from(h), insn, width)
        } else {
            let w = read_word(pc).unwrap();
            let insn = decode_arm(pc, w);
            // A PC write or branch after LR was set to an address after it is a call that
            // goes on at that address (eonrs_cpu::idiom::lr_call_return).
            let pc_write = match insn {
                ArmInsn::Branch { link: false, target, .. } => target < entry || target >= end,
                ArmInsn::Bx { cond: 14, link: false, rm } => rm < 14,
                ArmInsn::DataProc { cond: 14, rd: 15, op, rhs, .. } => {
                    !matches!(op, DataOp::Tst | DataOp::Teq | DataOp::Cmp | DataOp::Cmn)
                        && !matches!(rhs, ShiftedOperand::RegImm { rm: 14, .. })
                }
                ArmInsn::SingleTransfer { cond: 14, load: true, rd: 15, rn, .. } => rn != 13,
                _ => false,
            };
            if let Some(ret) = pc_write.then(|| eonrs_cpu::idiom::lr_call_return(pc, read_word)).flatten() {
                lr_calls.insert(pc, ret);
                if ret < end {
                    pending.insert(ret);
                    internal_targets.insert(ret);
                }
            }
            // The same idiom to a subroutine inside this function stays a local jump, but the
            // subroutine's `pop {pc}` comes back to the return point: lift it as a block.
            if let ArmInsn::Branch { link: false, target, .. } = insn {
                if target >= entry && target < end {
                    if let Some(ret) = eonrs_cpu::idiom::lr_call_return(pc, read_word).filter(|&r| r < end) {
                        pending.insert(ret);
                        internal_targets.insert(ret);
                    }
                }
            }
            (w, insn, 4)
        };
        widths.insert(pc, width);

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
            let pc_val = if thumb { pc.wrapping_add(4) & !3 } else { pc.wrapping_add(8) };
            let lit_addr = if add {
                pc_val.saturating_add(off)
            } else {
                pc_val.saturating_sub(off)
            };
            if let Some(val) = read_word(lit_addr) {
                if opts.runtime_literals.binary_search(&lit_addr).is_err() {
                    lit_pool_values.insert(lit_addr, val);
                }
                data_addrs.insert(lit_addr);
            }
        }

        // PC-relative VLDR literals (single = one word, double = two words).
        if let ArmInsn::Vfp {
            op: VfpInsn::LoadStore { load: true, double, add, rn: 15, imm, .. },
            ..
        } = insn
        {
            let base = (pc.wrapping_add(8)) & !3;
            let lit_addr = if add { base.wrapping_add(imm) } else { base.wrapping_sub(imm) };
            let words = if double { 2 } else { 1 };
            for i in 0..words {
                let a = lit_addr.wrapping_add(4 * i);
                if let Some(val) = read_word(a) {
                    lit_pool_values.insert(a, val);
                    data_addrs.insert(a);
                }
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

        if thumb {
            let next = pc.wrapping_add(width);
            // Resolve short position-independent jump/call idioms before pruning
            // unreachable bytes. MOV PC preserves Thumb; BX uses target bit zero.
            let indirect = match insn {
                ArmInsn::Bx { rm, .. } => Some((rm, true)),
                ArmInsn::DataProc { op: DataOp::Mov, rd: 15,
                    rhs: ShiftedOperand::RegImm { rm, shift_type: 0, imm5: 0 }, .. } => Some((rm, false)),
                _ => None,
            };
            if let Some((rm, exchange)) = indirect {
                if rm < 8 && pc >= entry + 4 {
                    let off = (pc - entry) as usize;
                    let a = u16::from_le_bytes(input.bytes[off-4..off-2].try_into().unwrap());
                    let b = u16::from_le_bytes(input.bytes[off-2..off].try_into().unwrap());
                    if a == (0x4678 | u16::from(rm)) && (b & 0xf700) == (0x3000 | (u16::from(rm) << 8)) {
                        let imm = u32::from(b & 255);
                        let target = if b & 0x800 == 0 { pc.wrapping_add(imm) } else { pc.wrapping_sub(imm) };
                        if !exchange || target & 1 != 0 { pending.insert(target & !1); }
                    }
                }
            }
            if matches!(insn, ArmInsn::BlxImm { target } if switch8_helpers.contains(&target)) {
                // LR points one byte beyond the count byte. The last table entry is default.
                let off = (next - entry) as usize;
                let count = *input.bytes.get(off).ok_or_else(|| LiftError::InvalidSlice { name: input.symbol.into(), len: input.bytes.len() })? as usize;
                let table = input.bytes.get(off + 1..off + count + 2).ok_or_else(|| LiftError::InvalidSlice { name: input.symbol.into(), len: input.bytes.len() })?;
                let targets: Vec<_> = table.iter().map(|&delta| next.wrapping_add(u32::from(delta) * 2)).collect();
                if targets.iter().any(|&t| t < next + (count as u32 + 3) / 2 * 2 || t >= end) {
                    return Err(LiftError::InvalidSlice { name: input.symbol.into(), len: input.bytes.len() });
                }
                pending.extend(targets.iter().copied());
                internal_targets.extend(targets.iter().copied());
                switches.insert(pc, targets);
            } else {
                match insn {
                    ArmInsn::Branch { cond, link, target } => {
                        pending.insert(target);
                        if link || cond != 14 { pending.insert(next); }
                    }
                    ArmInsn::Bx { link: false, .. }
                    | ArmInsn::BlockTransfer { load: true, reg_mask: 0x8000..=0xffff, .. } => {}
                    ArmInsn::DataProc { rd: 15, op: DataOp::Mov, rhs: ShiftedOperand::RegImm { rm: 14, .. }, .. } => {}
                    _ => { pending.insert(next); }
                }
            }
        } else if worklist {
            let next = pc.wrapping_add(4);
            let always = |cond: u8| cond == 14;
            let ends_flow = match insn {
                ArmInsn::Branch { cond, link, target } => {
                    pending.insert(target);
                    !link && always(cond)
                }
                ArmInsn::Bx { cond, link: false, .. } => always(cond),
                ArmInsn::BlockTransfer { cond, load: true, reg_mask, .. } => always(cond) && reg_mask & 0x8000 != 0,
                ArmInsn::SingleTransfer { cond, load: true, rd: 15, .. } => always(cond),
                ArmInsn::DataProc { cond, rd: 15, op, .. } => {
                    always(cond) && !matches!(op, DataOp::Tst | DataOp::Teq | DataOp::Cmp | DataOp::Cmn)
                }
                // A boot-mode gap halts the run: nothing after it is reached by falling through.
                ArmInsn::Unknown(_) => true,
                _ => false,
            };
            if let Some(jt) = jt_by_dispatch.get(&pc) {
                pending.extend(jt.targets.iter().map(|t| t & !1));
            }
            if !ends_flow || jt_by_dispatch.contains_key(&pc) {
                pending.insert(next);
            }
        }
        decoded.insert(pc, (w, insn));
        pc = pc.saturating_add(width);
    }

    // Remove any decoded entries that turned out to be literal-pool words.
    for &d in &data_addrs {
        decoded.remove(&d);
        if thumb { decoded.remove(&d.wrapping_add(2)); }
    }

    cx.lr_calls = lr_calls;
    let needs_loop = thumb || !internal_targets.is_empty() || !jt_by_dispatch.is_empty();

    let mut out = String::new();
    writeln!(
        out,
        "// Auto-lifted from {}:0x{:08X} ({} bytes, ARMv6K)",
        input.module,
        entry,
        input.bytes.len()
    )
    .unwrap();
    writeln!(out, "#[allow(non_snake_case, unused_variables, unused_mut, unused_assignments, unused_parens, clippy::all)]").unwrap();
    writeln!(
        out,
        // Boot lifts are reached only through their shard's `FUNCS` table; keeping them
        // private keeps ~74k symbols out of the shard metadata every dependent crate loads.
        "{}fn {}(cpu: &mut eonrs_cpu::CpuState, mem: &mut eonrs_cpu::GuestMemory, rt: &mut dyn eonrs_cpu::Rt) {{",
        if opts.boot { "" } else { "pub " },
        input.symbol
    )
    .unwrap();
    if let Some(slot) = opts.base_slot {
        writeln!(out, "    let base: u32 = rt.module_base({slot});").unwrap();
    }
    if opts.boot {
        // Return address the caller passed. An indirect branch back to it through a
        // register other than LR (`pop {r3}; add sp, #16; bx r3`, interworking returns)
        // is a return, not a tail call.
        writeln!(out, "    let entry_lr: u32 = cpu.r[14] & !1;").unwrap();
    }
    let gaps: Vec<(u32, u32)> = if opts.boot {
        decoded.iter().filter_map(|(&a, &(w, i))| matches!(i, ArmInsn::Unknown(_)).then_some((a, w))).collect()
    } else {
        Vec::new()
    };

    if needs_loop {
        // Group instructions into basic blocks starting at `entry` and every `internal_target`.
        let mut leaders: BTreeSet<u32> = BTreeSet::new();
        leaders.insert(entry);
        if thumb { leaders.extend(decoded.keys().copied()); }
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
        writeln!(
            out,
            "        if !rt.enter_block({}, {}) {{ cpu.r[15] = pc; return; }}",
            if cx.boot && cx.reloc { "base.wrapping_add(pc)" } else { "pc" },
            cx.boot
        )
        .unwrap();
        writeln!(out, "        match pc {{").unwrap();

        let leader_vec: Vec<u32> = leaders.iter().copied().collect();
        for (idx, &blk_start) in leader_vec.iter().enumerate() {
            let blk_end = leader_vec.get(idx + 1).copied().unwrap_or(end);
            writeln!(out, "            0x{blk_start:08X} => {{").unwrap();
            let mut cur = blk_start;
            let mut terminated = false;
            let mut decoded_end = blk_start;
            while cur < blk_end {
                if let Some(&(w, insn)) = decoded.get(&cur) {
                    decoded_end = cur.saturating_add(widths[&cur]);
                    if let Some(targets) = switches.get(&cur) {
                        let count = targets.len() - 1;
                        writeln!(out, "                cpu.r[14] = {} | 1;", cx.abs(cur + 4)).unwrap();
                        writeln!(out, "                let index = cpu.r[3];").unwrap();
                        writeln!(out, "                let _ = cpu.sub_flags(index, {count}, true);").unwrap();
                        writeln!(out, "                let targets: &[u32] = &{:?};", targets).unwrap();
                        writeln!(out, "                let target = targets[(index as usize).min({count})];").unwrap();
                        writeln!(out, "                cpu.r[3] = (target - 0x{:X}) / 2;", cur + 4).unwrap();
                        writeln!(out, "                cpu.r[12] = {} | 1; cpu.thumb = true; pc = target; continue;", if cx.reloc { "base.wrapping_add(target)" } else { "target" }).unwrap();
                        terminated = true;
                    } else if let Some(jt) = jt_by_dispatch.get(&cur) {
                        emit_jump_table(&mut out, "                ", jt, w, &leaders, thumb, &cx);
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
                            true, thumb, widths[&cur], &cx,
                        )?;
                    }
                    if terminated {
                        break;
                    }
                }
                cur = cur.saturating_add(*widths.get(&cur).unwrap_or(&stride));
            }
            if !terminated {
                if blk_end < end && decoded.contains_key(&blk_end) {
                    writeln!(out, "                pc = 0x{blk_end:08X};").unwrap();
                } else if opts.boot && decoded_end == end {
                    emit_fall_off(&mut out, "                ", end, thumb, &cx);
                } else {
                    writeln!(out, "                return;").unwrap();
                }
            }
            writeln!(out, "            }}").unwrap();
        }

        // An in-range pc with no block (an unresolved computed jump): the runtime finishes
        // the call (Rt::resume_unlifted; the boot runner interprets the range from there).
        writeln!(
            out,
            "            other => {{ rt.resume_unlifted({}, 0x{:X}, {thumb}, {}, {}, cpu, mem); return; }}",
            cx.abs(entry),
            end.wrapping_sub(entry),
            if cx.reloc { "base.wrapping_add(other)" } else { "other" },
            // The caller's return address, not LR at this point (often scratch by now).
            if opts.boot { "entry_lr" } else { "cpu.r[14] & !1" }
        )
        .unwrap();
        writeln!(out, "        }}").unwrap();
        writeln!(out, "    }}").unwrap();
    } else {
        let mut terminated = false;
        let mut decoded_end = entry;
        for (&addr, &(w, insn)) in &decoded {
            decoded_end = addr.saturating_add(widths[&addr]);
            terminated = emit_insn(
                &mut out,
                "    ",
                input.module,
                addr,
                w,
                insn,
                entry,
                end,
                &lit_pool_values,
                false, thumb, widths[&addr], &cx,
            )?;
            if terminated {
                break;
            }
        }
        if !terminated && opts.boot && decoded_end == end {
            emit_fall_off(&mut out, "    ", end, thumb, &cx);
        }
    }

    writeln!(out, "}}").unwrap();

    Ok(LiftedFunction {
        module: input.module.to_string(),
        symbol: input.symbol.to_string(),
        entry_addr: entry,
        rust_source: out,
        insn_count: decoded.len(),
        gaps,
    })
}

/// The last instruction of the slice falls through to `end`: the code continues into
/// whatever starts there (a compiler tail-merge into the next function, or a record the
/// atlas split too early), so it is a tail call, not a return.
/// After a call made by the LR-setting idiom at `x` (`Cx::lr_calls`), go on at its return
/// address `ret`: fall through, jump to the block, or continue past the function's end as a
/// tail call. Returns whether the code after `x` is not reached by falling through.
#[allow(clippy::too_many_arguments)]
fn emit_lr_continue(out: &mut String, ind: &str, x: u32, ret: u32, fn_start: u32, fn_end: u32, in_loop: bool, cx: &Cx) -> bool {
    writeln!(out, "{ind}cpu.thumb = false;").unwrap();
    if ret == x.wrapping_add(4) {
        false
    } else if in_loop && ret >= fn_start && ret < fn_end {
        writeln!(out, "{ind}pc = 0x{ret:08X}; continue;").unwrap();
        true
    } else {
        writeln!(out, "{ind}rt.call_vaddr({}, cpu, mem);", cx.abs(ret)).unwrap();
        writeln!(out, "{ind}return;").unwrap();
        true
    }
}

fn emit_fall_off(out: &mut String, indent: &str, end: u32, thumb: bool, cx: &Cx) {
    writeln!(out, "{indent}cpu.thumb = {thumb};").unwrap();
    writeln!(out, "{indent}rt.call_vaddr({}, cpu, mem);", cx.abs(end)).unwrap();
    writeln!(out, "{indent}return;").unwrap();
}

/// A switch dispatch. A case that lands on a block of this function continues there; a
/// case outside it (the atlas split the function before its case bodies) is a tail call,
/// like a branch that leaves the function.
fn emit_jump_table(out: &mut String, indent: &str, jt: &JumpTable, word: u32, blocks: &BTreeSet<u32>, thumb: bool, cx: &Cx) {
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
        let t = tgt & !1;
        if blocks.contains(&t) {
            writeln!(out, "{inner}    {idx} => {{ pc = 0x{t:08X}; continue; }}").unwrap();
        } else {
            let to_thumb = thumb || tgt & 1 != 0;
            writeln!(out, "{inner}    {idx} => {{ cpu.thumb = {to_thumb}; rt.call_vaddr({}, cpu, mem); return; }}", cx.abs(t)).unwrap();
        }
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
    thumb: bool,
    width: u32,
    cx: &Cx,
) -> Result<bool> {
    let pc_val = pc_addr.wrapping_add(if thumb { 4 } else { 8 });
    let return_addr = pc_addr.wrapping_add(width) | u32::from(thumb);

    let reg_read = |r: u8| -> String {
        if r == 15 {
            cx.abs(pc_val)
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
                writeln!(out, "{ind}cpu.r[14] = {};", cx.abs(return_addr)).unwrap();
                writeln!(out, "{ind}cpu.thumb = (tgt & 1) != 0;").unwrap();
                if thumb && in_loop {
                    { let r = cx.rel("tgt & !1"); writeln!(out, "{ind}if cpu.thumb && {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap(); }
                }
                writeln!(out, "{ind}rt.call_vaddr(tgt & if cpu.thumb {{ !1 }} else {{ !3 }}, cpu, mem);").unwrap();
                writeln!(out, "{ind}cpu.thumb = {thumb};").unwrap();
                close_cond(out, cond);
                Ok(false)
            } else if let Some(&ret) = cx.lr_calls.get(&pc_addr) {
                writeln!(out, "{ind}let tgt = {};", reg_read(rm)).unwrap();
                writeln!(out, "{ind}cpu.thumb = (tgt & 1) != 0;").unwrap();
                writeln!(out, "{ind}rt.call_vaddr(tgt & if cpu.thumb {{ !1 }} else {{ !3 }}, cpu, mem);").unwrap();
                let ends = emit_lr_continue(out, &ind, pc_addr, ret, fn_start, fn_end, in_loop, cx);
                close_cond(out, cond);
                Ok(ends && cond == 0xE)
            } else {
                writeln!(out, "{ind}let tgt = {};", reg_read(rm)).unwrap();
                writeln!(out, "{ind}cpu.thumb = (tgt & 1) != 0;").unwrap();
                writeln!(out, "{ind}let tgt = tgt & if cpu.thumb {{ !1 }} else {{ !3 }};").unwrap();
                if in_loop {
                    { let r = cx.rel("tgt"); writeln!(out, "{ind}if cpu.thumb == {thumb} && {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap(); }
                }
                writeln!(out, "{ind}cpu.r[15] = tgt;").unwrap();
                if rm != 14 {
                    if cx.boot { writeln!(out, "{ind}if tgt == entry_lr {{ return; }}").unwrap(); }
                    writeln!(out, "{ind}rt.call_vaddr(tgt, cpu, mem);").unwrap();
                }
                writeln!(out, "{ind}return;").unwrap();
                close_cond(out, cond);
                Ok(cond == 0xE)
            }
        }

        ArmInsn::Branch { cond, link, target } => {
            let ind = wrap_cond(out, cond);
            if link {
                writeln!(out, "{ind}cpu.r[14] = {};", cx.abs(return_addr)).unwrap();
                if thumb && target >= fn_start && target < fn_end {
                    writeln!(out, "{ind}pc = 0x{target:08X}; continue;").unwrap();
                    close_cond(out, cond);
                    return Ok(cond == 0xE);
                } else {
                    writeln!(out, "{ind}rt.call_vaddr({}, cpu, mem);", cx.abs(target)).unwrap();
                    writeln!(out, "{ind}cpu.thumb = {thumb};").unwrap();
                }
                close_cond(out, cond);
                Ok(false)
            } else if let Some(&ret) = cx.lr_calls.get(&pc_addr) {
                writeln!(out, "{ind}rt.call_vaddr({}, cpu, mem);", cx.abs(target)).unwrap();
                let ends = emit_lr_continue(out, &ind, pc_addr, ret, fn_start, fn_end, in_loop, cx);
                close_cond(out, cond);
                Ok(ends && cond == 0xE)
            } else if target >= fn_start && target < fn_end && in_loop {
                writeln!(out, "{ind}pc = 0x{target:08X}; continue;").unwrap();
                close_cond(out, cond);
                Ok(cond == 0xE)
            } else {
                writeln!(out, "{ind}rt.call_vaddr({}, cpu, mem);", cx.abs(target)).unwrap();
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
                if let (15, Some(&ret)) = (rd, cx.lr_calls.get(&pc_addr)) {
                    writeln!(out, "{ind}rt.call_vaddr(res & !3, cpu, mem);").unwrap();
                    let ends = emit_lr_continue(out, &ind, pc_addr, ret, fn_start, fn_end, in_loop, cx);
                    close_cond(out, cond);
                    return Ok(ends && cond == 0xE);
                } else if rd == 15 {
                    if thumb || cx.boot {
                        writeln!(out, "{ind}let tgt = res & !{};", if thumb { 1 } else { 3 }).unwrap();
                        writeln!(out, "{ind}cpu.r[15] = tgt;").unwrap();
                        let r = cx.rel("tgt");
                        if in_loop { writeln!(out, "{ind}if {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap(); }
                        if !matches!(rhs, ShiftedOperand::RegImm { rm: 14, .. }) {
                            if cx.boot { writeln!(out, "{ind}if tgt == entry_lr {{ return; }}").unwrap(); }
                            writeln!(out, "{ind}rt.call_vaddr(tgt, cpu, mem);").unwrap();
                        }
                    }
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
            let pc_val = if thumb { pc_val & !3 } else { pc_val };
            // Constant-fold static PC-relative literal pool loads. Not `ldr pc, [pc, #..]`:
            // that is a branch (import veneers) and must dispatch through the code below.
            if load && !byte && pre_index && rn == 15 && rd != 15 {
                if let AddrOffset::Imm(off) = offset {
                    let lit_addr = if add {
                        pc_val.saturating_add(off)
                    } else {
                        pc_val.saturating_sub(off)
                    };
                    if let Some(&const_val) = lit_pool.get(&lit_addr) {
                        if cx.reloc {
                            writeln!(out, "{ind}cpu.r[{rd}] = mem.read_u32(base.wrapping_add(0x{lit_addr:08X})); // literal pool (file value 0x{const_val:08X})").unwrap();
                        } else {
                            writeln!(out, "{ind}cpu.r[{rd}] = 0x{const_val:08X}; // literal pool @ 0x{lit_addr:08X}").unwrap();
                        }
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

            let base_expr = if thumb && rn == 15 { cx.abs(pc_val) } else { reg_read(rn) };
            let op_fn = if add { "wrapping_add" } else { "wrapping_sub" };
            writeln!(out, "{ind}let ea_base = {base_expr};").unwrap();
            writeln!(out, "{ind}let indexed = ea_base.{op_fn}({off_expr});").unwrap();
            let ea = if pre_index { "indexed" } else { "ea_base" };

            if load {
                if byte {
                    writeln!(out, "{ind}let val = mem.read_u8({ea}) as u32;").unwrap();
                } else {
                    writeln!(out, "{ind}let val = mem.read_u32({ea});").unwrap();
                }
                if (!pre_index || writeback) && rn != 15 && rn != rd {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
                if let (15, Some(&ret)) = (rd, cx.lr_calls.get(&pc_addr)) {
                    writeln!(out, "{ind}cpu.thumb = (val & 1) != 0;").unwrap();
                    writeln!(out, "{ind}rt.call_vaddr(val & if cpu.thumb {{ !1 }} else {{ !3 }}, cpu, mem);").unwrap();
                    let ends = emit_lr_continue(out, &ind, pc_addr, ret, fn_start, fn_end, in_loop, cx);
                    close_cond(out, cond);
                    return Ok(ends && cond == 0xE);
                } else if rd == 15 {
                    if cx.boot {
                        // `ldr pc, [sp], #4` is a return; anything else (CRO import veneers,
                        // `ldr pc, [pc, #-4]`, function-pointer tail calls) is a jump.
                        writeln!(out, "{ind}cpu.thumb = (val & 1) != 0;").unwrap();
                        writeln!(out, "{ind}let tgt = val & if cpu.thumb {{ !1 }} else {{ !3 }};").unwrap();
                        writeln!(out, "{ind}cpu.r[15] = tgt;").unwrap();
                        if rn == 13 && in_loop {
                            // A pop of an address in this function that is not the caller's
                            // return address: hand-written code returning from its own
                            // subroutine (entered by setting LR and jumping), not a return.
                            let r = cx.rel("tgt");
                            writeln!(out, "{ind}if tgt != entry_lr && cpu.thumb == {thumb} && {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap();
                        }
                        if rn != 13 {
                            writeln!(out, "{ind}if tgt == entry_lr {{ return; }}").unwrap();
                            writeln!(out, "{ind}rt.call_vaddr(tgt, cpu, mem);").unwrap();
                        }
                    }
                    writeln!(out, "{ind}return;").unwrap();
                } else {
                    writeln!(out, "{ind}cpu.r[{rd}] = val;").unwrap();
                }
            } else {
                let val_expr = if rd == 15 {
                    cx.abs(pc_addr.saturating_add(12))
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
            writeln!(out, "{ind}let ea_base = {base_expr};").unwrap();
            writeln!(out, "{ind}let indexed = ea_base.{op_fn}({off_expr});").unwrap();
            let ea = if pre_index { "indexed" } else { "ea_base" };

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
            writeln!(out, "{ind}let ea_base = cpu.r[{rn}];").unwrap();
            let start_expr = match (inc, before) {
                (true, false) => "ea_base".to_string(),
                (true, true) => "ea_base.wrapping_add(4)".to_string(),
                (false, false) => format!("ea_base.wrapping_sub({total_bytes}).wrapping_add(4)"),
                (false, true) => format!("ea_base.wrapping_sub({total_bytes})"),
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
                            writeln!(out, "{ind}cpu.r[15] = popped_pc;").unwrap();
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
                writeln!(out, "{ind}cpu.r[{rn}] = ea_base.{wb_op}({total_bytes});").unwrap();
            }
            if loads_pc {
                writeln!(out, "{ind}cpu.r[15] &= if cpu.thumb {{ !1 }} else {{ !3 }};").unwrap();
                if in_loop && cx.boot {
                    // As `ldr pc, [sp], #4`: an in-function target other than the caller's
                    // return address is a subroutine return inside hand-written code.
                    let r = cx.rel("cpu.r[15]");
                    writeln!(out, "{ind}if cpu.r[15] != entry_lr && cpu.thumb == {thumb} && {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap();
                } else if thumb && in_loop {
                    let r = cx.rel("cpu.r[15]");
                    writeln!(out, "{ind}if cpu.thumb && {r} >= 0x{fn_start:X} && {r} < 0x{fn_end:X} {{ pc = {r}; continue; }}").unwrap();
                }
                writeln!(out, "{ind}return;").unwrap();
            }
            close_cond(out, cond);
            Ok(loads_pc && cond == 0xE)
        }

        ArmInsn::Extend { cond, signed, half, dual, rd, rn, rm, rot } => {
            let ind = wrap_cond(out, cond);
            let src = if rot == 0 { reg_read(rm) } else { format!("{}.rotate_right({rot})", reg_read(rm)) };
            let expr = match (dual, signed, half) {
                (true, true, _) => format!(
                    "{{ let x = {src}; ((x as u8 as i8 as i16 as u16) as u32) | (((x >> 16) as u8 as i8 as i16 as u16) as u32) << 16 }}"
                ),
                (true, false, _) => format!("{src} & 0x00FF_00FF"),
                (false, true, true) => format!("((({src}) as u16) as i16) as i32 as u32"),
                (false, false, true) => format!("{src} & 0xFFFF"),
                (false, true, false) => format!("((({src}) as u8) as i8) as i32 as u32"),
                (false, false, false) => format!("{src} & 0xFF"),
            };
            if rn == 15 {
                writeln!(out, "{ind}cpu.r[{rd}] = {expr};").unwrap();
            } else if dual {
                writeln!(out, "{ind}let x = {expr}; let n = {};", reg_read(rn)).unwrap();
                writeln!(
                    out,
                    "{ind}cpu.r[{rd}] = ((n as u16).wrapping_add(x as u16) as u32) | (((n >> 16) as u16).wrapping_add((x >> 16) as u16) as u32) << 16;"
                )
                .unwrap();
            } else {
                writeln!(out, "{ind}cpu.r[{rd}] = {}.wrapping_add({expr});", reg_read(rn)).unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Reverse { cond, rd, rm, kind } => {
            let ind = wrap_cond(out, cond);
            let x = reg_read(rm);
            let expr = match kind {
                0 => format!("{x}.swap_bytes()"),
                1 => format!("(({x} & 0x00ff00ff) << 8) | (({x} & 0xff00ff00) >> 8)"),
                _ => format!("({x} as u16).swap_bytes() as i16 as i32 as u32"),
            };
            writeln!(out, "{ind}cpu.r[{rd}] = {expr};").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Parallel { cond, kind, op, rd, rn, rm } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::parallel(cpu, {kind}, {op}, {}, {});", reg_read(rn), reg_read(rm)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Sel { cond, rd, rn, rm } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::sel(cpu, {}, {});", reg_read(rn), reg_read(rm)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Saturate { cond, unsigned, bits, rd, rn, asr, imm } => {
            let ind = wrap_cond(out, cond);
            let x = reg_read(rn);
            let shifted = match (asr, imm) {
                (false, 0) => x,
                (false, n) => format!("({x} << {n})"),
                (true, 0) => format!("((({x}) as i32 >> 31) as u32)"),
                (true, n) => format!("((({x}) as i32 >> {n}) as u32)"),
            };
            let f = if unsigned { "usat" } else { "ssat" };
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::{f}(cpu, {shifted}, {bits});").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Saturate16 { cond, unsigned, bits, rd, rn } => {
            let ind = wrap_cond(out, cond);
            let f = if unsigned { "usat16" } else { "ssat16" };
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::{f}(cpu, {}, {bits});", reg_read(rn)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Pack { cond, top, rd, rn, rm, imm } => {
            let ind = wrap_cond(out, cond);
            let (n, m) = (reg_read(rn), reg_read(rm));
            if top {
                let sh = if imm == 0 { 31 } else { imm };
                writeln!(out, "{ind}cpu.r[{rd}] = ({n} & 0xFFFF_0000) | ((({m}) as i32 >> {sh}) as u32 & 0xFFFF);").unwrap();
            } else {
                writeln!(out, "{ind}cpu.r[{rd}] = ({n} & 0xFFFF) | (({m} << {imm}) & 0xFFFF_0000);").unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Usad { cond, rd, rn, rm, ra } => {
            let ind = wrap_cond(out, cond);
            let sum = format!("eonrs_cpu::media::usad8({}, {})", reg_read(rn), reg_read(rm));
            if ra == 15 {
                writeln!(out, "{ind}cpu.r[{rd}] = {sum};").unwrap();
            } else {
                writeln!(out, "{ind}cpu.r[{rd}] = {sum}.wrapping_add({});", reg_read(ra)).unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::HalfMul { cond, op, n_top, m_top, rd, ra, rm, rn } => {
            let ind = wrap_cond(out, cond);
            let hn = format!("eonrs_cpu::media::half({}, {n_top})", reg_read(rn));
            let hm = format!("eonrs_cpu::media::half({}, {m_top})", reg_read(rm));
            match op {
                0 => writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::add_q(cpu, ({hn} * {hm}) as u32, {});", reg_read(ra)).unwrap(),
                1 => {
                    writeln!(out, "{ind}let p = ((({} as i32 as i64) * ({hm} as i64)) >> 16) as u32;", reg_read(rn)).unwrap();
                    if n_top {
                        writeln!(out, "{ind}cpu.r[{rd}] = p;").unwrap();
                    } else {
                        writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::add_q(cpu, p, {});", reg_read(ra)).unwrap();
                    }
                }
                2 => {
                    writeln!(out, "{ind}let acc = ((cpu.r[{rd}] as u64) << 32) | cpu.r[{ra}] as u64;").unwrap();
                    writeln!(out, "{ind}let res = acc.wrapping_add(({hn} * {hm}) as i64 as u64);").unwrap();
                    writeln!(out, "{ind}cpu.r[{ra}] = res as u32; cpu.r[{rd}] = (res >> 32) as u32;").unwrap();
                }
                _ => writeln!(out, "{ind}cpu.r[{rd}] = ({hn} * {hm}) as u32;").unwrap(),
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::DualMul { cond, sub, swap, long, rd, ra, rm, rn } => {
            let ind = wrap_cond(out, cond);
            let (n, m) = (reg_read(rn), reg_read(rm));
            if long {
                writeln!(out, "{ind}let acc = ((cpu.r[{rd}] as u64) << 32) | cpu.r[{ra}] as u64;").unwrap();
                writeln!(out, "{ind}let res = eonrs_cpu::media::dual_mul_long({n}, {m}, acc, {sub}, {swap});").unwrap();
                writeln!(out, "{ind}cpu.r[{ra}] = res as u32; cpu.r[{rd}] = (res >> 32) as u32;").unwrap();
            } else {
                let acc = if ra == 15 { "None".to_string() } else { format!("Some({})", reg_read(ra)) };
                writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::dual_mul(cpu, {n}, {m}, {acc}, {sub}, {swap});").unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::MostSigMul { cond, sub, round, rd, ra, rm, rn } => {
            let ind = wrap_cond(out, cond);
            let acc = if ra == 15 && !sub { "0".to_string() } else { reg_read(ra) };
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::most_sig_mul({}, {}, {acc}, {sub}, {round});", reg_read(rn), reg_read(rm)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::SatArith { cond, op, rd, rn, rm } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = eonrs_cpu::media::qarith(cpu, {op}, {}, {});", reg_read(rm), reg_read(rn)).unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Umaal { cond, rd_hi, rd_lo, rm, rn } => {
            let ind = wrap_cond(out, cond);
            writeln!(
                out,
                "{ind}let res = ({} as u64) * ({} as u64) + cpu.r[{rd_hi}] as u64 + cpu.r[{rd_lo}] as u64;",
                reg_read(rn),
                reg_read(rm)
            )
            .unwrap();
            writeln!(out, "{ind}cpu.r[{rd_lo}] = res as u32; cpu.r[{rd_hi}] = (res >> 32) as u32;").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Mrs { cond, rd } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = cpu.cpsr();").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Msr { cond, flags, ge, rm, imm } => {
            let ind = wrap_cond(out, cond);
            let v = match rm {
                Some(r) => reg_read(r),
                None => format!("0x{imm:08X}u32"),
            };
            writeln!(out, "{ind}cpu.write_apsr({v}, {flags}, {ge});").unwrap();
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

        ArmInsn::BlxImm { target } => {
            writeln!(out, "{indent}cpu.r[14] = {};", cx.abs(return_addr)).unwrap();
            writeln!(out, "{indent}cpu.thumb = {};", !thumb).unwrap();
            writeln!(out, "{indent}rt.call_vaddr({}, cpu, mem);", cx.abs(target)).unwrap();
            writeln!(out, "{indent}cpu.thumb = {thumb};").unwrap();
            Ok(false)
        }

        ArmInsn::Vfp { cond, op } => {
            let ind = wrap_cond(out, cond);
            emit_vfp(out, &ind, pc_addr, op, lit_pool, cx);
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::LongMul { cond, signed, accumulate, s, rd_hi, rd_lo, rs, rm } => {
            let ind = wrap_cond(out, cond);
            if signed {
                writeln!(out, "{ind}let mut res = ((({}) as i32 as i64).wrapping_mul(({}) as i32 as i64)) as u64;", reg_read(rm), reg_read(rs)).unwrap();
            } else {
                writeln!(out, "{ind}let mut res = (({}) as u64).wrapping_mul(({}) as u64);", reg_read(rm), reg_read(rs)).unwrap();
            }
            if accumulate {
                writeln!(out, "{ind}res = res.wrapping_add(((cpu.r[{rd_hi}] as u64) << 32) | cpu.r[{rd_lo}] as u64);").unwrap();
            }
            writeln!(out, "{ind}cpu.r[{rd_lo}] = res as u32;").unwrap();
            writeln!(out, "{ind}cpu.r[{rd_hi}] = (res >> 32) as u32;").unwrap();
            if s {
                writeln!(out, "{ind}cpu.n = (res >> 63) != 0; cpu.z = res == 0;").unwrap();
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::LoadExclusive { cond, size, rt, rn } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}let ea = cpu.r[{rn}];").unwrap();
            writeln!(out, "{ind}cpu.exclusive_addr = Some(ea);").unwrap();
            match size {
                1 => writeln!(out, "{ind}cpu.r[{rt}] = mem.read_u8(ea) as u32;").unwrap(),
                2 => writeln!(out, "{ind}cpu.r[{rt}] = mem.read_u16(ea) as u32;").unwrap(),
                4 => writeln!(out, "{ind}cpu.r[{rt}] = mem.read_u32(ea);").unwrap(),
                _ => writeln!(out, "{ind}cpu.r[{rt}] = mem.read_u32(ea); cpu.r[{}] = mem.read_u32(ea.wrapping_add(4));", rt + 1).unwrap(),
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::StoreExclusive { cond, size, rd, rt, rn } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}let ea = cpu.r[{rn}];").unwrap();
            writeln!(out, "{ind}if cpu.exclusive_addr == Some(ea) {{").unwrap();
            match size {
                1 => writeln!(out, "{ind}    mem.write_u8(ea, cpu.r[{rt}] as u8);").unwrap(),
                2 => writeln!(out, "{ind}    mem.write_u16(ea, cpu.r[{rt}] as u16);").unwrap(),
                4 => writeln!(out, "{ind}    mem.write_u32(ea, cpu.r[{rt}]);").unwrap(),
                _ => writeln!(out, "{ind}    mem.write_u32(ea, cpu.r[{rt}]); mem.write_u32(ea.wrapping_add(4), cpu.r[{}]);", rt + 1).unwrap(),
            }
            writeln!(out, "{ind}    cpu.r[{rd}] = 0;").unwrap();
            writeln!(out, "{ind}}} else {{ cpu.r[{rd}] = 1; }}").unwrap();
            writeln!(out, "{ind}cpu.exclusive_addr = None;").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::DoubleTransfer { cond, load, pre_index, add, writeback, rn, rt, offset } => {
            let ind = wrap_cond(out, cond);
            let off_expr = match offset {
                HalfOffset::Imm(imm) => format!("0x{imm:X}u32"),
                HalfOffset::Reg(rm) => reg_read(rm),
            };
            let op_fn = if add { "wrapping_add" } else { "wrapping_sub" };
            writeln!(out, "{ind}let ea_base = {};", reg_read(rn)).unwrap();
            writeln!(out, "{ind}let indexed = ea_base.{op_fn}({off_expr});").unwrap();
            let ea = if pre_index { "indexed" } else { "ea_base" };
            if load {
                writeln!(out, "{ind}let lo = mem.read_u32({ea}); let hi = mem.read_u32({ea}.wrapping_add(4));").unwrap();
                if (!pre_index || writeback) && rn != 15 {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
                writeln!(out, "{ind}cpu.r[{rt}] = lo; cpu.r[{}] = hi;", rt + 1).unwrap();
            } else {
                writeln!(out, "{ind}mem.write_u32({ea}, {}); mem.write_u32({ea}.wrapping_add(4), {});", reg_read(rt), reg_read(rt + 1)).unwrap();
                if (!pre_index || writeback) && rn != 15 {
                    writeln!(out, "{ind}cpu.r[{rn}] = indexed;").unwrap();
                }
            }
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::ClearExclusive => {
            writeln!(out, "{indent}cpu.exclusive_addr = None;").unwrap();
            Ok(false)
        }

        ArmInsn::Hint { .. } => Ok(false),

        ArmInsn::ReadTls { cond, rd } => {
            let ind = wrap_cond(out, cond);
            writeln!(out, "{ind}cpu.r[{rd}] = cpu.tpidruro;").unwrap();
            close_cond(out, cond);
            Ok(false)
        }

        ArmInsn::Unknown(w) if cx.boot => {
            writeln!(out, "{indent}rt.lift_gap({module:?}, 0x{pc_addr:08X}, 0x{w:08X});").unwrap();
            Ok(true)
        }

        ArmInsn::Unknown(w) => Err(LiftError::UnsupportedInstruction {
            module: module.to_string(),
            addr: pc_addr,
            word: w,
        }),
    }
}

/// Read/write expressions for a VFP operand register of the given precision.
fn vreg_get(double: bool, i: u8) -> String {
    if double {
        format!("cpu.d({i})")
    } else {
        format!("cpu.vfp[{i}]")
    }
}

fn vreg_set(double: bool, i: u8, val: &str) -> String {
    if double {
        format!("cpu.set_d({i}, {val});")
    } else {
        format!("cpu.vfp[{i}] = {val};")
    }
}

/// Emit one VFPv2 instruction (scalar only; FPSCR.LEN/STRIDE are assumed zero).
fn emit_vfp(out: &mut String, ind: &str, pc_addr: u32, op: VfpInsn, lit_pool: &BTreeMap<u32, u32>, cx: &Cx) {
    const V: &str = "eonrs_cpu::vfp";
    let base_expr = |rn: u8| -> String {
        if rn == 15 {
            cx.abs(pc_addr.wrapping_add(8) & !3)
        } else {
            format!("cpu.r[{rn}]")
        }
    };
    match op {
        VfpInsn::LoadStore { load, double, add, rn, vd, imm } => {
            if load && rn == 15 {
                let base = pc_addr.wrapping_add(8) & !3;
                let a = if add { base.wrapping_add(imm) } else { base.wrapping_sub(imm) };
                let lo = lit_pool.get(&a).copied();
                let hi = lit_pool.get(&a.wrapping_add(4)).copied();
                match (double, lo, hi) {
                    (false, Some(v), _) => {
                        writeln!(out, "{ind}cpu.vfp[{vd}] = 0x{v:08X}; // literal pool @ 0x{a:08X}").unwrap();
                        return;
                    }
                    (true, Some(l), Some(h)) => {
                        writeln!(out, "{ind}cpu.set_d({vd}, 0x{h:08X}_{l:08X}); // literal pool @ 0x{a:08X}").unwrap();
                        return;
                    }
                    _ => {}
                }
            }
            let op_fn = if add { "wrapping_add" } else { "wrapping_sub" };
            writeln!(out, "{ind}let ea = {}.{op_fn}(0x{imm:X});", base_expr(rn)).unwrap();
            match (load, double) {
                (true, false) => writeln!(out, "{ind}cpu.vfp[{vd}] = mem.read_u32(ea);").unwrap(),
                (true, true) => {
                    writeln!(out, "{ind}cpu.vfp[{}] = mem.read_u32(ea);", 2 * vd).unwrap();
                    writeln!(out, "{ind}cpu.vfp[{}] = mem.read_u32(ea.wrapping_add(4));", 2 * vd + 1).unwrap();
                }
                (false, false) => writeln!(out, "{ind}mem.write_u32(ea, cpu.vfp[{vd}]);").unwrap(),
                (false, true) => {
                    writeln!(out, "{ind}mem.write_u32(ea, cpu.vfp[{}]);", 2 * vd).unwrap();
                    writeln!(out, "{ind}mem.write_u32(ea.wrapping_add(4), cpu.vfp[{}]);", 2 * vd + 1).unwrap();
                }
            }
        }
        VfpInsn::Block { load, double, inc, writeback, rn, vd, count, words } => {
            let bytes = u32::from(words) * 4;
            writeln!(out, "{ind}let ea_base = {};", base_expr(rn)).unwrap();
            if inc {
                writeln!(out, "{ind}let mut ea = ea_base;").unwrap();
            } else {
                writeln!(out, "{ind}let mut ea = ea_base.wrapping_sub(0x{bytes:X});").unwrap();
            }
            let (first, n) = if double {
                (2 * u32::from(vd), 2 * u32::from(count))
            } else {
                (u32::from(vd), u32::from(count))
            };
            for s in first..first + n {
                if load {
                    writeln!(out, "{ind}cpu.vfp[{s}] = mem.read_u32(ea); ea = ea.wrapping_add(4);").unwrap();
                } else {
                    writeln!(out, "{ind}mem.write_u32(ea, cpu.vfp[{s}]); ea = ea.wrapping_add(4);").unwrap();
                }
            }
            if writeback {
                let wb = if inc { "wrapping_add" } else { "wrapping_sub" };
                writeln!(out, "{ind}cpu.r[{rn}] = ea_base.{wb}(0x{bytes:X});").unwrap();
            }
        }
        VfpInsn::Arith { op, double, d, n, m } => {
            let w = if double { "64" } else { "32" };
            writeln!(out, "{ind}{{").unwrap();
            writeln!(out, "{ind}    let vn = {}; let vm = {}; let vd = {};", vreg_get(double, n), vreg_get(double, m), vreg_get(double, d)).unwrap();
            let f = "&mut cpu.fpscr";
            let expr = match op {
                VfpArith::Add => format!("{V}::add{w}(vn, vm, {f})"),
                VfpArith::Sub => format!("{V}::sub{w}(vn, vm, {f})"),
                VfpArith::Mul => format!("{V}::mul{w}(vn, vm, {f})"),
                VfpArith::Div => format!("{V}::div{w}(vn, vm, {f})"),
                VfpArith::Nmul => format!("{V}::neg{w}({V}::mul{w}(vn, vm, {f}))"),
                VfpArith::Mla => format!("{{ let p = {V}::mul{w}(vn, vm, {f}); {V}::add{w}(vd, p, {f}) }}"),
                VfpArith::Mls => format!("{{ let p = {V}::mul{w}(vn, vm, {f}); {V}::add{w}(vd, {V}::neg{w}(p), {f}) }}"),
                VfpArith::Nmls => format!("{{ let p = {V}::mul{w}(vn, vm, {f}); {V}::add{w}({V}::neg{w}(vd), p, {f}) }}"),
                VfpArith::Nmla => format!("{{ let p = {V}::mul{w}(vn, vm, {f}); {V}::add{w}({V}::neg{w}(vd), {V}::neg{w}(p), {f}) }}"),
            };
            writeln!(out, "{ind}    let r = {expr};").unwrap();
            writeln!(out, "{ind}    {}", vreg_set(double, d, "r")).unwrap();
            writeln!(out, "{ind}}}").unwrap();
        }
        VfpInsn::Unary { op, double, d, m } => {
            let w = if double { "64" } else { "32" };
            let src = vreg_get(double, m);
            let expr = match op {
                VfpUnary::Mov => src,
                VfpUnary::Abs => format!("{V}::abs{w}({src})"),
                VfpUnary::Neg => format!("{V}::neg{w}({src})"),
                VfpUnary::Sqrt => format!("{{ let vm = {src}; {V}::sqrt{w}(vm, &mut cpu.fpscr) }}"),
            };
            writeln!(out, "{ind}{{ let r = {expr}; {} }}", vreg_set(double, d, "r")).unwrap();
        }
        VfpInsn::Cmp { double, signalling, d, m } => {
            let w = if double { "64" } else { "32" };
            let b = m.map_or_else(|| "0".to_string(), |m| vreg_get(double, m));
            writeln!(
                out,
                "{ind}{{ let a = {}; let b = {b}; let nzcv = {V}::cmp{w}(a, b, {signalling}, &mut cpu.fpscr); cpu.set_fpscr_nzcv(nzcv); }}",
                vreg_get(double, d)
            )
            .unwrap();
        }
        VfpInsn::CvtFloat { to_double, d, m } => {
            if to_double {
                writeln!(out, "{ind}{{ let a = cpu.vfp[{m}]; let r = {V}::f32_to_f64(a, &mut cpu.fpscr); cpu.set_d({d}, r); }}").unwrap();
            } else {
                writeln!(out, "{ind}{{ let a = cpu.d({m}); cpu.vfp[{d}] = {V}::f64_to_f32(a, &mut cpu.fpscr); }}").unwrap();
            }
        }
        VfpInsn::CvtFromInt { double, signed, d, m } => {
            let f = if double { "f64_from_int" } else { "f32_from_int" };
            writeln!(
                out,
                "{ind}{{ let a = cpu.vfp[{m}]; let r = {V}::{f}(a, {signed}, &mut cpu.fpscr); {} }}",
                vreg_set(double, d, "r")
            )
            .unwrap();
        }
        VfpInsn::CvtToInt { double, signed, round_zero, d, m } => {
            let f = if double { "to_int32_from_f64" } else { "to_int32_from_f32" };
            writeln!(
                out,
                "{ind}{{ let a = {}; cpu.vfp[{d}] = {V}::{f}(a, {signed}, {round_zero}, &mut cpu.fpscr); }}",
                vreg_get(double, m)
            )
            .unwrap();
        }
        VfpInsn::CoreSingle { to_core, rt, sn } => {
            if to_core {
                writeln!(out, "{ind}cpu.r[{rt}] = cpu.vfp[{sn}];").unwrap();
            } else {
                writeln!(out, "{ind}cpu.vfp[{sn}] = cpu.r[{rt}];").unwrap();
            }
        }
        VfpInsn::CorePairSingles { to_core, rt, rt2, sm } => {
            if to_core {
                writeln!(out, "{ind}{{ let (a, b) = (cpu.vfp[{sm}], cpu.vfp[{}]); cpu.r[{rt}] = a; cpu.r[{rt2}] = b; }}", sm + 1).unwrap();
            } else {
                writeln!(out, "{ind}{{ let (a, b) = (cpu.r[{rt}], cpu.r[{rt2}]); cpu.vfp[{sm}] = a; cpu.vfp[{}] = b; }}", sm + 1).unwrap();
            }
        }
        VfpInsn::CorePairDouble { to_core, rt, rt2, dm } => {
            let (lo, hi) = (2 * dm, 2 * dm + 1);
            if to_core {
                writeln!(out, "{ind}{{ let (a, b) = (cpu.vfp[{lo}], cpu.vfp[{hi}]); cpu.r[{rt}] = a; cpu.r[{rt2}] = b; }}").unwrap();
            } else {
                writeln!(out, "{ind}{{ let (a, b) = (cpu.r[{rt}], cpu.r[{rt2}]); cpu.vfp[{lo}] = a; cpu.vfp[{hi}] = b; }}").unwrap();
            }
        }
        VfpInsn::CoreScalar { to_core, rt, dn, high } => {
            let s = 2 * dn + u8::from(high);
            if to_core {
                writeln!(out, "{ind}cpu.r[{rt}] = cpu.vfp[{s}];").unwrap();
            } else {
                writeln!(out, "{ind}cpu.vfp[{s}] = cpu.r[{rt}];").unwrap();
            }
        }
        VfpInsn::Vmrs { rt } => {
            if rt == 15 {
                writeln!(out, "{ind}cpu.fpscr_to_apsr();").unwrap();
            } else {
                writeln!(out, "{ind}cpu.r[{rt}] = cpu.fpscr;").unwrap();
            }
        }
        VfpInsn::Vmsr { rt } => {
            writeln!(out, "{ind}cpu.fpscr = cpu.r[{rt}] & {V}::FPSCR_WRITE_MASK;").unwrap();
        }
    }
}
