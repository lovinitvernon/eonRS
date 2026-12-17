//! The wgpu side (feature `wgpu`): draws PICA batches into GPU-resident render targets in
//! place of the software renderer, and keeps them in step with guest memory.
//!
//! **Surfaces.** Each guest colour or depth buffer the PICA renders to (address, size,
//! format) has a GPU texture: RGBA8 for colour, 32-bit float depth (+ 8-bit stencil when
//! the adapter has `Depth32FloatStencil8`) for depth. Depth values are the stored integers
//! times 2^-24 ([`formats::DEPTH_UNIT`]), so the depth test is exact.
//!
//! **Guest memory to GPU.** The first time a surface is used in a command list, its guest
//! bytes are read and compared with a snapshot of what the surface last held in memory
//! (after its last upload or write-back). If the CPU, a memory fill, a DMA or a display
//! transfer changed them, the surface is uploaded again (colour by a texture write, depth
//! and stencil by a full-screen pass).
//!
//! **GPU to guest memory.** A surface that drew is newer than memory ("dirty"). It is
//! read back, re-tiled into the PICA format and written to memory when something needs
//! the pixels: a texture read that overlaps it (`sync_for_read` from `eonrs-pica`), a
//! display transfer, DMA, fill or texture copy that touches it (`eonrs-runtime` calls
//! `Pica::sync_for_read`), `RENDERBUFFER_FLUSH`/`INVALIDATE`, or another surface over the
//! same memory being drawn to. CPU reads of a dirty surface that go through none of those
//! see stale memory (none known; such a change of memory under a dirty surface is counted
//! as a conflict, and memory wins).

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use eonrs_pica::fragment::overlaps;
use eonrs_pica::raster::{BatchSink, BatchView, SinkStats};
use eonrs_pica::texture::Texture;
use eonrs_pica::GpuMem;

use crate::convert::{self, Compare, Equation, Factor, PipelineKey, ShaderKey, TargetCaps};
use crate::formats;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const SAMPLED_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Uint;
const LUT_BYTES: u64 = (eonrs_pica::lighting::lut::COUNT * 256 * 4) as u64;
/// Clean surfaces kept beyond this many are dropped, least recently used first.
const MAX_SURFACES: usize = 48;

/// Full-screen passes that load guest depth and stencil into a depth surface.
const UPLOAD_SHADER: &str = r#"
@group(0) @binding(0) var src: texture_2d<u32>;

@vertex
fn vs_main(@builtin(vertex_index) i: u32) -> @builtin(position) vec4<f32> {
    let x = f32((i << 1u) & 2u) * 2.0 - 1.0;
    let y = f32(i & 2u) * 2.0 - 1.0;
    return vec4<f32>(x, y, 0.5, 1.0);
}

@fragment
fn fs_depth(@builtin(position) p: vec4<f32>) -> @builtin(frag_depth) f32 {
    return f32(textureLoad(src, vec2<i32>(p.xy), 0).x) / 16777216.0;
}
"#;

struct Surface {
    addr: u32,
    width: u32,
    height: u32,
    format: u32,
    depth: bool,
    texture: wgpu::Texture,
    /// Guest bytes as of the last upload or write-back.
    snapshot: Vec<u8>,
    /// Drawn to since: newer than guest memory.
    dirty: bool,
    /// List epoch of the last check against memory.
    checked: u64,
    /// Write-tracking epoch when `snapshot` was last synced with guest memory.
    synced_epoch: Option<u64>,
}

impl Surface {
    fn len(&self) -> u32 {
        let bpp = if self.depth { formats::depth_bpp(self.format) } else { formats::color_bpp(self.format) };
        self.width * self.height * bpp
    }
}

/// Uniform blocks sit at multiples of this in the per-submission uniform buffer (the
/// usual dynamic offset alignment, 256, rounded up to hold one block).
const UNIFORM_STRIDE: usize = (convert::UNIFORM_ROWS * 16).next_multiple_of(256);

/// A batch recorded at submit time.
struct PendingDraw {
    pipeline: wgpu::RenderPipeline,
    /// (colour surface, depth surface, width, height): draws with the same share a pass.
    target: (usize, Option<usize>, u32, u32),
    color_view: wgpu::TextureView,
    depth_view: wgpu::TextureView,
    tex_key: [usize; 3],
    views: [wgpu::TextureView; 3],
    luts: (u64, wgpu::Buffer),
    first_vertex: u32,
    count: u32,
    uniform_offset: u32,
    blend_constant: [f64; 4],
    stencil_ref: u32,
}

/// Compiled pipelines kept on disk between runs.
struct PipelineDiskCache {
    cache: wgpu::PipelineCache,
    path: std::path::PathBuf,
    /// Bytes read at start.
    loaded: usize,
    /// New pipelines since the last save.
    dirty: bool,
}

impl PipelineDiskCache {
    fn save(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let Some(data) = self.cache.get_data() else { return };
        let tmp = self.path.with_extension("tmp");
        let ok = self.path.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| std::fs::write(&tmp, &data)).and_then(|_| std::fs::rename(&tmp, &self.path));
        if let Err(e) = ok {
            eprintln!("gpu: pipeline cache {}: {e}", self.path.display());
        }
    }
}

struct UploadPipelines {
    layout: wgpu::BindGroupLayout,
    depth: wgpu::RenderPipeline,
    /// One per stencil bit (write mask 1 << k).
    stencil_bits: Vec<wgpu::RenderPipeline>,
}

#[derive(Default, Debug, Clone, Copy)]
struct Counters {
    uploads: u64,
    write_backs: u64,
    /// Waits for read-backs, by cause.
    waits_gx: u64,
    waits_texture: u64,
    waits_flush: u64,
    waits_alias: u64,
    conflicts: u64,
    flushes: u64,
    texture_uploads: u64,
    skipped_unmapped: u64,
}

