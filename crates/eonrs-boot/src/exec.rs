//! How guest function bodies run: lifted (the default), interpreted by `eonrs-diff`'s
//! `arm_ref` (`--interp`), or both side by side (`--compare`).
//!
//! All three share the dispatch table, HLE kernel, scheduler and guest memory: the boot
//! runner registers a handler per function entry, and only the handler differs.
//!
//! `--compare` runs each call twice from the same state. The lifted body runs first with a
//! recording [`Rt`] wrapper that logs every call and SVC the body makes (registers before
//! and after, and the guest writes in between, taken from the page map's write journal).
//! Its writes are then undone and the interpreter runs the body, replaying the logged
//! callee/SVC effects instead of executing them again, so callees and the HLE run once and
//! each function body is compared on its own. The first call whose interpreted run makes a
//! different call, ends with different registers, or leaves different memory stops the
//! boot with [`Halt::Divergence`].
//!
//! A call during which the scheduler switched guest threads is not compared (other threads'
//! writes are mixed into its journal); nor is a call whose journal grew past
//! [`JOURNAL_LIMIT`] entries (long-running outer frames such as the main loop). The report
//! counts both. Neither is a call during which the HLE unmapped guest memory (e.g.
//! `UnloadCRO`): the journal undoes writes, not unmaps, so the interpreted run would read
//! freed pages.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use eonrs_cpu::paging::JournalEntry;
use eonrs_cpu::{CpuState, GuestMemory, Halt, LiftedFn, ModuleFns, Rt};
use eonrs_diff::interp::{run_function, run_function_from, Function, Host};

/// How guest code runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ExecMode {
    /// Lifted shards (default).
    #[default]
    Lifted,
    /// The `arm_ref` interpreter only (`--interp`): needs no lifted shards.
    Interp,
    /// Lifted and interpreted per call, stopping at the first divergence (`--compare`).
    Compare,
}

/// Instructions one interpreted call may run before it is reported as stuck.
const MAX_STEPS_PER_CALL: u64 = 1 << 32;
/// Journal entries a compared call may accumulate before it is no longer compared.
pub const JOURNAL_LIMIT: usize = 8 << 20;

struct Entry {
    off: u32,
    size: u32,
    thumb: bool,
    lifted: Option<LiftedFn>,
}

struct Tables {
    names: &'static [&'static str],
    /// Per module slot, sorted by offset.
    modules: Vec<Vec<Entry>>,
    switch8: &'static [u32],
}

static TABLES: OnceLock<Tables> = OnceLock::new();

/// Per-mode counters for the report.
#[derive(Debug, Default)]
pub struct ExecStats {
    pub interpreted_calls: AtomicU64,
    pub compared_calls: AtomicU64,
    pub skipped_thread_switch: AtomicU64,
    pub skipped_journal_limit: AtomicU64,
    pub skipped_unmap: AtomicU64,
    pub lifted_only_calls: AtomicU64,
}

pub static STATS: ExecStats = ExecStats {
    interpreted_calls: AtomicU64::new(0),
    compared_calls: AtomicU64::new(0),
    skipped_thread_switch: AtomicU64::new(0),
    skipped_journal_limit: AtomicU64::new(0),
    skipped_unmap: AtomicU64::new(0),
    lifted_only_calls: AtomicU64::new(0),
};

/// Bumped whenever an SVC switched guest threads: compare frames older than the current
/// epoch are not compared.
static EPOCH: AtomicU64 = AtomicU64::new(0);

/// Bumped whenever an SVC unmapped guest memory: frames open across it are not compared.
static UNMAP_EPOCH: AtomicU64 = AtomicU64::new(0);

