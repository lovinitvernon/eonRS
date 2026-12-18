//! A software PICA200 (the 3DS GPU) renderer.
//!
//! The GSP hands [`Pica::run_command_list`] the words of a command list. Each command
//! writes internal registers (`regs`), and some writes trigger work: uploading shader
//! code and uniforms, fixed and immediate-mode vertex attributes, and draws. A draw loads
//! vertices (`vertex`), runs the vertex shader (`shader`) and, when enabled, the geometry
//! shader (`geometry`), assembles, clips and rasterizes
//! triangles (`raster`), and shades each fragment with textures (`texture`), the texture
//! combiners (`tev`) and the per-fragment operations (`fragment`) into the colour and depth
//! buffers in guest memory, which the DisplayTransfer then copies to the screen.
//!
//! The crate has no dependencies: guest memory is reached through [`GpuMem`] with the
//! physical addresses the GPU registers hold.
//!
//! Sources for register layouts and formats: GBATEK's 3DS GPU chapters
//! (<http://problemkaputt.de/gbatek-3ds-gpu-internal-register-list-summary.htm>) and
//! 3dbrew (<https://www.3dbrew.org/wiki/GPU/Internal_Registers>); where they are silent,
//! behaviour follows the Citra/Azahar software renderer's documented conventions
//! (<https://github.com/azahar-emu/azahar/tree/master/src/video_core>), re-implemented
//! here, not copied. Not implemented yet: lighting shadows, fog/gas,
//! procedural textures, shadow and cube textures, mipmaps.

pub mod float24;
pub mod fragment;
pub mod geometry;
pub mod lighting;
pub mod raster;
pub mod regs;
pub mod shader;
pub mod tev;
pub mod texture;
pub mod vertex;
pub mod vs_probe;

use std::collections::BTreeMap;
use std::time::{Duration, Instant};

use fragment::Targets;
use geometry::GsInput;
use raster::{OutputVertex, PrimitiveAssembler};
use regs::id;
use shader::{ShaderUnit, Vec4};
use texture::TextureCache;

/// Guest memory as the GPU sees it, by physical address.
pub trait GpuMem {
    /// Fill `out` from `paddr`; `false` if any byte is not backed by memory.
    fn read(&mut self, paddr: u32, out: &mut [u8]) -> bool;
    /// Write `data` at `paddr`; `false` if any byte is not backed by memory.
    fn write(&mut self, paddr: u32, data: &[u8]) -> bool;
    /// Advance and return a monotonic write epoch, if the backing memory tracks page writes.
    fn advance_write_epoch(&mut self) -> Option<u64> {
        None
    }
    /// True if any byte in `[addr, addr + len)` may have been written at or after `since`.
    fn range_written_since(&mut self, _paddr: u32, _len: u32, _since: u64) -> bool {
        true
    }
}

/// Counters for the boot report.
#[derive(Debug, Default, Clone)]
pub struct PicaStats {
    pub command_lists: u64,
    pub draws: u64,
    pub triangles: u64,
    pub fragments: u64,
    pub immediate_vertices: u64,
    /// Jumps to another command buffer (`CMDBUF_JUMP0/1`).
    pub cmdbuf_jumps: u64,
    /// Draws that ran the geometry shader, its invocations and the triangles it emitted.
    pub gs_draws: u64,
    pub gs_invocations: u64,
    pub gs_triangles: u64,
    /// Host time spent rendering: all command lists, and the stages inside draws
    /// (attribute loading + vertex shader, geometry shader, triangle setup + fragments).
    pub time: StageTimes,
    /// Where triangles and fragments were dropped, for finding draws that render nothing.
    pub dropped: Dropped,
    /// Features a draw used that this renderer does not implement, with use counts.
    pub unsupported: BTreeMap<&'static str, u64>,
    /// Triangle batches shaded (one per draw or immediate-mode run), and how many of
    /// them were split across threads.
    pub batches: u64,
    pub parallel_batches: u64,
}

/// Triangles and fragments a draw produced but did not write, by cause.
#[derive(Debug, Default, Clone, Copy)]
pub struct Dropped {
    /// Entirely outside the clip volume.
    pub clipped_triangles: u64,
    /// Removed by face culling, or zero area.
    pub culled_triangles: u64,
    pub scissor: u64,
    pub alpha_test: u64,
    pub stencil_test: u64,
    pub depth_test: u64,
    /// Colour write mask or colour buffer write disabled.
    pub masked: u64,
}