/// Why surfaces are written back.
#[derive(Clone, Copy)]
enum Cause {
    /// A GX command (display transfer, DMA, fill, texture copy) outside command lists.
    Gx,
    /// A texture read inside a command list.
    Texture,
    Flush,
    /// Another surface over the same memory is about to be used.
    Alias,
}

/// Draws PICA batches on the GPU.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    modules: HashMap<ShaderKey, wgpu::ShaderModule>,
    pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
    upload: UploadPipelines,
    depth_format: wgpu::TextureFormat,
    has_stencil: bool,
    surfaces: Vec<Surface>,
    /// Depth attachments for batches without a depth buffer, by size.
    scratch_depth: HashMap<(u32, u32), wgpu::Texture>,
    /// Sampled textures by the address of the decoded texture `eonrs-pica` caches.
    textures: HashMap<usize, (Arc<Texture>, wgpu::TextureView)>,
    dummy: wgpu::TextureView,
    luts: (u64, wgpu::Buffer),
    encoder: Option<wgpu::CommandEncoder>,
    cache: Option<PipelineDiskCache>,
    /// Draws waiting for the next submit, and their vertex and uniform data.
    pending: Vec<PendingDraw>,
    vertex_data: Vec<f32>,
    uniform_data: Vec<u32>,
    /// Render passes recorded.
    passes: u64,
    epoch: u64,
    /// Inside a command list (texture syncs) or between lists (GX command syncs).
    in_list: bool,
    written: Vec<(u32, u32)>,
    counters: Counters,
    /// Host time waiting for read-backs, and converting them into guest memory.
    wait: Duration,
    convert: Duration,
    pub profile_lists: bool,
    encode_cpu: Duration,
    submit_cpu: Duration,
    texture_readback: Duration,
    cache_save: Duration,
    /// Host time checking surfaces against memory and uploading them.
    check: Duration,
    /// Host time compiling shaders and pipelines.
    pipeline_time: Duration,
    /// Shade in place of the software renderer (default). `false` only observes.
    pub replace: bool,
    /// Write every drawn surface back at `RENDERBUFFER_FLUSH`/`INVALIDATE` (off by
    /// default). Games write those registers after nearly every draw; the pixels are
    /// written back anyway before any GX command or texture read touches them, so a
    /// flush only matters to CPU code reading a render target directly.
    pub sync_on_flush: bool,
    /// Batches drawn, and what drawn batches used that is not translated yet.
    pub batches: u64,
    pub unsupported: std::collections::BTreeMap<&'static str, u64>,
    pub adapter_name: String,
}

impl GpuRenderer {
    /// A renderer on the default adapter, or why there is none.
    pub fn new() -> Result<Self, String> {
        Self::with_cache_dir(None)
    }