/// The per-module handler tables `Os::new` and the code.bin registration use for `mode`.
pub fn module_tables(mode: ExecMode) -> &'static [ModuleFns] {
    let lifted = eonrs_game::modules();
    if mode == ExecMode::Lifted {
        // The planned extents, for `unregistered_fallback` (lifted bodies are not needed).
        let names = eonrs_game::MODULE_NAMES;
        let mut modules: Vec<Vec<Entry>> = (0..names.len()).map(|_| Vec::new()).collect();
        for i in eonrs_game::functions() {
            if let Some(m) = modules.get_mut(usize::from(i.module)) {
                m.push(Entry { off: i.addr, size: i.size, thumb: i.thumb, lifted: None });
            }
        }
        for m in &mut modules {
            m.sort_by_key(|e| e.off);
        }
        let _ = TABLES.set(Tables { names, modules, switch8: eonrs_game::SWITCH8_HELPERS });
        return lifted;
    }
    let infos = eonrs_game::functions();
    let names = eonrs_game::MODULE_NAMES;
    let mut modules: Vec<Vec<Entry>> = (0..names.len()).map(|_| Vec::new()).collect();
    for i in infos {
        if let Some(m) = modules.get_mut(usize::from(i.module)) {
            m.push(Entry { off: i.addr, size: i.size, thumb: i.thumb, lifted: None });
        }
    }
    for (slot, m) in lifted.iter().enumerate() {
        for &(off, _, f) in m.funcs {
            if let Ok(k) = modules[slot].binary_search_by_key(&off, |e| e.off) {
                modules[slot][k].lifted = Some(f);
            }
        }
    }
    for m in &mut modules {
        m.sort_by_key(|e| e.off);
    }
    let handler: LiftedFn = match mode {
        ExecMode::Interp => interp_call,
        _ => compare_call,
    };
    let out: Vec<ModuleFns> = modules
        .iter()
        .zip(names)
        .map(|(m, &name)| {
            // Interp registers every planned function; compare only those with a lifted body,
            // so unregistered targets stop both runs the same way the lifted boot does.
            let funcs: Vec<(u32, bool, LiftedFn)> =
                m.iter().filter(|e| mode == ExecMode::Interp || e.lifted.is_some()).map(|e| (e.off, e.thumb, handler)).collect();
            ModuleFns { name, funcs: Box::leak(funcs.into_boxed_slice()) }
        })
        .collect();
    let _ = TABLES.set(Tables { names, modules, switch8: eonrs_game::SWITCH8_HELPERS });
    Box::leak(out.into_boxed_slice())
}

thread_local! {
    /// vaddr -> (slot, index, slot base when resolved).
    static LOOKUP: RefCell<HashMap<u32, (usize, usize, u32)>> = RefCell::new(HashMap::new());
    /// Open compare frames on this host thread: `(journal start, epoch at start)`.
    static FRAMES: RefCell<Vec<(usize, u64)>> = const { RefCell::new(Vec::new()) };
}

/// Which planned function starts at `vaddr` given the current module bases.
fn resolve(vaddr: u32, rt: &dyn Rt) -> Option<(usize, usize)> {
    let t = TABLES.get()?;
    let base_of = |slot: usize| if slot == 0 { 0 } else { rt.module_base(slot as u32) };
    if let Some((slot, idx, base)) = LOOKUP.with(|l| l.borrow().get(&vaddr).copied()) {
        if base_of(slot) == base {
            return Some((slot, idx));
        }
    }
    for (slot, m) in t.modules.iter().enumerate() {
        let base = base_of(slot);
        if slot != 0 && base == 0 {
            continue;
        }
        let Some(off) = vaddr.checked_sub(base) else { continue };
        if let Ok(idx) = m.binary_search_by_key(&off, |e| e.off) {
            LOOKUP.with(|l| l.borrow_mut().insert(vaddr, (slot, idx, base)));
            return Some((slot, idx));
        }
    }
    None
}

fn describe(vaddr: u32, rt: &dyn Rt) -> String {
    match (resolve(vaddr, rt), TABLES.get()) {
        (Some((slot, idx)), Some(t)) => format!("{}:0x{:08X} (0x{vaddr:08X})", t.names[slot], t.modules[slot][idx].off),
        _ => format!("0x{vaddr:08X}"),
    }
}

/// Guest bytes of the function at `vaddr`, and its ISA.
fn function_code(vaddr: u32, rt: &dyn Rt, mem: &GuestMemory) -> Option<(Vec<u8>, bool)> {
    let (slot, idx) = resolve(vaddr, rt)?;
    let e = &TABLES.get()?.modules[slot][idx];
    let mut code = vec![0u8; e.size as usize];
    mem.read_bytes(vaddr, &mut code);
    Some((code, e.thumb))
}

/// Host for a plain interpreted call: everything goes to the real runtime.
struct Live<'a> {
    rt: &'a mut dyn Rt,
}

