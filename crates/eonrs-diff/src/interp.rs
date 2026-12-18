//! `arm_ref` as a whole-program interpreter for `eonrs-boot --interp` / `--compare`.
//!
//! [`run_function`] executes one guest function call the way a lifted function does:
//! from its entry until it returns to its caller, with every call out of it (`BL`, `BLX`,
//! tail calls) and every `SVC` handed to a [`Host`]. The boot runner's host dispatches
//! calls through the same `RuntimeCtx::call_vaddr` the lifted code uses, so the HLE
//! kernel, scheduler, memory and call stack are shared; only the function bodies differ.
//!
//! Ordinary instructions run through [`crate::arm_ref::step_arm_ref`]. This module decodes
//! only what decides control flow and what `arm_ref` leaves to a runtime (SVC, TLS reads,
//! exclusives), mirroring the function-scoped rules of `eonrs-lift` boot mode:
//! - `BL`/`BLX` out of the function call the host and continue after the call; a Thumb
//!   `BL`/`BLX Rm` into the function itself is a local jump;
//! - a branch or PC write that lands inside the function (same ISA) is a jump;
//! - `BX LR`, `MOV PC, LR`, `POP {..PC}` / `LDM ..{PC}` and `LDR PC, [SP], #4` return;
//! - any other PC write is a return when it targets the caller's return address and
//!   otherwise a tail call (host call, then return);
//! - running sequentially off the end of the function is a tail call to the next address.
//!
//! Code is read from `code`, a copy of guest memory over the function's lifted extent.

use eonrs_cpu::{CpuState, GuestMemory};

use crate::arm_ref::{eval_cond, step_arm_ref};

/// What a running function needs from the boot runtime.
pub trait Host {
    /// Call the guest function at `target` (direct, indirect or tail call).
    fn call(&mut self, target: u32, cpu: &mut CpuState, mem: &mut GuestMemory);
    /// `SVC #imm`.
    fn svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory);
    /// A taken branch to `pc` inside the function (block budget; may halt the run).
    fn block(&mut self, pc: u32);
}

/// The function being interpreted.
pub struct Function<'a> {
    /// Absolute entry address.
    pub start: u32,
    pub thumb: bool,
    /// Guest bytes `[start, start + code.len())`.
    pub code: &'a [u8],
    /// Absolute addresses of code.bin's Thumb switch8 helper (`__ARM_common_switch8`):
    /// a `BL` to one is a table dispatch, as the lifter lowers it.
    pub switch8: &'a [u32],
}

/// Run one call of `f`; `cpu.r[14]` holds the caller's return address. Returns when the
/// function returns; `Err` for an instruction `arm_ref` cannot execute (or `max_steps`).
pub fn run_function<H: Host>(f: &Function, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, max_steps: u64) -> Result<(), String> {
    let entry_lr = cpu.r[14] & !1;
    run_function_at(f, f.start, entry_lr, cpu, mem, host, max_steps)
}

/// [`run_function`] starting at `entry` inside `f` instead of its start (the rest of a call
/// a lifted function could not finish; `f`'s range bounds its local jumps). `entry_lr` is
/// the return address `f` was called with: mid-function LR may hold anything by then.
pub fn run_function_at<H: Host>(f: &Function, entry: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, max_steps: u64) -> Result<(), String> {
    run_span(f, entry, entry_lr, cpu, mem, host, max_steps, false).map(|_| ())
}

/// [`run_function_at`] for a span of hand-written code cut out of a larger routine (the
/// boot's fallback and resume): an ARM `bx lr`, `mov pc, lr` or `pop {.., pc}` whose
/// target is neither `entry_lr` nor inside `f` is not a return there but a jump (the code
/// calls its own subroutines by setting LR and jumping), so it stops with `Ok(Some(target))`
/// (bit 0 = Thumb) for the caller to go on interpreting at `target` in the same frame.
/// `Ok(None)`: the function returned or tail-called.
#[allow(clippy::too_many_arguments)]
pub fn run_function_from<H: Host>(f: &Function, entry: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, max_steps: u64) -> Result<Option<u32>, String> {
    run_span(f, entry, entry_lr, cpu, mem, host, max_steps, true)
}

