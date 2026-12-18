//! High-level emulation of the 3DS kernel (SVCs) and the system services a title talks to
//! during startup. Only what first boot needs: every call is logged with its name and raw
//! arguments, and anything not implemented is marked so the boot report can name the first
//! one. Unimplemented calls return success with zeroed outputs, which is what most callers
//! tolerate; blocking waits that nothing could ever satisfy stop the run instead.
//!
//! Guest threads created with `svcCreateThread` run under a cooperative round-robin
//! scheduler ([`sched`]): the running thread passes control on when it blocks in
//! `WaitSynchronization`, sleeps, or waits on an address arbiter.

pub mod display;
pub mod dsp;
pub mod dsp_codec;
#[cfg(feature = "pica-sw")]
pub mod gpu;
pub mod gsp;
pub mod hid;
pub mod profile;
pub mod romfs;
pub mod sched;
mod services;
pub mod y2r;

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use sched::{Sched, SchedAction, ThreadStart};

use crate::ro::{CroHelper, RoDiagnostics};
use crate::{CpuState, GuestMemory, Halt, ModuleFns, RuntimeCtx};

pub use services::{Session, Uds};

/// Result code returned for a wait that timed out.
pub const RESULT_TIMEOUT: u32 = 0x0940_1BFE;
pub const RESULT_NOT_FOUND: u32 = 0xC880_4478;
pub const RESULT_INVALID_HANDLE: u32 = 0xD8E0_07F7;
pub const RESULT_INVALID_ADDRESS: u32 = 0xE0E0_1BF5;
/// ARM11 system tick rate.
pub const ARM11_TICKS_PER_SEC: u64 = 268_111_856;

pub const TLS_BASE: u32 = 0x1FF8_2000;
pub const CONFIG_MEM: u32 = 0x1FF8_0000;
pub const SHARED_PAGE: u32 = 0x1FF8_1000;
pub const HEAP_BASE: u32 = 0x0800_0000;
/// Linear (FCRAM) heap for titles built for kernel 2.44 (system 8.0) or later.
pub const LINEAR_BASE: u32 = 0x3000_0000;
/// Linear heap for titles whose ExHeader asks for an older kernel.
pub const LINEAR_BASE_OLD: u32 = 0x1400_0000;
/// Physical address of FCRAM, which the linear heap maps.
pub const FCRAM_PADDR: u32 = 0x2000_0000;
/// FCRAM size the linear heap window covers (128 MiB, Old 3DS).
pub const FCRAM_SIZE: u32 = 0x0800_0000;
/// VRAM: physical 0x18000000, mapped into applications at 0x1F000000 (6 MiB).
pub const VRAM_PADDR: u32 = 0x1800_0000;
pub const VRAM_VADDR: u32 = 0x1F00_0000;
pub const VRAM_SIZE: u32 = 0x0060_0000;
/// DSP RAM (512 KiB): applications see it at the same virtual and physical address.
pub const DSP_RAM_ADDR: u32 = 0x1FF0_0000;
pub const DSP_RAM_SIZE: u32 = 0x0008_0000;
/// System ticks per VBlank (the LCDs refresh at ~59.83 Hz; 60 Hz is close enough for pacing).
pub const TICKS_PER_VBLANK: u64 = ARM11_TICKS_PER_SEC / 60;
/// System ticks per DSP audio frame: 160 samples at 32728 Hz (~4.89 ms).
pub const TICKS_PER_AUDIO_FRAME: u64 = ARM11_TICKS_PER_SEC * 160 / 32728;

/// Where the kernel puts the linear heap for a title, from the kernel version in its
/// ExHeader (`major << 8 | minor`): titles that ask for less than 2.44 keep the original
/// 0x14000000 mapping.
pub fn linear_base_for_kernel(version: u16) -> u32 {
    if version < 0x022C {
        LINEAR_BASE_OLD
    } else {
        LINEAR_BASE
    }
}
/// Backing store for kernel-allocated shared memory blocks (never visible to the guest
/// except through `svcMapMemoryBlock` aliases).
const KERNEL_BACKING: u32 = 0xE000_0000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CallStatus {
    /// Implemented (possibly minimally).
    Handled,
    /// Known call deliberately answered without doing the work (e.g. GPU commands).
    Stubbed,
    /// Not implemented; answered with success and zeroed outputs.
    Unimplemented,
}

#[derive(Debug, Clone)]
pub struct HleCall {
    pub seq: u64,
    pub kind: &'static str,
    pub name: String,
    pub args: Vec<u32>,
    pub status: CallStatus,
    pub result: u32,
    /// Most recently entered guest function when the call was made.
    pub caller: u32,
    pub note: String,
}

#[derive(Debug, Clone)]
pub enum KObj {
    Session(Session),
    Event { signaled: bool, oneshot: bool, name: String },
    Mutex { locked: bool },
    Semaphore { count: i32, max: i32 },
    Timer { signaled: bool, armed: bool, oneshot: bool },
    /// Shared memory: `backing` holds the frames; `addr` is where svcMapMemoryBlock puts it
    /// when the caller passes address 0 (0 = the block has no address of its own, e.g.
    /// one a title created itself, and must be given one).
    MemBlock { backing: u32, size: u32, addr: u32 },
    Thread { id: u32, entry: u32, arg: u32, stack_top: u32, priority: u32 },
    AddressArbiter,
    Process,
    ResourceLimit,
}

#[derive(Debug, Clone)]
pub struct LoadedModule {
    pub name: String,
    pub address: u32,
    pub size: u32,
    pub slot: Option<usize>,
    pub functions: usize,
    /// Unloaded again with `ldr:ro::UnloadCRO`.
    pub unloaded: bool,
}

