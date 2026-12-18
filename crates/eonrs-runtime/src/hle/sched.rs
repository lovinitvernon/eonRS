//! Cooperative round-robin scheduler for guest threads.
//!
//! Lifted code keeps guest state on the host stack (the host call stack mirrors the guest
//! one), so every guest thread runs on its own host thread. A baton makes sure exactly one
//! of them executes at a time: the holder passes it on when it blocks in
//! `WaitSynchronization`, sleeps, or waits on an address arbiter, and the next live thread
//! in creation order runs. The shared [`RuntimeCtx`] and [`GuestMemory`] are reached
//! through raw pointers by whichever host thread holds the baton; nobody else touches them.
//!
//! A stop (`Halt` panic) in any thread is handed to the main runner together with that
//! thread's guest backtrace, so the boot report describes the thread that stopped.

use std::any::Any;
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};

use crate::{CpuState, GuestMemory, Halt, RuntimeCtx};

/// The main thread's id (created by the kernel, not by `svcCreateThread`).
pub const MAIN_THREAD: u32 = 1;

/// Consecutive blocking calls without other progress after which every thread is taken to
/// be blocked for good.
const IDLE_LIMIT: u64 = 20_000;

/// What the SVC handler asks the scheduler to do once the HLE state is back in place.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SchedAction {
    /// Let the other threads run, then return to the caller (sleep, polling wait).
    Yield,
    /// The call cannot complete yet: let the other threads run, then issue it again.
    Retry,
    /// End the calling thread (`svcExitThread`).
    Exit,
    /// Start a host thread for a thread `svcCreateThread` just made.
    Spawn(ThreadStart),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ThreadStart {
    pub id: u32,
    pub entry: u32,
    pub arg: u32,
    pub stack_top: u32,
    pub tls: u32,
    pub fpscr: u32,
}

#[derive(Debug, Default)]
struct Slot {
    done: bool,
    call_stack: Vec<u32>,
    last_entered: u32,
    /// What the thread is blocked on (for the deadlock report).
    waiting: Option<String>,
    switches_in: u64,
}

/// Details of a stop raised in some guest thread.
pub struct StopInfo {
    pub thread: u32,
    pub call_stack: Vec<u32>,
    pub last_entered: u32,
    /// The stopping thread's registers when its stop unwound (lifted code keeps r15 only
    /// where it needs it), so a stop report shows that thread, not the main one.
    pub regs: Option<[u32; 16]>,
}

#[derive(Default)]
struct State {
    current: u32,
    order: Vec<u32>,
    threads: BTreeMap<u32, Slot>,
    payload: Option<Box<dyn Any + Send>>,
    stop: Option<StopInfo>,
    idle: u64,
    switches: u64,
    /// When the baton was last handed on (`--profile-frames` only).
    handed_at: Option<std::time::Instant>,
}

pub struct Sched {
    state: Mutex<State>,
    cv: Condvar,
}

/// Raw pointers to the shared emulator state, moved into spawned host threads.
struct Shared {
    rt: *mut RuntimeCtx,
    mem: *mut GuestMemory,
}
// SAFETY: only the host thread holding the scheduler baton dereferences these, and the
// baton hand-off goes through a mutex (a happens-before edge).
unsafe impl Send for Shared {}

impl Default for Sched {
    fn default() -> Self {
        let mut st = State { current: MAIN_THREAD, ..Default::default() };
        st.order.push(MAIN_THREAD);
        st.threads.insert(MAIN_THREAD, Slot::default());
        Self { state: Mutex::new(st), cv: Condvar::new() }
    }
}

/// Summary of one guest thread for reports.
#[derive(Debug, Clone)]
pub struct ThreadInfo {
    pub id: u32,
    pub done: bool,
    pub waiting: Option<String>,
    pub switches_in: u64,
    pub last_entered: u32,
}

impl Sched {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Id of the thread holding the baton.
    pub fn current(&self) -> u32 {
        self.lock().current
    }

    /// Whether any thread other than the current one could run.
    pub fn others_runnable(&self) -> bool {
        let st = self.lock();
        st.threads.iter().any(|(&id, s)| id != st.current && !s.done)
    }

    /// Whether guest thread `id` has ended (`svcExitThread` or its entry returned).
    pub fn has_exited(&self, id: u32) -> bool {
        self.lock().threads.get(&id).is_some_and(|s| s.done)
    }

