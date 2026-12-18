//! Runtime for lifted ARMv6K Rust code and `oras-decomp` overrides (following
//! `docs/history/translator.md`): call dispatch, the RO module loader and the HLE kernel.
//!
//! The CPU/memory model lives in `eonrs-cpu` and is re-exported here, so
//! `eonrs_runtime::{CpuState, GuestMemory, paging, vfp, media, ..}` keep working. Lifted
//! shards depend on `eonrs-cpu` only and reach this crate through [`Rt`].

pub mod ro;
pub mod hle;
pub mod png;

pub use eonrs_cpu::{media, paging, vfp};
pub use eonrs_cpu::{CpuState, GuestMemory, GuestPtr, Halt, LiftedFn, ModuleFns, PageMap, Rt};

use std::collections::HashMap;

/// Optional fallback handler for unregistered dispatch targets (used for differential call stubbing).
pub type FallbackCallFn = fn(u32, &mut CpuState, &mut GuestMemory, &mut RuntimeCtx);

/// Optional handler for a lifted function's unresolved in-range jump: `(start, len, thumb,
/// pc, ..)`, see [`eonrs_cpu::Rt::resume_unlifted`].
pub type ResumeFn = fn(u32, u32, bool, u32, u32, &mut CpuState, &mut GuestMemory, &mut RuntimeCtx);

/// Priority-ordered dispatch table for direct and indirect guest calls.
#[derive(Default)]
pub struct FunctionDispatchTable {
    by_vaddr: HashMap<u32, LiftedFn>,
    fallback: Option<FallbackCallFn>,
    resume: Option<ResumeFn>,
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

    pub fn set_resume(&mut self, func: ResumeFn) {
        self.resume = Some(func);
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
    /// Entry address of the call being dispatched (see [`Rt::current_call`]).
    pub current_call: u32,
}

impl RuntimeCtx {
    #[inline]
    pub fn call_vaddr(&mut self, vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        if let Some(&f) = self.dispatch.by_vaddr.get(&vaddr) {
            self.current_call = vaddr;
            if self.os.is_some() {
                self.calls += 1;
                self.last_entered = vaddr;
                self.entered.insert(vaddr);
                let tracing = self.trace_calls && self.os.as_ref().is_some_and(|o| o.trace_window());
                if tracing {
                    eprintln!("{:>4} call 0x{vaddr:08X} r0-3 {:08X?} sp {:08X} lr {:08X}", self.call_stack.len(), &cpu.r[..4], cpu.r[13], cpu.r[14]);
                } else if !self.trace_entries.is_empty() && self.trace_entries.contains(&vaddr) {
                    // `--trace-entry`: also the innermost callers, to place the call.
                    let tail = &self.call_stack[self.call_stack.len().saturating_sub(10)..];
                    eprintln!("{:>4} call 0x{vaddr:08X} r0-12 {:08X?} sp {:08X} lr {:08X} from {:08X?}", self.call_stack.len(), &cpu.r[..13], cpu.r[13], cpu.r[14], tail);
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
                if tracing {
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

    /// See [`Rt::enter_block`].
    #[inline]
    pub fn enter_block(&mut self, pc: u32, boot: bool) -> bool {
        if self.max_blocks != 0 {
            if self.blocks_executed >= self.max_blocks {
                if boot {
                    self.budget_exhausted(pc);
                }
                self.timed_out = true;
                return false;
            }
            self.blocks_executed += 1;
        }
        true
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
            let t = hle::profile::start();
            let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| os.svc(imm, cpu, mem, self)));
            hle::profile::end_svc(imm, t);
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

impl Rt for RuntimeCtx {
    #[inline]
    fn call_vaddr(&mut self, vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        RuntimeCtx::call_vaddr(self, vaddr, cpu, mem)
    }
    fn hle_svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        RuntimeCtx::hle_svc(self, imm, cpu, mem)
    }
    #[inline]
    fn module_base(&self, slot: u32) -> u32 {
        RuntimeCtx::module_base(self, slot)
    }
    #[inline]
    fn enter_block(&mut self, pc: u32, boot: bool) -> bool {
        RuntimeCtx::enter_block(self, pc, boot)
    }
    fn trap_oob_switch(&mut self, module: &str, dispatch_addr: u32, index: u32) -> ! {
        RuntimeCtx::trap_oob_switch(self, module, dispatch_addr, index)
    }
    fn lift_gap(&mut self, module: &'static str, addr: u32, word: u32) -> ! {
        RuntimeCtx::lift_gap(self, module, addr, word)
    }
    fn current_call(&self) -> u32 {
        self.current_call
    }
    fn resume_unlifted(&mut self, start: u32, len: u32, thumb: bool, pc: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        match self.dispatch.resume {
            Some(f) => f(start, len, thumb, pc, entry_lr, cpu, mem, self),
            None => panic!("unexpected pc 0x{pc:08X} in function 0x{start:08X}"),
        }
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
