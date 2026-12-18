//! First boot: map the player's prepared ORAS files into a paged guest address space, start
//! the lifted code at the entry point under the HLE kernel, and report how far it gets.

#[cfg(feature = "window")]
pub mod audio;
#[cfg(feature = "dev")]
pub mod dev;
pub mod exec;
#[cfg(feature = "window")]
pub mod live;
mod player_save;

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;

pub use exec::ExecMode;

use eonrs_loader::{GameImage, LoadOptions};
use eonrs_runtime::hle::{BootConfig, CallStatus, HleCall, KObj, Os, CONFIG_MEM, SHARED_PAGE, TLS_BASE};
use eonrs_runtime::{CpuState, GuestMemory, Halt, RuntimeCtx};
use serde::Serialize;

/// Initial main-thread stack top used by the 3DS kernel for applications.
pub const STACK_TOP: u32 = 0x1000_0000;
/// FPSCR the kernel gives new threads (default NaN, flush-to-zero, round towards zero).
pub const INITIAL_FPSCR: u32 = 0x03C0_0000;

#[derive(Debug, Clone)]
pub struct BootOptions {
    pub orig_dir: PathBuf,
    pub player_save: Option<PathBuf>,
    pub romfs_overlay: Option<PathBuf>,
    /// Basic-block budget before the run is stopped as a probable spin loop.
    pub max_blocks: u32,
    pub log_limit: usize,
    /// System shared font (any form `eonrs_loader::sysfont` accepts); `None` looks for the
    /// prepared `system/shared_font.bin` next to the game folder.
    pub shared_font: Option<PathBuf>,
    /// Debugging aids. All off by default; none changes what the guest sees.
    pub debug: DebugOptions,
    /// Lifted code (default), the reference interpreter, or both compared per call.
    pub exec: ExecMode,
}

/// Opt-in boot debugging (`eonrs-boot --watch-mem/--trace-gx/--trace-hle/--trace-calls/
/// --trace-entry/--peek/--dump-frames/--input-script`). Command-line flags only: no
/// environment variable turns any on. All but `input_script` only observe: they never skip
/// waits, fake events or write guest memory. `input_script` is the one test aid that
/// changes what the guest sees: it puts scripted buttons in the HID pad ring.
#[derive(Debug, Clone, Default)]
pub struct DebugOptions {
    /// `(address, length)` ranges whose every changing guest write is logged, one entry
    /// per aligned word changed (length 1..=`PageMap::MAX_WATCH_LEN`, i.e. 1 MiB).
    pub watch_mem: Vec<(u32, u32)>,
    /// Print each GX command as the GSP runs it.
    pub trace_gx: bool,
    /// Print each SVC / IPC call as it is made.
    pub trace_hle: bool,
    /// With `trace_hle`, start printing at this VBlank (`--trace-from-vblank N`).
    pub trace_from_vblank: u64,
    /// With a trace, stop printing at this VBlank (`--trace-until-vblank N`, 0 = never).
    pub trace_until_vblank: u64,
    /// Print the first N fully clipped triangles (`--probe-clipped N`, `pica-sw` only).
    pub probe_clipped: u32,
    /// Threads the software renderer shades with (`--render-threads N`; 0 = one per
    /// logical CPU, 1 = on the emulation thread).
    pub render_threads: usize,
    /// Shade on the GPU instead of in software (`--gpu`, feature `gpu`).
    pub gpu: bool,
    /// With `gpu`: also write GPU render targets back at every `RENDERBUFFER_FLUSH`
    /// (`--gpu-sync-flush`; slow, for checking that nothing reads them from the CPU).
    pub gpu_sync_flush: bool,
    /// Print where the emulation thread's time goes every N VBlanks
    /// (`--profile-frames N`, 0 = off).
    pub profile_every: u32,
    /// Print every draw's render target, viewport and texture setup inside the trace
    /// window (`--trace-draws`, `pica-sw` only).
    pub trace_draws: bool,
    /// Skip draws and frame dumps before this VBlank (`--render-from-vblank N`).
    pub render_from_vblank: u64,
    /// End the run after this VBlank (`--stop-at-vblank N`; 0 = never).
    pub stop_at_vblank: u64,
    /// Print every dispatched guest call (very verbose).
    pub trace_calls: bool,
    /// Print entries to these guest functions.
    pub trace_entries: Vec<u32>,
    /// Guest words to print after the run stops (`--peek`).
    pub peek: Vec<u32>,
    /// `--dump-mem 0xADDR:LEN`: guest bytes written to a file after the run stops
    /// (unmapped pages read as zero).
    pub dump_mem: Vec<(u32, u32, PathBuf)>,
    /// `--dump-frames N [--dump-every K]`: (directory, most PNGs, fewest VBlanks between two).
    pub dump_frames: Option<(PathBuf, u32, u64)>,
    /// `--input-script FILE` (testing only): buttons/touch per VBlank for the HID rings.
    pub input_script: Vec<eonrs_runtime::hle::hid::InputEvent>,
    /// `--input-record FILE`: write every change of the HID input (script and live window
    /// merged) to FILE in the input-script format after the run stops.
    pub input_record: Option<PathBuf>,
    /// `--input-follow FILE`: apply script lines appended to FILE while running.
    pub input_follow: Option<PathBuf>,
}

/// Parse `0xADDR` or `0xADDR:LEN` (hex address, decimal or hex length, default 4).
pub fn parse_watch(arg: &str) -> Option<(u32, u32)> {
    let (a, l) = arg.split_once(':').unwrap_or((arg, "4"));
    let hex = |t: &str| u32::from_str_radix(t.trim().trim_start_matches("0x").trim_start_matches("0X"), 16).ok();
    let len = if l.starts_with("0x") || l.starts_with("0X") { hex(l)? } else { l.parse().ok()? };
    if len == 0 || len > eonrs_runtime::paging::PageMap::MAX_WATCH_LEN {
        return None;
    }
    Some((hex(a)?, len))
}

#[derive(Debug, Clone, Serialize)]
pub struct FnRef {
    pub vaddr: String,
    pub module: String,
    pub offset: String,
}