/// Configuration for a boot run.
#[derive(Debug, Clone, Default)]
pub struct BootConfig {
    /// Extracted `romfs/` directory served as archive 3.
    pub romfs_dir: Option<PathBuf>,
    /// Maximum HLE calls kept in the detailed log (counts are always kept).
    pub log_limit: usize,
    /// The system shared font block (`eonrs_loader::sysfont::build_shared_font_block`),
    /// handed out by `APT:GetSharedFont`. `None` gives the title an empty font.
    pub shared_font: Option<Vec<u8>>,
    /// Kernel version the title's ExHeader asks for (`major << 8 | minor`); decides the
    /// linear heap base. `None` = a current kernel.
    pub kernel_version: Option<u16>,
    /// Print every GX command as the GSP runs it (`eonrs-boot --trace-gx`).
    pub trace_gx: bool,
    /// Print every HLE call as it is made (`eonrs-boot --trace-hle`).
    pub trace_hle: bool,
    /// Software renderer probe: print this many fully clipped triangles (`--probe-clipped N`).
    pub probe_clipped: u32,
    /// Software renderer threads (`--render-threads N`; 0 = one per logical CPU).
    pub render_threads: usize,
    /// Shade on the GPU instead of in software (`--gpu`, feature `gpu`): `eonrs-gpu`
    /// replaces software shading and keeps render targets on the GPU. If no GPU device
    /// can be opened the software renderer stays (see `Os::renderer_note`).
    pub gpu: bool,
    /// With `gpu`: write render targets back at every `RENDERBUFFER_FLUSH` too
    /// (`--gpu-sync-flush`), not only before GX commands and texture reads touch them.
    pub gpu_sync_flush: bool,
    /// Print where the emulation thread's time goes every N VBlanks
    /// (`--profile-frames N`, 0 = off); see [`profile`].
    pub profile_every: u32,
    /// Software renderer trace: print every draw's setup inside the trace window
    /// (`--trace-draws`).
    pub trace_draws: bool,
    /// Skip draws and frame dumps before this VBlank (`--render-from-vblank N`, testing
    /// aid; 0 = render everything).
    pub render_from_vblank: u64,
    /// End the run once this VBlank is done (`--stop-at-vblank N`, for replays; 0 = never).
    pub stop_at_vblank: u64,
    /// With `trace_hle`/`trace_calls`: print only from this VBlank on
    /// (`--trace-from-vblank`) and before `trace_until_vblank` (0 = no end).
    pub trace_from_vblank: u64,
    pub trace_until_vblank: u64,
    /// Scripted HID input (`eonrs-boot --input-script`, testing only). Empty = no buttons.
    pub input_script: Vec<hid::InputEvent>,
    /// Write presented frames as PNGs (`eonrs-boot --dump-frames`).
    pub frame_dump: Option<display::FrameDump>,
    /// Keep every change of the HID state (`eonrs-boot --input-record`).
    pub record_input: bool,
    /// `--input-follow FILE`: script lines appended to FILE during the run are applied.
    pub input_follow: Option<std::path::PathBuf>,
}

/// A live front end (`eonrs-boot --window`), called once per VBlank on the emulation
/// thread before the HID update. It gets the newly presented frame (top screen over the
/// bottom one, 400x480 RGBA, as [`display::compose`] lays it out; `None` when nothing new
/// was presented) and returns the input it holds. Pacing to real time is its business.
pub trait Live: Send {
    fn vblank(&mut self, vblank: u64, frame: Option<Vec<u8>>) -> LiveInput;
    /// Called once per DSP audio frame (160 stereo `i16` samples at 32,728 Hz).
    fn audio(&mut self, _samples: &[[i16; 2]]) {}
}

/// What a [`Live`] front end hands back each VBlank.
#[derive(Debug, Clone, Copy, Default)]
pub struct LiveInput {
    pub state: hid::InputState,
    /// The user closed the window: stop the run.
    pub quit: bool,
}

/// The HLE operating system state for one process.
pub struct Os {
    /// Live front end (`eonrs-boot --window`); `None` in batch runs.
    pub live: Option<Box<dyn Live>>,
    pub handles: BTreeMap<u32, KObj>,
    next_handle: u32,
    pub log: Vec<HleCall>,
    pub log_limit: usize,
    pub seq: u64,
    pub first_unimplemented: Option<HleCall>,
    pub unimplemented_counts: BTreeMap<String, u64>,
    pub heap_end: u32,
    pub linear_next: u32,
    /// Start of the linear heap for this title (see [`linear_base_for_kernel`]).
    pub linear_base: u32,
    kernel_next: u32,
    pub romfs: romfs::RomFsImage,
    pub romfs_files: usize,
    /// Unrelocated shared font block from the config, and the handle once handed out.
    pub shared_font: Option<Vec<u8>>,
    pub shared_font_handle: Option<u32>,
    pub save: BTreeMap<String, Vec<u8>>,
    pub save_secure_values: BTreeMap<u32, u64>,
    pub save_directories: std::collections::BTreeSet<String>,
    pub save_formatted: bool,
    /// The title's extdata exists (`CreateExtSaveData`); its files live in `save` under
    /// `ext:` keys.
    pub ext_save_created: bool,
    /// `GetFormatInfo` answers (total size, directories, files, duplicate data) for the
    /// save data and the extdata, as formatted / created.
    pub save_format: [u32; 4],
    pub ext_format: [u32; 4],
    pub crs: Option<CroHelper>,
    pub ro_diag: RoDiagnostics,
    pub loaded_modules: Vec<LoadedModule>,
    pub modules: &'static [ModuleFns],
    pub tick: u64,
    /// VBlank interrupts delivered to the GSP interrupt event.
    pub vblanks: u64,
    /// GSP interrupts delivered, by id (PSC0, PSC1, PDC0, PDC1, PPF, P3D, DMA).
    pub gsp_interrupts: [u64; 7],
    pub gsp: Option<(u32, u32)>, // (interrupt event handle, shared memory backing)
    /// GX commands run, by id (DMA, command list, fill, display transfer, texture copy,
    /// cache flush, other).
    pub gx_commands: [u64; 7],
    pub trace_gx: bool,
    pub trace_hle: bool,
    pub trace_from_vblank: u64,
    pub trace_until_vblank: u64,
    /// `--probe-clipped N`: armed on the renderer at `trace_from_vblank`.
    pub probe_clipped: u32,
    /// `--trace-draws`: the renderer prints each draw inside the trace window.
    pub trace_draws: bool,
    /// `--render-from-vblank N`: draws before VBlank N are skipped and no frame is
    /// dumped before it.
    pub render_from_vblank: u64,
    /// `--stop-at-vblank N`: halt after VBlank N (0 = never).
    pub stop_at_vblank: u64,
    /// System tick of the next VBlank and the next DSP audio frame.
    pub next_vblank: u64,
    pub next_audio_frame: u64,
    /// `dsp::DSP` service state.
    pub dsp: dsp::Dsp,
    pub debug_output: Vec<String>,
    next_thread_id: u32,
    /// Guest thread scheduler (shared with the host threads running secondary threads).
    pub sched: Arc<Sched>,
    /// Scheduler request from the SVC being handled, performed by `RuntimeCtx::hle_svc`.
    pub pending: Option<SchedAction>,
    /// How many times the current SVC has been retried after blocking.
    pub attempt: u32,
    /// Wake-up tick of each thread in a timed wait (`SleepThread`, a wait with a timeout).
    deadlines: BTreeMap<u32, u64>,
    /// `hid:USER` shared memory and input.
    pub hid: hid::Hid,
    /// `nwm::UDS` local wireless state (a console with no players nearby).
    pub uds: services::Uds,
    /// `y2r:u` YUV-to-RGB converter state.
    pub y2r: y2r::Y2r,
    /// What the LCDs scan out, and frame dumping.
    pub display: display::Display,
    /// GPU registers written through `GSP::WriteHWRegs(WithMask)` (offset from 0x1EB00000).
    pub gpu_regs: BTreeMap<u32, u32>,
    /// Guest memory unmaps done by the HLE (free, failed CRO load, CRO unload). `--compare`
    /// skips calls during which this changes: its write journal cannot undo an unmap.
    pub unmaps: u64,
    /// The software PICA200 renderer (feature `pica-sw`), with the GPU renderer as its
    /// batch sink when `BootConfig::gpu` is set.
    #[cfg(feature = "pica-sw")]
    pub pica: Box<eonrs_pica::Pica>,
    /// Which renderer shades, or why the requested one is not in use.
    pub renderer_note: String,
    /// `--profile-frames N`: the period and the totals at the start of it.
    profile: Option<ProfilePeriod>,
}