impl Host for Live<'_> {
    fn call(&mut self, target: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.rt.call_vaddr(target, cpu, mem);
    }
    fn svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.rt.hle_svc(imm, cpu, mem);
    }
    fn block(&mut self, pc: u32) {
        self.rt.enter_block(pc, true);
    }
}

/// `--interp` handler for every planned function entry.
fn interp_call(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt) {
    let vaddr = rt.current_call();
    let Some((code, thumb)) = function_code(vaddr, rt, mem) else {
        std::panic::panic_any(Halt::Interp { pc: vaddr, message: "no planned function starts here".into() });
    };
    STATS.interpreted_calls.fetch_add(1, Ordering::Relaxed);
    let switch8 = TABLES.get().map_or(&[][..], |t| t.switch8);
    let f = Function { start: vaddr, thumb, code: &code, switch8 };
    let entry_lr = cpu.r[14] & !1;
    match run_function_from(&f, vaddr, entry_lr, cpu, mem, &mut Live { rt }, MAX_STEPS_PER_CALL) {
        Ok(None) => {}
        // a subroutine return of hand-written code past this function: on in the same frame
        Ok(Some(next)) => follow_out(next, entry_lr, cpu, mem, rt, "interpreted"),
        Err(message) => std::panic::panic_any(Halt::Interp { pc: cpu.r[15], message: format!("in {}: {message}", describe(vaddr, rt)) }),
    }
}

/// Largest span one fallback call interprets before running off its end (a tail call to the
/// next address, which the interpreter hands back to the dispatcher).
const FALLBACK_MAX_SPAN: u32 = 64 << 10;

/// Unregistered call targets the lifted boot interpreted: vaddr -> calls.
pub static FALLBACKS: std::sync::Mutex<std::collections::BTreeMap<u32, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The dispatch fallback of lifted and `--interp` runs: a call to an address where the function table has no
/// start (a function reached only through a pointer, which the table missed) runs in the
/// `arm_ref` interpreter from that address to the next planned start, instead of stopping
/// the game. Its ISA is the target's Thumb bit, else the caller's (`cpu.thumb`). Every such address is counted in [`FALLBACKS`] for the boot report: each one is a
/// function-table correction to make (oras-decomp `extra_starts.txt`).
/// `EONRS_STRICT_TARGETS=1` keeps the old stop (`Halt::UnregisteredTarget`).
pub fn unregistered_fallback(vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut eonrs_runtime::RuntimeCtx) {
    let start = vaddr & !1;
    // The caller's mode is the target's: a Thumb `bl` cannot change it and `bx`/`blx` set
    // it from the target's bit 0. A planned entry in the other mode can sit inside the code
    // (a derived entry: 0x001C0B86 inside the codec routine at 0x001C0B84), so the span
    // ends at the next planned start in the same mode.
    let thumb = vaddr & 1 != 0 || cpu.thumb;
    let Some(len) = span_at(start, thumb, rt).filter(|_| std::env::var_os("EONRS_STRICT_TARGETS").is_none()) else {
        std::panic::panic_any(Halt::UnregisteredTarget { vaddr });
    };
    *FALLBACKS.lock().unwrap().entry(start).or_insert(0) += 1;
    let entry_lr = cpu.r[14] & !1;
    run_frame(start, len, thumb, start, entry_lr, cpu, mem, rt, "unregistered");
}

/// Bytes from `start` to the next planned start in the same mode (at most
/// [`FALLBACK_MAX_SPAN`]), when `start` lies in a module's code.
fn span_at(start: u32, thumb: bool, rt: &mut dyn Rt) -> Option<u32> {
    TABLES.get().and_then(|t| {
        t.modules.iter().enumerate().find_map(|(slot, m)| {
            let base = if slot == 0 { 0 } else { rt.module_base(slot as u32) };
            if slot != 0 && base == 0 {
                return None;
            }
            let off = start.checked_sub(base)?;
            let k = m.partition_point(|e| e.off <= off);
            let host = m.get(k.checked_sub(1)?)?;
            if off >= host.off + host.size.max(1) && k == m.len() {
                return None;
            }
            let next = m[k..].iter().find(|e| e.thumb == thumb).map_or(off + FALLBACK_MAX_SPAN, |e| e.off);
            Some(next.min(off + FALLBACK_MAX_SPAN) - off)
        })
    })
}