    pub fn switches(&self) -> u64 {
        self.lock().switches
    }

    /// The stop raised in another thread, if any (taken by the main runner).
    pub fn take_stop(&self) -> Option<StopInfo> {
        self.lock().stop.take()
    }

    pub fn threads(&self) -> Vec<ThreadInfo> {
        let st = self.lock();
        st.order
            .iter()
            .map(|id| {
                let s = &st.threads[id];
                ThreadInfo { id: *id, done: s.done, waiting: s.waiting.clone(), switches_in: s.switches_in, last_entered: s.last_entered }
            })
            .collect()
    }

    /// Blocking calls since the last call that made progress.
    pub fn idle(&self) -> u64 {
        self.lock().idle
    }

    /// Threads that have not ended.
    pub fn live_threads(&self) -> u64 {
        self.lock().threads.values().filter(|t| !t.done).count() as u64
    }

    /// Note a call that made progress (anything but a blocking call).
    pub fn progress(&self) {
        self.lock().idle = 0;
    }

    /// Count a blocking call; `true` once every thread has been blocked for long enough.
    pub fn note_blocked(&self, what: String) -> bool {
        let mut st = self.lock();
        let cur = st.current;
        if let Some(s) = st.threads.get_mut(&cur) {
            s.waiting = Some(what);
        }
        st.idle += 1;
        st.idle > IDLE_LIMIT
    }

    pub fn clear_waiting(&self) {
        let mut st = self.lock();
        let cur = st.current;
        if let Some(s) = st.threads.get_mut(&cur) {
            s.waiting = None;
        }
    }

    /// Describe every live thread's wait, for a deadlock report.
    pub fn describe_waits(&self) -> String {
        let st = self.lock();
        st.order
            .iter()
            .filter(|id| !st.threads[id].done)
            .map(|id| format!("thread {id}: {}", st.threads[id].waiting.as_deref().unwrap_or("running")))
            .collect::<Vec<_>>()
            .join("; ")
    }

    /// Next live thread after `from` in round-robin order (may be `from` itself).
    fn next_after(st: &State, from: u32) -> Option<u32> {
        let pos = st.order.iter().position(|&t| t == from).unwrap_or(0);
        let n = st.order.len();
        (1..=n).map(|k| st.order[(pos + k) % n]).find(|t| !st.threads[t].done)
    }