/// Host time per renderer stage, for profiling.
#[derive(Debug, Default, Clone, Copy)]
pub struct StageTimes {
    pub total: Duration,
    /// Vertex loading and the vertex shader.
    pub vertex: Duration,
    /// The part of `vertex` spent loading attributes from memory.
    pub vertex_load: Duration,
    pub geometry: Duration,
    pub raster: Duration,
    /// The part of `raster` spent shading batches (fragments; on the thread pool when a
    /// batch is split), the rest is triangle setup on the calling thread.
    pub shade: Duration,
    /// The part of `raster` spent opening batches (`raster::begin_batch`: targets, texture
    /// lookups, lighting and combiner state), the rest of setup being per triangle.
    pub batch_open: Duration,
    /// Parts of `batch_open`: binding the render targets, writing back targets that
    /// textures read (and evicting what was written), looking textures up.
    pub batch_bind: Duration,
    pub batch_sync: Duration,
    pub batch_textures: Duration,
    /// Command traversal, including work triggered by register writes.
    pub command_walk: Duration,
    /// Final batch flush and sink end-of-list work.
    pub list_finish: Duration,
    /// The slowest single command list.
    pub max_list: Duration,
}

/// The PICA200 state that persists between command lists.
pub struct Pica {
    pub regs: [u32; regs::COUNT],
    pub vs: ShaderUnit,
    /// The shader unit that runs as the geometry shader (registers 0x280-0x2AD).
    pub gs: ShaderUnit,
    gs_input: GsInput,
    /// Default (fixed) attribute values set through `FIXEDATTRIB_INDEX`/`DATA`.
    pub default_attrs: [[f32; 4]; 16],
    fixed_buf: [u32; 3],
    fixed_count: usize,
    immediate_input: [[f32; 4]; 16],
    immediate_index: usize,
    /// An immediate-mode run just began (for `trace_draws`).
    immediate_run_start: bool,
    immediate_regs_due: bool,
    assembler: PrimitiveAssembler,
    pub stats: PicaStats,
    /// Debug probe (off by default): print the clip-space positions of this many
    /// triangles that clipping removes entirely, with the draw's shader setup.
    pub probe_clipped: u32,
    /// Debug probe `EONRS_PROBE_VS_DIR` (see `vs_probe`).
    vs_probe: Option<vs_probe::VsProbe>,
    /// Fragment lighting lookup tables (`LIGHTING_LUT_DATA`).
    pub luts: lighting::Luts,
    /// Debug trace (off by default): print each draw's render target, viewport, scissor
    /// and texture setup.
    pub trace_draws: bool,
    /// Debug option (off by default): run command lists for their register state but
    /// draw nothing, to reach a late point of a boot fast (`--render-from-vblank`).
    pub skip_draws: bool,
    /// Decoded textures, kept across command lists (checked against memory per list).
    pub textures: TextureCache,
    /// Triangles of the current draw waiting to be shaded together.
    batch: Option<(raster::DrawState, Vec<raster::Tri>)>,
    /// Threads that shade a batch (1 = shade on the calling thread). Defaults to the
    /// number of logical CPUs.
    pub threads: usize,
    pub profile_lists: bool,
    pool: Option<rayon::ThreadPool>,
    /// Another renderer for batches (`eonrs-gpu`, feature `wgpu`): an observer that sees
    /// every batch before it is shaded here, or (when it [replaces shading]) the renderer
    /// that shades them and owns the render targets. `None` by default.
    ///
    /// [replaces shading]: raster::BatchSink::replaces_shading
    pub sink: Option<Box<dyn raster::BatchSink>>,
}

impl Default for Pica {
    fn default() -> Self {
        Self {
            regs: [0; regs::COUNT],
            vs: ShaderUnit::default(),
            gs: ShaderUnit::default(),
            gs_input: GsInput::default(),
            default_attrs: [[0.0, 0.0, 0.0, 1.0]; 16],
            fixed_buf: [0; 3],
            fixed_count: 0,
            immediate_input: [[0.0, 0.0, 0.0, 1.0]; 16],
            immediate_index: 0,
            immediate_run_start: false,
            immediate_regs_due: false,
            assembler: PrimitiveAssembler::default(),
            stats: PicaStats::default(),
            probe_clipped: 0,
            vs_probe: vs_probe::dir().map(|_| vs_probe::VsProbe::default()),
            luts: lighting::Luts::default(),
            trace_draws: false,
            skip_draws: false,
            textures: TextureCache::default(),
            batch: None,
            threads: std::thread::available_parallelism().map_or(1, |n| n.get()),
            profile_lists: false,
            pool: None,
            sink: None,
        }
    }
}

/// What a register write asks of the command list loop.
enum Flow {
    Next,
    /// `FINALIZE`: the list ends.
    Finalize,
    /// `CMDBUF_JUMPn`: continue in command buffer `n`.
    Jump(u32),
}

/// Guard against command buffers that jump to each other forever.
const MAX_JUMPS: u64 = 1 << 16;

/// Work state that lives for one command list: the render targets loaded from memory.
pub(crate) struct Frame<'m> {
    pub(crate) mem: &'m mut dyn GpuMem,
    pub(crate) targets: Targets,
}