    /// Like [`GpuRenderer::new`], keeping compiled pipelines in a cache file under `dir`
    /// across runs where the backend supports it (Vulkan): a pipeline takes ~0.1 s to
    /// compile, and a new scene needs several.
    pub fn with_cache_dir(dir: Option<&std::path::Path>) -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            ..Default::default()
        }))
        .map_err(|e| format!("no GPU adapter: {e}"))?;
        let info = adapter.get_info();
        let adapter_name = format!("{} ({:?})", info.name, info.backend);
        let has_stencil = adapter.features().contains(wgpu::Features::DEPTH32FLOAT_STENCIL8);
        let cache_file = match (dir, wgpu::util::pipeline_cache_key(&info)) {
            (Some(d), Some(key)) if adapter.features().contains(wgpu::Features::PIPELINE_CACHE) => Some(d.join(format!("{key}.bin"))),
            _ => None,
        };
        let required_features = adapter.features() & (wgpu::Features::DEPTH32FLOAT_STENCIL8 | if cache_file.is_some() { wgpu::Features::PIPELINE_CACHE } else { wgpu::Features::empty() });
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_features, ..Default::default() }))
            .map_err(|e| format!("no GPU device: {e}"))?;
        let depth_format = if has_stencil { wgpu::TextureFormat::Depth32FloatStencil8 } else { wgpu::TextureFormat::Depth32Float };
        let tex_entry = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Uint,
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pica batch"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: true, min_binding_size: wgpu::BufferSize::new(convert::UNIFORM_ROWS as u64 * 16) },
                    count: None,
                },
                tex_entry(1),
                tex_entry(2),
                tex_entry(3),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Storage { read_only: true }, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pica batch"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let upload = upload_pipelines(&device, depth_format, has_stencil, &tex_entry(0));
        let dummy = sampled_texture(&device, &queue, 1, 1, &[[0; 4]]).create_view(&Default::default());
        let luts = (u64::MAX, init_buffer(&device, &vec![0u8; LUT_BYTES as usize], wgpu::BufferUsages::STORAGE));
        let cache = cache_file.map(|path| {
            let data = std::fs::read(&path).ok();
            // SAFETY: the data was written by `PipelineCache::get_data` for this adapter key
            // (vendor and device); `fallback` makes the driver ignore data it rejects
            // (another driver version, a damaged file).
            let cache = unsafe { device.create_pipeline_cache(&wgpu::PipelineCacheDescriptor { label: Some("pica pipelines"), data: data.as_deref(), fallback: true }) };
            PipelineDiskCache { cache, path, loaded: data.map_or(0, |d| d.len()), dirty: false }
        });
        Ok(Self {
            device,
            queue,
            layout,
            pipeline_layout,
            modules: HashMap::new(),
            pipelines: HashMap::new(),
            upload,
            depth_format,
            has_stencil,
            surfaces: Vec::new(),
            scratch_depth: HashMap::new(),
            textures: HashMap::new(),
            dummy,
            luts,
            encoder: None,
            cache,
            pending: Vec::new(),
            vertex_data: Vec::new(),
            uniform_data: Vec::new(),
            passes: 0,
            epoch: 1,
            in_list: false,
            written: Vec::new(),
            counters: Counters::default(),
            wait: Duration::ZERO,
            convert: Duration::ZERO,
            profile_lists: false,
            encode_cpu: Duration::ZERO,
            submit_cpu: Duration::ZERO,
            texture_readback: Duration::ZERO,
            cache_save: Duration::ZERO,
            check: Duration::ZERO,
            pipeline_time: Duration::ZERO,
            replace: true,
            sync_on_flush: false,
            batches: 0,
            unsupported: Default::default(),
            adapter_name,
        })
    }

    fn encoder(&mut self) -> &mut wgpu::CommandEncoder {
        let device = &self.device;
        self.encoder.get_or_insert_with(|| device.create_command_encoder(&Default::default()))
    }

    /// Hand recorded work to the GPU.
    fn submit(&mut self) {
        self.encode_pending();
        if let Some(enc) = self.encoder.take() {
            self.submit_encoder(enc);
        }
    }

    fn submit_encoder(&mut self, encoder: wgpu::CommandEncoder) {
        let start = self.profile_lists.then(Instant::now);
        self.queue.submit([encoder.finish()]);
        if let Some(start) = start {
            self.submit_cpu += start.elapsed();
        }
    }

    /// Record the queued draws: one vertex and one uniform buffer for all of them, one
    /// render pass per run of draws into the same targets.
    fn encode_pending(&mut self) {
        if self.pending.is_empty() {
            return;
        }
        let start = self.profile_lists.then(Instant::now);
        let pending = std::mem::take(&mut self.pending);
        let vbytes: Vec<u8> = self.vertex_data.drain(..).flat_map(f32::to_le_bytes).collect();
        let ubytes: Vec<u8> = self.uniform_data.drain(..).flat_map(u32::to_le_bytes).collect();
        let vbuf = init_buffer(&self.device, &vbytes, wgpu::BufferUsages::VERTEX);
        let ubuf = init_buffer(&self.device, &ubytes, wgpu::BufferUsages::UNIFORM);
        // One bind group per distinct (textures, LUT buffer).
        let mut groups: Vec<(([usize; 3], u64), wgpu::BindGroup)> = Vec::new();
        let mut group_of = Vec::with_capacity(pending.len());
        for d in &pending {
            let key = (d.tex_key, d.luts.0);
            let i = match groups.iter().position(|(k, _)| *k == key) {
                Some(i) => i,
                None => {
                    let g = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("pica batch"),
                        layout: &self.layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding { buffer: &ubuf, offset: 0, size: wgpu::BufferSize::new(convert::UNIFORM_ROWS as u64 * 16) }),
                            },
                            wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&d.views[0]) },
                            wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::TextureView(&d.views[1]) },
                            wgpu::BindGroupEntry { binding: 3, resource: wgpu::BindingResource::TextureView(&d.views[2]) },
                            wgpu::BindGroupEntry { binding: 4, resource: d.luts.1.as_entire_binding() },
                        ],
                    });
                    groups.push((key, g));
                    groups.len() - 1
                }
            };
            group_of.push(i);
        }
        let has_stencil = self.has_stencil;
        let mut passes = 0;
        let enc = self.encoder();
        let mut i = 0;
        while i < pending.len() {
            let first = &pending[i];
            let end = i + pending[i..].iter().take_while(|d| d.target == first.target).count();
            passes += 1;
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pica batches"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &first.color_view,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &first.depth_view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: has_stencil.then_some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                }),
                ..Default::default()
            });
            pass.set_vertex_buffer(0, vbuf.slice(..));
            for (d, g) in pending[i..end].iter().zip(&group_of[i..end]) {
                pass.set_pipeline(&d.pipeline);
                let c = d.blend_constant;
                pass.set_blend_constant(wgpu::Color { r: c[0], g: c[1], b: c[2], a: c[3] });
                pass.set_stencil_reference(d.stencil_ref);
                pass.set_bind_group(0, &groups[*g].1, &[d.uniform_offset]);
                pass.draw(d.first_vertex..d.first_vertex + d.count, 0..1);
            }
            i = end;
        }
        self.passes += passes;
        if let Some(start) = start {
            self.encode_cpu += start.elapsed();
        }
    }

    fn pipeline(&mut self, key: PipelineKey) -> wgpu::RenderPipeline {
        if let Some(p) = self.pipelines.get(&key) {
            return p.clone();
        }
        let made = Instant::now();
        let device = &self.device;
        let module = self
            .modules
            .entry(key.shader)
            .or_insert_with(|| device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("pica batch"), source: wgpu::ShaderSource::Wgsl(convert::wgsl(&key.shader).into()) }))
            .clone();
        let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x4, 3 => Float32x4, 4 => Float32x4, 5 => Float32x4];
        let stencil = match key.stencil {
            Some(s) => {
                let face = wgpu::StencilFaceState { compare: compare(s.compare), fail_op: stencil_op(s.fail), depth_fail_op: stencil_op(s.depth_fail), pass_op: stencil_op(s.pass) };
                wgpu::StencilState { front: face, back: face, read_mask: u32::from(s.read_mask), write_mask: u32::from(s.write_mask) }
            }
            None => Default::default(),
        };
        let p = device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("pica batch"),
            layout: Some(&self.pipeline_layout),
            vertex: wgpu::VertexState {
                module: &module,
                entry_point: Some("vs_main"),
                compilation_options: Default::default(),
                buffers: &[Some(wgpu::VertexBufferLayout {
                    array_stride: (convert::VERTEX_WORDS * 4) as u64,
                    step_mode: wgpu::VertexStepMode::Vertex,
                    attributes: &attrs,
                })],
            },
            primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
            depth_stencil: Some(wgpu::DepthStencilState {
                format: self.depth_format,
                depth_write_enabled: Some(key.depth_write),
                depth_compare: Some(compare(key.depth_compare)),
                stencil,
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState {
                module: &module,
                entry_point: Some("fs_main"),
                compilation_options: Default::default(),
                targets: &[Some(wgpu::ColorTargetState {
                    format: COLOR_FORMAT,
                    blend: key.blend.map(|(c, a)| wgpu::BlendState { color: blend(c), alpha: blend(a) }),
                    write_mask: wgpu::ColorWrites::from_bits_truncate(u32::from(key.color_mask)),
                })],
            }),
            multiview_mask: None,
            cache: self.cache.as_ref().map(|c| &c.cache),
        });
        if let Some(c) = &mut self.cache {
            c.dirty = true;
        }
        self.pipelines.insert(key, p.clone());
        self.pipeline_time += made.elapsed();
        p
    }

    fn make_texture(&self, width: u32, height: u32, depth: bool) -> wgpu::Texture {
        self.device.create_texture(&wgpu::TextureDescriptor {
            label: Some(if depth { "pica depth" } else { "pica colour" }),
            size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: if depth { self.depth_format } else { COLOR_FORMAT },
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
            texture_binding_view_dimension: None,
        })
    }

    /// The surface for a guest buffer, checked against memory once per list. `None` when
    /// the buffer is not in guest memory.
    fn bind_surface(&mut self, mem: &mut dyn GpuMem, addr: u32, width: u32, height: u32, format: u32, depth: bool) -> Option<usize> {
        let found = self.surfaces.iter().position(|s| s.addr == addr && s.width == width && s.height == height && s.format == format && s.depth == depth);
        let idx = match found {
            Some(i) => i,
            None => {
                let texture = self.make_texture(width, height, depth);
                self.surfaces.push(Surface { addr, width, height, format, depth, texture, snapshot: Vec::new(), dirty: false, checked: 0, synced_epoch: None });
                self.surfaces.len() - 1
            }
        };
        if self.surfaces[idx].checked == self.epoch {
            return Some(idx);
        }
        // Another surface over the same memory that drew goes to memory first.
        let len = self.surfaces[idx].len();
        let others: Vec<usize> = (0..self.surfaces.len()).filter(|&j| j != idx && self.surfaces[j].dirty && overlaps(self.surfaces[j].addr, self.surfaces[j].len(), addr, len)).collect();
        self.write_back(mem, &others, Cause::Alias);
        if found.is_some() {
            if let Some(since) = self.surfaces[idx].synced_epoch {
                if !mem.range_written_since(addr, len, since) {
                    self.surfaces[idx].checked = self.epoch;
                    return Some(idx);
                }
            }
        }
        let check = Instant::now();
        let mut bytes = vec![0u8; len as usize];
        if addr == 0 || !mem.read(addr, &mut bytes) {
            if found.is_none() {
                self.surfaces.pop();
            }
            return None;
        }
        let synced_epoch = mem.advance_write_epoch();
        let s = &mut self.surfaces[idx];
        s.checked = self.epoch;
        s.synced_epoch = synced_epoch;
        if s.snapshot != bytes || found.is_none() {
            if s.dirty {
                self.counters.conflicts += 1;
            }
            self.upload_surface(idx, &bytes);
            let s = &mut self.surfaces[idx];
            s.snapshot = bytes;
            s.dirty = false;
        }
        self.check += check.elapsed();
        Some(idx)
    }

    /// Load guest bytes into a surface. Uniformly filled buffers (the common `GX::MemoryFill`
    /// clear case) use a GPU `LoadOp::Clear` pass directly without untiling or uploading.
    fn upload_surface(&mut self, idx: usize, bytes: &[u8]) {
        self.counters.uploads += 1;
        let (width, height, format, depth) = {
            let s = &self.surfaces[idx];
            (s.width, s.height, s.format, s.depth)
        };
        if !depth {
            if let Some(raw) = formats::uniform_pixel(bytes, formats::color_bpp(format)) {
                self.encode_pending();
                let px = formats::decode_pixel(format, &raw);
                let view = self.surfaces[idx].texture.create_view(&Default::default());
                let enc = self.encoder();
                let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("color clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: f64::from(px[0]) / 255.0,
                                g: f64::from(px[1]) / 255.0,
                                b: f64::from(px[2]) / 255.0,
                                a: f64::from(px[3]) / 255.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    ..Default::default()
                });
                return;
            }
            // Texture writes land before the next submit: earlier draws go first.
            self.submit();
            let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
            let px = formats::untile_color(bytes, width, height, format);
            self.queue.write_texture(
                self.surfaces[idx].texture.as_image_copy(),
                px.as_flattened(),
                wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
                size,
            );
            return;
        }
        if let Some(raw) = formats::uniform_pixel(bytes, formats::depth_bpp(format)) {
            self.encode_pending();
            let word = u32::from_le_bytes(raw);
            let d = (word & formats::depth_max(format)) as f32 * formats::DEPTH_UNIT;
            let st = if format == 3 { word >> 24 } else { 0 };
            let view = self.surfaces[idx].texture.create_view(&Default::default());
            let has_stencil = self.has_stencil;
            let enc = self.encoder();
            let _pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("depth clear"),
                color_attachments: &[],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &view,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(d), store: wgpu::StoreOp::Store }),
                    stencil_ops: has_stencil.then_some(wgpu::Operations { load: wgpu::LoadOp::Clear(st), store: wgpu::StoreOp::Store }),
                }),
                ..Default::default()
            });
            return;
        }
        // Texture writes land before the next submit: earlier draws go first.
        self.submit();
        let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
        let (d, st) = formats::untile_depth(bytes, width, height, format);
        let make = |format, data: &[u8], bpp: u32| {
            let t = self.device.create_texture(&wgpu::TextureDescriptor {
                label: Some("depth upload"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
                texture_binding_view_dimension: None,
            });
            self.queue.write_texture(t.as_image_copy(), data, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * bpp), rows_per_image: Some(height) }, size);
            t
        };
        let dtex = make(wgpu::TextureFormat::R32Uint, &d.iter().flat_map(|v| v.to_le_bytes()).collect::<Vec<_>>(), 4);
        let stex = self.has_stencil.then(|| make(wgpu::TextureFormat::R32Uint, &st.iter().flat_map(|v| u32::from(*v).to_le_bytes()).collect::<Vec<_>>(), 4));
        let bind = |t: &wgpu::Texture| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("depth upload"),
                layout: &self.upload.layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: wgpu::BindingResource::TextureView(&t.create_view(&Default::default())) }],
            })
        };
        let dbind = bind(&dtex);
        let sbind = stex.as_ref().map(bind);
        let view = self.surfaces[idx].texture.create_view(&Default::default());
        let (depth_pipe, bit_pipes) = (self.upload.depth.clone(), self.upload.stencil_bits.clone());
        let has_stencil = self.has_stencil;
        let enc = self.encoder();
        let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
            label: Some("depth upload"),
            color_attachments: &[],
            depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                view: &view,
                depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(0.0), store: wgpu::StoreOp::Store }),
                stencil_ops: has_stencil.then_some(wgpu::Operations { load: wgpu::LoadOp::Clear(0), store: wgpu::StoreOp::Store }),
            }),
            ..Default::default()
        });
        pass.set_pipeline(&depth_pipe);
        pass.set_bind_group(0, &dbind, &[]);
        pass.draw(0..3, 0..1);
        if let Some(sbind) = &sbind {
            pass.set_bind_group(0, sbind, &[]);
            pass.set_stencil_reference(0xFF);
            for p in &bit_pipes {
                pass.set_pipeline(p);
                pass.draw(0..3, 0..1);
            }
        }
    }

    /// Read surfaces back and write them to guest memory, in one wait.
    fn write_back(&mut self, mem: &mut dyn GpuMem, indices: &[usize], cause: Cause) {
        let indices: Vec<usize> = indices.iter().copied().filter(|&i| self.surfaces[i].dirty).collect();
        if indices.is_empty() {
            return;
        }
        let c = &mut self.counters;
        *match cause {
            Cause::Gx => &mut c.waits_gx,
            Cause::Texture => &mut c.waits_texture,
            Cause::Flush => &mut c.waits_flush,
            Cause::Alias => &mut c.waits_alias,
        } += 1;
        let start = Instant::now();
        self.encode_pending();
        let mut enc = self.encoder.take().unwrap_or_else(|| self.device.create_command_encoder(&Default::default()));
        // (surface, aspect buffers: (buffer, bytes per pixel, padded row))
        let mut reads = Vec::new();
        for &i in &indices {
            let s = &self.surfaces[i];
            let aspects: Vec<(wgpu::TextureAspect, u32)> = if !s.depth {
                vec![(wgpu::TextureAspect::All, 4)]
            } else if self.has_stencil {
                vec![(wgpu::TextureAspect::DepthOnly, 4), (wgpu::TextureAspect::StencilOnly, 1)]
            } else {
                vec![(wgpu::TextureAspect::DepthOnly, 4)]
            };
            let mut bufs = Vec::new();
            for (aspect, bpp) in aspects {
                let row = (s.width * bpp).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
                let buf = self.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("read back"),
                    size: u64::from(row * s.height),
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                enc.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo { texture: &s.texture, mip_level: 0, origin: wgpu::Origin3d::ZERO, aspect },
                    wgpu::TexelCopyBufferInfo { buffer: &buf, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(s.height) } },
                    wgpu::Extent3d { width: s.width, height: s.height, depth_or_array_layers: 1 },
                );
                bufs.push((buf, bpp, row));
            }
            reads.push((i, bufs));
        }
        self.submit_encoder(enc);
        for (_, bufs) in &reads {
            for (b, _, _) in bufs {
                b.slice(..).map_async(wgpu::MapMode::Read, |_| {});
            }
        }
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());
        self.wait += start.elapsed();
        let convert = Instant::now();
        for (i, bufs) in reads {
            let (w, h, format, depth) = {
                let s = &self.surfaces[i];
                (s.width, s.height, s.format, s.depth)
            };
            let bytes = if !depth {
                let (b, _, row) = &bufs[0];
                let data = b.slice(..).get_mapped_range().expect("mapped read-back");
                formats::tile_color_strided(&data, *row, w, h, format)
            } else {
                let (db, _, drow) = &bufs[0];
                let ddata = db.slice(..).get_mapped_range().expect("mapped read-back");
                if bufs.len() > 1 {
                    let (sb, _, srow) = &bufs[1];
                    let sdata = sb.slice(..).get_mapped_range().expect("mapped read-back");
                    formats::tile_depth_strided(&ddata, *drow, Some((&sdata, *srow)), &[], w, h, format)
                } else {
                    let fallback = self.surfaces[i].snapshot_stencil(w, h, format);
                    formats::tile_depth_strided(&ddata, *drow, None, &fallback, w, h, format)
                }
            };
            for (b, _, _) in &bufs {
                b.unmap();
            }
            let addr = self.surfaces[i].addr;
            if mem.write(addr, &bytes) {
                self.counters.write_backs += 1;
                self.written.push((addr, bytes.len() as u32));
            }
            let synced_epoch = mem.advance_write_epoch();
            let len = bytes.len() as u32;
            let s = &mut self.surfaces[i];
            s.snapshot = bytes;
            s.dirty = false;
            s.synced_epoch = synced_epoch;
            // Surfaces over the same memory see the new bytes at their next use.
            for (j, o) in self.surfaces.iter_mut().enumerate() {
                if j != i && overlaps(o.addr, o.len(), addr, len) {
                    o.checked = 0;
                    o.synced_epoch = None;
                }
            }
        }
        self.convert += convert.elapsed();
        if self.profile_lists && matches!(cause, Cause::Texture) {
            self.texture_readback += start.elapsed();
        }
    }

    fn sampled(&mut self, tex: &Arc<Texture>) -> wgpu::TextureView {
        let key = Arc::as_ptr(tex) as usize;
        if let Some((_, v)) = self.textures.get(&key) {
            return v.clone();
        }
        self.counters.texture_uploads += 1;
        let v = sampled_texture(&self.device, &self.queue, tex.width, tex.height, &tex.texels).create_view(&Default::default());
        self.textures.insert(key, (tex.clone(), v.clone()));
        v
    }

    /// Draw one batch into its GPU targets. `false` if it could not be drawn here.
    pub fn draw(&mut self, batch: &BatchView, mem: &mut dyn GpuMem) -> bool {
        let fb = batch.fb;
        let Some(color) = self.bind_surface(mem, fb.color_addr, fb.width, fb.height, fb.color_format, false) else {
            self.counters.skipped_unmapped += 1;
            return true;
        };
        let depth = if fb.depth_addr != 0 { self.bind_surface(mem, fb.depth_addr, fb.width, fb.height, fb.depth_format, true) } else { None };
        let t = convert::translate(batch, TargetCaps { depth: depth.is_some(), stencil: self.has_stencil });
        for m in &t.unsupported.0 {
            *self.unsupported.entry(m).or_default() += 1;
        }
        if batch.vertices.is_empty() {
            return true;
        }
        self.batches += 1;
        let pipeline = self.pipeline(t.key);
        let mut tex_key = [0usize; 3];
        let views: [wgpu::TextureView; 3] = std::array::from_fn(|n| match &batch.units[n] {
            Some((_, tex)) => {
                tex_key[n] = Arc::as_ptr(tex) as usize;
                self.sampled(tex)
            }
            None => self.dummy.clone(),
        });
        if t.key.shader.lighting && self.luts.0 != batch.luts.1 {
            let bytes: Vec<u8> = batch.luts.0.iter().flatten().flat_map(|v| v.to_le_bytes()).collect();
            self.luts = (batch.luts.1, init_buffer(&self.device, &bytes, wgpu::BufferUsages::STORAGE));
        }
        let verts = convert::vertices(&batch.vertices, fb.width, fb.height);
        let first_vertex = (self.vertex_data.len() / convert::VERTEX_WORDS) as u32;
        let count = (verts.len() / convert::VERTEX_WORDS) as u32;
        self.vertex_data.extend_from_slice(&verts);
        let uniform_offset = (self.uniform_data.len() * 4) as u32;
        self.uniform_data.extend_from_slice(&t.uniforms);
        self.uniform_data.resize(self.uniform_data.len().next_multiple_of(UNIFORM_STRIDE / 4), 0);
        let color_view = self.surfaces[color].texture.create_view(&Default::default());
        let depth_view = match depth {
            Some(d) => self.surfaces[d].texture.create_view(&Default::default()),
            None => {
                let (w, h) = (fb.width, fb.height);
                if !self.scratch_depth.contains_key(&(w, h)) {
                    let t = self.make_texture(w, h, true);
                    self.scratch_depth.insert((w, h), t);
                }
                self.scratch_depth[&(w, h)].create_view(&Default::default())
            }
        };
        self.pending.push(PendingDraw {
            pipeline,
            target: (color, depth, fb.width, fb.height),
            color_view,
            depth_view,
            tex_key,
            views,
            luts: self.luts.clone(),
            first_vertex,
            count,
            uniform_offset,
            blend_constant: t.blend_constant,
            stencil_ref: t.stencil_ref,
        });
        if t.writes_color {
            self.surfaces[color].dirty = true;
        }
        if let (Some(d), true) = (depth, t.writes_depth) {
            self.surfaces[d].dirty = true;
        }
        true
    }

    /// Write every surface that drew back to guest memory.
    pub fn write_back_all(&mut self, mem: &mut dyn GpuMem) {
        let all: Vec<usize> = (0..self.surfaces.len()).collect();
        self.write_back(mem, &all, Cause::Flush);
    }

    /// Drop textures `eonrs-pica` no longer caches and clean surfaces beyond the limit.
    fn trim(&mut self) {
        self.textures.retain(|_, (t, _)| Arc::strong_count(t) > 1);
        while self.surfaces.len() > MAX_SURFACES {
            let Some(i) = (0..self.surfaces.len()).filter(|&i| !self.surfaces[i].dirty).min_by_key(|&i| self.surfaces[i].checked) else { break };
            self.surfaces.remove(i);
        }
    }

    fn counters(&self) -> Vec<(&'static str, u64)> {
        let c = &self.counters;
        vec![
            ("surface uploads", c.uploads),
            ("surfaces written back", c.write_backs),
            ("read-back waits for GX commands", c.waits_gx),
            ("for texture reads", c.waits_texture),
            ("for flushes", c.waits_flush),
            ("for aliased surfaces", c.waits_alias),
            ("flushes", c.flushes),
            ("memory changed under a drawn surface", c.conflicts),
            ("texture uploads", c.texture_uploads),
            ("batches on an unmapped colour buffer", c.skipped_unmapped),
            ("render passes", self.passes),
            ("pipelines", self.pipelines.len() as u64),
            ("shaders", self.modules.len() as u64),
            ("surfaces", self.surfaces.len() as u64),
            ("write-back conversion ms", self.convert.as_millis() as u64),
            ("GPU submission us", self.submit_cpu.as_micros() as u64),
            ("GPU draw encoding us", self.encode_cpu.as_micros() as u64),
            ("texture read-back us", self.texture_readback.as_micros() as u64),
            ("pipeline cache save us", self.cache_save.as_micros() as u64),
            ("surface check + upload ms", self.check.as_millis() as u64),
            ("pipeline creation ms", self.pipeline_time.as_millis() as u64),
            ("pipeline cache bytes loaded", self.cache.as_ref().map_or(0, |c| c.loaded as u64)),
        ]
    }
}