struct ProfilePeriod {
    every: u64,
    from_vblank: u64,
    at: std::time::Instant,
    probes: profile::Snapshot,
    /// Renderer stage totals at the start: vertex, geometry, raster, shade, GPU wait, vertex load.
    stages: [std::time::Duration; 12],
}

/// Physical address to the title's virtual address, given its linear heap base.
pub fn phys_to_virt(linear_base: u32, paddr: u32) -> Option<u32> {
    if (FCRAM_PADDR..FCRAM_PADDR + FCRAM_SIZE).contains(&paddr) {
        return Some(paddr - FCRAM_PADDR + linear_base);
    }
    if (VRAM_PADDR..VRAM_PADDR + VRAM_SIZE).contains(&paddr) {
        return Some(paddr - VRAM_PADDR + VRAM_VADDR);
    }
    if (DSP_RAM_ADDR..DSP_RAM_ADDR + DSP_RAM_SIZE).contains(&paddr) {
        return Some(paddr);
    }
    None
}

impl Os {
    pub fn new(cfg: &BootConfig, modules: &'static [ModuleFns]) -> Self {
        let romfs = match &cfg.romfs_dir {
            Some(dir) => romfs::RomFsImage::build(dir).unwrap_or_default(),
            None => romfs::RomFsImage::default(),
        };
        let romfs_files = romfs.file_count();
        let mut os = Self {
            handles: BTreeMap::new(),
            next_handle: 0x0001_0000,
            log: Vec::new(),
            log_limit: if cfg.log_limit == 0 { 100_000 } else { cfg.log_limit },
            seq: 0,
            first_unimplemented: None,
            unimplemented_counts: BTreeMap::new(),
            heap_end: HEAP_BASE,
            linear_next: cfg.kernel_version.map_or(LINEAR_BASE, linear_base_for_kernel),
            linear_base: cfg.kernel_version.map_or(LINEAR_BASE, linear_base_for_kernel),
            kernel_next: KERNEL_BACKING,
            romfs,
            romfs_files,
            shared_font: cfg.shared_font.clone(),
            shared_font_handle: None,
            save: BTreeMap::new(),
            save_secure_values: BTreeMap::new(),
            save_directories: Default::default(),
            save_formatted: false,
            ext_save_created: false,
            save_format: [0; 4],
            ext_format: [0; 4],
            crs: None,
            ro_diag: RoDiagnostics::default(),
            loaded_modules: Vec::new(),
            modules,
            tick: 0,
            vblanks: 0,
            gsp_interrupts: [0; 7],
            gsp: None,
            gx_commands: [0; 7],
            trace_gx: cfg.trace_gx,
            trace_hle: cfg.trace_hle,
            trace_from_vblank: cfg.trace_from_vblank,
            trace_until_vblank: cfg.trace_until_vblank,
            next_vblank: TICKS_PER_VBLANK,
            next_audio_frame: TICKS_PER_AUDIO_FRAME,
            dsp: dsp::Dsp::default(),
            debug_output: Vec::new(),
            next_thread_id: 2,
            sched: Sched::new(),
            pending: None,
            attempt: 0,
            deadlines: BTreeMap::new(),
            hid: {
                let mut h = hid::Hid::new(cfg.input_script.clone(), cfg.record_input);
                h.follow = cfg.input_follow.clone().map(hid::Follow::new);
                h
            },
            uds: services::Uds::default(),
            y2r: y2r::Y2r::default(),
            live: None,
            display: display::Display { dump: cfg.frame_dump.clone(), ..Default::default() },
            gpu_regs: BTreeMap::new(),
            unmaps: 0,
            #[cfg(feature = "pica-sw")]
            pica: {
                let mut pica = Box::<eonrs_pica::Pica>::default();
                pica.profile_lists = cfg.profile_every > 0;
                pica.vs.probe_uniforms = cfg.probe_clipped > 0;
                if cfg.render_threads > 0 {
                    pica.threads = cfg.render_threads;
                }
                pica
            },
            renderer_note: String::new(),
            profile: None,
            probe_clipped: cfg.probe_clipped,
            trace_draws: cfg.trace_draws,
            render_from_vblank: cfg.render_from_vblank,
            stop_at_vblank: cfg.stop_at_vblank,
        };
        #[cfg(feature = "pica-sw")]
        os.init_renderer(cfg);
        if cfg.profile_every > 0 {
            profile::enable();
            os.profile = Some(ProfilePeriod {
                every: u64::from(cfg.profile_every),
                from_vblank: 0,
                at: std::time::Instant::now(),
                probes: profile::Snapshot::now(),
                stages: os.stage_totals(),
            });
        }
        #[cfg(not(feature = "pica-sw"))]
        {
            os.renderer_note = if cfg.gpu { "none (GPU requested but this build has no renderer)" } else { "none (build without `pica-sw`)" }.into();
        }
        os
    }