/// A call target the function table has no start for, interpreted by
/// [`exec::unregistered_fallback`]: a table correction to review (oras-decomp
/// `scripts/inventory.py`'s `runtime` source reads these).
#[derive(Debug, Clone, Serialize)]
pub struct UnregisteredTarget {
    pub target: FnRef,
    pub calls: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CallRec {
    pub seq: u64,
    pub kind: String,
    pub name: String,
    pub args: Vec<String>,
    pub status: String,
    pub result: String,
    pub caller: FnRef,
    pub note: String,
}

/// A screen at the stop: FNV-1a hash of its decoded RGBA rows (hex) and its distinct
/// colours (capped at 4096). One colour means a blank screen.
#[derive(Debug, Clone, Serialize)]
pub struct ScreenRec {
    pub vblank: u64,
    pub hash: String,
    pub colours: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct GapRec {
    pub module: String,
    pub function: String,
    pub address: String,
    pub word: String,
    pub isa: String,
    pub class: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct LiftSummary {
    pub atlas_records: usize,
    pub skipped_records: usize,
    pub attempted: usize,
    pub derived_entries: usize,
    pub extended_records: usize,
    pub lifted: usize,
    pub failed_functions: usize,
    pub gap_sites: usize,
    pub functions_with_gaps: usize,
    /// What a straight linear decode of the same function slices would report.
    pub linear_gap_sites: usize,
    pub linear_gap_functions: usize,
    pub gap_classes: BTreeMap<String, usize>,
    pub failure_reasons: BTreeMap<String, usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleRec {
    pub name: String,
    pub address: String,
    pub size: String,
    pub lifted_functions: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct BootReport {
    pub orig_dir: String,
    /// `lifted`, `interp` or `compare`, with the per-mode call counters.
    pub exec_mode: String,
    /// The generated shards predate the lifter/generator in this checkout (rerun `cargo lift`).
    pub lift_stale: bool,
    /// System shared font used (path and facts) or why there is none.
    pub shared_font: String,
    /// Files in the served RomFS.
    pub romfs_files: usize,
    pub entry: String,
    pub stop_kind: String,
    pub stop_detail: String,
    pub last_function: FnRef,
    pub backtrace: Vec<FnRef>,
    /// Unregistered call targets interpreted instead of stopping, in address order.
    pub unregistered_targets: Vec<UnregisteredTarget>,
    pub guest_calls: u64,
    pub distinct_functions_entered: usize,
    pub registered_functions: usize,
    pub first_unimplemented: Option<CallRec>,
    pub unimplemented_counts: BTreeMap<String, u64>,
    pub hle_calls: u64,
    pub hle_tail: Vec<CallRec>,
    pub modules_loaded: Vec<ModuleRec>,
    /// Emulated time and periodic hardware: system ticks, VBlanks, DSP audio frames.
    pub system_ticks: u64,
    pub vblanks: u64,
    pub dsp: String,
    /// GX commands run: DMA, command list, fill, display transfer, texture copy, flush, other.
    pub gx_commands: [u64; 7],
    /// HID pad/touch ring updates written (one per VBlank once `hid:USER` is set up).
    pub hid_updates: u64,
    /// Framebuffer changes seen (register writes, `SetBufferSwap`, shared-memory infos).
    pub framebuffer_swaps: u64,
    /// Where the screens scan out at the stop (top, bottom).
    pub framebuffers: Vec<String>,
    /// PNGs written by `--dump-frames`, and their directory.
    pub frames_dir: Option<String>,
    pub frames_dumped: Vec<String>,
    /// Software renderer summary (feature `pica-sw`), empty without it.
    pub gpu: String,
    /// The top screen at the stop, when the renderer drew it (feature `pica-sw` and the
    /// stop at or after `--render-from-vblank`); `None` otherwise.
    pub top_screen: Option<ScreenRec>,
    /// `--watch-mem` hits (writes that changed a watched range).
    pub watch_hits: Vec<String>,
    pub threads_created: Vec<String>,
    /// Guest thread that raised the stop (1 = main thread).
    pub stop_thread: u32,
    /// Scheduler thread switches during the run.
    pub thread_switches: u64,
    pub ro_unsupported_relocations: usize,
    pub debug_output: Vec<String>,
    pub lift: LiftSummary,
    pub gap_hit: Option<GapRec>,
    /// Gaps inside functions that were entered during the run (whether or not the gap
    /// instruction itself executed; gaps halt the run, so at most one is "hit").
    pub gaps_in_entered_functions: Vec<GapRec>,
    /// Every logged HLE call (written to `hle_calls.csv`, not to the JSON).
    #[serde(skip)]
    pub hle_log: Vec<CallRec>,
}

struct Mapper {
    text: (u32, u32),
    modules: Vec<(String, u32, u32)>,
}

impl Mapper {
    fn new(image: &GameImage, os: Option<&Os>) -> Self {
        let text = (image.code_bin.text.vaddr, image.code_bin.text_end_vaddr());
        let modules = os
            .map(|o| o.loaded_modules.iter().map(|m| (m.name.clone(), m.address, m.size)).collect())
            .unwrap_or_default();
        Self { text, modules }
    }

    fn locate(&self, vaddr: u32) -> (String, u32) {
        if vaddr >= self.text.0 && vaddr < self.text.1 {
            return ("main".into(), vaddr);
        }
        // Latest first: a module loaded where an unloaded one was takes precedence.
        for (name, base, size) in self.modules.iter().rev() {
            if vaddr >= *base && vaddr < base + size {
                return (name.clone(), vaddr - base);
            }
        }
        ("?".into(), vaddr)
    }

    fn fn_ref(&self, vaddr: u32) -> FnRef {
        let (module, offset) = self.locate(vaddr);
        FnRef { vaddr: format!("0x{vaddr:08X}"), module, offset: format!("0x{offset:08X}") }
    }
}

fn status_str(s: CallStatus) -> &'static str {
    match s {
        CallStatus::Handled => "handled",
        CallStatus::Stubbed => "stubbed",
        CallStatus::Unimplemented => "unimplemented",
    }
}

fn call_rec(c: &HleCall, map: &Mapper) -> CallRec {
    CallRec {
        seq: c.seq,
        kind: c.kind.into(),
        name: c.name.clone(),
        args: c.args.iter().map(|a| format!("0x{a:08X}")).collect(),
        status: status_str(c.status).into(),
        result: format!("0x{:08X}", c.result),
        caller: map.fn_ref(c.caller),
        note: c.note.clone(),
    }
}

fn gap_rec(g: &eonrs_game::Gap) -> GapRec {
    GapRec {
        module: g.0.into(),
        function: format!("0x{:08X}", g.1),
        address: format!("0x{:08X}", g.2),
        word: format!("0x{:08X}", g.3),
        isa: if g.4 { "thumb" } else { "arm" }.into(),
        class: g.5.into(),
    }
}

/// Summary of the build-time lift (independent of any run).
pub fn lift_summary() -> LiftSummary {
    let mut gap_classes = BTreeMap::new();
    let mut fns = BTreeSet::new();
    let mut sites = 0;
    for g in eonrs_game::gaps() {
        sites += 1;
        *gap_classes.entry(g.5.to_string()).or_insert(0) += 1;
        fns.insert((g.0, g.1));
    }
    let mut failure_reasons = BTreeMap::new();
    let mut failed = 0;
    for f in eonrs_game::failed() {
        failed += 1;
        let reason = if f.3.contains("misaligned") { "size not a multiple of the ISA width" } else { "other" };
        *failure_reasons.entry(reason.to_string()).or_insert(0) += 1;
    }
    LiftSummary {
        atlas_records: eonrs_game::ATLAS_RECORDS,
        skipped_records: eonrs_game::SKIPPED.len(),
        attempted: eonrs_game::ATTEMPTED,
        derived_entries: eonrs_game::DERIVED,
        extended_records: eonrs_game::EXTENDED,
        lifted: eonrs_game::LIFTED,
        failed_functions: failed,
        gap_sites: sites,
        functions_with_gaps: fns.len(),
        linear_gap_sites: eonrs_game::LINEAR_GAP_SITES,
        linear_gap_functions: eonrs_game::LINEAR_GAP_FUNCS,
        gap_classes,
        failure_reasons,
    }
}

/// Write every lifter gap and failed function as CSV.
pub fn write_lift_report(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut s = String::from("module,function,address,word,isa,class\n");
    for g in eonrs_game::gaps() {
        let r = gap_rec(g);
        s.push_str(&format!("{},{},{},{},{},{}\n", r.module, r.function, r.address, r.word, r.isa, r.class));
    }
    std::fs::write(dir.join("lift_gaps.csv"), s)?;
    let mut s = String::from("module,function,isa,error\n");
    for f in eonrs_game::failed() {
        s.push_str(&format!("{},0x{:08X},{},\"{}\"\n", f.0, f.1, if f.2 { "thumb" } else { "arm" }, f.3.replace('"', "'")));
    }
    for f in eonrs_game::SKIPPED {
        s.push_str(&format!("{},0x{:08X},-,\"skipped: {}\"\n", f.0, f.1, f.2));
    }
    std::fs::write(dir.join("lift_failed_functions.csv"), s)
}

/// Kernel version (`major << 8 | minor`) from the ExHeader's ARM11 kernel capabilities.
fn read_kernel_version(opts: &LoadOptions) -> Option<u16> {
    let b = std::fs::read(opts.exheader.as_ref()?).ok()?;
    (0..28)
        .filter_map(|i| b.get(0x370 + 4 * i..0x374 + 4 * i))
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .find(|w| w >> 25 == 0b111_1110)
        .map(|w| (w & 0xFFFF) as u16)
}

fn read_stack_size(opts: &LoadOptions) -> u32 {
    opts.exheader
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .and_then(|b| b.get(0x1C..0x20).map(|s| u32::from_le_bytes(s.try_into().unwrap())))
        .filter(|&s| s != 0)
        .unwrap_or(0x4000)
}

/// Static mappings the ExHeader's ARM11 kernel capabilities grant the process:
/// "map address range" descriptor pairs (`0xFF8xxxxx`/`0xFF9xxxxx`: start page, then end
/// page, exclusive) and "map I/O page" descriptors (`0xFFExxxxx`). For ORAS these are VRAM
/// (`0x1F000000`-`0x1F600000`) and two DSP memory windows.
pub fn exheader_static_mappings(exheader: &[u8]) -> Vec<(u32, u32)> {
    let words: Vec<u32> = (0..28)
        .filter_map(|i| exheader.get(0x370 + 4 * i..0x374 + 4 * i))
        .map(|s| u32::from_le_bytes(s.try_into().unwrap()))
        .collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < words.len() {
        let w = words[i];
        if w >> 23 == 0x1FF && i + 1 < words.len() && words[i + 1] >> 23 == 0x1FF {
            let start = (w & 0xF_FFFF) << 12;
            let end = (words[i + 1] & 0xF_FFFF) << 12;
            if end > start {
                out.push((start, end - start));
            }
            i += 2;
            continue;
        }
        if w >> 20 == 0xFFE {
            out.push(((w & 0xF_FFFF) << 12, 0x1000));
        }
        i += 1;
    }
    out
}

fn setup_memory(image: &GameImage, mem: &mut GuestMemory, stack_size: u32, static_maps: &[(u32, u32)]) {
    let cb = &image.code_bin;
    for (sec, bytes) in [(&cb.text, cb.text_bytes()), (&cb.rodata, cb.rodata_bytes()), (&cb.data, cb.data_bytes())] {
        if sec.size > 0 {
            mem.pages().map_new(sec.vaddr, sec.size);
            mem.write_bytes(sec.vaddr, bytes);
        }
    }
    // The 3DS maps .text read+execute and .rodata read-only: a stray guest write there
    // must stop the run instead of silently corrupting code and literal pools.
    for sec in [&cb.text, &cb.rodata] {
        mem.pages().protect(sec.vaddr, sec.size, true);
    }
    for &(addr, size) in static_maps {
        mem.pages().map_new(addr, size);
    }
    if cb.bss.size > 0 {
        mem.pages().map_new(cb.bss.vaddr, cb.bss.size);
    }
    let stack_size = (stack_size + 0xFFF) & !0xFFF;
    mem.pages().map_new(STACK_TOP - stack_size, stack_size);
    // Config memory, shared page and TLS for up to 8 threads.
    mem.pages().map_new(CONFIG_MEM, 0x3000);
    let kver = 0x0237_0000; // kernel/FIRM 2.55-0 (system 11.x)
    for (off, v) in [(0x00, kver), (0x10, 2), (0x14, 1), (0x30, 0), (0x40, 0x0400_0000), (0x44, 0x02C0_0000), (0x48, 0x0140_0000), (0x60, kver), (0x64, 0)] {
        mem.write_u32(CONFIG_MEM + off, v);
    }
    // Shared page: running hardware = retail; time reference slot 0 (selected by the low
    // bit of the counter at +0x00) = 2026-12-08 12:00. Slot layout (libctru osTimeRef_s):
    // +0x00 u64 ms since 1900-01-01, +0x08 u64 system tick at that time, +0x10 s64 system
    // clock in Hz, +0x18 s64 drift in ms. Readers add (tick - update tick) * 1000 / Hz.
    let ms: u64 = ((126 * 365 + 31 + 341) * 86_400 + 12 * 3600) * 1000;
    let sysclock_hz = eonrs_runtime::hle::ARM11_TICKS_PER_SEC;
    mem.write_u32(SHARED_PAGE + 0x04, 1);
    mem.write_u32(SHARED_PAGE + 0x20, ms as u32);
    mem.write_u32(SHARED_PAGE + 0x24, (ms >> 32) as u32);
    mem.write_u32(SHARED_PAGE + 0x30, sysclock_hz as u32);
    mem.write_u32(SHARED_PAGE + 0x34, (sysclock_hz >> 32) as u32);
}

/// Run the game from its entry point until it stops.
pub fn boot(opts: &BootOptions) -> Result<BootReport, String> {
    boot_with(opts, None)
}

/// [`boot`] with a live front end (`--window`) called every VBlank.
pub fn boot_with(opts: &BootOptions, live: Option<Box<dyn eonrs_runtime::hle::Live>>) -> Result<BootReport, String> {
    let load = LoadOptions::from_orig_dir(&opts.orig_dir).map_err(|e| e.to_string())?;
    let image = GameImage::load(&load).map_err(|e| e.to_string())?;
    if eonrs_game::MODULE_NAMES.is_empty() {
        return Err("no generated lift: run `cargo lift` (needs the prepared dump and atlas), then rebuild".into());
    }
    if opts.exec != ExecMode::Interp && !eonrs_game::HAS_LIFTED_CODE {
        return Err("built without the lifted shards (--no-default-features): only --interp is available".into());
    }
    if eonrs_game::lift_is_stale() {
        eprintln!("warning: the generated shards predate this checkout's lifter/generator; run `cargo lift` and rebuild");
    }
    let modules = exec::module_tables(opts.exec);

    let mut mem = GuestMemory::new_paged();
    let static_maps = load
        .exheader
        .as_ref()
        .and_then(|p| std::fs::read(p).ok())
        .map(|b| exheader_static_mappings(&b))
        .unwrap_or_default();
    setup_memory(&image, &mut mem, read_stack_size(&load), &static_maps);
    let font_path = opts.shared_font.clone().or_else(|| eonrs_loader::sysfont::find_prepared_font(&opts.orig_dir));
    let (shared_font, shared_font_note) = match &font_path {
        Some(p) => match std::fs::read(p).map_err(|e| e.to_string()).and_then(|d| eonrs_loader::sysfont::build_shared_font_block(&d)) {
            Ok(b) => {
                let note = format!("`{}` ({:?}, 0x{:X}-byte font, {} sections, {} glyph sheets)", p.display(), b.source, b.font_size, b.sections, b.glyph_sheets);
                (Some(b.block), note)
            }
            Err(e) => (None, format!("`{}` rejected: {e}", p.display())),
        },
        None => match eonrs_loader::sysfont::find_romfs_fallback_font(&load.romfs_dir) {
            Some((p, b)) => {
                let note = format!(
                    "RomFS fallback `{}` (0x{:X}-byte font, {} sections, {} glyph sheets; optional 3DS system font not installed)",
                    p.display(),
                    b.font_size,
                    b.sections,
                    b.glyph_sheets
                );
                (Some(b.block), note)
            }
            None => (None, "none (no 3DS system font installed and no RomFS fallback font found)".into()),
        },
    };
    let cfg = BootConfig {
        romfs_dir: opts.romfs_overlay.is_none().then(|| load.romfs_dir.clone()),
        log_limit: opts.log_limit,
        shared_font,
        kernel_version: read_kernel_version(&load),
        trace_gx: opts.debug.trace_gx,
        trace_hle: opts.debug.trace_hle,
        trace_from_vblank: opts.debug.trace_from_vblank,
        trace_until_vblank: opts.debug.trace_until_vblank,
        probe_clipped: opts.debug.probe_clipped,
        render_threads: opts.debug.render_threads,
        gpu: opts.debug.gpu,
        gpu_sync_flush: opts.debug.gpu_sync_flush,
        profile_every: opts.debug.profile_every,
        trace_draws: opts.debug.trace_draws,
        render_from_vblank: opts.debug.render_from_vblank,
        stop_at_vblank: opts.debug.stop_at_vblank,
        input_script: opts.debug.input_script.clone(),
        frame_dump: opts.debug.dump_frames.as_ref().map(|(dir, n, every)| eonrs_runtime::hle::display::FrameDump::new(dir.clone(), *n, *every)),
        record_input: opts.debug.input_record.is_some(),
        input_follow: opts.debug.input_follow.clone(),
    };
    let mut os = Box::new(Os::new(&cfg, modules));
    if let Some(overlay) = &opts.romfs_overlay {
        os.romfs = eonrs_runtime::hle::romfs::RomFsImage::build_with_overlay(&load.romfs_dir, overlay)
            .map_err(|e| format!("mounting RomFS overlay: {e}"))?;
        os.romfs_files = os.romfs.file_count();
    }
    let player_save = opts.player_save.as_deref()
        .map(|path| player_save::PlayerSave::load(path, &mut os))
        .transpose()
        .map_err(|e| format!("opening player save: {e}"))?;
    os.live = live;
    let mut rt = RuntimeCtx { os: Some(os), max_blocks: opts.max_blocks, ..Default::default() };
    rt.module_bases = vec![0; modules.len()];
    rt.trace_calls = opts.debug.trace_calls;
    rt.trace_entries = opts.debug.trace_entries.clone();
    for &(addr, len) in &opts.debug.watch_mem {
        mem.pages().watch(addr, len);
    }
    rt.watch_mem = mem.pages().watching();
    if opts.exec == ExecMode::Compare {
        mem.pages().set_journaling(true);
    }
    for &(off, _, f) in modules[0].funcs {
        rt.dispatch.register(off, f);
    }
    let registered = rt.dispatch.len();
    if opts.exec != ExecMode::Compare {
        rt.dispatch.set_fallback(exec::unregistered_fallback);
        rt.dispatch.set_resume(exec::resume_unlifted);
    }
    let entry = image.code_bin.text.vaddr;
    let mut cpu = CpuState { tpidruro: TLS_BASE, fpscr: INITIAL_FPSCR, ..Default::default() };
    cpu.r[13] = STACK_TOP;
    cpu.r[15] = entry;

    // Silence the default hook for expected halts; keep it for genuine host panics.
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        if info.payload().downcast_ref::<Halt>().is_none() {
            prev(info);
        }
    }));
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| rt.call_vaddr(entry, &mut cpu, &mut mem)));
    let _ = std::panic::take_hook();

    // `--peek 0xADDR`: print guest words after the stop.
    for &a in &opts.debug.peek {
        let v = if mem.pages().is_range_mapped(a, 4) { format!("0x{:08X}", mem.read_u32(a)) } else { "unmapped".into() };
        eprintln!("peek 0x{a:08X} = {v}");
    }
    for (a, len, path) in &opts.debug.dump_mem {
        let mut bytes = vec![0u8; *len as usize];
        for (i, b) in bytes.iter_mut().enumerate() {
            let at = a.wrapping_add(i as u32);
            if mem.pages().is_mapped(at & !0xFFF) {
                *b = mem.read_u8(at);
            }
        }
        if let Err(e) = path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(path, &bytes)) {
            eprintln!("--dump-mem {}: {e}", path.display());
        }
    }
    let mut os = rt.os.take().expect("os");
    os.live = None;
    if let (Some(path), Some(rec)) = (&opts.debug.input_record, &os.hid.record) {
        let text = eonrs_runtime::hle::hid::format_input_script(rec);
        match path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(path, text)) {
            Ok(()) => eprintln!("input recorded to {} ({} changes)", path.display(), rec.len()),
            Err(e) => eprintln!("--input-record {}: {e}", path.display()),
        }
    }
    let stop = os.sched.take_stop();
    let stop_thread = stop.as_ref().map_or(eonrs_runtime::hle::sched::MAIN_THREAD, |s| s.thread);
    // The stopping thread's registers: a guest thread's own, else the main thread's.
    let regs = stop.as_ref().and_then(|s| s.regs).unwrap_or(cpu.r);
    let sched_threads = os.sched.threads();
    let map = Mapper::new(&image, Some(&os));
    let (stop_kind, stop_detail, gap_hit) = match result {
        Ok(()) => ("returned".to_string(), "entry function returned to the host".to_string(), None),
        Err(p) => match p.downcast_ref::<Halt>() {
            Some(Halt::Fault { addr, width, write }) => (
                "memory fault".into(),
                format!("{} of {width} byte(s) at unmapped 0x{addr:08X} (thread {stop_thread}: r0-r12 {:08X?}, sp 0x{:08X}, lr 0x{:08X})", if *write { "write" } else { "read" }, &regs[..13], regs[13], regs[14]),
                None,
            ),
            Some(Halt::ReadOnlyWrite { addr, width }) => (
                "write to read-only memory".into(),
                format!("{width}-byte write at 0x{addr:08X} in code.bin .text/.rodata (thread {stop_thread}: r0-r12 {:08X?}, sp 0x{:08X}, lr 0x{:08X})", &regs[..13], regs[13], regs[14]),
                None,
            ),
            Some(Halt::UnregisteredTarget { vaddr }) => {
                let f = map.fn_ref(*vaddr);
                let failed = eonrs_game::failed().find(|x| x.0 == f.module && format!("0x{:08X}", x.1) == f.offset);
                let why = match failed {
                    Some(x) => format!("; the atlas has a function there but it was not lifted: {}", x.3),
                    None => "; no atlas function starts there".into(),
                };
                ("unregistered call target".into(), format!("call/jump to {}:{} ({}){why}", f.module, f.offset, f.vaddr), None)
            }
            Some(Halt::LiftGap { module, addr, word }) => {
                let g = eonrs_game::gaps().find(|g| g.0 == *module && g.2 == *addr);
                ("lifter gap".into(), format!("untranslated instruction 0x{word:08X} at {module}:0x{addr:08X}"), g.map(gap_rec))
            }
            Some(Halt::OobSwitch { module, dispatch, index }) => ("switch out of range".into(), format!("{module} @0x{dispatch:08X} index {index}"), None),
            Some(Halt::Kernel(s)) => ("kernel stop".into(), s.clone(), None),
            Some(Halt::Budget { pc }) => ("block budget exhausted".into(), format!("{} blocks executed; next block 0x{pc:08X} (probable spin loop)", opts.max_blocks), None),
            Some(Halt::ThreadExit) => ("thread exit".into(), "a guest thread exited".into(), None),
            Some(Halt::Interp { pc, message }) => ("interpreter stop".into(), format!("at 0x{pc:08X}: {message}"), None),
            Some(Halt::Divergence(d)) => ("lifted/interpreted divergence".into(), d.clone(), None),
            None => {
                let msg = p.downcast_ref::<String>().cloned().or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string())).unwrap_or_default();
                ("host panic".into(), msg, None)
            }
        },
    };

    // Gaps in functions that ran.
    let entered: BTreeSet<(String, u32)> = rt.entered.iter().map(|&v| map.locate(v)).collect();
    let gaps_in_entered: Vec<GapRec> = eonrs_game::gaps().filter(|g| entered.contains(&(g.0.to_string(), g.1))).map(gap_rec).collect();

    let threads_created = os
        .handles
        .values()
        .filter_map(|o| match o {
            KObj::Thread { id, entry, arg, stack_top, priority } => {
                let f = map.fn_ref(*entry);
                let state = match sched_threads.iter().find(|t| t.id == *id) {
                    Some(t) if t.done => "exited".to_string(),
                    Some(t) => {
                        let last = map.fn_ref(t.last_entered);
                        format!(
                            "ran {} time(s), last in {}:{}{}",
                            t.switches_in,
                            last.module,
                            last.offset,
                            t.waiting.as_ref().map(|w| format!(", waiting on {w}")).unwrap_or_default()
                        )
                    }
                    None => "not started".to_string(),
                };
                Some(format!("thread {id}: entry {}:{} arg 0x{arg:08X} stack 0x{stack_top:08X} prio 0x{priority:X}; {state}", f.module, f.offset))
            }
            _ => None,
        })
        .collect();
    let backtrace = rt.call_stack.iter().rev().take(24).map(|&v| map.fn_ref(v)).collect();
    let pages = mem.pages();
    let mut watch_hits: Vec<String> = pages
        .watch_log
        .iter()
        .map(|h| {
            let f = map.fn_ref(h.function);
            format!("0x{:08X}: 0x{:X} -> 0x{:X} ({}-byte write at 0x{:08X}) in {}:{}", h.watch, h.before, h.after, h.width, h.addr, f.module, f.offset)
        })
        .collect();
    if pages.watch_hits > pages.watch_log.len() as u64 {
        watch_hits.push(format!("... {} more not logged", pages.watch_hits - pages.watch_log.len() as u64));
    }
    let d = &os.dsp;
    let top_screen = rendered_top_screen(&os, &mut mem);
    let dsp = format!(
        "component {}, firmware {}, {} audio frames, {} address conversions, interrupt events {:X?}, semaphore event {:X?}",
        if d.component_loaded { "loaded" } else { "not loaded" },
        if d.running { "on" } else { "off" },
        d.frames,
        d.address_conversions,
        d.interrupt_events,
        d.semaphore_event
    );
    let hle_tail = os.log.iter().rev().take(40).rev().map(|c| call_rec(c, &map)).collect();
    let st = &exec::STATS;
    let exec_mode = match opts.exec {
        ExecMode::Lifted => {
            let fb = exec::FALLBACKS.lock().unwrap();
            let resumes = exec::RESUMES.lock().unwrap();
            let resumed = if resumes.is_empty() {
                String::new()
            } else {
                let list: Vec<String> = resumes.iter().take(20).map(|(a, n)| format!("0x{a:08X} x{n}")).collect();
                format!("; {} unresolved in-function jump(s) interpreted: {}{}", resumes.len(), list.join(", "), if resumes.len() > 20 { ", ..." } else { "" })
            };
            if fb.is_empty() {
                format!("lifted{resumed}")
            } else {
                let list: Vec<String> = fb.iter().take(20).map(|(a, n)| format!("0x{a:08X} x{n}")).collect();
                format!(
                    "lifted; {} unregistered call target(s) interpreted (no function-table start; add to oras-decomp extra_starts.txt): {}{}{resumed}",
                    fb.len(),
                    list.join(", "),
                    if fb.len() > 20 { ", ..." } else { "" }
                )
            }
        }
        ExecMode::Interp => format!("interp ({} interpreted calls)", st.interpreted_calls.load(Ordering::Relaxed)),
        ExecMode::Compare => format!(
            "compare ({} calls compared; not compared: {} with a thread switch, {} with an unmap, {} past the {}-entry journal limit, {} without interpretable code)",
            st.compared_calls.load(Ordering::Relaxed),
            st.skipped_thread_switch.load(Ordering::Relaxed),
            st.skipped_unmap.load(Ordering::Relaxed),
            st.skipped_journal_limit.load(Ordering::Relaxed),
            exec::JOURNAL_LIMIT,
            st.lifted_only_calls.load(Ordering::Relaxed)
        ),
    };
    if let Some(save) = player_save {
        if stop_kind == "returned" || (stop_kind == "kernel stop" && stop_detail == "live window closed") {
            save.store(&os).map_err(|e| format!("writing player save: {e}"))?;
        }
    }
    Ok(BootReport {
        orig_dir: opts.orig_dir.display().to_string(),
        exec_mode,
        lift_stale: eonrs_game::lift_is_stale(),
        shared_font: shared_font_note,
        romfs_files: os.romfs_files,
        entry: format!("0x{entry:08X}"),
        stop_kind,
        stop_detail,
        last_function: map.fn_ref(rt.last_entered),
        backtrace,
        unregistered_targets: exec::FALLBACKS
            .lock()
            .unwrap()
            .iter()
            .map(|(&a, &calls)| UnregisteredTarget { target: map.fn_ref(a), calls })
            .collect(),
        guest_calls: rt.calls,
        distinct_functions_entered: rt.entered.len(),
        registered_functions: registered,
        first_unimplemented: os.first_unimplemented.as_ref().map(|c| call_rec(c, &map)),
        unimplemented_counts: os.unimplemented_counts.clone(),
        hle_calls: os.seq,
        hle_tail,
        modules_loaded: os
            .loaded_modules
            .iter()
            .map(|m| ModuleRec { name: if m.unloaded { format!("{} (unloaded)", m.name) } else { m.name.clone() }, address: format!("0x{:08X}", m.address), size: format!("0x{:X}", m.size), lifted_functions: m.functions })
            .collect(),
        system_ticks: os.tick,
        vblanks: os.vblanks,
        dsp,
        gx_commands: os.gx_commands,
        hid_updates: os.hid.updates,
        gpu: gpu_summary(&os),
        top_screen,
        framebuffer_swaps: os.display.swaps,
        framebuffers: os
            .display
            .screens
            .iter()
            .zip(["top", "bottom"])
            .map(|(s, n)| match s {
                Some(s) => format!("{n}: 0x{:08X} stride 0x{:X} format {}{}", s.addr, s.stride, s.format, if s.tiled { " tiled" } else { "" }),
                None => format!("{n}: unknown"),
            })
            .collect(),
        frames_dir: os.display.dump.as_ref().map(|d| d.dir.display().to_string()),
        frames_dumped: os.display.dump.as_ref().map(|d| d.written.clone()).unwrap_or_default(),
        watch_hits,
        threads_created,
        stop_thread,
        thread_switches: os.sched.switches(),
        ro_unsupported_relocations: os.ro_diag.unsupported_relocations.len(),
        debug_output: os.debug_output.clone(),
        lift: lift_summary(),
        gap_hit,
        gaps_in_entered_functions: gaps_in_entered,
        hle_log: os.log.iter().map(|c| call_rec(c, &map)).collect(),
    })
}