impl Surface {
    /// The stencil bytes of the snapshot (for adapters without a GPU stencil format,
    /// whose depth surfaces keep the stencil the guest wrote).
    fn snapshot_stencil(&self, w: u32, h: u32, format: u32) -> Vec<u8> {
        if self.snapshot.is_empty() {
            return vec![0; (w * h) as usize];
        }
        formats::untile_depth(&self.snapshot, w, h, format).1
    }
}

impl BatchSink for GpuRenderer {
    fn batch(&mut self, batch: &BatchView, mem: &mut dyn GpuMem) -> bool {
        self.draw(batch, mem) && self.replace
    }
    fn replaces_shading(&self) -> bool {
        self.replace
    }
    fn begin_list(&mut self) {
        self.epoch += 1;
        self.in_list = true;
    }
    fn end_list(&mut self, _mem: &mut dyn GpuMem) {
        self.in_list = false;
        self.submit();
        self.trim();
        if let Some(c) = &mut self.cache {
            let start = self.profile_lists.then(Instant::now);
            c.save();
            if let Some(start) = start {
                self.cache_save += start.elapsed();
            }
        }
    }
    fn sync_for_read(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        let hit: Vec<usize> = (0..self.surfaces.len()).filter(|&i| self.surfaces[i].dirty && overlaps(self.surfaces[i].addr, self.surfaces[i].len(), addr, len)).collect();
        self.write_back(mem, &hit, if self.in_list { Cause::Texture } else { Cause::Gx });
    }
    fn sync_for_overwrite(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        let end = u64::from(addr) + u64::from(len);
        let mut partial = Vec::new();
        for (i, s) in self.surfaces.iter_mut().enumerate() {
            let s_start = u64::from(s.addr);
            let s_end = s_start + u64::from(s.len());
            if s_start < end && u64::from(addr) < s_end {
                if s_start >= u64::from(addr) && s_end <= end {
                    // Completely overwritten: discard GPU pixels without a PCIe read-back.
                    s.dirty = false;
                    s.checked = 0;
                    s.synced_epoch = None;
                    s.snapshot.clear();
                } else if s.dirty {
                    partial.push(i);
                } else {
                    s.checked = 0;
                    s.synced_epoch = None;
                }
            }
        }
        if !partial.is_empty() {
            self.write_back(mem, &partial, Cause::Gx);
        }
    }
    fn flush(&mut self, mem: &mut dyn GpuMem) {
        self.counters.flushes += 1;
        if self.sync_on_flush {
            self.write_back_all(mem);
        }
    }
    fn take_written(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.written)
    }
    fn stats(&self) -> SinkStats {
        SinkStats { name: format!("wgpu, {}", self.adapter_name), batches: self.batches, unsupported: self.unsupported.clone(), counters: self.counters(), wait: self.wait }
    }
}

