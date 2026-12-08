//! Runtime primitives shared by lifted ARMv6K Rust code and `oras-decomp` overrides
//! (following `docs/translator.md`).

pub mod vfp;
pub mod media;
pub mod paging;
pub mod ro;
pub mod hle;

pub use paging::PageMap;

use std::collections::HashMap;
use std::marker::PhantomData;

/// 4-byte guest virtual address pointer (matches 32-bit ARMv6 pointer width on 64-bit PC).
#[repr(transparent)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct GuestPtr<T> {
    pub addr: u32,
    _marker: PhantomData<T>,
}

impl<T> GuestPtr<T> {
    pub const fn new(addr: u32) -> Self {
        Self {
            addr,
            _marker: PhantomData,
        }
    }
}

/// ARMv6K CPU register file, unpacked CPSR flags, and the VFPv2 register bank.
#[repr(C)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CpuState {
    /// r0..r15 (r13 = SP, r14 = LR, r15 = PC).
    pub r: [u32; 16],
    pub n: bool,
    pub z: bool,
    pub c: bool,
    pub v: bool,
    pub q: bool,
    /// APSR.GE[3:0], written by the ARMv6 parallel add/subtract instructions, read by `SEL`.
    pub ge: u8,
    pub thumb: bool,
    pub tpidruro: u32,
    pub exclusive_addr: Option<u32>,
    /// VFPv2 single-precision view `s0..s31`; `d[n]` is `s[2n+1]:s[2n]` (`d0..d15`).
    /// The game uses the hard-float AAPCS variant: float/double arguments and results
    /// travel in `s0..s15` / `d0..d7`, and `s16..s31` (`d8..d15`) are callee-saved.
    pub vfp: [u32; 32],
    /// FPSCR including its own NZCV (bits 31:28), copied to CPSR by `VMRS APSR_nzcv, FPSCR`.
    pub fpscr: u32,
}

impl Default for CpuState {
    fn default() -> Self {
        Self {
            r: [0; 16],
            n: false,
            z: false,
            c: false,
            v: false,
            q: false,
            ge: 0,
            thumb: false,
            tpidruro: 0,
            exclusive_addr: None,
            vfp: [0; 32],
            fpscr: 0,
        }
    }
}

impl CpuState {
    /// CPSR as `MRS` reads it in user mode: NZCVQ, GE[3:0], T and mode `0x10`.
    pub fn cpsr(&self) -> u32 {
        (u32::from(self.n) << 31)
            | (u32::from(self.z) << 30)
            | (u32::from(self.c) << 29)
            | (u32::from(self.v) << 28)
            | (u32::from(self.q) << 27)
            | (u32::from(self.ge & 0xF) << 16)
            | (u32::from(self.thumb) << 5)
            | 0x10
    }

    /// `MSR APSR_<fields>, value` in user mode: `flags` writes NZCVQ, `ge` writes GE[3:0].
    pub fn write_apsr(&mut self, value: u32, flags: bool, ge: bool) {
        if flags {
            self.n = value & (1 << 31) != 0;
            self.z = value & (1 << 30) != 0;
            self.c = value & (1 << 29) != 0;
            self.v = value & (1 << 28) != 0;
            self.q = value & (1 << 27) != 0;
        }
        if ge {
            self.ge = ((value >> 16) & 0xF) as u8;
        }
    }

    /// Read double-precision register `d[i]` (`i < 16`).
    #[inline]
    pub fn d(&self, i: usize) -> u64 {
        u64::from(self.vfp[2 * i]) | (u64::from(self.vfp[2 * i + 1]) << 32)
    }

    /// Write double-precision register `d[i]` (`i < 16`).
    #[inline]
    pub fn set_d(&mut self, i: usize, val: u64) {
        self.vfp[2 * i] = val as u32;
        self.vfp[2 * i + 1] = (val >> 32) as u32;
    }

    /// `VMRS APSR_nzcv, FPSCR`.
    #[inline]
    pub fn fpscr_to_apsr(&mut self) {
        self.n = self.fpscr & (1 << 31) != 0;
        self.z = self.fpscr & (1 << 30) != 0;
        self.c = self.fpscr & (1 << 29) != 0;
        self.v = self.fpscr & (1 << 28) != 0;
    }