/// Interpret one call of hand-written code from `pc` in `[start, start + len)`, following
/// its jumps out of the span (a `bx lr` / `pop {pc}` to a subroutine's return point that
/// lies past the span) in the same frame until it returns to `entry_lr` or tail-calls.
#[allow(clippy::too_many_arguments)]
fn run_frame(start: u32, len: u32, thumb: bool, pc: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt, what: &str) {
    let switch8 = TABLES.get().map_or(&[][..], |t| t.switch8);
    let (mut start, mut len, mut thumb, mut pc) = (start, len, thumb, pc);
    loop {
        let mut code = vec![0u8; len as usize];
        mem.read_bytes(start, &mut code);
        let f = Function { start, thumb, code: &code, switch8 };
        match run_function_from(&f, pc, entry_lr, cpu, mem, &mut Live { rt }, MAX_STEPS_PER_CALL) {
            Ok(None) => return,
            Ok(Some(next)) => {
                thumb = next & 1 != 0;
                pc = next & !1;
                start = pc;
                *JUMPS_OUT.lock().unwrap().entry(pc).or_insert(0) += 1;
                match span_at(pc, thumb, rt) {
                    Some(l) => len = l,
                    None => {
                        // Not code the table knows: let the dispatcher take it as before.
                        cpu.thumb = thumb;
                        rt.call_vaddr(pc | u32::from(thumb), cpu, mem);
                        return;
                    }
                }
            }
            Err(message) => std::panic::panic_any(Halt::Interp { pc: cpu.r[15], message: format!("{what} 0x{start:08X}: {message}") }),
        }
    }
}

/// [`run_frame`] from a jump out of a span (`next`, bit 0 = Thumb) to its end.
fn follow_out(next: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt, what: &str) {
    let (pc, thumb) = (next & !1, next & 1 != 0);
    *JUMPS_OUT.lock().unwrap().entry(pc).or_insert(0) += 1;
    match span_at(pc, thumb, rt) {
        Some(len) => run_frame(pc, len, thumb, pc, entry_lr, cpu, mem, rt, what),
        None => {
            cpu.thumb = thumb;
            rt.call_vaddr(pc | u32::from(thumb), cpu, mem);
        }
    }
}

/// Jumps out of an interpreted span that were not returns (the hand-written code's own
/// subroutine returns), followed in the same frame: target -> times.
pub static JUMPS_OUT: std::sync::Mutex<std::collections::BTreeMap<u32, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// Unresolved in-range jumps of lifted functions the boot interpreted: pc -> times.
pub static RESUMES: std::sync::Mutex<std::collections::BTreeMap<u32, u64>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());

/// The resume handler of lifted and `--interp` runs ([`eonrs_cpu::Rt::resume_unlifted`]): a
/// lifted function reached `pc` inside its range with no block for it (a computed jump the
/// lifter could not resolve, as in the hand-written movie codec at main 0x001BB000). The
/// rest of the call runs in the `arm_ref` interpreter over the function's whole range, where
/// every jump resolves at run time. Counted in [`RESUMES`] for the boot report.
/// `EONRS_STRICT_TARGETS=1` stops instead.
#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
pub fn resume_unlifted(start: u32, len: u32, thumb: bool, pc: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut eonrs_runtime::RuntimeCtx) {
    if std::env::var_os("EONRS_STRICT_TARGETS").is_some() {
        std::panic::panic_any(Halt::Interp { pc, message: format!("unexpected pc 0x{pc:08X} in lifted 0x{start:08X} (EONRS_STRICT_TARGETS)") });
    }
    *RESUMES.lock().unwrap().entry(pc).or_insert(0) += 1;
    run_frame(start, len, thumb, pc, entry_lr, cpu, mem, rt, "resumed in");
}

/// One call or SVC the lifted body made, for replay into the interpreted run.
#[derive(Clone)]
struct Event {
    /// `Ok(target)` for a call, `Err(imm)` for an SVC.
    what: Result<u32, u32>,
    before: CpuState,
    after: CpuState,
    /// Journal range (relative to the frame start) of the guest writes it made.
    writes: (usize, usize),
}