/// Full HLE call log as CSV (for the report directory).
pub fn hle_log_csv(report: &BootReport) -> String {
    let mut s = String::from("seq,kind,name,status,result,caller,args,note\n");
    for c in &report.hle_log {
        s.push_str(&format!("{},{},{},{},{},{}:{},{},\"{}\"\n", c.seq, c.kind, c.name, c.status, c.result, c.caller.module, c.caller.offset, c.args.join(" "), c.note.replace('"', "'")));
    }
    s
}

/// Human-readable summary.
pub fn markdown(r: &BootReport) -> String {
    let mut s = String::new();
    s.push_str("# eonRS first boot report\n\n");
    s.push_str(&format!(
        "- Dump: `{}` (RomFS: {} files)\n- System font: {}\n- Execution: {}{}\n- Entry: {}\n- Stop: **{}**: {}\n",
        r.orig_dir,
        r.romfs_files,
        r.shared_font,
        r.exec_mode,
        if r.lift_stale { " (generated shards are stale: run `cargo lift`)" } else { "" },
        r.entry,
        r.stop_kind,
        r.stop_detail
    ));
    s.push_str(&format!(
        "- Last function entered: {}:{} ({})\n- Guest calls dispatched: {} ({} distinct functions; {} code.bin functions registered at start)\n",
        r.last_function.module, r.last_function.offset, r.last_function.vaddr, r.guest_calls, r.distinct_functions_entered, r.registered_functions
    ));
    match &r.first_unimplemented {
        Some(c) => s.push_str(&format!("- First unimplemented SVC/service call: `{}` (#{}, args {}) from {}:{}\n", c.name, c.seq, c.args.join(" "), c.caller.module, c.caller.offset)),
        None => s.push_str("- First unimplemented SVC/service call: none reached\n"),
    }
    if let Some(g) = &r.gap_hit {
        s.push_str(&format!("- Lifter gap hit: {}:{} word {} ({}, {}) in function {}\n", g.module, g.address, g.word, g.isa, g.class, g.function));
    }
    s.push_str(&format!(
        "- HLE calls: {}; modules mapped by ldr:ro: {}; guest threads created: {} ({} scheduler switches); stopped in thread {}\n\n",
        r.hle_calls,
        r.modules_loaded.len(),
        r.threads_created.len(),
        r.thread_switches,
        r.stop_thread
    ));
    s.push_str(&format!(
        "- Emulated time: {} ticks ({:.2} s), {} VBlanks; GX commands run (DMA/list/fill/transfer/copy/flush/other): {:?}\n- DSP: {}\n\n",
        r.system_ticks,
        r.system_ticks as f64 / eonrs_runtime::hle::ARM11_TICKS_PER_SEC as f64,
        r.vblanks,
        r.gx_commands,
        r.dsp
    ));
    s.push_str(&format!("- Display: {} framebuffer changes; {}; HID updates: {}\n", r.framebuffer_swaps, r.framebuffers.join(", "), r.hid_updates));
    if !r.gpu.is_empty() {
        s.push_str(&format!("- GPU (software): {}\n", r.gpu));
    }
    if let Some(t) = &r.top_screen {
        s.push_str(&format!("- Top screen at VBlank {}: {} colour(s), hash {}\n", t.vblank, t.colours, t.hash));
    }
    if let Some(dir) = &r.frames_dir {
        s.push_str(&format!("- Frames dumped to `{dir}`: {}{}\n", r.frames_dumped.len(), r.frames_dumped.last().map(|f| format!(" (last {f})")).unwrap_or_default()));
    }
    s.push('\n');
    if !r.watch_hits.is_empty() {
        s.push_str("## Watched memory (--watch-mem)\n\n");
        for h in r.watch_hits.iter().take(200) {
            s.push_str(&format!("- {h}\n"));
        }
        if r.watch_hits.len() > 200 {
            s.push_str(&format!("- ... {} more entries in boot_report.json\n", r.watch_hits.len() - 200));
        }
        s.push('\n');
    }
    s.push_str("## Backtrace (innermost first)\n\n");
    for f in &r.backtrace {
        s.push_str(&format!("- {}:{} ({})\n", f.module, f.offset, f.vaddr));
    }
    s.push_str("\n## Lift\n\n");
    let l = &r.lift;
    s.push_str(&format!(
        "- Atlas records: {} ({} skipped before lifting); {} extra entry points derived from direct branches; {} records extended past a fall-through end; attempted {}, lifted {}, failed {}\n- Untranslated instruction sites: {} in {} functions\n",
        l.atlas_records, l.skipped_records, l.derived_entries, l.extended_records, l.attempted, l.lifted, l.failed_functions, l.gap_sites, l.functions_with_gaps
    ));
    s.push_str(&format!(
        "  - (a linear decode of the same slices, as before reachability decoding, would report {} sites in {} functions)\n",
        l.linear_gap_sites, l.linear_gap_functions
    ));
    for (k, v) in &l.gap_classes {
        s.push_str(&format!("  - {k}: {v}\n"));
    }
    s.push_str(&format!("- Gaps inside functions entered this run: {}\n", r.gaps_in_entered_functions.len()));
    for g in r.gaps_in_entered_functions.iter().take(30) {
        s.push_str(&format!("  - {}:{} {} ({})\n", g.module, g.address, g.word, g.class));
    }
    s.push_str("\n## Unimplemented calls\n\n");
    for (k, v) in &r.unimplemented_counts {
        s.push_str(&format!("- {k}: {v}\n"));
    }
    s.push_str("\n## Last HLE calls\n\n");
    for c in &r.hle_tail {
        s.push_str(&format!("- #{} {} [{}] -> {} {}\n", c.seq, c.name, c.status, c.result, c.note));
    }
    if !r.modules_loaded.is_empty() {
        s.push_str("\n## Modules mapped\n\n");
        for m in &r.modules_loaded {
            s.push_str(&format!("- {} at {} (+{}), {} lifted functions registered\n", m.name, m.address, m.size, m.lifted_functions));
        }
    }
    if !r.threads_created.is_empty() {
        s.push_str("\n## Threads created\n\n");
        for t in &r.threads_created {
            s.push_str(&format!("- {t}\n"));
        }
    }
    s
}