/// A renderer shared between `Pica::sink` and its owner.
#[derive(Clone)]
pub struct SharedGpu(pub Arc<std::sync::Mutex<GpuRenderer>>);

impl BatchSink for SharedGpu {
    fn batch(&mut self, batch: &BatchView, mem: &mut dyn GpuMem) -> bool {
        self.0.lock().unwrap().batch(batch, mem)
    }
    fn replaces_shading(&self) -> bool {
        self.0.lock().unwrap().replace
    }
    fn begin_list(&mut self) {
        self.0.lock().unwrap().begin_list();
    }
    fn end_list(&mut self, mem: &mut dyn GpuMem) {
        self.0.lock().unwrap().end_list(mem);
    }
    fn sync_for_read(&mut self, mem: &mut dyn GpuMem, addr: u32, len: u32) {
        self.0.lock().unwrap().sync_for_read(mem, addr, len);
    }
    fn flush(&mut self, mem: &mut dyn GpuMem) {
        self.0.lock().unwrap().flush(mem);
    }
    fn take_written(&mut self) -> Vec<(u32, u32)> {
        self.0.lock().unwrap().take_written()
    }
    fn stats(&self) -> SinkStats {
        self.0.lock().unwrap().stats()
    }
}

fn upload_pipelines(device: &wgpu::Device, format: wgpu::TextureFormat, stencil: bool, entry: &wgpu::BindGroupLayoutEntry) -> UploadPipelines {
    let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor { label: Some("depth upload"), entries: &[*entry] });
    let pl = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor { label: Some("depth upload"), bind_group_layouts: &[Some(&layout)], ..Default::default() });
    let mut src = String::from(UPLOAD_SHADER);
    for k in 0..8 {
        src.push_str(&format!(
            "@fragment\nfn fs_bit{k}(@builtin(position) p: vec4<f32>) {{\n    if ((textureLoad(src, vec2<i32>(p.xy), 0).x >> {k}u) & 1u) == 0u {{ discard; }}\n}}\n"
        ));
    }
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("depth upload"), source: wgpu::ShaderSource::Wgsl(src.into()) });
    let make = |entry: &str, depth_write: bool, stencil_state: wgpu::StencilState| {
        device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
            label: Some("depth upload"),
            layout: Some(&pl),
            vertex: wgpu::VertexState { module: &module, entry_point: Some("vs_main"), compilation_options: Default::default(), buffers: &[] },
            primitive: Default::default(),
            depth_stencil: Some(wgpu::DepthStencilState {
                format,
                depth_write_enabled: Some(depth_write),
                depth_compare: Some(wgpu::CompareFunction::Always),
                stencil: stencil_state,
                bias: Default::default(),
            }),
            multisample: Default::default(),
            fragment: Some(wgpu::FragmentState { module: &module, entry_point: Some(entry), compilation_options: Default::default(), targets: &[] }),
            multiview_mask: None,
            cache: None,
        })
    };
    let depth = make("fs_depth", true, Default::default());
    let stencil_bits = if stencil {
        (0..8)
            .map(|k| {
                let face = wgpu::StencilFaceState { compare: wgpu::CompareFunction::Always, fail_op: wgpu::StencilOperation::Keep, depth_fail_op: wgpu::StencilOperation::Keep, pass_op: wgpu::StencilOperation::Replace };
                make(&format!("fs_bit{k}"), false, wgpu::StencilState { front: face, back: face, read_mask: 0xFF, write_mask: 1 << k })
            })
            .collect()
    } else {
        Vec::new()
    };
    UploadPipelines { layout, depth, stencil_bits }
}

