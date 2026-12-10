//! The wgpu side (feature `wgpu`): a headless device that draws PICA batches into GPU
//! render targets, one colour (RGBA8) and depth (32-bit float) texture pair per PICA
//! colour buffer address, and reads them back.

use std::collections::HashMap;

use eonrs_pica::raster::{BatchSink, BatchView};
use eonrs_pica::texture::Unit;

use crate::convert::{self, Combine, Compare, Equation, Factor, GpuVertex, PipelineKey};

const SHADER: &str = r#"
struct Uniforms {
    // x: alpha test function (0-7), y: alpha reference, z: combine (0 primary, 1 texture, 2 modulate)
    params: vec4<f32>,
};
@group(0) @binding(0) var<uniform> u: Uniforms;
@group(0) @binding(1) var tex0: texture_2d<f32>;
@group(0) @binding(2) var samp0: sampler;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) uv: vec2<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec4<f32>, @location(1) color: vec4<f32>, @location(2) uv: vec2<f32>) -> VsOut {
    var o: VsOut;
    o.pos = pos;
    o.color = color;
    o.uv = uv;
    return o;
}

fn pass_alpha(f: u32, a: f32, r: f32) -> bool {
    switch f {
        case 0u: { return false; }
        case 2u: { return a == r; }
        case 3u: { return a != r; }
        case 4u: { return a < r; }
        case 5u: { return a <= r; }
        case 6u: { return a > r; }
        case 7u: { return a >= r; }
        default: { return true; }
    }
}

@fragment
fn fs_main(i: VsOut) -> @location(0) vec4<f32> {
    let t = textureSample(tex0, samp0, i.uv);
    var c = i.color;
    let mode = u32(u.params.z);
    if mode == 1u {
        c = t;
    } else if mode == 2u {
        c = i.color * t;
    }
    // Alpha test on 8-bit values, as the PICA compares them.
    let a8 = floor(c.a * 255.0 + 0.5);
    let r8 = floor(u.params.y * 255.0 + 0.5);
    if !pass_alpha(u32(u.params.x), a8, r8) {
        discard;
    }
    return c;
}
"#;

const COLOR_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;
const DEPTH_FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Depth32Float;

struct Target {
    width: u32,
    height: u32,
    color: wgpu::Texture,
    depth: wgpu::Texture,
}

/// Draws PICA batches on the GPU.
pub struct GpuRenderer {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline_layout: wgpu::PipelineLayout,
    module: wgpu::ShaderModule,
    pipelines: HashMap<PipelineKey, wgpu::RenderPipeline>,
    targets: HashMap<u32, Target>,
    /// A 1x1 white texture bound when a batch samples none.
    white: wgpu::TextureView,
    /// Batches drawn, and what drawn batches used that is not translated yet.
    pub batches: u64,
    pub unsupported: HashMap<&'static str, u64>,
    pub adapter_name: String,
}