    /// Store a VFP compare result nibble into FPSCR.NZCV.
    #[inline]
    pub fn set_fpscr_nzcv(&mut self, nzcv: u32) {
        self.fpscr = (self.fpscr & 0x0FFF_FFFF) | (nzcv << 28);
    }
    /// Evaluate a 4-bit ARM condition code (`0x0..=0xE`).
    #[inline]
    pub fn cond(&self, cond: u8) -> bool {
        match cond & 0xF {
            0x0 => self.z,                          // EQ
            0x1 => !self.z,                         // NE
            0x2 => self.c,                          // CS / HS
            0x3 => !self.c,                         // CC / LO
            0x4 => self.n,                          // MI
            0x5 => !self.n,                         // PL
            0x6 => self.v,                          // VS
            0x7 => !self.v,                         // VC
            0x8 => self.c && !self.z,               // HI
            0x9 => !self.c || self.z,               // LS
            0xA => self.n == self.v,                // GE
            0xB => self.n != self.v,                // LT
            0xC => !self.z && (self.n == self.v),   // GT
            0xD => self.z || (self.n != self.v),    // LE
            0xE => true,                            // AL
            _ => true,
        }
    }

    #[inline]
    pub fn set_nz(&mut self, val: u32) {
        self.n = (val as i32) < 0;
        self.z = val == 0;
    }

    #[inline]
    pub fn set_nzc(&mut self, val: u32, carry: bool) {
        self.set_nz(val);
        self.c = carry;
    }

    /// ARM `ADD`/`ADDS`/`CMN` with exact N, Z, C, V flags.
    #[inline]
    pub fn add_flags(&mut self, a: u32, b: u32, update: bool) -> u32 {
        let (res, carry) = a.overflowing_add(b);
        if update {
            self.n = (res as i32) < 0;
            self.z = res == 0;
            self.c = carry;
            self.v = ((!(a ^ b)) & (a ^ res)) >> 31 != 0;
        }
        res
    }

    /// ARM `ADC`/`ADCS` with exact N, Z, C, V flags.
    #[inline]
    pub fn adc_flags(&mut self, a: u32, b: u32, update: bool) -> u32 {
        let cin = u64::from(self.c);
        let full = (a as u64) + (b as u64) + cin;
        let res = full as u32;
        if update {
            self.n = (res as i32) < 0;
            self.z = res == 0;
            self.c = (full >> 32) != 0;
            self.v = ((!(a ^ b)) & (a ^ res)) >> 31 != 0;
        }
        res
    }

    /// ARM `SUB`/`SUBS`/`CMP`/`RSB`/`RSBS` with inverted borrow (`C = !borrow`).
    #[inline]
    pub fn sub_flags(&mut self, a: u32, b: u32, update: bool) -> u32 {
        let (res, borrow) = a.overflowing_sub(b);
        if update {
            self.n = (res as i32) < 0;
            self.z = res == 0;
            self.c = !borrow;
            self.v = ((a ^ b) & (a ^ res)) >> 31 != 0;
        }
        res
    }

    /// ARM `SBC`/`SBCS`/`RSC`/`RSCS`.
    #[inline]
    pub fn sbc_flags(&mut self, a: u32, b: u32, update: bool) -> u32 {
        let borrow_in = u64::from(!self.c);
        let full = (a as u64).wrapping_sub(b as u64).wrapping_sub(borrow_in);
        let res = full as u32;
        if update {
            self.n = (res as i32) < 0;
            self.z = res == 0;
            self.c = (a as u64) >= (b as u64) + borrow_in;
            self.v = ((a ^ b) & (a ^ res)) >> 31 != 0;
        }
        res
    }