/// A batch whose triangles' bounding boxes cover fewer pixels than this is shaded on the
/// calling thread: splitting it would cost more than it saves.
const PARALLEL_MIN_PIXELS: u64 = 4096;

/// A draw with fewer distinct vertices than this runs its vertex shader on the calling
/// thread; larger ones go to the renderer pool in chunks of at least `VERTEX_CHUNK`.
const PARALLEL_MIN_VERTICES: usize = 128;
const VERTEX_CHUNK: usize = 32;

impl Pica {
    pub fn new() -> Self {
        Self::default()
    }

    /// Note a feature a draw needs but this renderer lacks.
    pub(crate) fn unsupported(&mut self, what: &'static str) {
        *self.stats.unsupported.entry(what).or_default() += 1;
    }

    /// Guest memory at `[addr, addr + len)` (physical) is about to be read or written
    /// outside a command list (a display transfer, DMA, memory fill or texture copy):
    /// write back what a replacing sink rendered there. Nothing to do for the software
    /// renderer, whose targets are written back at the end of every list.
    pub fn sync_for_read(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        let Some(sink) = self.sink.as_mut().filter(|s| s.replaces_shading()) else { return };
        let start = Instant::now();
        sink.sync_for_read(mem, addr, len);
        for (a, l) in sink.take_written() {
            self.textures.evict(a, l);
        }
        self.stats.time.total += start.elapsed();
    }

    /// Guest memory at `[addr, addr + len)` (physical) is about to be completely
    /// overwritten outside a command list (e.g. `GX::MemoryFill`): discard fully-covered
    /// GPU targets without a read-back, and sync only partially-overlapping ones.
    pub fn sync_for_overwrite(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        let Some(sink) = self.sink.as_mut().filter(|s| s.replaces_shading()) else { return };
        let start = Instant::now();
        sink.sync_for_overwrite(mem, addr, len);
        for (a, l) in sink.take_written() {
            self.textures.evict(a, l);
        }
        self.stats.time.total += start.elapsed();
    }

    /// Decoded textures that overlap render targets just written back are stale.
    pub(crate) fn evict_written(&mut self, frame: &mut Frame) {
        for (a, l) in frame.targets.take_written() {
            self.textures.evict(a, l);
        }
        if let Some(sink) = &mut self.sink {
            for (a, l) in sink.take_written() {
                self.textures.evict(a, l);
            }
        }
    }