impl GpuRenderer {
    /// A renderer on the default adapter, or why there is none.
    pub fn new() -> Result<Self, String> {
        let instance = wgpu::Instance::default();
        let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions::default())).map_err(|e| format!("no GPU adapter: {e}"))?;
        let adapter_name = adapter.get_info().name;
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor::default())).map_err(|e| format!("no GPU device: {e}"))?;
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("pica batch"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Buffer { ty: wgpu::BufferBindingType::Uniform, has_dynamic_offset: false, min_binding_size: None },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 1,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 2,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("pica batch"),
            bind_group_layouts: &[Some(&layout)],
            ..Default::default()
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: Some("pica batch"), source: wgpu::ShaderSource::Wgsl(SHADER.into()) });
        let white = texture_from_rgba(&device, &queue, 1, 1, &[[255; 4]]).create_view(&Default::default());
        Ok(Self {
            device,
            queue,
            layout,
            pipeline_layout,
            module,
            pipelines: HashMap::new(),
            targets: HashMap::new(),
            white,
            batches: 0,
            unsupported: HashMap::new(),
            adapter_name,
        })
    }

    fn pipeline(&mut self, key: PipelineKey) -> &wgpu::RenderPipeline {
        let (device, layout, module) = (&self.device, &self.pipeline_layout, &self.module);
        self.pipelines.entry(key).or_insert_with(|| {
            let attrs = wgpu::vertex_attr_array![0 => Float32x4, 1 => Float32x4, 2 => Float32x2];
            device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                label: Some("pica batch"),
                layout: Some(layout),
                vertex: wgpu::VertexState {
                    module,
                    entry_point: Some("vs_main"),
                    compilation_options: Default::default(),
                    buffers: &[Some(wgpu::VertexBufferLayout {
                        array_stride: std::mem::size_of::<GpuVertex>() as u64,
                        step_mode: wgpu::VertexStepMode::Vertex,
                        attributes: &attrs,
                    })],
                },
                primitive: wgpu::PrimitiveState { cull_mode: None, ..Default::default() },
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: DEPTH_FORMAT,
                    depth_write_enabled: Some(key.depth_write),
                    depth_compare: Some(compare(key.depth_compare)),
                    stencil: Default::default(),
                    bias: Default::default(),
                }),
                multisample: Default::default(),
                fragment: Some(wgpu::FragmentState {
                    module,
                    entry_point: Some("fs_main"),
                    compilation_options: Default::default(),
                    targets: &[Some(wgpu::ColorTargetState {
                        format: COLOR_FORMAT,
                        blend: key.blend.map(|(c, a)| wgpu::BlendState { color: blend(c), alpha: blend(a) }),
                        write_mask: wgpu::ColorWrites::from_bits_truncate(u32::from(key.color_mask)),
                    })],
                }),
                multiview_mask: None,
                cache: None,
            })
        })
    }

    fn target(&mut self, addr: u32, width: u32, height: u32) -> &Target {
        let device = &self.device;
        let stale = self.targets.get(&addr).is_some_and(|t| t.width != width || t.height != height);
        if stale {
            self.targets.remove(&addr);
        }
        self.targets.entry(addr).or_insert_with(|| {
            let make = |format, label| {
                device.create_texture(&wgpu::TextureDescriptor {
                    label: Some(label),
                    size: wgpu::Extent3d { width, height, depth_or_array_layers: 1 },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC | wgpu::TextureUsages::COPY_DST,
                    view_formats: &[],
                    texture_binding_view_dimension: None,
                })
            };
            let t = Target { width, height, color: make(COLOR_FORMAT, "pica colour"), depth: make(DEPTH_FORMAT, "pica depth") };
            // A new target starts cleared: colour 0, depth 1 (far).
            let mut enc = device.create_command_encoder(&Default::default());
            {
                let color = t.color.create_view(&Default::default());
                let depth = t.depth.create_view(&Default::default());
                enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &color,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations { load: wgpu::LoadOp::Clear(wgpu::Color::TRANSPARENT), store: wgpu::StoreOp::Store },
                    })],
                    depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                        view: &depth,
                        depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Clear(1.0), store: wgpu::StoreOp::Store }),
                        stencil_ops: None,
                    }),
                    ..Default::default()
                });
            }
            self.queue.submit([enc.finish()]);
            t
        })
    }

    /// Draw one batch.
    pub fn draw(&mut self, batch: &BatchView) {
        let (key, uniforms, missing) = convert::state(batch.regs);
        for m in missing.0 {
            *self.unsupported.entry(m).or_default() += 1;
        }
        if batch.vertices.is_empty() {
            return;
        }
        self.batches += 1;
        let fb = batch.fb;
        let verts = convert::vertices(&batch.vertices, fb.width, fb.height);
        let bytes: Vec<u8> = verts
            .iter()
            .flat_map(|v| v.position.iter().chain(&v.color).chain(&v.uv).flat_map(|f| f.to_le_bytes()))
            .collect();
        let vbuf = buffer(&self.device, &self.queue, &bytes, wgpu::BufferUsages::VERTEX);
        let params = [compare_bits(uniforms.alpha_test) as f32, uniforms.alpha_ref, combine_bits(uniforms.combine) as f32, 0.0];
        let ubuf = buffer(&self.device, &self.queue, &params.iter().flat_map(|f| f.to_le_bytes()).collect::<Vec<_>>(), wgpu::BufferUsages::UNIFORM);
        let (view, sampler) = match (&batch.texture0, uniforms.combine) {
            (Some((unit, tex)), Combine::Texture | Combine::Modulate) => {
                let t = texture_from_rgba(&self.device, &self.queue, tex.width, tex.height, &tex.texels);
                (t.create_view(&Default::default()), self.device.create_sampler(&sampler_desc(unit)))
            }
            _ => (self.white.clone(), self.device.create_sampler(&Default::default())),
        };
        let bind = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("pica batch"),
            layout: &self.layout,
            entries: &[
                wgpu::BindGroupEntry { binding: 0, resource: ubuf.as_entire_binding() },
                wgpu::BindGroupEntry { binding: 1, resource: wgpu::BindingResource::TextureView(&view) },
                wgpu::BindGroupEntry { binding: 2, resource: wgpu::BindingResource::Sampler(&sampler) },
            ],
        });
        let (color, depth) = {
            let t = self.target(fb.color_addr, fb.width, fb.height);
            (t.color.create_view(&Default::default()), t.depth.create_view(&Default::default()))
        };
        let pipeline = self.pipeline(key).clone();
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("pica batch"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &color,
                    depth_slice: None,
                    resolve_target: None,
                    ops: wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store },
                })],
                depth_stencil_attachment: Some(wgpu::RenderPassDepthStencilAttachment {
                    view: &depth,
                    depth_ops: Some(wgpu::Operations { load: wgpu::LoadOp::Load, store: wgpu::StoreOp::Store }),
                    stencil_ops: None,
                }),
                ..Default::default()
            });
            pass.set_pipeline(&pipeline);
            pass.set_blend_constant(wgpu::Color {
                r: f64::from(uniforms.blend_color[0]),
                g: f64::from(uniforms.blend_color[1]),
                b: f64::from(uniforms.blend_color[2]),
                a: f64::from(uniforms.blend_color[3]),
            });
            pass.set_bind_group(0, &bind, &[]);
            pass.set_vertex_buffer(0, vbuf.slice(..));
            pass.draw(0..verts.len() as u32, 0..1);
        }
        self.queue.submit([enc.finish()]);
    }

    /// The colour target drawn at PICA address `addr` as RGBA rows, top row first (the
    /// order the PICA stores rows in, without its 8x8 tiling). `None` if nothing was drawn
    /// there.
    pub fn read_color(&mut self, addr: u32) -> Option<(u32, u32, Vec<[u8; 4]>)> {
        let t = self.targets.get(&addr)?;
        let (w, h) = (t.width, t.height);
        let row = (w * 4).div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let out = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read back"),
            size: u64::from(row * h),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut enc = self.device.create_command_encoder(&Default::default());
        enc.copy_texture_to_buffer(
            t.color.as_image_copy(),
            wgpu::TexelCopyBufferInfo { buffer: &out, layout: wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(row), rows_per_image: Some(h) } },
            wgpu::Extent3d { width: w, height: h, depth_or_array_layers: 1 },
        );
        self.queue.submit([enc.finish()]);
        let slice = out.slice(..);
        slice.map_async(wgpu::MapMode::Read, |_| {});
        self.device.poll(wgpu::PollType::wait_indefinitely()).ok()?;
        let data = slice.get_mapped_range().ok()?;
        let mut px = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            let r = &data[(y * row) as usize..][..(w * 4) as usize];
            px.extend(r.as_chunks::<4>().0.iter().copied());
        }
        Some((w, h, px))
    }
}