    /// Pass the baton to `next` and block until it comes back to `me` (or a stop is
    /// raised elsewhere, which is re-raised here).
    fn hand_off_and_wait(&self, mut st: std::sync::MutexGuard<'_, State>, me: u32, next: u32, rt: &mut RuntimeCtx) {
        if let Some(s) = st.threads.get_mut(&me) {
            s.call_stack = std::mem::take(&mut rt.call_stack);
            s.last_entered = rt.last_entered;
        }
        st.current = next;
        st.switches += 1;
        if let Some(s) = st.threads.get_mut(&next) {
            s.switches_in += 1;
        }
        st.handed_at = super::profile::start();
        self.cv.notify_all();
        while st.current != me && st.payload.is_none() {
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        if st.current == me {
            super::profile::end(super::profile::Cat::ThreadWake, st.handed_at.take());
        }
        if let Some(p) = st.payload.take() {
            // Re-raise the other thread's stop here, with its backtrace.
            if let Some(info) = &st.stop {
                rt.call_stack = info.call_stack.clone();
                rt.last_entered = info.last_entered;
            }
            drop(st);
            std::panic::resume_unwind(p);
        }
        if let Some(s) = st.threads.get_mut(&me) {
            rt.call_stack = std::mem::take(&mut s.call_stack);
            rt.last_entered = s.last_entered;
        }
    }

    /// Let the other live threads run once around, then continue. `mem` is passed only so
    /// the compiler treats guest memory as possibly changed across the switch.
    pub fn yield_now(&self, rt: &mut RuntimeCtx, mem: &mut GuestMemory) {
        let _ = &mem;
        let st = self.lock();
        let me = st.current;
        match Self::next_after(&st, me) {
            Some(next) if next != me => self.hand_off_and_wait(st, me, next, rt),
            _ => {}
        }
    }

    /// The calling thread ends. A secondary thread's host thread then unwinds out; the main
    /// thread keeps the boot runner waiting until a stop is raised or every thread is done.
    pub fn exit_current(&self, rt: &mut RuntimeCtx) -> ! {
        let mut st = self.lock();
        let me = st.current;
        if let Some(s) = st.threads.get_mut(&me) {
            s.done = true;
            s.waiting = None;
        }
        match Self::next_after(&st, me) {
            Some(next) => {
                st.current = next;
                st.switches += 1;
                st.handed_at = super::profile::start();
                self.cv.notify_all();
            }
            None => {
                drop(st);
                std::panic::panic_any(Halt::Kernel("every guest thread has exited".into()));
            }
        }
        if me != MAIN_THREAD {
            drop(st);
            std::panic::panic_any(Halt::ThreadExit);
        }
        // Main thread: wait for a stop raised by another thread.
        while st.payload.is_none() {
            st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
        }
        let p = st.payload.take().unwrap();
        if let Some(info) = &st.stop {
            rt.call_stack = info.call_stack.clone();
            rt.last_entered = info.last_entered;
        }
        drop(st);
        std::panic::resume_unwind(p)
    }

    /// Start a host thread for guest thread `t`; it waits for the baton before running.
    pub fn spawn(self: &Arc<Self>, t: ThreadStart, rt: &mut RuntimeCtx, mem: &mut GuestMemory) {
        {
            let mut st = self.lock();
            st.order.push(t.id);
            st.threads.insert(t.id, Slot::default());
        }
        let shared = Shared { rt: rt as *mut RuntimeCtx, mem: mem as *mut GuestMemory };
        let sched = Arc::clone(self);
        std::thread::Builder::new()
            .name(format!("guest-thread-{}", t.id))
            .stack_size(512 << 20)
            .spawn(move || sched.thread_main(t, shared))
            .expect("spawn guest thread");
    }

    fn thread_main(&self, t: ThreadStart, shared: Shared) {
        {
            let mut st = self.lock();
            while st.current != t.id && st.payload.is_none() {
                st = self.cv.wait(st).unwrap_or_else(|e| e.into_inner());
            }
            if st.payload.is_some() {
                return;
            }
        }
        // SAFETY: this thread holds the baton (see `Shared`).
        let rt = unsafe { &mut *shared.rt };
        let mem = unsafe { &mut *shared.mem };
        rt.call_stack = Vec::new();
        let mut cpu = CpuState { tpidruro: t.tls, fpscr: t.fpscr, ..Default::default() };
        cpu.r[0] = t.arg;
        cpu.r[13] = t.stack_top;
        cpu.thumb = t.entry & 1 != 0;
        let entry = t.entry & !1;
        let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.call_vaddr(entry, &mut cpu, mem)));
        match r {
            Ok(()) => self.finish(t.id),
            Err(p) if matches!(p.downcast_ref::<Halt>(), Some(Halt::ThreadExit)) => {}
            Err(p) => {
                let mut st = self.lock();
                // A thread re-raising another's stop (taken from `payload` when it woke)
                // ends here too: keep the first thread's record, pass the payload on.
                if st.stop.is_none() {
                    st.stop = Some(StopInfo { thread: t.id, call_stack: rt.call_stack.clone(), last_entered: rt.last_entered, regs: Some(cpu.r) });
                }
                if st.payload.is_none() {
                    st.payload = Some(p);
                }
                self.cv.notify_all();
            }
        }
    }

    /// A thread's entry function returned: same as `svcExitThread`.
    fn finish(&self, id: u32) {
        let mut st = self.lock();
        if let Some(s) = st.threads.get_mut(&id) {
            s.done = true;
        }
        match Self::next_after(&st, id) {
            Some(next) => {
                st.current = next;
                st.switches += 1;
            }
            None => {
                st.stop = Some(StopInfo { thread: id, call_stack: Vec::new(), last_entered: 0, regs: None });
                st.payload = Some(Box::new(Halt::Kernel("every guest thread has exited".into())));
            }
        }
        self.cv.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finished_threads_report_exited() {
        let s = Sched::new();
        {
            let mut st = s.lock();
            st.order.push(2);
            st.threads.insert(2, Slot::default());
        }
        assert!(!s.has_exited(2));
        s.finish(2);
        assert!(s.has_exited(2));
        assert!(!s.has_exited(MAIN_THREAD));
        assert!(!s.has_exited(99), "unknown ids are not exited");
    }
}