#[cfg(test)]
mod tests {
    #[test]
    fn watch_arguments_parse_and_default_off() {
        assert_eq!(super::parse_watch("0x0068A8EC"), Some((0x0068_A8EC, 4)));
        assert_eq!(super::parse_watch("68a8ec:2"), Some((0x0068_A8EC, 2)));
        assert_eq!(super::parse_watch("0x10:0x1"), Some((0x10, 1)));
        assert_eq!(super::parse_watch("zz"), None);
        // Ranges longer than a word are accepted, up to 1 MiB.
        assert_eq!(super::parse_watch("0x19C000:0x200"), Some((0x0019_C000, 0x200)));
        assert_eq!(super::parse_watch("0x08C70E90:32"), Some((0x08C7_0E90, 32)));
        assert_eq!(super::parse_watch("0x1000:0x100000"), Some((0x1000, 0x10_0000)));
        assert_eq!(super::parse_watch("0x1000:0x100001"), None);
        assert_eq!(super::parse_watch("0x1000:0"), None);
        assert_eq!(super::BootOptions { orig_dir: Default::default(), player_save: None, romfs_overlay: None, max_blocks: 0, log_limit: 0, shared_font: None, debug: Default::default(), exec: Default::default() }.exec, super::ExecMode::Lifted);
        let d = super::DebugOptions::default();
        assert!(d.watch_mem.is_empty() && !d.trace_gx && !d.trace_hle && !d.trace_calls && d.trace_entries.is_empty() && d.peek.is_empty());
    }