/// Rt wrapper for the lifted half of a compared call.
struct Recorder<'a> {
    inner: &'a mut dyn Rt,
    frame_start: usize,
    events: Vec<Event>,
}

impl Recorder<'_> {
    fn record(&mut self, what: Result<u32, u32>, cpu: &mut CpuState, mem: &mut GuestMemory, run: impl FnOnce(&mut dyn Rt, &mut CpuState, &mut GuestMemory)) {
        let before = cpu.clone();
        let j0 = mem.pages().journal_pos();
        let switches0 = thread_switches(self.inner);
        let unmaps0 = unmaps(self.inner);
        run(self.inner, cpu, mem);
        if thread_switches(self.inner) != switches0 {
            EPOCH.fetch_add(1, Ordering::Relaxed);
        }
        if unmaps(self.inner) != unmaps0 {
            UNMAP_EPOCH.fetch_add(1, Ordering::Relaxed);
        }
        let j1 = mem.pages().journal_pos();
        let rel = |p: usize| p.saturating_sub(self.frame_start);
        self.events.push(Event { what, before, after: cpu.clone(), writes: (rel(j0), rel(j1)) });
    }
}

fn unmaps(rt: &mut dyn Rt) -> u64 {
    rt.as_any().downcast_mut::<eonrs_runtime::RuntimeCtx>().and_then(|r| r.os.as_ref().map(|o| o.unmaps)).unwrap_or(0)
}

fn thread_switches(rt: &mut dyn Rt) -> u64 {
    rt.as_any()
        .downcast_mut::<eonrs_runtime::RuntimeCtx>()
        .and_then(|r| r.os.as_ref().map(|o| o.sched.switches()))
        .unwrap_or(0)
}

impl Rt for Recorder<'_> {
    fn resume_unlifted(&mut self, start: u32, len: u32, thumb: bool, pc: u32, entry_lr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.inner.resume_unlifted(start, len, thumb, pc, entry_lr, cpu, mem);
    }
    fn call_vaddr(&mut self, vaddr: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.record(Ok(vaddr), cpu, mem, |rt, cpu, mem| rt.call_vaddr(vaddr, cpu, mem));
    }
    fn hle_svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.record(Err(imm), cpu, mem, |rt, cpu, mem| rt.hle_svc(imm, cpu, mem));
    }
    fn module_base(&self, slot: u32) -> u32 {
        self.inner.module_base(slot)
    }
    fn enter_block(&mut self, pc: u32, boot: bool) -> bool {
        self.inner.enter_block(pc, boot)
    }
    fn trap_oob_switch(&mut self, module: &str, dispatch_addr: u32, index: u32) -> ! {
        self.inner.trap_oob_switch(module, dispatch_addr, index)
    }
    fn lift_gap(&mut self, module: &'static str, addr: u32, word: u32) -> ! {
        self.inner.lift_gap(module, addr, word)
    }
    fn current_call(&self) -> u32 {
        self.inner.current_call()
    }
    fn as_any(&mut self) -> &mut dyn std::any::Any {
        self.inner.as_any()
    }
}

/// Host for the interpreted half: replays the lifted half's calls and SVCs.
struct Replay<'a> {
    events: &'a [Event],
    writes: &'a [JournalEntry],
    next: usize,
    divergence: Option<String>,
}

impl Replay<'_> {
    fn replay(&mut self, what: Result<u32, u32>, cpu: &mut CpuState, mem: &mut GuestMemory) {
        if self.divergence.is_some() {
            return;
        }
        let show = |w: Result<u32, u32>| match w {
            Ok(t) => format!("call to 0x{t:08X}"),
            Err(i) => format!("SVC 0x{i:02X}"),
        };
        let Some(e) = self.events.get(self.next) else {
            self.divergence = Some(format!("interpreted body made an extra {} (lifted body made {} calls/SVCs)", show(what), self.events.len()));
            return;
        };
        if e.what != what {
            self.divergence = Some(format!("call/SVC #{}: lifted {}, interpreted {}", self.next, show(e.what), show(what)));
            return;
        }
        let diffs = cpu_diffs(&e.before, cpu);
        if !diffs.is_empty() {
            self.divergence = Some(format!("before {} (#{}): registers differ (lifted vs interpreted): {}", show(what), self.next, diffs.join(", ")));
            return;
        }
        let pages = mem.pages();
        for w in &self.writes[e.writes.0.min(self.writes.len())..e.writes.1.min(self.writes.len())] {
            pages.journal_poke(w.addr, w.new);
        }
        *cpu = e.after.clone();
        self.next += 1;
    }
}