    pub fn new_handle(&mut self, obj: KObj) -> u32 {
        let h = self.next_handle;
        self.next_handle += 1;
        self.handles.insert(h, obj);
        h
    }

    /// Allocate kernel-owned backing pages (for shared memory a service hands out).
    pub fn alloc_backing(&mut self, mem: &mut GuestMemory, size: u32) -> u32 {
        let size = (size + 0xFFF) & !0xFFF;
        let addr = self.kernel_next;
        self.kernel_next += size + 0x1000;
        mem.pages().map_new(addr, size);
        addr
    }

    /// Inside the `--trace-from-vblank`/`--trace-until-vblank` window.
    pub fn trace_window(&self) -> bool {
        self.vblanks >= self.trace_from_vblank && (self.trace_until_vblank == 0 || self.vblanks < self.trace_until_vblank)
    }

    pub fn record(&mut self, kind: &'static str, name: String, args: Vec<u32>, status: CallStatus, result: u32, caller: u32, note: String) {
        self.seq += 1;
        let call = HleCall { seq: self.seq, kind, name, args, status, result, caller, note };
        if self.trace_hle && self.trace_window() {
            eprintln!("hle v{} #{} t{} {} [{:?}] -> 0x{:08X} caller 0x{:08X} args {:08X?} {}", self.vblanks, call.seq, self.sched.current(), call.name, call.status, call.result, call.caller, call.args, call.note);
        }
        if status == CallStatus::Unimplemented {
            *self.unimplemented_counts.entry(call.name.clone()).or_default() += 1;
            if self.first_unimplemented.is_none() {
                self.first_unimplemented = Some(call.clone());
            }
        }
        if self.log.len() < self.log_limit {
            self.log.push(call);
        }
    }

    fn halt(&self, why: String) -> ! {
        std::panic::panic_any(Halt::Kernel(why))
    }

    // ---- address translation ---------------------------------------------------------

    /// Physical address of a process virtual address, as the kernel (`svcConvertVaToPa`)
    /// and the GSP/DSP sysmodules compute it: the linear heap window maps FCRAM at
    /// `linear_base` (so `paddr = vaddr + GetProcessInfo(20)`), VRAM is at 0x1F000000 and
    /// DSP RAM is identity mapped.
    pub fn vaddr_to_paddr(&self, vaddr: u32) -> Option<u32> {
        if (self.linear_base..self.linear_base + FCRAM_SIZE).contains(&vaddr) {
            return Some(vaddr - self.linear_base + FCRAM_PADDR);
        }
        if (VRAM_VADDR..VRAM_VADDR + VRAM_SIZE).contains(&vaddr) {
            return Some(vaddr - VRAM_VADDR + VRAM_PADDR);
        }
        if (DSP_RAM_ADDR..DSP_RAM_ADDR + DSP_RAM_SIZE).contains(&vaddr) {
            return Some(vaddr);
        }
        None
    }

    /// Inverse of [`Os::vaddr_to_paddr`].
    pub fn paddr_to_vaddr(&self, paddr: u32) -> Option<u32> {
        phys_to_virt(self.linear_base, paddr)
    }

    // ---- hardware time -----------------------------------------------------------------

    /// Deliver the periodic hardware events whose time has come: VBlank (GSP PDC0/PDC1
    /// interrupts, 60 Hz) and DSP audio frames (one every 160 samples, ~4.9 ms). Time is
    /// the emulated system tick; a long jump delivers a few events and then resynchronises,
    /// as interrupts that pile up while nobody waits collapse into one signalled event.
    pub fn run_hardware(&mut self, mem: &mut GuestMemory) {
        if self.tick >= self.next_vblank {
            let behind = (self.tick - self.next_vblank) / TICKS_PER_VBLANK;
            if behind > 4 {
                self.next_vblank += (behind - 1) * TICKS_PER_VBLANK;
            }
            while self.tick >= self.next_vblank {
                if self.gsp.is_some() {
                    self.vblanks += 1;
                    if self.vblanks == self.trace_from_vblank {
                        // `--watch-mem` with `--trace-from-vblank`: log from the window's
                        // start, so writes during boot do not fill the log.
                        let pages = mem.pages();
                        pages.watch_log.clear();
                        pages.watch_hits = 0;
                    }
                    #[cfg(feature = "pica-sw")]
                    if self.vblanks == self.trace_from_vblank.max(1) {
                        self.pica.probe_clipped = self.probe_clipped;
                    }
                    #[cfg(feature = "pica-sw")]
                    {
                        self.pica.trace_draws = self.trace_draws && self.trace_window();
                        self.pica.skip_draws = self.vblanks < self.render_from_vblank;
                        if self.pica.trace_draws {
                            eprintln!("pica vblank {}", self.vblanks);
                        }
                    }
                    self.gsp_interrupt(mem, gsp::irq::PDC0);
                    self.gsp_interrupt(mem, gsp::irq::PDC1);
                    let live = self.live_vblank(mem);
                    self.hid_update(mem, live);
                    self.display_vblank(mem);
                    self.profile_vblank();
                    if self.stop_at_vblank != 0 && self.vblanks >= self.stop_at_vblank {
                        self.halt(format!("reached --stop-at-vblank {}", self.stop_at_vblank));
                    }
                }
                self.next_vblank += TICKS_PER_VBLANK;
            }
        }
        if self.tick >= self.next_audio_frame {
            let behind = (self.tick - self.next_audio_frame) / TICKS_PER_AUDIO_FRAME;
            if behind > 4 {
                self.next_audio_frame += (behind - 1) * TICKS_PER_AUDIO_FRAME;
            }
            while self.tick >= self.next_audio_frame {
                let t = profile::start();
                self.dsp_audio_frame(mem);
                profile::end(profile::Cat::Dsp, t);
                self.next_audio_frame += TICKS_PER_AUDIO_FRAME;
            }
        }
    }

    /// Which periodic hardware source signals `h`, if any.
    fn hardware_source(&self, h: u32) -> Option<u64> {
        if self.gsp.is_some_and(|(ev, _)| ev == h) {
            return Some(self.next_vblank);
        }
        if self.dsp.signals(h) {
            return self.dsp.running.then_some(self.next_audio_frame);
        }
        None
    }

    // ---- synchronisation ----------------------------------------------------------