#[allow(clippy::too_many_arguments)]
fn run_span<H: Host>(f: &Function, entry: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, max_steps: u64, leave: bool) -> Result<Option<u32>, String> {
    let start = f.start;
    let end = start.wrapping_add(f.code.len() as u32);
    let in_fn = |a: u32| a >= start && a < end;
    let half = |a: u32| -> Option<u16> {
        let o = a.wrapping_sub(start) as usize;
        f.code.get(o..o + 2).map(|b| u16::from_le_bytes([b[0], b[1]]))
    };
    let word = |a: u32| -> Option<u32> {
        let o = a.wrapping_sub(start) as usize;
        f.code.get(o..o + 4).map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };

    cpu.thumb = f.thumb;
    cpu.r[15] = entry;
    for _ in 0..max_steps {
        let pc = cpu.r[15];
        if pc == end {
            // Fell off the end of the slice: execution continues into whatever starts
            // there (a tail-merge into the next function), so it is a tail call, as the
            // lifter emits it.
            host.call(end, cpu, mem);
            return Ok(None);
        }
        if cpu.thumb {
            let h = half(pc).ok_or_else(|| format!("Thumb PC 0x{pc:08X} outside function 0x{start:08X}..0x{end:08X}"))?;
            // SVC #imm8
            if h & 0xFF00 == 0xDF00 {
                host.svc(u32::from(h & 0xFF), cpu, mem);
                cpu.r[15] = pc + 2;
                continue;
            }
            // B<cond> label
            if h & 0xF000 == 0xD000 && (h >> 8) & 0xF < 0xE {
                if eval_cond(((h >> 8) & 0xF) as u8, cpu) {
                    let target = pc.wrapping_add(4).wrapping_add(((h as u8 as i8 as i32) << 1) as u32);
                    if branch(target, true, f, cpu, mem, host, entry_lr) {
                        return Ok(None);
                    }
                } else {
                    cpu.r[15] = pc + 2;
                }
                continue;
            }
            // B label
            if h & 0xF800 == 0xE000 {
                let target = pc.wrapping_add(4).wrapping_add(((((h & 0x7FF) as i32) << 21) >> 20) as u32);
                if branch(target, true, f, cpu, mem, host, entry_lr) {
                    return Ok(None);
                }
                continue;
            }
            // BL / BLX label (two halfwords)
            if h & 0xF800 == 0xF000 {
                let Some(h2) = half(pc + 2) else { return Err(format!("Thumb BL prefix at 0x{pc:08X} without suffix")) };
                let off = ((((h & 0x7FF) as i32) << 21) >> 9) as u32 | (u32::from(h2 & 0x7FF) << 1);
                let mut target = pc.wrapping_add(4).wrapping_add(off);
                if h2 & 0xF800 == 0xE800 {
                    target &= !3;
                }
                cpu.r[14] = (pc + 4) | 1;
                match h2 & 0xF800 {
                    // `BLX __ARM_common_switch8` (an ARM helper) with its byte table after the call.
                    0xE800 | 0xF800 if f.switch8.contains(&target) => switch8(pc + 4, f, cpu)?,
                    0xF800 if in_fn(target) => {
                        host.block(target);
                        cpu.r[15] = target;
                    }
                    0xF800 => {
                        host.call(target, cpu, mem);
                        cpu.thumb = true;
                        cpu.r[15] = pc + 4;
                    }
                    0xE800 => {
                        cpu.thumb = false;
                        host.call(target, cpu, mem);
                        cpu.thumb = true;
                        cpu.r[15] = pc + 4;
                    }
                    _ => return Err(format!("invalid Thumb BL suffix 0x{h2:04X} at 0x{pc:08X}")),
                }
                continue;
            }
            // BX / BLX Rm
            if h & 0xFF00 == 0x4700 {
                let rm = usize::from((h >> 3) & 0xF);
                let raw = if rm == 15 { pc.wrapping_add(4) } else { cpu.r[rm] };
                if h & 0x80 != 0 {
                    cpu.r[14] = (pc + 2) | 1;
                    let t = raw & 1 != 0;
                    let target = raw & if t { !1 } else { !3 };
                    if t && in_fn(target) {
                        host.block(target);
                        cpu.r[15] = target;
                    } else {
                        cpu.thumb = t;
                        host.call(target, cpu, mem);
                        cpu.thumb = true;
                        cpu.r[15] = pc + 2;
                    }
                } else if indirect(raw, true, rm == 14, f, cpu, mem, host, entry_lr) {
                    return Ok(None);
                }
                continue;
            }
            // POP {.., PC}
            let pops_pc = h & 0xFF00 == 0xBD00;
            // ADD/MOV PC, Rm (high-register forms)
            let hi_pc = matches!(h & 0xFF00, 0x4400 | 0x4600) && h & 0x87 == 0x87;
            // Calls and branches are routed above, so `arm_ref` only reports an "external
            // call" for a Thumb PC load (`POP {pc}`, `MOV/ADD pc, Rm`) that leaves the
            // function. Keep the target and the ISA it selected; it is classified below.
            let mut left: Option<(u32, bool)> = None;
            step_arm_ref(start, f.code, cpu, mem, &[], &mut |t: u32, c: &mut CpuState, _: &mut GuestMemory| left = Some((t, c.thumb)))?;
            if let Some((t, thumb)) = left {
                cpu.r[15] = t;
                cpu.thumb = thumb;
            }
            if pops_pc {
                cpu.r[15] &= if cpu.thumb { !1 } else { !3 };
                let target = cpu.r[15];
                if cpu.thumb && in_fn(target) {
                    host.block(target);
                    continue;
                }
                return Ok(None);
            }
            if hi_pc {
                let target = cpu.r[15] & !1;
                cpu.r[15] = target;
                let from_lr = (h >> 3) & 0xF == 14;
                if data_pc_write(target, from_lr, f, cpu, mem, host, entry_lr) {
                    return Ok(None);
                }
                continue;
            }
            if cpu.r[15] != pc + 2 && cpu.r[15] != pc + 4 {
                return Err(format!("unexpected Thumb PC write at 0x{pc:08X} (0x{h:04X})"));
            }
            continue;
        }

        let w = word(pc).ok_or_else(|| format!("ARM PC 0x{pc:08X} outside function 0x{start:08X}..0x{end:08X}"))?;
        let cond = (w >> 28) as u8;
        if cond == 0xF {
            // BLX label
            if (w >> 25) & 7 == 0b101 {
                let off = ((((w & 0x00FF_FFFF) << 8) as i32) >> 6) as u32 | (((w >> 24) & 1) << 1);
                let target = pc.wrapping_add(8).wrapping_add(off);
                cpu.r[14] = pc + 4;
                cpu.thumb = true;
                host.call(target, cpu, mem);
                cpu.thumb = false;
                cpu.r[15] = pc + 4;
                continue;
            }
            // CLREX
            if w == 0xF57F_F01F {
                cpu.exclusive_addr = None;
                cpu.r[15] = pc + 4;
                continue;
            }
            step_arm_ref(start, f.code, cpu, mem, &[], &mut |t: u32, _: &mut CpuState, _: &mut GuestMemory| panic!("interp: arm_ref call to 0x{t:08X} not routed"))?;
            continue;
        }
        let op = (w >> 24) & 0xF;
        // Control flow and system instructions this driver owns; conditions first.
        let owned = op == 0xF
            || op & 0xE == 0xA
            || w & 0x0FFF_FFD0 == 0x012F_FF10
            || w & 0x0FFF_0FFF == 0x0E1D_0F70
            || exclusive(w).is_some();
        if owned && !eval_cond(cond, cpu) {
            cpu.r[15] = pc + 4;
            continue;
        }
        // SVC #imm24
        if op == 0xF {
            host.svc(w & 0x00FF_FFFF, cpu, mem);
            cpu.r[15] = pc + 4;
            continue;
        }
        // B / BL label
        if op & 0xE == 0xA {
            let target = pc.wrapping_add(8).wrapping_add((((w & 0x00FF_FFFF) << 8) as i32 >> 6) as u32);
            let lr_call = (op == 0xA && !in_fn(target)).then(|| eonrs_cpu::idiom::lr_call_return(pc, word)).flatten();
            if op == 0xB {
                cpu.r[14] = pc + 4;
                host.call(target, cpu, mem);
                cpu.thumb = false;
                cpu.r[15] = pc + 4;
            } else if let Some(ret) = lr_call {
                // a call by the LR-setting idiom, as the lifter reads it
                host.call(target, cpu, mem);
                if lr_continue(ret, f, cpu, mem, host) {
                    return Ok(None);
                }
            } else if branch(target, false, f, cpu, mem, host, entry_lr) {
                return Ok(None);
            }
            continue;
        }
        // BX / BLX Rm
        if w & 0x0FFF_FFD0 == 0x012F_FF10 {
            let rm = (w & 0xF) as usize;
            let raw = if rm == 15 { pc.wrapping_add(8) } else { cpu.r[rm] };
            if w & 0x20 != 0 {
                cpu.r[14] = pc + 4;
                cpu.thumb = raw & 1 != 0;
                host.call(raw & if cpu.thumb { !1 } else { !3 }, cpu, mem);
                cpu.thumb = false;
                cpu.r[15] = pc + 4;
            } else if let Some(ret) = (w >> 28 == 0xE && rm < 14).then(|| eonrs_cpu::idiom::lr_call_return(pc, word)).flatten() {
                // a call by the LR-setting idiom, as the lifter reads it
                cpu.thumb = raw & 1 != 0;
                host.call(raw & if cpu.thumb { !1 } else { !3 }, cpu, mem);
                if lr_continue(ret, f, cpu, mem, host) {
                    return Ok(None);
                }
            } else if leave && rm == 14 && raw & !1 != entry_lr && !(raw & 1 == 0 && !f.thumb && in_fn(raw & !3)) {
                cpu.r[15] = raw;
                return Ok(Some(raw));
            } else if indirect(raw, false, rm == 14, f, cpu, mem, host, entry_lr) {
                return Ok(None);
            }
            continue;
        }
        // MRC p15, 0, Rd, c13, c0, 3 (TPIDRURO)
        if w & 0x0FFF_0FFF == 0x0E1D_0F70 {
            cpu.r[((w >> 12) & 0xF) as usize] = cpu.tpidruro;
            cpu.r[15] = pc + 4;
            continue;
        }
        if let Some((load, size)) = exclusive(w) {
            let rn = ((w >> 16) & 0xF) as usize;
            let rd = ((w >> 12) & 0xF) as usize;
            let rt = (w & 0xF) as usize;
            let ea = cpu.r[rn];
            if load {
                cpu.exclusive_addr = Some(ea);
                match size {
                    1 => cpu.r[rd] = u32::from(mem.read_u8(ea)),
                    2 => cpu.r[rd] = u32::from(mem.read_u16(ea)),
                    4 => cpu.r[rd] = mem.read_u32(ea),
                    _ => {
                        cpu.r[rd] = mem.read_u32(ea);
                        cpu.r[rd + 1] = mem.read_u32(ea.wrapping_add(4));
                    }
                }
            } else {
                if cpu.exclusive_addr == Some(ea) {
                    match size {
                        1 => mem.write_u8(ea, cpu.r[rt] as u8),
                        2 => mem.write_u16(ea, cpu.r[rt] as u16),
                        4 => mem.write_u32(ea, cpu.r[rt]),
                        _ => {
                            mem.write_u32(ea, cpu.r[rt]);
                            mem.write_u32(ea.wrapping_add(4), cpu.r[rt + 1]);
                        }
                    }
                    cpu.r[rd] = 0;
                } else {
                    cpu.r[rd] = 1;
                }
                cpu.exclusive_addr = None;
            }
            cpu.r[15] = pc + 4;
            continue;
        }

        // Everything else runs in arm_ref; then classify any PC write it made.
        let op27_25 = (w >> 25) & 7;
        let ldr_pc = (op27_25 == 0b010 || (op27_25 == 0b011 && w & 0x10 == 0)) && w & 0x0010_F000 == 0x0010_F000;
        let ldm_pc = op27_25 == 0b100 && w & 0x0010_8000 == 0x0010_8000;
        let dp_op = (w >> 21) & 0xF;
        let dp_pc = (op27_25 == 0b000 || op27_25 == 0b001)
            && (w >> 12) & 0xF == 15
            && !(0x8..=0xB).contains(&dp_op)
            && !(op27_25 == 0b000 && w & 0x90 == 0x90);
        step_arm_ref(start, f.code, cpu, mem, &[], &mut |t: u32, _: &mut CpuState, _: &mut GuestMemory| panic!("interp: arm_ref call to 0x{t:08X} not routed"))?;
        if dp_pc {
            // ARMv6 (the ARM11): a data-processing write to PC does not interwork (that came
            // with ARMv7), so bit 0 never selects Thumb, as the lifter emits it.
            cpu.thumb = false;
        }
        if cpu.r[15] == pc + 4 {
            continue;
        }
        let idiom = (ldr_pc && (w >> 16) & 0xF != 13 || dp_pc && !(op27_25 == 0b000 && w & 0x10 == 0 && w & 0xF == 14)) && w >> 28 == 0xE;
        if let Some(ret) = idiom.then(|| eonrs_cpu::idiom::lr_call_return(pc, word)).flatten() {
            // a call by the LR-setting idiom, as the lifter reads it
            let target = cpu.r[15] & if cpu.thumb { !1 } else { !3 };
            host.call(target, cpu, mem);
            if lr_continue(ret, f, cpu, mem, host) {
                return Ok(None);
            }
            continue;
        }
        if ldm_pc {
            let target = cpu.r[15] & if cpu.thumb { !1 } else { !3 };
            cpu.r[15] = target;
            if target != entry_lr && cpu.thumb == f.thumb && in_fn(target) {
                // `pop {.., pc}` back into this function: hand-written code returning from
                // its own subroutine (entered by setting LR and jumping), as the lifter reads it.
                host.block(target);
                continue;
            }
            if leave && target != entry_lr && (w >> 16) & 0xF == 13 {
                return Ok(Some(target | u32::from(cpu.thumb)));
            }
            return Ok(None);
        }
        if ldr_pc {
            let target = cpu.r[15] & if cpu.thumb { !1 } else { !3 };
            cpu.r[15] = target;
            if cpu.thumb == f.thumb && in_fn(target) {
                // Jump-table dispatch (`ldr pc, [pc, rN, lsl #2]`); the lifter lowers the
                // recovered table to local jumps.
                host.block(target);
                continue;
            }
            let rn = (w >> 16) & 0xF;
            if leave && rn == 13 && target != entry_lr {
                return Ok(Some(target | u32::from(cpu.thumb)));
            }
            if rn == 13 || target == entry_lr {
                return Ok(None);
            }
            host.call(target, cpu, mem);
            return Ok(None);
        }
        if dp_pc {
            let target = cpu.r[15] & !3;
            cpu.r[15] = target;
            let from_lr = op27_25 == 0b000 && w & 0x10 == 0 && w & 0xF == 14;
            if leave && from_lr && target != entry_lr && !in_fn(target) {
                return Ok(Some(target));
            }
            if data_pc_write(target, from_lr, f, cpu, mem, host, entry_lr) {
                return Ok(None);
            }
            continue;
        }
        return Err(format!("unexpected ARM PC write at 0x{pc:08X} (0x{w:08X})"));
    }
    Err(format!("function 0x{start:08X} ran {max_steps} instructions without returning"))
}