    /// Run a command list (its words, as read from guest memory). Rendering lands in
    /// guest memory by the time this returns.
    pub fn run_command_list(&mut self, words: &[u32], mem: &mut dyn GpuMem) {
        self.stats.command_lists += 1;
        let start = Instant::now();
        self.textures.begin_list();
        if let Some(sink) = &mut self.sink {
            sink.begin_list();
        }
        let mut frame = Frame { mem, targets: Targets::default() };
        // A jump replaces the list being run (the Citra/Azahar convention; GBATEK says only
        // that execution starts at the buffer's address); a buffer returns by jumping back.
        let mut list: std::borrow::Cow<[u32]> = std::borrow::Cow::Borrowed(words);
        let mut jumps = 0u64;
        let walk_start = self.profile_lists.then(Instant::now);
        'lists: loop {
            let mut i = 0;
            let mut jump = None;
            'commands: while i + 1 < list.len() {
                let mut param = list[i];
                let header = list[i + 1];
                let mut reg = header & 0xFFFF;
                let mask = (header >> 16) & 0xF;
                let extra = ((header >> 20) & 0xFF) as usize;
                let consecutive = header >> 31 != 0;
                for k in 0..=extra {
                    if k > 0 {
                        let Some(&w) = list.get(i + 1 + k) else { break };
                        param = w;
                        if consecutive {
                            reg += 1;
                        }
                    }
                    match self.write_reg(reg, param, mask, &mut frame) {
                        Flow::Next => {}
                        Flow::Finalize => break 'lists,
                        Flow::Jump(n) => {
                            jump = Some(n);
                            break 'commands;
                        }
                    }
                }
                // Parameter words after the header are padded to keep commands 8-byte aligned.
                i += 2 + extra + (extra & 1);
            }
            let Some(n) = jump else { break };
            jumps += 1;
            if jumps > MAX_JUMPS {
                self.unsupported("command buffer jump loop");
                break;
            }
            match self.fetch_buffer(n, frame.mem) {
                Some(words) => list = std::borrow::Cow::Owned(words),
                None => {
                    self.unsupported("unmapped command buffer");
                    break;
                }
            }
        }
        let finish_start = walk_start.map(|walk_start| {
            let now = Instant::now();
            self.stats.time.command_walk += now.duration_since(walk_start);
            now
        });
        self.stats.cmdbuf_jumps += jumps;
        self.flush_batch(&mut frame);
        frame.targets.flush(frame.mem);
        if let Some(sink) = &mut self.sink {
            sink.end_list(frame.mem);
        }
        if let Some(start) = finish_start {
            self.stats.time.list_finish += start.elapsed();
        }
        let took = start.elapsed();
        self.stats.time.total += took;
        self.stats.time.max_list = self.stats.time.max_list.max(took);
    }

    /// The words of command buffer `n` (`CMDBUF_ADDRn`, `CMDBUF_SIZEn`).
    fn fetch_buffer(&self, n: u32, mem: &mut dyn GpuMem) -> Option<Vec<u32>> {
        let addr = (self.regs[(id::CMDBUF_ADDR0 + n) as usize] & 0x1FFF_FFFE) * 8;
        let size = ((self.regs[(id::CMDBUF_SIZE0 + n) as usize] & 0x1F_FFFE) * 8) as usize;
        let mut bytes = vec![0u8; size];
        if !mem.read(addr, &mut bytes) {
            return None;
        }
        Some(bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).collect())
    }

    /// Write one register with a byte-enable mask and run what the write triggers.
    fn write_reg(&mut self, reg: u32, value: u32, mask: u32, frame: &mut Frame) -> Flow {
        // A batch shares one register state: any write but immediate-mode vertex data ends it.
        if self.batch.is_some() && !(id::FIXEDATTRIB_DATA0..=id::FIXEDATTRIB_DATA2).contains(&reg) {
            self.flush_batch(frame);
        }
        let Some(slot) = self.regs.get_mut(reg as usize) else { return Flow::Next };
        let bytes: u32 = (0..4).filter(|b| mask >> b & 1 != 0).map(|b| 0xFFu32 << (8 * b)).sum();
        *slot = (*slot & !bytes) | (value & bytes);
        let value = *slot;
        match reg {
            id::FINALIZE => return Flow::Finalize,
            id::CMDBUF_JUMP0 | id::CMDBUF_JUMP1 => return Flow::Jump(reg - id::CMDBUF_JUMP0),
            id::RENDERBUFFER_INVALIDATE | id::RENDERBUFFER_FLUSH => {
                frame.targets.flush(frame.mem);
                if let Some(sink) = self.sink.as_mut().filter(|s| s.replaces_shading()) {
                    sink.flush(frame.mem);
                }
                self.textures.clear();
            }
            id::LIGHTING_LUT_DATA0..=id::LIGHTING_LUT_DATA7 => {
                let index = &mut self.regs[id::LIGHTING_LUT_INDEX as usize];
                self.luts.write(index, value);
            }
            id::DRAWARRAYS => self.draw(false, frame),
            id::DRAWELEMENTS => self.draw(true, frame),
            id::FIXEDATTRIB_INDEX => {
                self.fixed_count = 0;
                self.immediate_index = 0;
                if value & 0xF == 0xF {
                    self.immediate_run_start = true;
                    self.immediate_regs_due = true;
                    self.begin_geometry();
                }
            }
            id::FIXEDATTRIB_DATA0..=id::FIXEDATTRIB_DATA2 => {
                self.fixed_buf[self.fixed_count] = value;
                self.fixed_count += 1;
                if self.fixed_count == 3 {
                    self.fixed_count = 0;
                    self.fixed_attribute(frame);
                }
            }
            id::PRIMITIVE_CONFIG | id::RESTART_PRIMITIVE => self.assembler.restart(),
            id::GSH_BASE..id::VSH_BASE => {
                if reg < id::GSH_BASE + shader::off::END {
                    self.gs.write_reg(reg - id::GSH_BASE, value);
                }
            }
            id::VSH_BOOLUNIFORM..=id::VSH_OPDESCS_DATA7 => {
                self.vs.write_reg(reg - id::VSH_BASE, value);
                // Shared configuration: the GS unit follows the VS block while it is not
                // running as a geometry shader.
                if !regs::gs_config_separate(&self.regs) && !regs::geometry_shader_enabled(&self.regs) {
                    self.gs.write_reg(reg - id::VSH_BASE, value);
                }
            }
            _ => {}
        }
        Flow::Next
    }

    /// The three `FIXEDATTRIB_DATA` words are in: set a default attribute, or feed one
    /// attribute of an immediate-mode vertex.
    fn fixed_attribute(&mut self, frame: &mut Frame) {
        let v = float24::unpack_vec4(&self.fixed_buf);
        let index = (self.regs[id::FIXEDATTRIB_INDEX as usize] & 0xF) as usize;
        if index < 15 {
            self.default_attrs[index] = v;
            let next = (self.regs[id::FIXEDATTRIB_INDEX as usize] & !0xF) | (index as u32 + 1);
            self.regs[id::FIXEDATTRIB_INDEX as usize] = next;
            return;
        }
        // Immediate mode: attributes arrive in order; the last one completes a vertex.
        self.immediate_input[self.immediate_index] = v;
        let last = (self.regs[id::VSH_NUM_ATTR as usize] & 0xF) as usize;
        if self.immediate_index < last {
            self.immediate_index += 1;
            return;
        }
        self.immediate_index = 0;
        self.stats.immediate_vertices += 1;
        let mut inputs = [[0.0, 0.0, 0.0, 1.0]; 16];
        for (attr, value) in self.immediate_input.iter().enumerate().take(last + 1) {
            inputs[regs::input_register(&self.regs, attr)] = *value;
        }
        let out = self.vs.run(&inputs);
        if self.trace_draws && !self.skip_draws {
            self.trace_immediate(&inputs[..=last], &out);
        }
        let mut assembler = std::mem::take(&mut self.assembler);
        self.assemble(&out, &mut assembler, frame);
        self.assembler = assembler;
    }

    /// Prepare the geometry shader input stage for a new draw (or immediate-mode run).
    fn begin_geometry(&mut self) {
        if !regs::geometry_shader_enabled(&self.regs) {
            return;
        }
        self.stats.gs_draws += 1;
        // INPUTBUFFER_CONFIG bit 27 marks a unit configured as a geometry shader.
        if self.gs.input_config >> 27 & 1 == 0 {
            self.unsupported("geometry shader unit not in GS mode");
        }
        let config = regs::GsConfig::from_regs(&self.regs);
        if config.is_none() {
            self.unsupported("unknown geometry shader mode");
        }
        self.gs_input.reset(config);
    }

    /// One vertex shader output vertex goes on to primitive assembly, through the
    /// geometry shader when it is in use.
    fn assemble(&mut self, vs_out: &[Vec4; 16], assembler: &mut PrimitiveAssembler, frame: &mut Frame) {
        if !regs::geometry_shader_enabled(&self.regs) {
            let mask = self.regs[id::VSH_OUTMAP_MASK as usize] as u16;
            let v = raster::map_outputs(&self.regs, mask, vs_out);
            if let Some(tri) = assembler.push(v, regs::primitive_mode(&self.regs)) {
                self.draw_triangle(&tri, frame);
            }
            return;
        }
        let vs_mask = self.regs[id::VSH_OUTMAP_MASK as usize] as u16;
        let attrs = geometry::compact_outputs(vs_out, vs_mask, regs::vs_output_count(&self.regs));
        let Some(input) = self.gs_input.submit_vertex(&mut self.gs, &attrs) else { return };
        self.stats.gs_invocations += 1;
        let start = Instant::now();
        self.gs.run_with(&input, Some(&mut self.gs_input.emitter));
        self.stats.time.geometry += start.elapsed();
        let emitted = std::mem::take(&mut self.gs_input.emitter.triangles);
        let gs_mask = self.regs[id::GSH_OUTMAP_MASK as usize] as u16;
        for t in &emitted {
            self.stats.gs_triangles += 1;
            if t.winding {
                assembler.set_winding();
            }
            for v in &t.vertices {
                let out = raster::map_outputs(&self.regs, gs_mask, v);
                if let Some(tri) = assembler.push(out, regs::PrimitiveMode::Geometry) {
                    self.draw_triangle(&tri, frame);
                }
            }
        }
        self.gs_input.emitter.triangles = emitted;
        self.gs_input.emitter.triangles.clear();
    }

    /// `DRAWARRAYS` / `DRAWELEMENTS`.
    /// `--trace-draws`: one immediate-mode vertex (inputs, outputs) with the fragment
    /// state that decides what it writes: blend/logic op, the six combiner stages and the
    /// colour buffer access.
    fn trace_immediate(&mut self, inputs: &[Vec4], out: &[Vec4; 16]) {
        let r = &self.regs;
        if std::mem::take(&mut self.immediate_run_start) {
            let tev: Vec<String> = (0..6).map(|i| {
                let b = id::texenv(i) as usize;
                format!("{:08X}/{:08X}/{:08X}/{:08X}/{:08X}", r[b], r[b + 1], r[b + 2], r[b + 3], r[b + 4])
            }).collect();
            eprintln!(
                "pica immediate | fragment ops 0x100-0x107 {:08X?} | cb read {:X} write {:X} | tev {}",
                &r[0x100..0x108],
                r[id::COLORBUFFER_READ as usize], r[id::COLORBUFFER_WRITE as usize], tev.join(" ")
            );
        }
        if self.immediate_regs_due {
            self.immediate_regs_due = false;
            let r = &self.regs;
            let dump = |lo: usize, hi: usize| (lo..hi).filter(|&i| r[i] != 0).map(|i| format!("{i:03X}={:08X}", r[i])).collect::<Vec<_>>().join(" ");
            eprintln!("pica immediate regs outmap {} | tex {}", dump(0x4F, 0x5F), dump(0x80, 0xBF));
        }
        eprintln!("pica immediate vertex in {inputs:?} out o0 {:?} o1 {:?} o2 {:?}", out[0], out[1], out[2]);
    }

    fn trace_draw(&self, indexed: bool) {
        let r = &self.regs;
        let fb = regs::FramebufferConfig::from_regs(r);
        let xy = r[id::VIEWPORT_XY as usize];
        let (s1, s2) = (r[id::SCISSORTEST_POS1 as usize], r[id::SCISSORTEST_POS2 as usize]);
        let tex = r[id::TEXUNIT_CONFIG as usize];
        let t0 = texture::Unit::from_regs(r, 0);
        eprintln!(
            "pica draw #{} {} n={} cb 0x{:08X} {}x{} fmt {} db 0x{:08X} | vp {}x{} at ({},{}) | scissor mode {} ({},{})-({},{}) | tex 0x{:X} t0 0x{:08X} {}x{} fmt {} wrap {}/{} | blend {:X}/{:X} alpha {:X} stencil {:X} depth {:X} | light {} gs {} cull {}",
            self.stats.draws,
            if indexed { "elements" } else { "arrays" },
            r[id::NUMVERTICES as usize],
            fb.color_addr,
            fb.width,
            fb.height,
            fb.color_format,
            fb.depth_addr,
            regs::f24(r, id::VIEWPORT_WIDTH) * 2.0,
            regs::f24(r, id::VIEWPORT_HEIGHT) * 2.0,
            regs::s10(xy),
            regs::s10(xy >> 16),
            r[id::SCISSORTEST_MODE as usize] & 3,
            s1 & 0x3FF,
            (s1 >> 16) & 0x3FF,
            s2 & 0x3FF,
            (s2 >> 16) & 0x3FF,
            tex & 0x7,
            t0.addr,
            t0.width,
            t0.height,
            t0.format,
            t0.wrap_s,
            t0.wrap_t,
            r[id::COLOR_OPERATION as usize],
            r[id::BLEND_FUNC as usize],
            r[id::ALPHA_TEST as usize],
            r[id::STENCIL_TEST as usize],
            r[id::DEPTH_COLOR_MASK as usize],
            r[id::LIGHTING_ENABLE as usize] & 1,
            u8::from(regs::geometry_shader_enabled(r)),
            r[id::FACECULLING_CONFIG as usize] & 3,
        );
    }

    fn draw(&mut self, indexed: bool, frame: &mut Frame) {
        self.stats.draws += 1;
        if self.skip_draws {
            return;
        }
        if self.trace_draws {
            self.trace_draw(indexed);
        }
        self.begin_geometry();
        let gs = regs::geometry_shader_enabled(&self.regs);
        let loader = vertex::Loader::new(&self.regs, &self.default_attrs);
        let count = self.regs[id::NUMVERTICES as usize];
        let first = self.regs[id::VERTEX_OFFSET as usize];
        let index_cfg = self.regs[id::INDEXBUFFER_CONFIG as usize];
        let index_addr = loader.base.wrapping_add(index_cfg & 0x0FFF_FFFF);
        let wide = index_cfg >> 31 != 0;
        let mut assembler = PrimitiveAssembler::default();
        if !gs && self.probe_clipped == 0 {
            self.draw_vertices(indexed, &loader, frame, &mut assembler);
            return;
        }
        let mut cache: std::collections::HashMap<u32, [Vec4; 16]> = std::collections::HashMap::new();
        for n in 0..count.min(0x10_0000) {
            let index = if indexed {
                let mut b = [0u8; 2];
                let size = if wide { 2 } else { 1 };
                if !frame.mem.read(index_addr + n * size, &mut b[..size as usize]) {
                    self.unsupported("unmapped index buffer");
                    return;
                }
                u32::from(u16::from_le_bytes(b))
            } else {
                first.wrapping_add(n)
            };
            if gs && indexed && self.gs_input.needs_index() {
                self.gs_input.submit_index(&mut self.gs, index);
                continue;
            }
            let out = match cache.get(&index) {
                Some(v) => *v,
                None => {
                    let start = Instant::now();
                    let inputs = loader.load(index, &self.regs, frame.mem);
                    let v = self.vs.run(&inputs);
                    self.stats.time.vertex += start.elapsed();
                    if self.probe_clipped > 0 && v[0].iter().any(|x| x.is_nan()) {
                        self.probe_clipped = 0;
                        self.vs.run_traced(&inputs);
                        let used: Vec<(usize, Vec4)> = self.vs.floats.iter().copied().enumerate().filter(|(_, f)| f.iter().any(|x| !x.is_finite())).collect();
                        eprintln!("non-finite float uniforms: {used:?}");
                    }
                    cache.insert(index, v);
                    v
                }
            };
            self.assemble(&out, &mut assembler, frame);
        }
        self.flush_batch(frame);
    }

    /// The draw's vertices without a geometry shader: read the indices, load each distinct
    /// vertex once (in first-use order), run the vertex shader on them (in parallel on the
    /// renderer pool when there are enough), then assemble in index order. The shader
    /// keeps no state between vertices, so the outputs are the same as running them one by
    /// one. An unmapped index buffer stops the draw after the vertices before it, leaving
    /// the batch open, as a vertex-by-vertex loop would.
    fn draw_vertices(&mut self, indexed: bool, loader: &vertex::Loader, frame: &mut Frame, assembler: &mut PrimitiveAssembler) {
        let count = self.regs[id::NUMVERTICES as usize].min(0x10_0000);
        let first = self.regs[id::VERTEX_OFFSET as usize];
        let index_cfg = self.regs[id::INDEXBUFFER_CONFIG as usize];
        let index_addr = loader.base.wrapping_add(index_cfg & 0x0FFF_FFFF);
        let wide = index_cfg >> 31 != 0;
        let start = Instant::now();
        let mut slots: Vec<u32> = Vec::with_capacity(count as usize);
        let mut distinct: Vec<u32> = Vec::new();
        let mut seen: std::collections::HashMap<u32, u32> = std::collections::HashMap::new();
        let mut unmapped = false;
        if indexed {
            let size = if wide { 2 } else { 1 };
            let mut raw = vec![0u8; (count * size) as usize];
            // Whole buffer at once when it is mapped, else index by index up to the gap.
            let whole = frame.mem.read(index_addr, &mut raw);
            for n in 0..count {
                let at = (n * size) as usize;
                if !whole && !frame.mem.read(index_addr + n * size, &mut raw[at..at + size as usize]) {
                    unmapped = true;
                    break;
                }
                let index = if wide { u32::from(u16::from_le_bytes([raw[at], raw[at + 1]])) } else { u32::from(raw[at]) };
                let next = distinct.len() as u32;
                let slot = *seen.entry(index).or_insert(next);
                if slot == next {
                    distinct.push(index);
                }
                slots.push(slot);
            }
        } else {
            distinct.extend((0..count).map(|n| first.wrapping_add(n)));
            slots.extend(0..count);
        }
        let load = Instant::now();
        let inputs: Vec<[Vec4; 16]> = distinct.iter().map(|&i| loader.load(i, &self.regs, frame.mem)).collect();
        self.stats.time.vertex_load += load.elapsed();
        let vs_start = Instant::now();
        let outputs: Vec<[Vec4; 16]> = if self.threads > 1 && inputs.len() >= PARALLEL_MIN_VERTICES {
            if self.pool.as_ref().is_none_or(|p| p.current_num_threads() != self.threads) {
                self.pool = rayon::ThreadPoolBuilder::new().num_threads(self.threads).thread_name(|i| format!("pica-raster-{i}")).build().ok();
            }
            let vs = &self.vs;
            match &self.pool {
                Some(pool) => pool.install(|| {
                    use rayon::prelude::*;
                    inputs.par_iter().with_min_len(VERTEX_CHUNK).map(|i| vs.run(i)).collect()
                }),
                None => inputs.iter().map(|i| vs.run(i)).collect(),
            }
        } else {
            inputs.iter().map(|i| self.vs.run(i)).collect()
        };
        let vs_time = vs_start.elapsed();
        self.stats.time.vertex += start.elapsed();
        if let Some(probe) = self.vs_probe.as_mut() {
            let h = Instant::now();
            let _ = vs_probe::program_hash(&self.vs);
            let hash_time = h.elapsed();
            probe.record(&self.vs, &inputs, vs_time, hash_time);
            if self.stats.draws % 20_000 == 0 {
                probe.flush();
            }
        }
        for &slot in &slots {
            self.assemble(&outputs[slot as usize], assembler, frame);
        }
        if unmapped {
            self.unsupported("unmapped index buffer");
            return;
        }
        self.flush_batch(frame);
    }

    /// Set up one triangle and add it to the open batch (opened for the current
    /// registers if there is none).
    fn draw_triangle(&mut self, tri: &[OutputVertex; 3], frame: &mut Frame) {
        self.stats.triangles += 1;
        if self.skip_draws {
            return;
        }
        let start = Instant::now();
        let (state, mut tris) = match self.batch.take() {
            Some(b) => b,
            None => {
                let opened = raster::begin_batch(self, frame);
                self.stats.time.batch_open += start.elapsed();
                match opened {
                    Some(state) => (state, Vec::new()),
                    None => {
                        self.stats.time.raster += start.elapsed();
                        return;
                    }
                }
            }
        };
        raster::setup_triangle(self, &state, tri, &mut tris);
        self.batch = Some((state, tris));
        self.stats.time.raster += start.elapsed();
    }

    /// Shade the open batch into the render targets: on this thread when it is small,
    /// else split into bands of 8-pixel tile rows shaded in parallel. Bands own disjoint
    /// rows and keep the triangles' order, so the result is the same either way.
    fn flush_batch(&mut self, frame: &mut Frame) {
        let Some((state, tris)) = self.batch.take() else { return };
        if tris.is_empty() {
            return;
        }
        if self.trace_draws {
            let (mut x0, mut x1, mut y0, mut y1) = (u32::MAX, 0u32, u32::MAX, 0u32);
            let (mut u0, mut u1, mut v0, mut v1) = (f32::INFINITY, f32::NEG_INFINITY, f32::INFINITY, f32::NEG_INFINITY);
            for t in &tris {
                x0 = x0.min(t.min_x);
                x1 = x1.max(t.max_x);
                y0 = y0.min(t.min_y);
                y1 = y1.max(t.max_y);
                for v in &t.v {
                    let s = v.attr[raster::sem::TC0] / v.inv_w;
                    let tt = v.attr[raster::sem::TC0 + 1] / v.inv_w;
                    u0 = u0.min(s);
                    u1 = u1.max(s);
                    v0 = v0.min(tt);
                    v1 = v1.max(tt);
                }
            }
            eprintln!("  -> batch tris={} screen ({x0}..{x1}, {y0}..{y1}) uv ({u0:.3}..{u1:.3}, {v0:.3}..{v1:.3})", tris.len());
        }
        let start = Instant::now();
        self.stats.batches += 1;
        if let Some(sink) = &mut self.sink {
            if sink.batch(&raster::export(&state, &tris, &self.luts), frame.mem) {
                let took = start.elapsed();
                self.stats.time.raster += took;
                self.stats.time.shade += took;
                return;
            }
        }
        let pixels: u64 = tris.iter().map(|t| u64::from(t.max_x - t.min_x) * u64::from(t.max_y - t.min_y)).sum();
        let fb = state.fb;
        let mut counts = raster::FragCounts::default();
        let (mut color_dirty, mut depth_dirty) = (false, false);
        if self.threads <= 1 || pixels < PARALLEL_MIN_PIXELS {
            let mut bands = frame.targets.bands(&fb, u32::MAX);
            for band in &mut bands {
                counts.add(&raster::rasterize(&state, &self.luts, tris.iter(), band));
                let (c, d) = band.dirty();
                (color_dirty, depth_dirty) = (color_dirty | c, depth_dirty | d);
            }
        } else {
            self.stats.parallel_batches += 1;
            if self.pool.as_ref().is_none_or(|p| p.current_num_threads() != self.threads) {
                    self.pool = rayon::ThreadPoolBuilder::new().num_threads(self.threads).thread_name(|i| format!("pica-raster-{i}")).build().ok();
            }
            let mut bands = frame.targets.bands(&fb, 1);
            // Bin the triangles: each band gets the ones whose rows it holds, in order.
            let mut bins: Vec<Vec<u32>> = vec![Vec::new(); bands.len()];
            for (i, t) in tris.iter().enumerate() {
                for (band, bin) in bands.iter().zip(&mut bins) {
                    if t.min_y < band.y1 && t.max_y > band.y0 {
                        bin.push(i as u32);
                    }
                }
            }
            let (luts, state, tris) = (&self.luts, &state, &tris);
            let shade = |(band, bin): (&mut fragment::Band, &Vec<u32>)| {
                let n = raster::rasterize(state, luts, bin.iter().map(|&i| &tris[i as usize]), band);
                (n, band.dirty())
            };
            let results: Vec<_> = match &self.pool {
                Some(pool) => pool.install(|| {
                    use rayon::prelude::*;
                    bands.par_iter_mut().zip(bins.par_iter()).map(shade).collect()
                }),
                None => bands.iter_mut().zip(bins.iter()).map(shade).collect(),
            };
            for (n, (c, d)) in results {
                counts.add(&n);
                (color_dirty, depth_dirty) = (color_dirty | c, depth_dirty | d);
            }
        }
        frame.targets.mark_dirty(color_dirty, depth_dirty);
        self.stats.fragments += counts.written;
        let d = &mut self.stats.dropped;
        d.scissor += counts.scissor;
        d.alpha_test += counts.alpha_test;
        d.stencil_test += counts.stencil_test;
        d.depth_test += counts.depth_test;
        d.masked += counts.masked;
        let took = start.elapsed();
        self.stats.time.raster += took;
        self.stats.time.shade += took;
    }
}