    /// Barrel shifter with immediate shift amount (`shift_type`: 0=LSL, 1=LSR, 2=ASR, 3=ROR/RRX).
    #[inline]
    pub fn shift_imm(&self, val: u32, shift_type: u8, imm5: u8) -> (u32, bool) {
        match shift_type & 3 {
            0 => {
                // LSL
                if imm5 == 0 {
                    (val, self.c)
                } else {
                    let c = ((val >> (32 - imm5)) & 1) != 0;
                    (val << imm5, c)
                }
            }
            1 => {
                // LSR
                if imm5 == 0 {
                    // LSR #32
                    (0, (val >> 31) != 0)
                } else {
                    let c = ((val >> (imm5 - 1)) & 1) != 0;
                    (val >> imm5, c)
                }
            }
            2 => {
                // ASR
                if imm5 == 0 {
                    // ASR #32
                    let sign = (val as i32) < 0;
                    (if sign { u32::MAX } else { 0 }, sign)
                } else {
                    let c = ((val >> (imm5 - 1)) & 1) != 0;
                    (((val as i32) >> imm5) as u32, c)
                }
            }
            _ => {
                // ROR / RRX
                if imm5 == 0 {
                    // RRX
                    let c = (val & 1) != 0;
                    let res = (val >> 1) | (if self.c { 1 << 31 } else { 0 });
                    (res, c)
                } else {
                    let res = val.rotate_right(imm5 as u32);
                    let c = (res >> 31) != 0;
                    (res, c)
                }
            }
        }
    }

    /// Barrel shifter with register shift amount (`rs_val & 0xFF`).
    #[inline]
    pub fn shift_reg(&self, val: u32, shift_type: u8, rs_val: u32) -> (u32, bool) {
        let amt = rs_val & 0xFF;
        if amt == 0 {
            return (val, self.c);
        }
        match shift_type & 3 {
            0 => {
                if amt < 32 {
                    (val << amt, ((val >> (32 - amt)) & 1) != 0)
                } else if amt == 32 {
                    (0, (val & 1) != 0)
                } else {
                    (0, false)
                }
            }
            1 => {
                if amt < 32 {
                    (val >> amt, ((val >> (amt - 1)) & 1) != 0)
                } else if amt == 32 {
                    (0, (val >> 31) != 0)
                } else {
                    (0, false)
                }
            }
            2 => {
                if amt < 32 {
                    (((val as i32) >> amt) as u32, ((val >> (amt - 1)) & 1) != 0)
                } else {
                    let sign = (val as i32) < 0;
                    (if sign { u32::MAX } else { 0 }, sign)
                }
            }
            _ => {
                let rot = amt & 31;
                if rot == 0 {
                    (val, (val >> 31) != 0)
                } else {
                    let res = val.rotate_right(rot);
                    (res, (res >> 31) != 0)
                }
            }
        }
    }
}

/// Contiguous little-endian 32-bit guest RAM region mapped at `base_vaddr`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuestMemory {
    pub base_vaddr: u32,
    pub data: Vec<u8>,
    /// When true (used in randomized differential fuzzing), any 32-bit address wraps
    /// cleanly into `data` (requires `data.len()` to be a power of 2) so arbitrary
    /// pointer chains in random RAM never panic on OOB.
    pub wrap_addresses: bool,
    /// Sparse 4 KiB page table covering the full 32-bit space (boot runtime). When set,
    /// `data`/`base_vaddr` are ignored and every access goes through the page table.
    pub paged: Option<Box<PageMap>>,
}

impl GuestMemory {
    pub fn new(base_vaddr: u32, size: usize) -> Self {
        Self {
            base_vaddr,
            data: vec![0u8; size],
            wrap_addresses: false,
            paged: None,
        }
    }

    pub fn new_wrapping(base_vaddr: u32, size_pow2: usize) -> Self {
        assert!(size_pow2.is_power_of_two() && size_pow2 >= 16);
        Self {
            base_vaddr,
            data: vec![0u8; size_pow2],
            wrap_addresses: true,
            paged: None,
        }
    }

    /// Empty sparse 32-bit address space (map regions with [`PageMap::map_new`]).
    pub fn new_paged() -> Self {
        Self { base_vaddr: 0, data: Vec::new(), wrap_addresses: false, paged: Some(Box::new(PageMap::new())) }
    }

