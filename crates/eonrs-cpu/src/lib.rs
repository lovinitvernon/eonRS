//! Guest CPU and memory model shared by lifted code, the HLE runtime and the reference
//! interpreter: register file, paged guest memory, VFP/media helpers, and [`Rt`], the
//! narrow interface lifted functions call the runtime through.
//!
//! This crate is the only dependency of the generated shard crates (`eonrs-game-sNN`), so
//! HLE work in `eonrs-runtime` never forces the lifted game to recompile. Keep it free of
//! kernel/service logic.

pub mod idiom;
pub mod media;
pub mod paging;
pub mod vfp;

pub use paging::PageMap;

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
        if let Some(p) = &self.paged {
            p.read_bytes(addr, out);
            return;
        }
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
    /// `eonrs-boot --interp`: the reference interpreter could not run an instruction.
    Interp { pc: u32, message: String },
    /// `eonrs-boot --compare`: lifted and interpreted runs of a call disagree.
    Divergence(String),
}

/// Lifted functions of one module (`main` = code.bin with absolute addresses; CROs use
/// module-relative entry offsets and read their load base from `RuntimeCtx::module_bases`).
pub struct ModuleFns {
    pub name: &'static str,
    /// `(entry offset, thumb, function)`.
    pub funcs: &'static [(u32, bool, LiftedFn)],
}

/// Canonical lifted function signature (see `docs/history/translator.md`).
pub type LiftedFn = fn(&mut CpuState, &mut GuestMemory, &mut dyn Rt);

/// What lifted code needs from the runtime. `eonrs_runtime::RuntimeCtx` implements it; the
/// boot runner's `--compare` mode wraps it to record a call's callees and SVCs.
pub trait Rt {
    /// Call the guest function at `vaddr` (direct or indirect call, tail call).
    fn call_vaddr(&mut self, vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory);
    /// Supervisor call `SVC #imm`.
    fn hle_svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory);
    /// Load base of relocatable module `slot` (0 when unset).
    fn module_base(&self, slot: u32) -> u32;
    /// About to run the basic block at `pc`. Returns false when a non-boot block budget is
    /// spent (the caller then returns); in boot mode a spent budget halts instead.
    fn enter_block(&mut self, pc: u32, boot: bool) -> bool;
    /// Jump-table index past the recovered table.
    fn trap_oob_switch(&mut self, module: &str, dispatch_addr: u32, index: u32) -> !;
    /// Reached an instruction the lifter could not translate.
    fn lift_gap(&mut self, module: &'static str, addr: u32, word: u32) -> !;
    /// Entry address of the call `call_vaddr` is dispatching right now (for handlers that
    /// serve many addresses, such as the interpreter).
    fn current_call(&self) -> u32;
    /// The concrete runtime behind this interface.
    fn as_any(&mut self) -> &mut dyn std::any::Any;
    /// A lifted function reached `pc` inside its own range `[start, start + len)` where it
    /// has no block (a computed jump the lifter could not resolve, such as a relative jump
    /// table in hand-written code). The runtime may finish this call another way (the boot
    /// runner interprets the range from `pc`); the default stops, as before. `entry_lr` is
    /// the return address the function was called with: the resumed code's return to it is
    /// a return, wherever LR points by then.
    #[allow(clippy::too_many_arguments)]
    fn resume_unlifted(&mut self, start: u32, len: u32, thumb: bool, pc: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        let _ = (len, thumb, entry_lr, cpu, mem);
        panic!("unexpected pc 0x{pc:08X} in function 0x{start:08X}");
    }
}