impl Host for Replay<'_> {
    fn call(&mut self, target: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.replay(Ok(target), cpu, mem);
    }
    fn svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory) {
        self.replay(Err(imm), cpu, mem);
    }
    fn block(&mut self, _pc: u32) {}
}

/// Register-file differences that matter at a call boundary (not PC or the T bit, which
/// lifted code leaves stale at returns).
fn cpu_diffs(a: &CpuState, b: &CpuState) -> Vec<String> {
    let mut d = Vec::new();
    for i in 0..15 {
        if a.r[i] != b.r[i] {
            d.push(format!("r{i} 0x{:08X} vs 0x{:08X}", a.r[i], b.r[i]));
        }
    }
    for (n, x, y) in [("N", a.n, b.n), ("Z", a.z, b.z), ("C", a.c, b.c), ("V", a.v, b.v), ("Q", a.q, b.q)] {
        if x != y {
            d.push(format!("{n} {x} vs {y}"));
        }
    }
    if a.ge != b.ge {
        d.push(format!("GE {:X} vs {:X}", a.ge, b.ge));
    }
    for i in 0..32 {
        if a.vfp[i] != b.vfp[i] {
            d.push(format!("s{i} 0x{:08X} vs 0x{:08X}", a.vfp[i], b.vfp[i]));
        }
    }
    if a.fpscr != b.fpscr {
        d.push(format!("FPSCR 0x{:08X} vs 0x{:08X}", a.fpscr, b.fpscr));
    }
    if a.exclusive_addr != b.exclusive_addr {
        d.push(format!("exclusive {:X?} vs {:X?}", a.exclusive_addr, b.exclusive_addr));
    }
    if a.tpidruro != b.tpidruro {
        d.push(format!("TPIDRURO 0x{:08X} vs 0x{:08X}", a.tpidruro, b.tpidruro));
    }
    d
}

/// Drop journal entries no open, still-comparable frame on this thread needs. Frames from
/// an older epoch or past the size limit will not be compared and need nothing.
fn trim_journal(mem: &mut GuestMemory) {
    let epoch = EPOCH.load(Ordering::Relaxed);
    let pos = mem.pages().journal_pos();
    let oldest = FRAMES.with(|f| f.borrow().iter().filter(|&&(start, e)| e == epoch && pos - start <= JOURNAL_LIMIT).map(|&(s, _)| s).min());
    match oldest {
        Some(s) => mem.pages().journal_drop_before(s),
        None => mem.pages().journal_drop_all(),
    }
}