    /// Page table of a paged memory (panics for flat memories).
    pub fn pages(&mut self) -> &mut PageMap {
        self.paged.as_mut().expect("GuestMemory is not paged")
    }

    /// Copy guest bytes out (paged or flat).
    pub fn read_bytes(&self, addr: u32, out: &mut [u8]) {
        for (i, b) in out.iter_mut().enumerate() {
            *b = self.read_u8(addr.wrapping_add(i as u32));
        }
    }

    /// Copy bytes into guest memory (paged or flat).
    pub fn write_bytes(&mut self, addr: u32, bytes: &[u8]) {
        if let Some(p) = &mut self.paged {
            p.write_bytes(addr, bytes);
            return;
        }
        for (i, &b) in bytes.iter().enumerate() {
            self.write_u8(addr.wrapping_add(i as u32), b);
        }
    }

    /// NUL-terminated string at `addr` (at most `max` bytes).
    pub fn read_cstr(&self, addr: u32, max: usize) -> String {
        let mut v = Vec::new();
        for i in 0..max {
            let b = self.read_u8(addr.wrapping_add(i as u32));
            if b == 0 { break; }
            v.push(b);
        }
        String::from_utf8_lossy(&v).into_owned()
    }

    #[inline]
    fn offset(&self, addr: u32, width: usize) -> usize {
        if self.wrap_addresses {
            let mask = self.data.len() - 1;
            let off = (addr.wrapping_sub(self.base_vaddr) as usize) & mask;
            if off + width <= self.data.len() {
                return off;
            }
            return off & !(width - 1);
        }
        let off = addr
            .checked_sub(self.base_vaddr)
            .unwrap_or_else(|| panic!("guest memory underflow: 0x{addr:08X} < 0x{:08X}", self.base_vaddr))
            as usize;
        assert!(
            off + width <= self.data.len(),
            "guest memory out of bounds: 0x{addr:08X} (+{width}) > 0x{:08X}",
            self.base_vaddr.wrapping_add(self.data.len() as u32)
        );
        off
    }

    #[inline]
    pub fn read_u8(&self, addr: u32) -> u8 {
        if let Some(p) = &self.paged { return p.read_u8(addr); }
        let off = self.offset(addr, 1);
        self.data[off]
    }

    #[inline]
    pub fn read_u16(&self, addr: u32) -> u16 {
        if let Some(p) = &self.paged { return p.read_u16(addr); }
        let off = self.offset(addr, 2);
        u16::from_le_bytes([self.data[off], self.data[off + 1]])
    }

    #[inline]
    pub fn read_u32(&self, addr: u32) -> u32 {
        if let Some(p) = &self.paged { return p.read_u32(addr); }
        let off = self.offset(addr, 4);
        u32::from_le_bytes([
            self.data[off],
            self.data[off + 1],
            self.data[off + 2],
            self.data[off + 3],
        ])
    }

    #[inline]
    pub fn write_u8(&mut self, addr: u32, val: u8) {
        if let Some(p) = &mut self.paged { p.write_u8(addr, val); return; }
        let off = self.offset(addr, 1);
        self.data[off] = val;
    }

    #[inline]
    pub fn write_u16(&mut self, addr: u32, val: u16) {
        if let Some(p) = &mut self.paged { p.write_u16(addr, val); return; }
        let off = self.offset(addr, 2);
        self.data[off..off + 2].copy_from_slice(&val.to_le_bytes());
    }

    #[inline]
    pub fn write_u32(&mut self, addr: u32, val: u32) {
        if let Some(p) = &mut self.paged { p.write_u32(addr, val); return; }
        let off = self.offset(addr, 4);
        self.data[off..off + 4].copy_from_slice(&val.to_le_bytes());
    }
}

/// Canonical lifted function signature (see `docs/translator.md`).
pub type LiftedFn = fn(&mut CpuState, &mut GuestMemory, &mut RuntimeCtx);

/// Optional fallback handler for unregistered dispatch targets (used for differential call stubbing).
pub type FallbackCallFn = fn(u32, &mut CpuState, &mut GuestMemory, &mut RuntimeCtx);