impl BatchSink for GpuRenderer {
    fn batch(&mut self, batch: &BatchView) {
        self.draw(batch);
    }
}

/// A renderer shared between `Pica::sink` and its owner, who reads targets back.
#[derive(Clone)]
pub struct SharedGpu(pub std::sync::Arc<std::sync::Mutex<GpuRenderer>>);

impl BatchSink for SharedGpu {
    fn batch(&mut self, batch: &BatchView) {
        self.0.lock().unwrap().draw(batch);
    }
}

fn buffer(device: &wgpu::Device, queue: &wgpu::Queue, bytes: &[u8], usage: wgpu::BufferUsages) -> wgpu::Buffer {
    let size = (bytes.len() as u64).div_ceil(16).max(1) * 16;
    let b = device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage: usage | wgpu::BufferUsages::COPY_DST, mapped_at_creation: false });
    let mut padded = bytes.to_vec();
    padded.resize(size as usize, 0);
    queue.write_buffer(&b, 0, &padded);
    b
}

fn texture_from_rgba(device: &wgpu::Device, queue: &wgpu::Queue, width: u32, height: u32, texels: &[[u8; 4]]) -> wgpu::Texture {
    let size = wgpu::Extent3d { width, height, depth_or_array_layers: 1 };
    let t = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("pica texture"),
        size,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format: COLOR_FORMAT,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
        texture_binding_view_dimension: None,
    });
    let bytes: Vec<u8> = texels.iter().flatten().copied().collect();
    queue.write_texture(
        t.as_image_copy(),
        &bytes,
        wgpu::TexelCopyBufferLayout { offset: 0, bytes_per_row: Some(width * 4), rows_per_image: Some(height) },
        size,
    );
    t
}

fn sampler_desc(unit: &Unit) -> wgpu::SamplerDescriptor<'static> {
    let wrap = |m: u32| match m {
        0 | 1 => wgpu::AddressMode::ClampToEdge,
        3 => wgpu::AddressMode::MirrorRepeat,
        _ => wgpu::AddressMode::Repeat,
    };
    let filter = |linear: bool| if linear { wgpu::FilterMode::Linear } else { wgpu::FilterMode::Nearest };
    wgpu::SamplerDescriptor {
        address_mode_u: wrap(unit.wrap_s),
        address_mode_v: wrap(unit.wrap_t),
        mag_filter: filter(unit.mag_linear),
        min_filter: filter(unit.min_linear),
        ..Default::default()
    }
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

fn compare_bits(c: Compare) -> u32 {
    c as u32
}

fn combine_bits(c: Combine) -> u32 {
    match c {
        Combine::Primary => 0,
        Combine::Texture => 1,
        Combine::Modulate => 2,
    }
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