/// `--compare` handler for every lifted function entry.
fn compare_call(cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut dyn Rt) {
    let vaddr = rt.current_call();
    let found = resolve(vaddr, rt).and_then(|(slot, idx)| TABLES.get().map(|t| &t.modules[slot][idx]));
    let Some(lifted) = found.and_then(|e| e.lifted) else {
        std::panic::panic_any(Halt::Interp { pc: vaddr, message: "compare: no lifted function here".into() });
    };
    trim_journal(mem);
    let start = mem.pages().journal_pos();
    let epoch = EPOCH.load(Ordering::Relaxed);
    let unmap_epoch = UNMAP_EPOCH.load(Ordering::Relaxed);
    FRAMES.with(|f| f.borrow_mut().push((start, epoch)));
    let cpu0 = cpu.clone();

    let mut rec = Recorder { inner: rt, frame_start: start, events: Vec::new() };
    lifted(cpu, mem, &mut rec);
    let events = std::mem::take(&mut rec.events);
    FRAMES.with(|f| f.borrow_mut().pop());

    if EPOCH.load(Ordering::Relaxed) != epoch {
        STATS.skipped_thread_switch.fetch_add(1, Ordering::Relaxed);
        return;
    }
    if UNMAP_EPOCH.load(Ordering::Relaxed) != unmap_epoch {
        STATS.skipped_unmap.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let pages = mem.pages();
    if !pages.journal_holds(start) || pages.journal_pos() - start > JOURNAL_LIMIT {
        STATS.skipped_journal_limit.fetch_add(1, Ordering::Relaxed);
        return;
    }
    let lifted_writes: Vec<JournalEntry> = pages.journal_since(start).to_vec();
    let cpu_lifted = cpu.clone();
    pages.journal_undo(start);
    *cpu = cpu0;

    let Some((code, thumb)) = function_code(vaddr, rt, mem) else {
        STATS.lifted_only_calls.fetch_add(1, Ordering::Relaxed);
        replay_all(&lifted_writes, mem);
        *cpu = cpu_lifted;
        return;
    };
    let switch8 = TABLES.get().map_or(&[][..], |t| t.switch8);
    let f = Function { start: vaddr, thumb, code: &code, switch8 };
    let mut host = Replay { events: &events, writes: &lifted_writes, next: 0, divergence: None };
    let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run_function(&f, cpu, mem, &mut host, MAX_STEPS_PER_CALL)));
    let mut problems = Vec::new();
    match run {
        Ok(Ok(())) => {}
        Ok(Err(e)) => problems.push(format!("interpreter error: {e}")),
        Err(p) => problems.push(format!("interpreted body halted: {}", panic_text(&p))),
    }
    if let Some(d) = host.divergence.take() {
        problems.push(d);
    } else if host.next != events.len() && problems.is_empty() {
        problems.push(format!("interpreted body made {} of the lifted body's {} calls/SVCs", host.next, events.len()));
    }
    if problems.is_empty() {
        let d = cpu_diffs(&cpu_lifted, cpu);
        if !d.is_empty() {
            problems.push(format!("registers at return differ (lifted vs interpreted): {}", d.join(", ")));
        }
        let interp_writes = mem.pages().journal_since(start).to_vec();
        let m = memory_diffs(&lifted_writes, &interp_writes, mem);
        if !m.is_empty() {
            problems.push(format!("memory at return differs (address: lifted vs interpreted): {}", m.join(", ")));
        }
    }
    if !problems.is_empty() {
        std::panic::panic_any(Halt::Divergence(format!("call to {} (call stack depth {}): {}", describe(vaddr, rt), FRAMES.with(|f| f.borrow().len()), problems.join("; "))));
    }
    STATS.compared_calls.fetch_add(1, Ordering::Relaxed);
    // Same state either way; keep the lifted run's PC/T bit.
    *cpu = cpu_lifted;
}

/// Re-apply a run's journaled writes (newest value per byte wins).
fn replay_all(writes: &[JournalEntry], mem: &mut GuestMemory) {
    let pages = mem.pages();
    for w in writes {
        pages.journal_poke(w.addr, w.new);
    }
}

/// Bytes whose final value differs between the lifted run (`lifted`) and the interpreted
/// run, which left its result in `mem` and its own writes in `interp`. Bytes are keyed by
/// their backing frame, because a write through one alias (e.g. the HLE writing GSP shared
/// memory at the block's own address) changes every other mapping of it.
fn memory_diffs(lifted: &[JournalEntry], interp: &[JournalEntry], mem: &mut GuestMemory) -> Vec<String> {
    let pages = mem.pages();
    let mut want: HashMap<u64, (u32, u8)> = HashMap::new();
    for w in lifted {
        if let Some(k) = pages.backing(w.addr) {
            want.insert(k, (w.addr, w.new));
        }
    }
    for w in interp {
        // Bytes only the interpreter wrote should still hold their original value.
        if let Some(k) = pages.backing(w.addr) {
            want.entry(k).or_insert((w.addr, w.old));
        }
    }
    let mut out: Vec<(u32, u8, u8)> =
        want.into_values().filter_map(|(a, v)| (pages.read_u8(a) != v).then(|| (a, v, pages.read_u8(a)))).collect();
    out.sort_unstable();
    let n = out.len();
    let mut s: Vec<String> = out.into_iter().take(16).map(|(a, l, i)| format!("0x{a:08X}: {l:02X} vs {i:02X}")).collect();
    if n > 16 {
        s.push(format!("... {} more bytes", n - 16));
    }
    s
}

fn panic_text(p: &Box<dyn std::any::Any + Send>) -> String {
    if let Some(h) = p.downcast_ref::<Halt>() {
        return format!("{h:?}");
    }
    p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default()
}