/// `(load, size)` of an `LDREX{B,H,D}` / `STREX{B,H,D}` (size 8 = doubleword).
fn exclusive(w: u32) -> Option<(bool, u32)> {
    let size = |op: u32| match op & 3 {
        0 => 4,
        1 => 8,
        2 => 1,
        _ => 2,
    };
    if w & 0x0F90_0FFF == 0x0190_0F9F {
        return Some((true, size((w >> 21) & 3)));
    }
    if w & 0x0F90_0FF0 == 0x0180_0F90 {
        return Some((false, size((w >> 21) & 3)));
    }
    None
}

/// After a call by the LR-setting idiom (`eonrs_cpu::idiom::lr_call_return`), go on at its
/// return address `ret`: inside the function, there; past its end, as a tail call (as the
/// lifter does). Returns true to return.
fn lr_continue<H: Host>(ret: u32, f: &Function, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H) -> bool {
    cpu.thumb = false;
    cpu.r[15] = ret;
    if ret >= f.start && ret < f.start.wrapping_add(f.code.len() as u32) {
        host.block(ret);
        return false;
    }
    host.call(ret, cpu, mem);
    true
}

/// Direct non-linking branch: a local jump, else a tail call. Returns true to return.
fn branch<H: Host>(target: u32, thumb: bool, f: &Function, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, _entry_lr: u32) -> bool {
    let end = f.start.wrapping_add(f.code.len() as u32);
    if target >= f.start && target < end {
        host.block(target);
        cpu.r[15] = target;
        return false;
    }
    cpu.thumb = thumb;
    cpu.r[15] = target;
    host.call(target, cpu, mem);
    true
}