    #[test]
    fn exheader_static_mappings_decode_oras_capabilities() {
        // ORAS v1.4 ARM11 kernel capabilities (unused slots 0xFFFFFFFF).
        let caps: [u32; 12] = [
            0xF0FA_9F4E, 0xF1FF_BFFF, 0xF200_3FE7, 0xFF81_FF50, 0xFF81_FF58, 0xFF81_FF70, 0xFF81_FF78,
            0xFF91_F000, 0xFF91_F600, 0xFF00_0101, 0xFE00_0200, 0xFC00_0227,
        ];
        let mut ex = vec![0xFFu8; 0x400];
        for (i, w) in caps.iter().enumerate() {
            ex[0x370 + 4 * i..0x374 + 4 * i].copy_from_slice(&w.to_le_bytes());
        }
        assert_eq!(
            super::exheader_static_mappings(&ex),
            vec![(0x1FF5_0000, 0x8000), (0x1FF7_0000, 0x8000), (0x1F00_0000, 0x60_0000)]
        );
    }
}

/// The top screen at the stop, if the renderer drew it.
fn rendered_top_screen(os: &Os, mem: &mut GuestMemory) -> Option<ScreenRec> {
    if !cfg!(feature = "pica-sw") || os.vblanks < os.render_from_vblank {
        return None;
    }
    let s = os.screen_summary(mem, 0)?;
    Some(ScreenRec { vblank: os.vblanks, hash: format!("{:016X}", s.hash), colours: s.colours })
}