    /// Try to acquire `h` without blocking. Advances simulated time for objects that only
    /// the (absent) hardware would signal: armed timers fire and the GSP interrupt event
    /// receives a VBlank pair.
    fn try_acquire(&mut self, mem: &mut GuestMemory, h: u32) -> bool {
        let pending = matches!(self.handles.get(&h), Some(KObj::Event { signaled: true, .. }));
        if !pending {
            if let Some(at) = self.hardware_source(h) {
                // An event only hardware signals (VBlank, DSP audio frame): the waiter gets
                // the next one after every other runnable thread has had a turn (otherwise
                // an interrupt thread spins and starves the rest); then emulated time moves
                // on to it. Interrupts already queued (command completions) are taken at once.
                if self.attempt == 0 && self.sched.others_runnable() {
                    return false;
                }
                self.tick = self.tick.max(at);
                self.run_hardware(mem);
            }
        }
        match self.handles.get_mut(&h) {
            Some(KObj::Event { signaled, oneshot, .. }) => {
                if *signaled {
                    if *oneshot {
                        *signaled = false;
                    }
                    true
                } else {
                    false
                }
            }
            Some(KObj::Semaphore { count, .. }) => {
                if *count > 0 {
                    *count -= 1;
                    true
                } else {
                    false
                }
            }
            Some(KObj::Mutex { locked }) => {
                // Single running thread: a recursive lock is fine.
                *locked = true;
                true
            }
            // A thread object is signalled once its thread has ended, and stays signalled
            // (waiting never consumes it): this is how callers join a worker thread.
            Some(KObj::Thread { id, .. }) => self.sched.has_exited(*id),
            Some(KObj::Timer { signaled, armed, oneshot }) => {
                if *signaled || *armed {
                    *signaled = !*oneshot;
                    if *oneshot {
                        *armed = false;
                    }
                    true
                } else {
                    false
                }
            }
            _ => false,
        }
    }

    fn describe(&self, h: u32) -> String {
        match self.handles.get(&h) {
            Some(KObj::Event { name, .. }) => format!("0x{h:X}=event({name})"),
            Some(KObj::Session(s)) => format!("0x{h:X}=session({})", s.label()),
            Some(KObj::Thread { id, entry, .. }) => format!("0x{h:X}=thread(id {id}, entry 0x{entry:08X})"),
            Some(o) => format!("0x{h:X}={}", format!("{o:?}").split([' ', '{']).next().unwrap_or("?")),
            None => format!("0x{h:X}=invalid"),
        }
    }

    /// Try to satisfy a wait. `None` means the caller blocks: `pending` is set to retry the
    /// call after the other threads have run.
    fn wait(&mut self, mem: &mut GuestMemory, handles: &[u32], wait_all: bool, timeout_ns: i64) -> Option<(u32, u32)> {
        if wait_all {
            if handles.iter().all(|&h| self.is_ready(h)) {
                for &h in handles {
                    self.try_acquire(mem, h);
                }
                self.sched.clear_waiting();
                return Some((0, 0));
            }
        } else {
            for (i, &h) in handles.iter().enumerate() {
                if self.try_acquire(mem, h) {
                    self.sched.clear_waiting();
                    return Some((0, i as u32));
                }
            }
        }
        let objs: Vec<String> = handles.iter().map(|&h| self.describe(h)).collect();
        let what = format!("WaitSynchronization([{}], wait_all={wait_all}, timeout {timeout_ns} ns)", objs.join(", "));
        self.block(what, timeout_ns)
    }

    /// A timed wait of `ns` from the current thread's first attempt: true once it is due.
    /// Emulated time moves while the other threads run (their VBlank and DSP waits advance
    /// it); when no other thread can move (none runnable, or a whole round of blocked
    /// calls since the last progress) time skips to the deadline, as an idle CPU would.
    /// The sleeping thread never pushes the clock past what the others see.
    fn timed_wait_due(&mut self, ns: u64) -> bool {
        let me = self.sched.current();
        if self.attempt == 0 {
            self.deadlines.insert(me, self.tick.saturating_add(ns.saturating_mul(268) / 1000));
        }
        let due = self.deadlines.get(&me).copied().unwrap_or(self.tick);
        let stalled = !self.sched.others_runnable() || (self.attempt > 0 && self.sched.idle() > self.sched.live_threads());
        if self.tick < due && !stalled {
            return false;
        }
        self.tick = self.tick.max(due);
        self.deadlines.remove(&me);
        true
    }

    /// Common blocking policy for waits and arbiters: a finite timeout waits until its
    /// deadline ([`Os::timed_wait_due`]) and then times out; an infinite wait retries until
    /// satisfied and stops the run once every thread has been blocked for a long time.
    fn block(&mut self, what: String, timeout_ns: i64) -> Option<(u32, u32)> {
        let others = self.sched.others_runnable();
        let stuck = self.sched.note_blocked(what.clone());
        if stuck {
            self.halt(format!("every guest thread is blocked: {}", self.sched.describe_waits()));
        }
        if timeout_ns >= 0 {
            if timeout_ns > 0 && !self.timed_wait_due(timeout_ns as u64) {
                self.pending = Some(SchedAction::Retry);
                return None;
            }
            // A zero timeout is a poll: the kernel answers at once and does not
            // reschedule. Yielding here let lower-priority threads (file loaders) run in
            // the middle of the caller's work, so a title saw "busy" from one poll and
            // "done" from the next with nothing in between (ORAS skipped a file load
            // that way and crashed entering the player's house).
            self.sched.clear_waiting();
            return Some((RESULT_TIMEOUT, 0));
        }
        if !others {
            let threads = self.sched.threads().iter().map(|t| format!("{}{}", t.id, if t.done { " (exited)" } else { "" })).collect::<Vec<_>>().join(", ");
            self.halt(format!("thread {} blocks forever on {what}; no other thread can run (threads: {threads})", self.sched.current()));
        }
        self.pending = Some(SchedAction::Retry);
        None
    }

    fn is_ready(&self, h: u32) -> bool {
        match self.handles.get(&h) {
            Some(KObj::Event { signaled, .. }) => *signaled,
            Some(KObj::Semaphore { count, .. }) => *count > 0,
            Some(KObj::Mutex { .. }) => true,
            Some(KObj::Timer { signaled, armed, .. }) => *signaled || *armed,
            Some(KObj::Thread { id, .. }) => self.sched.has_exited(*id),
            _ => false,
        }
    }

    // ---- SVC dispatch ---------------------------------------------------------------