/// `BX Rm`: local jump (same ISA, inside), return (`LR`, or the caller's return address),
/// else tail call. Returns true to return.
#[allow(clippy::too_many_arguments)]
fn indirect<H: Host>(raw: u32, fn_thumb: bool, via_lr: bool, f: &Function, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, entry_lr: u32) -> bool {
    let _ = fn_thumb;
    let end = f.start.wrapping_add(f.code.len() as u32);
    cpu.thumb = raw & 1 != 0;
    let target = raw & if cpu.thumb { !1 } else { !3 };
    cpu.r[15] = target;
    if cpu.thumb == f.thumb && target >= f.start && target < end {
        host.block(target);
        return false;
    }
    if !via_lr && target != entry_lr {
        host.call(target, cpu, mem);
    }
    true
}

/// A data-processing write to PC (`mov pc, rN`, `add pc, ..`): local jump, return through
/// `LR` or to the caller, else tail call. Returns true to return.
#[allow(clippy::too_many_arguments)]
fn data_pc_write<H: Host>(target: u32, from_lr: bool, f: &Function, cpu: &mut CpuState, mem: &mut GuestMemory, host: &mut H, entry_lr: u32) -> bool {
    let end = f.start.wrapping_add(f.code.len() as u32);
    if target >= f.start && target < end {
        host.block(target);
        return false;
    }
    if !from_lr && target != entry_lr {
        host.call(target, cpu, mem);
    }
    true
}