/// Priority-ordered dispatch table for direct and indirect guest calls.
#[derive(Default)]
pub struct FunctionDispatchTable {
    by_vaddr: HashMap<u32, LiftedFn>,
    fallback: Option<FallbackCallFn>,
}

impl FunctionDispatchTable {
    pub fn contains(&self, vaddr: u32) -> bool {
        self.by_vaddr.contains_key(&vaddr)
    }

    pub fn len(&self) -> usize {
        self.by_vaddr.len()
    }

    pub fn is_empty(&self) -> bool {
        self.by_vaddr.is_empty()
    }

    pub fn register(&mut self, vaddr: u32, func: LiftedFn) {
        self.by_vaddr.insert(vaddr, func);
    }

    pub fn set_fallback(&mut self, func: FallbackCallFn) {
        self.fallback = Some(func);
    }

    pub fn call_vaddr(
        &self,
        vaddr: u32,
        cpu: &mut CpuState,
        mem: &mut GuestMemory,
        rt: &mut RuntimeCtx,
    ) {
        if let Some(&f) = self.by_vaddr.get(&vaddr) {
            f(cpu, mem, rt);
        } else if let Some(fb) = self.fallback {
            fb(vaddr, cpu, mem, rt);
        } else {
            panic!("unregistered dispatch target 0x{vaddr:08X}");
        }
    }
}

/// Why a boot run stopped. Raised with `std::panic::panic_any` from deep inside lifted
/// code (the host stack mirrors the guest call stack) and caught by the boot runner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Halt {
    /// Access to an unmapped guest page.
    Fault { addr: u32, width: u32, write: bool },
    /// Write to a read-only guest page (code.bin `.text`/`.rodata`).
    ReadOnlyWrite { addr: u32, width: u32 },
    /// Call/jump to an address with no lifted function registered.
    UnregisteredTarget { vaddr: u32 },
    /// The lifter could not translate this instruction (module-relative address).
    LiftGap { module: &'static str, addr: u32, word: u32 },
    /// Jump-table index past the recovered table.
    OobSwitch { module: String, dispatch: u32, index: u32 },
    /// HLE kernel stop (process exit, deadlock, `svcBreak`, ...).
    Kernel(String),
    /// `RuntimeCtx::max_blocks` basic blocks executed (likely a spin loop); `pc` is the
    /// block about to run.
    Budget { pc: u32 },
    /// A secondary guest thread called `svcExitThread` (unwinds its host thread; never
    /// reaches the boot runner).
    ThreadExit,
}

/// Lifted functions of one module (`main` = code.bin with absolute addresses; CROs use
/// module-relative entry offsets and read their load base from `RuntimeCtx::module_bases`).
pub struct ModuleFns {
    pub name: &'static str,
    /// `(entry offset, thumb, function)`.
    pub funcs: &'static [(u32, bool, LiftedFn)],
}

/// Runtime context passed to every lifted function.
#[derive(Default)]
pub struct RuntimeCtx {
    pub dispatch: FunctionDispatchTable,
    /// Optional call trace `(target_vaddr, [r0, r1, r2, r3])` recorded by fallback stubs.
    pub call_log: Vec<(u32, [u32; 4])>,
    /// Optional basic-block execution cap for fuzzing loops (0 = unlimited).
    pub max_blocks: u32,
    pub blocks_executed: u32,
    pub timed_out: bool,
    /// Load base of each relocatable (CRO) module slot; lifted CRO code adds this to every
    /// module-relative address it materialises.
    pub module_bases: Vec<u32>,
    /// Guest call stack (callee entry addresses) maintained by `call_vaddr`. It is left as-is
    /// when a `Halt` unwinds, so it doubles as a backtrace.
    pub call_stack: Vec<u32>,
    /// Total dispatched calls and the most recently entered target.
    pub calls: u64,
    pub last_entered: u32,
    /// Every function entry dispatched during a boot run.
    pub entered: std::collections::HashSet<u32>,
    /// HLE operating system (present only in boot runs).
    pub os: Option<Box<hle::Os>>,
    /// Print every dispatched call with r0-r3, sp and lr (boot debugging).
    pub trace_calls: bool,
    /// Tell the page map which function is running, for `--watch-mem` (boot debugging).
    pub watch_mem: bool,
    /// Print entries to these functions with r0-r3, sp and lr (boot debugging).
    pub trace_entries: Vec<u32>,
}