/// A buffer holding `bytes` (padded to 16), written at creation.
fn init_buffer(device: &wgpu::Device, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let size = (bytes.len() as u64).div_ceil(16).max(1) * 16;
    let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: true });
    let mut padded = bytes.to_vec();
    padded.resize(size as usize, 0);
    b.slice(..).get_mapped_range_mut().expect("mapped at creation").copy_from_slice(&padded);
    b.unmap();
    b
}

fn sampled_texture(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, texels: &[[u8; 4]]) -> wgpu::Texture {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pica texture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: SAMPLED_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let bytes: Vec<u8> = texels.iter().flatten().copied().collect();
    queue.write_texture(t.as_image_copy(), &bytes, wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) }, size);
    t
}

fn compare(c: Compare) -> wgpu::CompareFunction {
    match c {
        Compare::Never => wgpu::CompareFunction::Never,
        Compare::Always => wgpu::CompareFunction::Always,
        Compare::Equal => wgpu::CompareFunction::Equal,
        Compare::NotEqual => wgpu::CompareFunction::NotEqual,
        Compare::Less => wgpu::CompareFunction::Less,
        Compare::LessEqual => wgpu::CompareFunction::LessEqual,
        Compare::Greater => wgpu::CompareFunction::Greater,
        Compare::GreaterEqual => wgpu::CompareFunction::GreaterEqual,
    }
}