/// `BL __ARM_common_switch8` with the byte table after the call (`ret` = return address
/// without the Thumb bit): `r12 = table[-1]` (case count), index `r3` clamped to it,
/// continue at `ret + 2 * table[index]` (Thumb). Same effects as `arm_ref`'s helper model.
fn switch8(ret: u32, f: &Function, cpu: &mut CpuState) -> Result<(), String> {
    let byte = |a: u32| -> Result<u32, String> {
        f.code.get(a.wrapping_sub(f.start) as usize).map(|&b| u32::from(b)).ok_or_else(|| format!("switch8 table outside function at 0x{a:08X}"))
    };
    let lr = ret | 1;
    cpu.r[12] = byte(lr.wrapping_sub(1))?;
    // CMP r3, r12 (sets flags as the helper does)
    let (res, borrow) = cpu.r[3].overflowing_sub(cpu.r[12]);
    cpu.n = (res as i32) < 0;
    cpu.z = res == 0;
    cpu.c = !borrow;
    cpu.v = ((cpu.r[3] ^ cpu.r[12]) & (cpu.r[3] ^ res)) >> 31 != 0;
    let index = if cpu.c { cpu.r[12] } else { cpu.r[3] };
    cpu.r[3] = byte(lr.wrapping_add(index))?;
    cpu.r[12] = lr.wrapping_add(cpu.r[3] << 1);
    cpu.thumb = cpu.r[12] & 1 != 0;
    cpu.r[15] = cpu.r[12] & !1;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoHost;
    impl Host for NoHost {
        fn call(&mut self, t: u32, _: &mut CpuState, _: &mut GuestMemory) {
            panic!("unexpected call to 0x{t:08X}");
        }
        fn svc(&mut self, i: u32, _: &mut CpuState, _: &mut GuestMemory) {
            panic!("unexpected SVC 0x{i:X}");
        }
        fn block(&mut self, _: u32) {}
    }

    /// `push {r4, lr}; movs r0, #7; pop {r4, pc}` returns to a caller outside the function.
    #[test]
    fn thumb_pop_pc_returns_to_caller() {
        let code: Vec<u8> = [0xB510u16, 0x2007, 0xBD10].iter().flat_map(|h| h.to_le_bytes()).collect();
        let f = Function { start: 0x0010_0000, thumb: true, code: &code, switch8: &[] };
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x0800_0000, 0x1000);
        let mut cpu = CpuState::default();
        cpu.r[13] = 0x0800_1000;
        cpu.r[14] = 0x0020_0101;
        run_function(&f, &mut cpu, &mut mem, &mut NoHost, 100).unwrap();
        assert_eq!(cpu.r[0], 7);
        assert_eq!(cpu.r[13], 0x0800_1000);
        assert_eq!(cpu.r[15], 0x0020_0100);
        assert!(cpu.thumb);
    }

    struct NoCalls;
    impl Host for NoCalls {
        fn call(&mut self, t: u32, _: &mut CpuState, _: &mut GuestMemory) {
            panic!("unexpected call 0x{t:08X}");
        }
        fn svc(&mut self, i: u32, _: &mut CpuState, _: &mut GuestMemory) {
            panic!("unexpected SVC 0x{i:X}");
        }
        fn block(&mut self, _: u32) {}
    }

    fn arm_fn(words: &[u32]) -> Vec<u8> {
        words.iter().flat_map(|w| w.to_le_bytes()).collect()
    }

    fn stack() -> (GuestMemory, CpuState) {
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x0800_0000, 0x1000);
        let mut cpu = CpuState::default();
        cpu.r[13] = 0x0800_1000;
        (mem, cpu)
    }

    /// The movie codec's shape: a subroutine entered by `add lr, pc, #4; b sub` pushes LR
    /// and returns with `pop {pc}` to a point inside the function. That pop is a local
    /// jump, not the function's return; the function's own `pop {pc}` (its caller's
    /// address) is.
    #[test]
    fn nested_subroutine_return_stays_in_the_function() {
        let code = arm_fn(&[
            0xE92D_4000, // 00 push {lr}
            0xE28F_E004, // 04 add lr, pc, #4      (lr = 0x10)
            0xEA00_0002, // 08 b 0x18
            0xE3A0_0063, // 0C mov r0, #99         (skipped)
            0xE280_0001, // 10 add r0, r0, #1
            0xE49D_F004, // 14 ldr pc, [sp], #4    (the caller's return)
            0xE92D_4000, // 18 push {lr}
            0xE3A0_0007, // 1C mov r0, #7
            0xE8BD_8000, // 20 pop {pc}            (back to 0x10)
        ]);
        let f = Function { start: 0x0010_0000, thumb: false, code: &code, switch8: &[] };
        let (mut mem, mut cpu) = stack();
        cpu.r[14] = 0x0020_0000;
        run_function(&f, &mut cpu, &mut mem, &mut NoCalls, 100).unwrap();
        assert_eq!(cpu.r[0], 8);
        assert_eq!(cpu.r[15], 0x0020_0000);
        assert_eq!(cpu.r[13], 0x0800_1000);
    }

    /// Resumed mid-function (a lifted function's unresolved jump), LR holds scratch: the
    /// jump to the caller's return address is a return, not a call of it.
    #[test]
    fn resumed_span_returns_to_the_callers_address_not_lr() {
        let code = arm_fn(&[
            0xE3A0_0001, // 00 mov r0, #1 (before the resume point)
            0xE1A0_F003, // 04 mov pc, r3
        ]);
        let f = Function { start: 0x0010_0000, thumb: false, code: &code, switch8: &[] };
        let (mut mem, mut cpu) = stack();
        cpu.r[14] = 0x80;
        cpu.r[3] = 0x0020_0000;
        run_function_at(&f, 0x0010_0004, 0x0020_0000, &mut cpu, &mut mem, &mut NoCalls, 100).unwrap();
        assert_eq!(cpu.r[15], 0x0020_0000);
    }

    /// In a fallback span, `bx lr` to a point that is neither the caller's address nor in
    /// the span is reported for the runner to follow in the same frame; `run_function`
    /// keeps taking it for a return.
    #[test]
    fn bx_lr_out_of_the_span_is_reported_not_returned() {
        let code = arm_fn(&[0xE12F_FF1E]); // bx lr
        let f = Function { start: 0x0010_0000, thumb: false, code: &code, switch8: &[] };
        let (mut mem, mut cpu) = stack();
        cpu.r[14] = 0x0030_0000;
        let got = run_function_from(&f, 0x0010_0000, 0x0020_0000, &mut cpu, &mut mem, &mut NoCalls, 100).unwrap();
        assert_eq!(got, Some(0x0030_0000));
        cpu.r[14] = 0x0020_0000;
        let got = run_function_from(&f, 0x0010_0000, 0x0020_0000, &mut cpu, &mut mem, &mut NoCalls, 100).unwrap();
        assert_eq!(got, None);
    }

    /// `push {r4, lr}; add lr, pc, #0; bx r4; mov r0, #5; pop {r4, pc}`: the `bx` is a call
    /// (LR was set to the next instruction), so the function goes on after it.
    #[test]
    fn arm_bx_after_lr_setup_is_a_call() {
        struct One(u32);
        impl Host for One {
            fn call(&mut self, t: u32, cpu: &mut CpuState, _: &mut GuestMemory) {
                assert_eq!(t, 0x0030_0000);
                assert_eq!(cpu.r[14], 0x0010_000C);
                self.0 += 1;
                cpu.r[0] = 1;
            }
            fn svc(&mut self, i: u32, _: &mut CpuState, _: &mut GuestMemory) {
                panic!("unexpected SVC 0x{i:X}");
            }
            fn block(&mut self, _: u32) {}
        }
        let words = [0xE92D_4010u32, 0xE28F_E000, 0xE12F_FF14, 0xE280_0004, 0xE8BD_8010];
        let code: Vec<u8> = words.iter().flat_map(|w| w.to_le_bytes()).collect();
        let f = Function { start: 0x0010_0000, thumb: false, code: &code, switch8: &[] };
        let mut mem = GuestMemory::new_paged();
        mem.pages().map_new(0x0800_0000, 0x1000);
        let mut cpu = CpuState::default();
        cpu.r[13] = 0x0800_1000;
        cpu.r[14] = 0x0020_0000;
        cpu.r[4] = 0x0030_0000;
        let mut host = One(0);
        run_function(&f, &mut cpu, &mut mem, &mut host, 100).unwrap();
        assert_eq!(host.0, 1);
        assert_eq!(cpu.r[0], 5);
        assert_eq!(cpu.r[15], 0x0020_0000);
        assert_eq!(cpu.r[13], 0x0800_1000);
    }
}