    pub fn svc(&mut self, imm: u32, cpu: &mut CpuState, mem: &mut GuestMemory, rt: &mut RuntimeCtx) {
        if !matches!(imm, 0x0A | 0x22 | 0x24 | 0x25 | 0x28) {
            self.sched.progress();
        }
        self.run_hardware(mem);
        let caller = rt.last_entered;
        let args = cpu.r[0..6].to_vec();
        let mut status = CallStatus::Handled;
        let mut note = String::new();
        let r = &mut cpu.r;
        let name: &str = match imm {
            0x01 => {
                let (op, addr0, addr1, size) = (r[0], r[1], r[2], r[3]);
                let size = (size + 0xFFF) & !0xFFF;
                match op & 0xFF {
                    3 => {
                        let addr = if op & 0x10000 != 0 {
                            let a = if addr0 == 0 { self.linear_next } else { addr0 };
                            self.linear_next = self.linear_next.max(a + size);
                            a
                        } else {
                            let a = if addr0 == 0 { self.heap_end } else { addr0 };
                            self.heap_end = self.heap_end.max(a + size);
                            a
                        };
                        mem.pages().map_new(addr, size);
                        note = format!("commit 0x{addr:08X}+0x{size:X}");
                        r[0] = 0;
                        r[1] = addr;
                    }
                    1 => {
                        mem.pages().unmap(addr0, size);
                        self.unmaps += 1;
                        note = format!("free 0x{addr0:08X}+0x{size:X}");
                        r[0] = 0;
                        r[1] = addr0;
                    }
                    6 => {
                        note = format!("protect 0x{addr0:08X}+0x{size:X} perm {}", r[4]);
                        r[0] = 0;
                    }
                    4 => {
                        // MEMOP_MAP: mirror [addr1, +size) at addr0; both share the pages
                        // (3dbrew "SVC" ControlMemory). Titles use it to place thread stacks
                        // in the 0x0E000000 region. The source keeps its permissions; the
                        // title re-protects it itself (op 6).
                        let p = mem.pages();
                        if addr0 & 0xFFF != 0 || addr1 & 0xFFF != 0 || !p.is_range_free(addr0, size) || !p.alias(addr0, addr1, size) {
                            note = format!("map 0x{addr1:08X} -> 0x{addr0:08X}+0x{size:X}: source unmapped or destination in use");
                            status = CallStatus::Unimplemented;
                            r[0] = RESULT_INVALID_ADDRESS;
                        } else {
                            note = format!("map 0x{addr1:08X} -> 0x{addr0:08X}+0x{size:X}");
                            r[0] = 0;
                            r[1] = addr0;
                        }
                    }
                    5 => {
                        // MEMOP_UNMAP: remove a mirror made by MEMOP_MAP.
                        let p = mem.pages();
                        if p.shares_frames(addr0, addr1, size) {
                            p.unmap(addr0, size);
                            self.unmaps += 1;
                            note = format!("unmap mirror 0x{addr0:08X}+0x{size:X} of 0x{addr1:08X}");
                            r[0] = 0;
                        } else {
                            note = format!("unmap 0x{addr0:08X}+0x{size:X}: not a mirror of 0x{addr1:08X}");
                            status = CallStatus::Unimplemented;
                            r[0] = RESULT_INVALID_ADDRESS;
                        }
                    }
                    o => {
                        note = format!("op {o} 0x{addr0:08X}+0x{size:X}");
                        status = CallStatus::Unimplemented;
                        r[0] = 0;
                    }
                }
                "ControlMemory"
            }
            0x02 => {
                let addr = r[2] & !0xFFF;
                let p = mem.pages();
                let mapped = p.is_mapped(addr);
                let mut lo = addr;
                let mut hi = addr;
                while lo >= 0x1000 && p.is_mapped(lo - 0x1000) == mapped {
                    lo -= 0x1000;
                }
                while hi < 0xFFFF_F000 && p.is_mapped(hi + 0x1000) == mapped {
                    hi += 0x1000;
                }
                r[0] = 0;
                r[1] = lo;
                r[2] = hi + 0x1000 - lo;
                r[3] = if mapped { 3 } else { 0 };
                r[4] = if mapped { 9 } else { 0 };
                r[5] = 0;
                note = format!("0x{:08X} -> 0x{lo:08X}+0x{:X} {}", args[2], r[2], if mapped { "mapped" } else { "free" });
                "QueryMemory"
            }
            0x03 => {
                self.record("svc", "ExitProcess".into(), args, status, 0, caller, note);
                self.halt("guest called svcExitProcess".into());
            }
            0x08 => {
                let id = self.next_thread_id;
                self.next_thread_id += 1;
                let (prio, entry, arg, stack_top) = (r[0], r[1], r[2], r[3]);
                let h = self.new_handle(KObj::Thread { id, entry, arg, stack_top, priority: prio });
                // 0x200 bytes of TLS per thread after the main thread's.
                let tls = TLS_BASE + 0x200 * (id - 1);
                if !mem.pages().is_mapped(tls & !0xFFF) {
                    mem.pages().map_new(tls & !0xFFF, 0x1000);
                }
                self.pending = Some(SchedAction::Spawn(ThreadStart { id, entry, arg, stack_top, tls, fpscr: cpu.fpscr }));
                note = format!("thread {id} entry 0x{entry:08X} arg 0x{arg:08X} tls 0x{tls:08X}");
                r[0] = 0;
                r[1] = h;
                "CreateThread"
            }
            0x09 => {
                note = format!("thread {}", self.sched.current());
                self.record("svc", "ExitThread".into(), args, status, 0, caller, note);
                self.pending = Some(SchedAction::Exit);
                return;
            }
            0x0A => {
                // The thread sleeps until its deadline while the others run; see
                // `timed_wait_due`. A zero (or negative) sleep is a yield.
                let ns = ((u64::from(r[1]) << 32) | u64::from(r[0])) as i64;
                if self.sched.note_blocked(format!("SleepThread({ns} ns)")) {
                    self.halt(format!("every guest thread is blocked: {}", self.sched.describe_waits()));
                }
                if ns > 0 && !self.timed_wait_due(ns as u64) {
                    if self.attempt == 0 {
                        self.record("svc", "SleepThread".into(), args, status, 0, caller, note);
                    }
                    self.pending = Some(SchedAction::Retry);
                    return;
                }
                self.sched.clear_waiting();
                if ns <= 0 && self.sched.others_runnable() {
                    self.pending = Some(SchedAction::Yield);
                }
                "SleepThread"
            }
            0x0B => {
                r[0] = 0;
                r[1] = 0x30;
                "GetThreadPriority"
            }
            0x0C => {
                r[0] = 0;
                "SetThreadPriority"
            }
            0x13 => {
                let h = self.new_handle(KObj::Mutex { locked: r[1] != 0 });
                r[0] = 0;
                r[1] = h;
                "CreateMutex"
            }
            0x14 => {
                if let Some(KObj::Mutex { locked }) = self.handles.get_mut(&r[0]) {
                    *locked = false;
                }
                r[0] = 0;
                "ReleaseMutex"
            }
            0x15 => {
                let h = self.new_handle(KObj::Semaphore { count: r[1] as i32, max: r[2] as i32 });
                r[0] = 0;
                r[1] = h;
                "CreateSemaphore"
            }
            0x16 => {
                let (h, n) = (r[1], r[2] as i32);
                let prev = match self.handles.get_mut(&h) {
                    Some(KObj::Semaphore { count, max }) => {
                        let p = *count;
                        *count = (*count + n).min(*max);
                        p
                    }
                    _ => 0,
                };
                r[0] = 0;
                r[1] = prev as u32;
                "ReleaseSemaphore"
            }
            0x17 => {
                let h = self.new_handle(KObj::Event { signaled: false, oneshot: r[1] == 0, name: "user".into() });
                r[0] = 0;
                r[1] = h;
                "CreateEvent"
            }
            0x18 => {
                if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&r[0]) {
                    *signaled = true;
                }
                r[0] = 0;
                "SignalEvent"
            }
            0x19 => {
                if let Some(KObj::Event { signaled, .. }) = self.handles.get_mut(&r[0]) {
                    *signaled = false;
                }
                r[0] = 0;
                "ClearEvent"
            }
            0x1A => {
                let h = self.new_handle(KObj::Timer { signaled: false, armed: false, oneshot: r[1] == 0 });
                r[0] = 0;
                r[1] = h;
                "CreateTimer"
            }
            0x1B => {
                if let Some(KObj::Timer { armed, .. }) = self.handles.get_mut(&r[0]) {
                    *armed = true;
                }
                r[0] = 0;
                "SetTimer"
            }
            0x1C | 0x1D => {
                if let Some(KObj::Timer { armed, signaled, .. }) = self.handles.get_mut(&r[0]) {
                    if imm == 0x1C {
                        *armed = false;
                    } else {
                        *signaled = false;
                    }
                }
                r[0] = 0;
                if imm == 0x1C { "CancelTimer" } else { "ClearTimer" }
            }
            0x1E => {
                let (addr, size) = (r[1], r[2]);
                let backing = if addr == 0 { self.alloc_backing(mem, size) } else { addr };
                let h = self.new_handle(KObj::MemBlock { backing, size, addr });
                r[0] = 0;
                r[1] = h;
                "CreateMemoryBlock"
            }
            0x1F => {
                let (h, requested) = (r[0], r[1]);
                match self.handles.get(&h) {
                    Some(&KObj::MemBlock { backing, size, addr: own }) => {
                        // Address 0 maps the block at its own address (system blocks such as
                        // the shared font); a block without one cannot be mapped that way.
                        let addr = if requested == 0 { own } else { requested };
                        let pages = mem.pages();
                        r[0] = if addr == 0 || addr & 0xFFF != 0 {
                            note = format!("0x{requested:08X}: no address to map the block at");
                            RESULT_INVALID_ADDRESS
                        } else if addr == backing || pages.shares_frames(addr, backing, size) {
                            note = format!("0x{addr:08X} size 0x{size:X} (already mapped)");
                            0
                        } else if !pages.is_range_free(addr, size) {
                            // Never replace live pages (code, heap, another block).
                            note = format!("0x{addr:08X} size 0x{size:X}: range already in use");
                            RESULT_INVALID_ADDRESS
                        } else if pages.alias(addr, backing, size) {
                            note = format!("0x{addr:08X} size 0x{size:X}");
                            0
                        } else {
                            status = CallStatus::Unimplemented;
                            note = "backing not mapped".into();
                            0
                        };
                    }
                    _ => {
                        r[0] = RESULT_INVALID_HANDLE;
                    }
                }
                "MapMemoryBlock"
            }
            0x20 => {
                r[0] = 0;
                "UnmapMemoryBlock"
            }
            0x21 => {
                let h = self.new_handle(KObj::AddressArbiter);
                r[0] = 0;
                r[1] = h;
                "CreateAddressArbiter"
            }
            0x22 => {
                let (addr, ty, value) = (r[1], r[2], r[3] as i32);
                let cur = mem.read_u32(addr) as i32;
                // A woken waiter re-checks its condition (libctru/SDK locks loop), so a retry
                // after the other threads ran returns as a (possibly spurious) wake-up.
                let retried = self.attempt > 0;
                match ty {
                    0 => {
                        self.sched.progress();
                        r[0] = 0;
                    }
                    1 | 2 if retried => {
                        self.sched.clear_waiting();
                        r[0] = 0;
                    }
                    1 | 2 => {
                        if cur < value {
                            if ty == 2 {
                                mem.write_u32(addr, (cur - 1) as u32);
                            }
                            self.record("svc", "ArbitrateAddress".into(), args.clone(), status, 0, caller, format!("wait *0x{addr:08X} = {cur} < {value}"));
                            if self.block(format!("ArbitrateAddress(type {ty}, *0x{addr:08X} = {cur} < {value})"), -1).is_none() {
                                return;
                            }
                        }
                        r[0] = 0;
                    }
                    3 | 4 => {
                        if cur < value && !retried {
                            if ty == 4 {
                                mem.write_u32(addr, (cur - 1) as u32);
                            }
                            let ns = ((u64::from(r[5]) << 32) | u64::from(r[4])) as i64;
                            match self.block(format!("ArbitrateAddress(type {ty}, *0x{addr:08X} = {cur} < {value}, timeout)"), ns.max(1)) {
                                None => return,
                                Some((res, _)) => r[0] = res,
                            }
                        } else if cur < value {
                            self.sched.clear_waiting();
                            r[0] = RESULT_TIMEOUT;
                        } else {
                            r[0] = 0;
                        }
                    }
                    _ => {
                        status = CallStatus::Unimplemented;
                        r[0] = 0;
                    }
                }
                "ArbitrateAddress"
            }
            0x23 => {
                // Handles are never reused, so closed objects can stay in the table.
                r[0] = 0;
                "CloseHandle"
            }
            0x24 => {
                let h = r[0];
                let timeout = ((u64::from(r[3]) << 32) | u64::from(r[2])) as i64;
                if self.attempt == 0 {
                    let regs = args.clone();
                    self.record("svc", "WaitSynchronization1".into(), regs, status, 0, caller, self.describe(h));
                }
                if let Some((res, _)) = self.wait(mem, &[h], false, timeout) {
                    cpu.r[0] = res;
                }
                return;
            }
            0x25 => {
                let (ptr, count, all) = (r[1], r[2], r[3] != 0);
                let timeout = ((u64::from(r[4]) << 32) | u64::from(r[0])) as i64;
                let hs: Vec<u32> = (0..count.min(64)).map(|i| mem.read_u32(ptr + 4 * i)).collect();
                if self.attempt == 0 {
                    let objs: Vec<String> = hs.iter().map(|&h| self.describe(h)).collect();
                    self.record("svc", "WaitSynchronizationN".into(), args, status, 0, caller, objs.join(", "));
                }
                if let Some((res, idx)) = self.wait(mem, &hs, all, timeout) {
                    cpu.r[0] = res;
                    cpu.r[1] = idx;
                }
                return;
            }
            0x27 => {
                let obj = self.handles.get(&r[1]).cloned();
                match obj {
                    Some(o) => {
                        let h = self.new_handle(o);
                        r[0] = 0;
                        r[1] = h;
                    }
                    None => {
                        // 0xFFFF8000 (current thread) / 0xFFFF8001 (current process).
                        r[0] = 0;
                        r[1] = self.new_handle(KObj::Process);
                    }
                }
                "DuplicateHandle"
            }
            0x28 => {
                self.tick += 1_000;
                r[0] = self.tick as u32;
                r[1] = (self.tick >> 32) as u32;
                "GetSystemTick"
            }
            0x2A => {
                let (ty, param) = (r[1], r[2]);
                let v: u64 = match (ty, param) {
                    (0, 1) => 0x0400_0000, // APPLICATION region used
                    (0, _) => 0x0080_0000,
                    (26, _) => 5,
                    _ => {
                        status = CallStatus::Stubbed;
                        0
                    }
                };
                r[0] = 0;
                r[1] = v as u32;
                r[2] = (v >> 32) as u32;
                note = format!("type {ty} param {param} -> 0x{v:X}");
                "GetSystemInfo"
            }
            0x2B => {
                let ty = r[2];
                let v: u64 = match ty {
                    0 => u64::from(self.heap_end - HEAP_BASE) + u64::from(self.linear_next - self.linear_base),
                    2 => u64::from(self.heap_end - HEAP_BASE),
                    // Signed: FCRAM physical address minus the linear heap base
                    // (0x0C000000 for 0x14000000, -0x10000000 for 0x30000000).
                    20 => (i64::from(FCRAM_PADDR) - i64::from(self.linear_base)) as u64,
                    _ => {
                        status = CallStatus::Stubbed;
                        0
                    }
                };
                r[0] = 0;
                r[1] = v as u32;
                r[2] = (v >> 32) as u32;
                note = format!("type {ty} -> 0x{v:X}");
                "GetProcessInfo"
            }
            0x2D => {
                let name = mem.read_cstr(cpu.r[1], 12);
                let h = self.new_handle(KObj::Session(Session::Service(name.clone())));
                note = name;
                cpu.r[0] = 0;
                cpu.r[1] = h;
                "ConnectToPort"
            }
            0x32 => {
                let h = cpu.r[0];
                cpu.r[0] = self.send_sync_request(h, cpu, mem, rt);
                return;
            }
            0x35 => {
                r[0] = 0;
                r[1] = 0x28;
                "GetProcessId"
            }
            0x37 => {
                r[0] = 0;
                r[1] = match self.handles.get(&r[1]) {
                    Some(KObj::Thread { id, .. }) => *id,
                    _ => self.sched.current(),
                };
                "GetThreadId"
            }
            0x38 => {
                let h = self.new_handle(KObj::ResourceLimit);
                r[0] = 0;
                r[1] = h;
                "GetResourceLimit"
            }
            0x39 | 0x3A => {
                let (out, names, count) = (r[0], r[2], r[3]);
                for i in 0..count.min(16) {
                    let name = mem.read_u32(names + 4 * i);
                    let v: u64 = match (imm, name) {
                        (0x39, 0) => 0x30,         // priority
                        (0x39, 1) => 0x0400_0000,   // commit
                        (0x39, 2) => 32,            // threads
                        (0x39, _) => 32,
                        (_, 1) => u64::from(self.heap_end - HEAP_BASE),
                        _ => 1,
                    };
                    mem.write_u32(out + 8 * i, v as u32);
                    mem.write_u32(out + 8 * i + 4, (v >> 32) as u32);
                }
                cpu.r[0] = 0;
                if imm == 0x39 { "GetResourceLimitLimitValues" } else { "GetResourceLimitCurrentValues" }
            }
            0x3C => {
                self.record("svc", "Break".into(), args, status, 0, caller, note);
                self.halt(format!("guest called svcBreak(reason {})", cpu.r[0]));
            }
            0x3D => {
                let s = mem.read_cstr(cpu.r[0], cpu.r[1].min(0x400) as usize);
                note = s.clone();
                self.debug_output.push(s);
                "OutputDebugString"
            }
            _ => {
                status = CallStatus::Unimplemented;
                cpu.r[0] = 0;
                ""
            }
        };
        let name = if name.is_empty() { format!("svc 0x{imm:02X}") } else { name.to_string() };
        let res = cpu.r[0];
        if self.attempt == 0 || !matches!(imm, 0x0A | 0x22) {
            self.record("svc", name, args, status, res, caller, note);
        }
    }

    /// Register lifted functions for a module the RO service just mapped.
    pub(crate) fn on_module_loaded(&mut self, rt: &mut RuntimeCtx, name: String, address: u32, size: u32) {
        let slot = self.modules.iter().position(|m| m.name == name);
        let mut functions = 0;
        if let Some(s) = slot {
            if rt.module_bases.len() <= s {
                rt.module_bases.resize(s + 1, 0);
            }
            rt.module_bases[s] = address;
            for &(off, _thumb, f) in self.modules[s].funcs {
                rt.dispatch.register(address.wrapping_add(off), f);
                functions += 1;
            }
        }
        self.loaded_modules.push(LoadedModule { name, address, size, slot, functions, unloaded: false });
    }
}