impl RuntimeCtx {
    #[inline]
    pub fn call_vaddr(&mut self, vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        if let Some(&f) = self.dispatch.by_vaddr.get(&vaddr) {
            if self.os.is_some() {
                self.calls += 1;
                self.last_entered = vaddr;
                self.entered.insert(vaddr);
                if self.trace_calls || (!self.trace_entries.is_empty() && self.trace_entries.contains(&vaddr)) {
                    eprintln!("{:>4} call 0x{vaddr:08X} r0-3 {:08X?} sp {:08X} lr {:08X}", self.call_stack.len(), &cpu.r[..4], cpu.r[13], cpu.r[14]);
                }
                if self.watch_mem {
                    if let Some(p) = mem.paged.as_mut() {
                        p.watch_function = vaddr;
                    }
                }
                self.call_stack.push(vaddr);
                f(cpu, mem, self);
                self.call_stack.pop();
                if self.watch_mem {
                    if let (Some(p), Some(&back)) = (mem.paged.as_mut(), self.call_stack.last()) {
                        p.watch_function = back;
                    }
                }
                if self.trace_calls {
                    eprintln!("{:>4} ret  0x{vaddr:08X} r0-1 {:08X?}", self.call_stack.len(), &cpu.r[..2]);
                }
            } else {
                f(cpu, mem, self);
            }
        } else if let Some(fb) = self.dispatch.fallback {
            fb(vaddr, cpu, mem, self);
        } else if self.os.is_some() {
            std::panic::panic_any(Halt::UnregisteredTarget { vaddr });
        } else {
            panic!("unregistered dispatch target 0x{vaddr:08X}");
        }
    }

    /// Load base of relocatable module `slot` (0 when unset).
    #[inline]
    pub fn module_base(&self, slot: u32) -> u32 {
        self.module_bases.get(slot as usize).copied().unwrap_or(0)
    }

    pub fn trap_oob_switch(&mut self, module: &str, dispatch_addr: u32, index: u32) -> ! {
        if self.os.is_some() {
            std::panic::panic_any(Halt::OobSwitch { module: module.to_string(), dispatch: dispatch_addr, index });
        }
        panic!("out-of-bounds switch in {module} @ 0x{dispatch_addr:08X}: index={index}");
    }

    /// Basic-block budget exhausted in boot mode.
    #[cold]
    pub fn budget_exhausted(&mut self, pc: u32) -> ! {
        self.timed_out = true;
        std::panic::panic_any(Halt::Budget { pc })
    }

    /// Reached an instruction the lifter could not translate.
    #[cold]
    pub fn lift_gap(&mut self, module: &'static str, addr: u32, word: u32) -> ! {
        std::panic::panic_any(Halt::LiftGap { module, addr, word })
    }

    pub fn hle_svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        use hle::sched::SchedAction;
        let mut attempt = 0u32;
        loop {
            let Some(mut os) = self.os.take() else {
                panic!("unhandled SVC #0x{imm:02X}");
            };
            os.attempt = attempt;
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| os.svc(imm, cpu, mem, self)));
            let action = os.pending.take();
            let sched = std::sync::Arc::clone(&os.sched);
            self.os = Some(os);
            if let Err(p) = r {
                std::panic::resume_unwind(p);
            }
            // Thread switches happen only here, with the HLE state back in `self.os`.
            match action {
                None => return,
                Some(SchedAction::Yield) => {
                    sched.yield_now(self, mem);
                    return;
                }
                Some(SchedAction::Retry) => {
                    sched.yield_now(self, mem);
                    attempt += 1;
                }
                Some(SchedAction::Exit) => sched.exit_current(self),
                Some(SchedAction::Spawn(t)) => {
                    sched.spawn(t, self, mem);
                    return;
                }
            }
        }
    }
}