#[cfg(feature = "pica-sw")]
fn gpu_summary(os: &eonrs_runtime::hle::Os) -> String {
    let st = &os.pica.stats;
    let missing: Vec<String> = st.unsupported.iter().map(|(k, v)| format!("{k} x{v}")).collect();
    let t = &st.time;
    let ms = |d: std::time::Duration| d.as_secs_f64() * 1000.0;
    // Per rendered VBlank: VBlanks before `--render-from-vblank` skip their draws.
    let rendered = os.vblanks.saturating_sub(os.render_from_vblank.saturating_sub(1));
    let per_vblank = if rendered == 0 { 0.0 } else { ms(t.total) / rendered as f64 };
    format!(
        "{} command lists ({} buffer jumps), {} draws, {} triangles, {} fragments, {} immediate vertices; geometry shader: {} draws, {} invocations, {} triangles; not implemented: {}
- Renderer time: {:.1} s total ({:.2} ms per rendered VBlank over {rendered}, {:.1}x the 16.7 ms frame), slowest command list {:.1} ms; vertex load + VS {:.2} s (load {:.2} s), GS {:.1} s, triangle setup + fragments {:.1} s (shading {:.1} s)\n- Renderer threads: {}; {} triangle batches ({} split across threads); textures decoded {}, reused {}\n- Dropped: {:?}",
        st.command_lists,
        st.cmdbuf_jumps,
        st.draws,
        st.triangles,
        st.fragments,
        st.immediate_vertices,
        st.gs_draws,
        st.gs_invocations,
        st.gs_triangles,
        if missing.is_empty() { "none".into() } else { missing.join(", ") },
        t.total.as_secs_f64(),
        per_vblank,
        per_vblank / (1000.0 / 60.0),
        ms(t.max_list),
        t.vertex.as_secs_f64(),
        t.vertex_load.as_secs_f64(),
        t.geometry.as_secs_f64(),
        t.raster.as_secs_f64(),
        t.shade.as_secs_f64(),
        os.pica.threads,
        st.batches,
        st.parallel_batches,
        os.pica.textures.decodes,
        os.pica.textures.reuses,
        st.dropped,
    ) + &sink_summary(os)
}

/// The GPU renderer's part of the summary, when it shades (`--gpu`).
#[cfg(feature = "pica-sw")]
fn sink_summary(os: &eonrs_runtime::hle::Os) -> String {
    let Some(sink) = &os.pica.sink else { return format!("\n- Renderer: {}", os.renderer_note) };
    let s = sink.stats();
    let missing: Vec<String> = s.unsupported.iter().map(|(k, v)| format!("{k} x{v}")).collect();
    let counters: Vec<String> = s.counters.iter().map(|(k, v)| format!("{k} {v}")).collect();
    format!(
        "\n- Renderer: {} (fragments are shaded on the GPU and not counted); {} batches drawn; GPU not translated: {}; {}; waiting for the GPU {:.1} s",
        os.renderer_note,
        s.batches,
        if missing.is_empty() { "none".into() } else { missing.join(", ") },
        counters.join(", "),
        s.wait.as_secs_f64(),
    )
}

#[cfg(not(feature = "pica-sw"))]
fn gpu_summary(_os: &eonrs_runtime::hle::Os) -> String {
    String::new()
}