fn stencil_op(op: u8) -> wgpu::StencilOperation {
    use wgpu::StencilOperation::*;
    [Keep, Zero, Replace, IncrementClamp, DecrementClamp, Invert, IncrementWrap, DecrementWrap][usize::from(op & 7)]
}

fn blend(p: convert::BlendPart) -> wgpu::BlendComponent {
    let f = |f: Factor| match f {
        Factor::Zero => wgpu::BlendFactor::Zero,
        Factor::One => wgpu::BlendFactor::One,
        Factor::Src => wgpu::BlendFactor::Src,
        Factor::OneMinusSrc => wgpu::BlendFactor::OneMinusSrc,
        Factor::Dst => wgpu::BlendFactor::Dst,
        Factor::OneMinusDst => wgpu::BlendFactor::OneMinusDst,
        Factor::SrcAlpha => wgpu::BlendFactor::SrcAlpha,
        Factor::OneMinusSrcAlpha => wgpu::BlendFactor::OneMinusSrcAlpha,
        Factor::DstAlpha => wgpu::BlendFactor::DstAlpha,
        Factor::OneMinusDstAlpha => wgpu::BlendFactor::OneMinusDstAlpha,
        Factor::Constant | Factor::ConstantAlpha => wgpu::BlendFactor::Constant,
        Factor::OneMinusConstant | Factor::OneMinusConstantAlpha => wgpu::BlendFactor::OneMinusConstant,
        Factor::SrcAlphaSaturated => wgpu::BlendFactor::SrcAlphaSaturated,
    };
    let operation = match p.equation {
        Equation::Add => wgpu::BlendOperation::Add,
        Equation::Subtract => wgpu::BlendOperation::Subtract,
        Equation::ReverseSubtract => wgpu::BlendOperation::ReverseSubtract,
        Equation::Min => wgpu::BlendOperation::Min,
        Equation::Max => wgpu::BlendOperation::Max,
    };
    // Min and max ignore the factors (as on the PICA); wgpu requires them to be One.
    let (src, dst) = if matches!(p.equation, Equation::Min | Equation::Max) { (wgpu::BlendFactor::One, wgpu::BlendFactor::One) } else { (f(p.src), f(p.dst)) };
    wgpu::BlendComponent { src_factor: src, dst_factor: dst, operation }
}
