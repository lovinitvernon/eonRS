//! PICA batch state to GPU pipeline state, uniforms, vertices and generated WGSL. No GPU
//! needed.
//!
//! The fragment shader reproduces `eonrs_pica`'s fragment stage: textures are fetched and
//! filtered by hand (`textureLoad`, the software renderer's wrap modes, border colour and
//! bilinear weights), fragment lighting follows `eonrs_pica::lighting::Setup::shade`, and
//! the six TEV stages are generated per combiner setup ([`ShaderKey`]) and computed on
//! 8-bit integers as `eonrs_pica::tev` does. Fixed-function GPU state carries the depth
//! and stencil tests, blending and write masks. Register meanings as `eonrs_pica::fragment`
//! implements them (GBATEK "3DS GPU Internal Registers - Framebuffer registers").

use std::fmt::Write as _;

use eonrs_pica::lighting::{lut, Setup};
use eonrs_pica::raster::{BatchVertex, BatchView};
use eonrs_pica::regs::id;

use crate::formats;

/// `BLEND_FUNC` factors 0-14.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Factor {
    Zero,
    One,
    Src,
    OneMinusSrc,
    Dst,
    OneMinusDst,
    SrcAlpha,
    OneMinusSrcAlpha,
    DstAlpha,
    OneMinusDstAlpha,
    Constant,
    OneMinusConstant,
    ConstantAlpha,
    OneMinusConstantAlpha,
    SrcAlphaSaturated,
}

impl Factor {
    fn from_bits(f: u32) -> Self {
        use Factor::*;
        match f {
            0 => Zero,
            1 => One,
            2 => Src,
            3 => OneMinusSrc,
            4 => Dst,
            5 => OneMinusDst,
            6 => SrcAlpha,
            7 => OneMinusSrcAlpha,
            8 => DstAlpha,
            9 => OneMinusDstAlpha,
            10 => Constant,
            11 => OneMinusConstant,
            12 => ConstantAlpha,
            13 => OneMinusConstantAlpha,
            14 => SrcAlphaSaturated,
            _ => One,
        }
    }
}

/// `BLEND_FUNC` equations 0-4.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Equation {
    Add,
    Subtract,
    ReverseSubtract,
    Min,
    Max,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct BlendPart {
    pub equation: Equation,
    pub src: Factor,
    pub dst: Factor,
}

/// Depth, stencil (and alpha) test functions 0-7.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Compare {
    Never,
    Always,
    Equal,
    NotEqual,
    Less,
    LessEqual,
    Greater,
    GreaterEqual,
}

impl Compare {
    fn from_bits(f: u32) -> Self {
        use Compare::*;
        [Never, Always, Equal, NotEqual, Less, LessEqual, Greater, GreaterEqual][(f & 7) as usize]
    }

    /// The same test with its operands swapped (`a < b` is `b > a`).
    pub fn swapped(self) -> Self {
        use Compare::*;
        match self {
            Less => Greater,
            LessEqual => GreaterEqual,
            Greater => Less,
            GreaterEqual => LessEqual,
            c => c,
        }
    }
}

/// The stencil test as a GPU states it: `reference <compare> stored`, both masked by
/// `read_mask`. The PICA (and the software renderer) test `stored <func> reference`, so
/// [`translate`] swaps ordered functions. Ops are `STENCIL_OP` values 0-7: keep, zero,
/// replace, increment (saturating), decrement (saturating), invert, increment and
/// decrement (wrapping).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct StencilKey {
    pub compare: Compare,
    pub fail: u8,
    pub depth_fail: u8,
    pub pass: u8,
    pub read_mask: u8,
    pub write_mask: u8,
}

/// One TEV stage's registers (`TEXENVi_SOURCE`, `_OPERAND`, `_COMBINER`, `_SCALE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub struct TevStage {
    pub src: u32,
    pub opnd: u32,
    pub comb: u32,
    pub scale: u32,
}

/// Everything that changes the generated fragment shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct ShaderKey {
    pub stages: [TevStage; 6],
    /// `TEXENV_UPDATE_BUFFER` bits 8-15 (which stages 0-3 update the combiner buffer).
    pub update: u32,
    /// Bit n: texture unit n has a decoded texture.
    pub units: u8,
    /// Texture 0 coordinates divide by q.
    pub tex0_projective: bool,
    pub lighting: bool,
}

/// Everything that selects a GPU pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    /// `(colour, alpha)` blending; `None` = logic op mode (drawn as a plain copy).
    pub blend: Option<(BlendPart, BlendPart)>,
    pub depth_compare: Compare,
    pub depth_write: bool,
    pub stencil: Option<StencilKey>,
    /// Colour channels written, bits R, G, B, A = 0-3.
    pub color_mask: u8,
    pub shader: ShaderKey,
}

/// Features a batch uses that this renderer does not translate yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unsupported(pub Vec<&'static str>);

/// A batch's GPU state.
#[derive(Debug, Clone)]
pub struct Translation {
    pub key: PipelineKey,
    /// The fragment uniform block (`struct Frag` in the shader), as words.
    pub uniforms: Vec<u32>,
    pub stencil_ref: u32,
    pub blend_constant: [f64; 4],
    pub unsupported: Unsupported,
    /// The batch writes colour / depth or stencil (the targets become newer than memory).
    pub writes_color: bool,
    pub writes_depth: bool,
}

/// What the target offers: a depth buffer (`depth` false when the batch has none), and
/// stencil bits in the GPU's depth format.
#[derive(Debug, Clone, Copy)]
pub struct TargetCaps {
    pub depth: bool,
    pub stencil: bool,
}

/// Words per vertex in the GPU vertex buffer ([`vertices`]).
pub const VERTEX_WORDS: usize = 24;
/// Uniform block size in 16-byte rows ([`translate`]).
pub const UNIFORM_ROWS: usize = 93;
/// Lights the uniform block holds.
pub const MAX_LIGHTS: usize = 8;

fn stage(regs: &[u32], i: usize) -> TevStage {
    let b = id::texenv(i) as usize;
    TevStage { src: regs[b] & 0x0FFF_0FFF, opnd: regs[b + 1] & 0x00FF_FFFF, comb: regs[b + 2] & 0x000F_000F, scale: regs[b + 4] & 0x0003_0003 }
}

struct Words(Vec<u32>);

impl Words {
    fn u(&mut self, v: [u32; 4]) {
        self.0.extend(v);
    }
    fn i(&mut self, v: [i32; 4]) {
        self.0.extend(v.map(|x| x as u32));
    }
    fn f(&mut self, v: [f32; 4]) {
        self.0.extend(v.map(f32::to_bits));
    }
    fn f3(&mut self, v: [f32; 3]) {
        self.f([v[0], v[1], v[2], 0.0]);
    }
}

/// Translate a batch's registers to GPU state.
pub fn translate(batch: &BatchView, caps: TargetCaps) -> Translation {
    let regs = batch.regs;
    let r = |i: u32| regs[i as usize];
    let mut missing = Vec::new();

    // Blending, or a logic op (only "copy" can be drawn).
    let constant = r(id::BLEND_COLOR).to_le_bytes().map(|b| f64::from(b) / 255.0);
    let mut blend_constant = constant;
    let blend = if r(id::COLOR_OPERATION) >> 8 & 1 != 0 {
        let f = r(id::BLEND_FUNC);
        let eq = |e: u32| [Equation::Add, Equation::Subtract, Equation::ReverseSubtract, Equation::Min, Equation::Max][(e & 7).min(4) as usize];
        let rgb = BlendPart { equation: eq(f), src: Factor::from_bits((f >> 16) & 0xF), dst: Factor::from_bits((f >> 20) & 0xF) };
        let alpha = BlendPart { equation: eq(f >> 8), src: Factor::from_bits((f >> 24) & 0xF), dst: Factor::from_bits((f >> 28) & 0xF) };
        // The GPU has one blend constant: "constant alpha" factors on colour channels are
        // drawn as "constant" with the alpha replicated, unless colour also needs the
        // constant colour.
        let uses = |p: &BlendPart, fs: &[Factor]| fs.contains(&p.src) || fs.contains(&p.dst);
        let const_alpha = [Factor::ConstantAlpha, Factor::OneMinusConstantAlpha];
        let const_color = [Factor::Constant, Factor::OneMinusConstant];
        if uses(&rgb, &const_alpha) {
            if uses(&rgb, &const_color) {
                missing.push("blend with constant colour and constant alpha");
            } else {
                blend_constant = [constant[3]; 4];
            }
        }
        Some((rgb, alpha))
    } else {
        if r(id::LOGIC_OP) & 0xF != 3 {
            missing.push("logic op other than copy");
        }
        None
    };

    // Depth and stencil, as `eonrs_pica::fragment::write_fragment` applies them.
    let dcm = r(id::DEPTH_COLOR_MASK);
    let depth_read = r(id::DEPTHBUFFER_READ) & 2 != 0;
    let depth_test_on = dcm & 1 != 0 && depth_read;
    let mut depth_compare = if depth_test_on { Compare::from_bits(dcm >> 4) } else { Compare::Always };
    let mut depth_write = r(id::DEPTHBUFFER_WRITE) & 2 != 0 && dcm >> 12 & 1 != 0;
    let stencil_cfg = r(id::STENCIL_TEST);
    let depth_format = batch.fb.depth_format;
    let mut stencil = None;
    if !caps.depth {
        // No depth buffer: only "never" still fails every fragment.
        depth_compare = if dcm & 1 != 0 && (dcm >> 4) & 7 == 0 { Compare::Never } else { Compare::Always };
        depth_write = false;
    } else if stencil_cfg & 1 != 0 && depth_format == 3 {
        if caps.stencil {
            let ops = r(id::STENCIL_OP);
            stencil = Some(StencilKey {
                compare: Compare::from_bits(stencil_cfg >> 4).swapped(),
                fail: (ops & 7) as u8,
                depth_fail: ((ops >> 4) & 7) as u8,
                pass: ((ops >> 8) & 7) as u8,
                read_mask: ((stencil_cfg >> 24) & 0xFF) as u8,
                write_mask: ((stencil_cfg >> 8) & 0xFF) as u8,
            });
        } else {
            missing.push("stencil test (no GPU stencil format)");
        }
    }
    let color_mask = if r(id::COLORBUFFER_WRITE) & 0xF == 0 { 0 } else { ((dcm >> 8) & 0xF) as u8 };

    let tex = r(id::TEXUNIT_CONFIG);
    let units = (0..3).filter(|&n| batch.units[n].is_some()).fold(0u8, |m, n| m | 1 << n);
    let lit = batch.lighting.is_some();
    let key = PipelineKey {
        blend,
        depth_compare,
        depth_write,
        stencil,
        color_mask,
        shader: ShaderKey {
            stages: std::array::from_fn(|i| stage(regs, i)),
            update: r(id::TEXENV_UPDATE_BUFFER) & 0xFF00,
            units,
            tex0_projective: batch.tex0_projective && units & 1 != 0,
            lighting: lit,
        },
    };

    // The uniform block, in the order of `struct Frag` in the shader.
    let mut w = Words(Vec::with_capacity(UNIFORM_ROWS * 4));
    for i in 0..6 {
        let c = regs[id::texenv(i) as usize + 3].to_le_bytes().map(u32::from);
        w.u(c);
    }
    w.u(r(id::TEXENV_BUFFER_COLOR).to_le_bytes().map(u32::from));
    let alpha = r(id::ALPHA_TEST);
    let alpha_func = if alpha & 1 != 0 { (alpha >> 4) & 7 } else { 1 };
    w.u([alpha_func, (alpha >> 8) & 0xFF, 0, 0]);
    let (p1, p2) = (r(id::SCISSORTEST_POS1), r(id::SCISSORTEST_POS2));
    w.u([r(id::SCISSORTEST_MODE) & 3, p1 & 0x3FF, (p1 >> 16) & 0x3FF, p2 & 0x3FF]);
    // Without blending the stored colour is the shader output in the target's format:
    // quantise it, so later blends read the destination the PICA reads.
    let quantize = if blend.is_none() { batch.fb.color_format } else { 0 };
    w.u([(p2 >> 16) & 0x3FF, batch.fb.height, formats::depth_max(depth_format), quantize]);
    for n in 0..3 {
        match &batch.units[n] {
            Some((u, t)) => {
                w.i([t.width as i32, t.height as i32, u.wrap_s as i32, u.wrap_t as i32]);
                w.u(u.border.map(u32::from));
                w.u([u32::from(u.mag_linear || u.min_linear), 0, 0, 0]);
            }
            None => {
                w.i([1, 1, 0, 0]);
                w.u([0; 4]);
                w.u([0; 4]);
            }
        }
    }
    lighting_uniforms(&mut w, batch.lighting);
    debug_assert_eq!(w.0.len(), UNIFORM_ROWS * 4);

    if tex & 0b111 != 0 && units != (tex & 0b111) as u8 {
        missing.push("texture unit without a decodable texture");
    }
    if batch.lighting.is_some_and(|l| l.lights.len() > MAX_LIGHTS) {
        missing.push("more than 8 lights");
    }

    let writes_color = color_mask != 0;
    let writes_depth = caps.depth && (depth_write || stencil.is_some_and(|s| s.write_mask != 0 && (s.fail | s.depth_fail | s.pass) != 0));
    Translation {
        key,
        uniforms: w.0,
        stencil_ref: (stencil_cfg >> 16) & 0xFF,
        blend_constant,
        unsupported: Unsupported(missing),
        writes_color,
        writes_depth,
    }
}

fn lighting_uniforms(w: &mut Words, setup: Option<&Setup>) {
    let Some(l) = setup else {
        w.0.resize(w.0.len() + (1 + 1 + 1 + 7 + 8 * MAX_LIGHTS) * 4, 0);
        return;
    };
    w.f3(l.global_ambient);
    w.u([l.lights.len().min(MAX_LIGHTS) as u32, l.fresnel, u32::from(l.clamp_highlights), l.bump_mode]);
    let enabled = (0..lut::COUNT).filter(|&t| l.enabled[t]).fold(0u32, |m, t| m | 1 << t);
    w.u([l.bump_unit as u32, u32::from(l.bump_renorm), enabled, 0]);
    for inp in &l.inputs {
        w.f([inp.select as f32, if inp.abs { 1.0 } else { 0.0 }, inp.scale, 0.0]);
    }
    for i in 0..MAX_LIGHTS {
        match l.lights.get(i) {
            Some(li) => {
                w.f3(li.specular0);
                w.f3(li.specular1);
                w.f3(li.diffuse);
                w.f3(li.ambient);
                w.f3(li.vector);
                w.f3(li.spot_dir);
                w.f([li.atten_bias, li.atten_scale, 0.0, 0.0]);
                let flags = u32::from(li.directional)
                    | u32::from(li.two_sided) << 1
                    | u32::from(li.geo0) << 2
                    | u32::from(li.geo1) << 3
                    | u32::from(li.spot) << 4
                    | u32::from(li.dist_atten) << 5;
                w.u([flags, li.id as u32, 0, 0]);
            }
            None => w.0.resize(w.0.len() + 8 * 4, 0),
        }
    }
}

/// Window-space batch vertices to GPU vertices for a `width` x `height` target:
/// position in clip space (`(x, y, 0.5, 1) * w`, so the GPU's divide by w gives back the
/// window position and interpolates attributes perspective-correctly; depth goes through
/// its own screen-linear attribute, as the PICA interpolates it), then colour, texture
/// coordinates (0, 1 | 2, q, depth), quaternion and view vector. Window y grows upwards
/// like clip-space y, and the target's first stored row is the top one, as the GPU's.
pub fn vertices(batch: &[BatchVertex], width: u32, height: u32) -> Vec<f32> {
    let mut out = Vec::with_capacity(batch.len() * VERTEX_WORDS);
    for v in batch {
        let w = 1.0 / v.inv_w;
        let ndc = [v.x / width as f32 * 2.0 - 1.0, v.y / height as f32 * 2.0 - 1.0];
        out.extend([ndc[0] * w, ndc[1] * w, 0.5 * w, w]);
        out.extend(v.color);
        out.extend([v.tc0[0], v.tc0[1], v.tc1[0], v.tc1[1]]);
        out.extend([v.tc2[0], v.tc2[1], v.tc0_w, v.z]);
        out.extend(v.quat);
        out.extend([v.view[0], v.view[1], v.view[2], 0.0]);
    }
    out
}

/// The shared part of every fragment shader: uniforms, bindings, texture sampling and
/// fragment lighting.
const PRELUDE: &str = r#"
struct TexUnit {
    size: vec4<i32>,   // width, height, wrap s, wrap t
    border: vec4<u32>,
    mode: vec4<u32>,   // x: bilinear
};
struct Light {
    specular0: vec4<f32>,
    specular1: vec4<f32>,
    diffuse: vec4<f32>,
    ambient: vec4<f32>,
    vector: vec4<f32>,
    spot_dir: vec4<f32>,
    atten: vec4<f32>,  // bias, scale
    flags: vec4<u32>,  // x: directional 1, two-sided 2, geo0 4, geo1 8, spot 16, distance 32; y: id
};
struct Frag {
    tev_const: array<vec4<u32>, 6>,
    tev_buffer: vec4<u32>,
    alpha: vec4<u32>,     // function, reference
    scissor: vec4<u32>,   // mode, x0, y0, x1
    scissor2: vec4<u32>,  // y1, target height, depth max, quantise to colour format
    tex: array<TexUnit, 3>,
    light_ambient: vec4<f32>,
    light_cfg: vec4<u32>,  // lights, fresnel, clamp highlights, bump mode
    light_cfg2: vec4<u32>, // bump unit, bump renormalise, enabled LUTs (bit per LUT number)
    lut_in: array<vec4<f32>, 7>, // select, abs, scale (D0, D1, SP, FR, RB, RG, RR)
    lights: array<Light, 8>,
};
@group(0) @binding(0) var<uniform> u: Frag;
@group(0) @binding(1) var tex0: texture_2d<u32>;
@group(0) @binding(2) var tex1: texture_2d<u32>;
@group(0) @binding(3) var tex2: texture_2d<u32>;
@group(0) @binding(4) var<storage, read> luts: array<u32>;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) color: vec4<f32>,
    @location(1) tc01: vec4<f32>,
    @location(2) tc2q: vec3<f32>,
    @location(3) @interpolate(linear) z: f32,
    @location(4) quat: vec4<f32>,
    @location(5) view: vec3<f32>,
};

@vertex
fn vs_main(@location(0) pos: vec4<f32>, @location(1) color: vec4<f32>, @location(2) tc01: vec4<f32>,
           @location(3) tc2qz: vec4<f32>, @location(4) quat: vec4<f32>, @location(5) view: vec4<f32>) -> VsOut {
    var o: VsOut;
    o.pos = pos;
    o.color = color;
    o.tc01 = tc01;
    o.tc2q = tc2qz.xyz;
    o.z = tc2qz.w;
    o.quat = quat;
    o.view = view.xyz;
    return o;
}

fn wrap(mode: i32, v: i32, size: i32) -> i32 {
    switch mode {
        case 0: { return clamp(v, 0, size - 1); }
        case 1: { if v >= 0 && v < size { return v; } return -1; }
        case 3: {
            let p = ((v % (2 * size)) + 2 * size) % (2 * size);
            if p < size { return p; }
            return 2 * size - 1 - p;
        }
        default: { return ((v % size) + size) % size; }
    }
}

fn fetch(t: texture_2d<u32>, k: u32, s: i32, tt: i32) -> vec4<f32> {
    let un = u.tex[k];
    let ws = wrap(un.size.z, s, un.size.x);
    let wt = wrap(un.size.w, tt, un.size.y);
    if ws < 0 || wt < 0 { return vec4<f32>(un.border); }
    return vec4<f32>(textureLoad(t, vec2<i32>(ws, un.size.y - 1 - wt), 0));
}

// eonrs_pica::texture::sample
fn sample_unit(t: texture_2d<u32>, k: u32, uv: vec2<f32>) -> vec4<u32> {
    let un = u.tex[k];
    let fs = uv.x * f32(un.size.x);
    let ft = uv.y * f32(un.size.y);
    if un.mode.x == 0u {
        return vec4<u32>(fetch(t, k, i32(floor(fs)), i32(floor(ft))));
    }
    let fs2 = fs - 0.5;
    let ft2 = ft - 0.5;
    let s0 = floor(fs2);
    let t0 = floor(ft2);
    let ds = fs2 - s0;
    let dt = ft2 - t0;
    let si = i32(s0);
    let ti = i32(t0);
    let c0 = fetch(t, k, si, ti);
    let c1 = fetch(t, k, si + 1, ti);
    let c2 = fetch(t, k, si, ti + 1);
    let c3 = fetch(t, k, si + 1, ti + 1);
    let top = c0 * (1.0 - ds) + c1 * ds;
    let bottom = c2 * (1.0 - ds) + c3 * ds;
    return vec4<u32>(top * (1.0 - dt) + bottom * dt + 0.5);
}

fn to8(v: f32) -> u32 {
    return u32(clamp(v, 0.0, 1.0) * 255.0 + 0.5);
}

// eonrs_pica::lighting
fn lut(table: u32, i: u32, frac: f32) -> f32 {
    let e = luts[table * 256u + i];
    let value = f32(e & 0xFFFu) / 4095.0;
    let diff = (i32((e >> 12u) & 0xFFFu) << 20u) >> 20u;
    return value + frac * f32(diff) / 4095.0;
}

fn lut_abs(table: u32, x: f32, scale: f32) -> f32 {
    let xx = min(abs(x), 1.0) * 256.0;
    let i = min(u32(xx), 255u);
    return lut(table, i, xx - f32(i)) * scale;
}

fn lookup(table: u32, k: u32, x: f32) -> f32 {
    let inp = u.lut_in[k];
    if inp.y != 0.0 {
        return lut_abs(table, x, inp.z);
    }
    let xx = clamp(x, -1.0, 1.0) * 128.0;
    let i = clamp(floor(xx), -128.0, 127.0);
    return lut(table, u32(i32(i)) & 0xFFu, xx - i) * inp.z;
}

fn nrm(a: vec3<f32>) -> vec3<f32> {
    let l = sqrt(dot(a, a));
    if l > 0.0 { return a * (1.0 / l); }
    return a;
}

fn rotate(q: vec4<f32>, v: vec3<f32>) -> vec3<f32> {
    let t = cross(q.xyz, v) + v * q.w;
    return v + cross(q.xyz, t) * 2.0;
}

fn enabled(table: u32) -> bool {
    return (u.light_cfg2.z >> table & 1u) != 0u;
}

struct Lit {
    primary: vec4<u32>,
    secondary: vec4<u32>,
};

fn shade(quat_in: vec4<f32>, view: vec3<f32>, bump: vec4<u32>) -> Lit {
    let ql = sqrt(dot(quat_in, quat_in));
    var q = vec4<f32>(0.0, 0.0, 0.0, 1.0);
    if ql > 0.0 { q = quat_in / ql; }
    let bx = f32(bump.x) / 127.5 - 1.0;
    let by = f32(bump.y) / 127.5 - 1.0;
    var bz = f32(bump.z) / 127.5 - 1.0;
    if u.light_cfg2.y != 0u { bz = sqrt(max(1.0 - bx * bx - by * by, 0.0)); }
    let perturbed = vec3<f32>(bx, by, bz);
    var sn = vec3<f32>(0.0, 0.0, 1.0);
    var st = vec3<f32>(1.0, 0.0, 0.0);
    if u.light_cfg.w == 1u { sn = perturbed; }
    if u.light_cfg.w == 2u { st = perturbed; }
    let n = nrm(rotate(q, sn));
    let t = nrm(rotate(q, st));
    let v = nrm(view);
    var diffuse_sum = vec3<f32>(0.0);
    var specular_sum = vec3<f32>(0.0);
    var fresnel = 0.0;
    var has_fresnel = false;
    for (var j = 0u; j < u.light_cfg.x; j++) {
        let li = u.lights[j];
        let flags = li.flags.x;
        var l_raw = li.vector.xyz + view;
        if (flags & 1u) != 0u { l_raw = li.vector.xyz; }
        let l = nrm(l_raw);
        let h_raw = l + v;
        let h = nrm(h_raw);
        let p = nrm(h + n * (-dot(n, h)));
        var inputs = array<f32, 8>(dot(n, h), dot(v, h), dot(n, v), dot(l, n), dot(l, li.spot_dir.xyz), dot(p, t), 1.0, 1.0);
        var dist_atten = 1.0;
        if (flags & 32u) != 0u {
            let d = sqrt(dot(l_raw, l_raw));
            let x = clamp(li.atten.x + li.atten.y * d, 0.0, 1.0) * 256.0;
            let i = min(u32(x), 255u);
            dist_atten = lut(16u + li.flags.y, i, x - f32(i));
        }
        var spot = 1.0;
        if (flags & 16u) != 0u { spot = lookup(8u + li.flags.y, 2u, inputs[u32(u.lut_in[2].x)]); }
        let atten = dist_atten * spot;
        var nl = dot(l, n);
        if (flags & 2u) != 0u { nl = abs(nl); } else { nl = max(nl, 0.0); }
        var geo = 0.0;
        if nl != 0.0 { geo = clamp(dot(n, l) / dot(h_raw, h_raw), 0.0, 1.0); }
        var d0 = 1.0;
        if enabled(0u) { d0 = lookup(0u, 0u, inputs[u32(u.lut_in[0].x)]); }
        if (flags & 4u) != 0u { d0 = d0 * geo; }
        var d1 = 1.0;
        if enabled(1u) { d1 = lookup(1u, 1u, inputs[u32(u.lut_in[1].x)]); }
        if (flags & 8u) != 0u { d1 = d1 * geo; }
        var rr = 1.0;
        if enabled(6u) { rr = lookup(6u, 6u, inputs[u32(u.lut_in[6].x)]); }
        var rg = rr;
        if enabled(5u) { rg = lookup(5u, 5u, inputs[u32(u.lut_in[5].x)]); }
        var rb = rr;
        if enabled(4u) { rb = lookup(4u, 4u, inputs[u32(u.lut_in[4].x)]); }
        if u.light_cfg.y != 0u {
            fresnel = lookup(3u, 3u, inputs[u32(u.lut_in[3].x)]);
            has_fresnel = true;
        }
        var clampf = 1.0;
        if u.light_cfg.z != 0u && nl == 0.0 { clampf = 0.0; }
        diffuse_sum += (li.diffuse.xyz * nl + li.ambient.xyz) * atten;
        specular_sum += (li.specular0.xyz * d0 + li.specular1.xyz * d1 * vec3<f32>(rr, rg, rb)) * clampf * atten;
    }
    var o: Lit;
    let pa = diffuse_sum + u.light_ambient.xyz;
    o.primary = vec4<u32>(to8(pa.x), to8(pa.y), to8(pa.z), 255u);
    o.secondary = vec4<u32>(to8(specular_sum.x), to8(specular_sum.y), to8(specular_sum.z), 255u);
    if has_fresnel {
        if (u.light_cfg.y & 1u) != 0u { o.primary.w = to8(fresnel); }
        if (u.light_cfg.y & 2u) != 0u { o.secondary.w = to8(fresnel); }
    }
    return o;
}

fn sat_sub(a: u32, b: u32) -> u32 {
    return select(0u, a - b, a > b);
}

// eonrs_pica::tev::combine, per channel on 8-bit values.
fn combine(mode: u32, a: u32, b: u32, c: u32) -> u32 {
    switch mode {
        case 1u: { return a * b / 255u; }
        case 2u: { return min(a + b, 255u); }
        case 3u: { return min(sat_sub(a + b, 128u), 255u); }
        case 4u: { return (a * c + b * (255u - c)) / 255u; }
        case 5u: { return sat_sub(a, b); }
        case 8u: { return min(a * b / 255u + c, 255u); }
        case 9u: { return min(a + b, 255u) * c / 255u; }
        default: { return a; }
    }
}

fn dot3(a: vec3<u32>, b: vec3<u32>) -> u32 {
    let ai = vec3<i32>(a) * 2 - 255;
    let bi = vec3<i32>(b) * 2 - 255;
    let s = ai.x * bi.x + ai.y * bi.y + ai.z * bi.z;
    return u32(clamp(s / 255, 0, 255));
}

fn pass_test(f: u32, v: u32, r: u32) -> bool {
    switch f {
        case 0u: { return false; }
        case 2u: { return v == r; }
        case 3u: { return v != r; }
        case 4u: { return v < r; }
        case 5u: { return v <= r; }
        case 6u: { return v > r; }
        case 7u: { return v >= r; }
        default: { return true; }
    }
}

// A colour as the PICA stores it in colour format `f` and reads it back.
fn quantize(c: vec4<u32>, f: u32) -> vec4<u32> {
    switch f {
        case 1u: { return vec4<u32>(c.rgb, 255u); }
        case 2u: {
            let v = c >> vec4<u32>(3u, 3u, 3u, 7u);
            return vec4<u32>((v.rgb << vec3<u32>(3u)) | (v.rgb >> vec3<u32>(2u)), v.a * 255u);
        }
        case 3u: {
            let v = c.rgb >> vec3<u32>(3u, 2u, 3u);
            return vec4<u32>((v << vec3<u32>(3u, 2u, 3u)) | (v >> vec3<u32>(2u, 4u, 2u)), 255u);
        }
        case 4u: { return (c >> vec4<u32>(4u)) * 17u; }
        default: { return c; }
    }
}

struct FsOut {
    @location(0) color: vec4<f32>,
    @builtin(frag_depth) depth: f32,
};
"#;

/// A TEV source (`TEXENVi_SOURCE` nibble) as a WGSL expression.
fn source(n: u32, stage: usize) -> String {
    match n {
        0 => "primary".into(),
        1 => "fp".into(),
        2 => "fs".into(),
        3 => "t0".into(),
        4 => "t1".into(),
        5 => "t2".into(),
        6 => "t3".into(),
        0xD => "buf".into(),
        0xE => format!("u.tev_const[{stage}]"),
        _ => "prev".into(),
    }
}

fn rgb_operand(op: u32, c: &str) -> String {
    match op {
        1 => format!("(vec3<u32>(255u) - {c}.rgb)"),
        2 => format!("vec3<u32>({c}.a)"),
        3 => format!("vec3<u32>(255u - {c}.a)"),
        4 => format!("vec3<u32>({c}.r)"),
        5 => format!("vec3<u32>(255u - {c}.r)"),
        8 => format!("vec3<u32>({c}.g)"),
        9 => format!("vec3<u32>(255u - {c}.g)"),
        0xC => format!("vec3<u32>({c}.b)"),
        0xD => format!("vec3<u32>(255u - {c}.b)"),
        _ => format!("{c}.rgb"),
    }
}

fn alpha_operand(op: u32, c: &str) -> String {
    let ch = ["a", "r", "g", "b"][((op >> 1) & 3) as usize];
    if op & 1 != 0 {
        format!("(255u - {c}.{ch})")
    } else {
        format!("{c}.{ch}")
    }
}

/// The fragment shader (and the shared vertex shader) for a combiner setup.
pub fn wgsl(key: &ShaderKey) -> String {
    let mut s = String::from(PRELUDE);
    s.push_str("@fragment\nfn fs_main(i: VsOut) -> FsOut {\n");
    s.push_str("    let wx = u32(i.pos.x);\n    let wy = u.scissor2.y - 1u - u32(i.pos.y);\n");
    s.push_str(
        "    let inside = wx >= u.scissor.y && wx <= u.scissor.w && wy >= u.scissor.z && wy <= u.scissor2.x;\n    \
         if (u.scissor.x == 3u && !inside) || (u.scissor.x == 1u && inside) { discard; }\n",
    );
    s.push_str("    let c = min(abs(i.color), vec4<f32>(1.0));\n");
    s.push_str("    let primary = vec4<u32>(c * 255.0 + 0.5);\n");
    s.push_str("    var t0 = vec4<u32>(0u);\n    var t1 = vec4<u32>(0u);\n    var t2 = vec4<u32>(0u);\n    let t3 = vec4<u32>(0u);\n");
    if key.units & 1 != 0 {
        if key.tex0_projective {
            s.push_str("    var uv0 = i.tc01.xy;\n    if i.tc2q.z != 0.0 { uv0 = uv0 / i.tc2q.z; }\n    t0 = sample_unit(tex0, 0u, uv0);\n");
        } else {
            s.push_str("    t0 = sample_unit(tex0, 0u, i.tc01.xy);\n");
        }
    }
    if key.units & 2 != 0 {
        s.push_str("    t1 = sample_unit(tex1, 1u, i.tc01.zw);\n");
    }
    if key.units & 4 != 0 {
        s.push_str("    t2 = sample_unit(tex2, 2u, i.tc2q.xy);\n");
    }
    if key.lighting {
        s.push_str(
            "    var bump = vec4<u32>(0u);\n    switch u.light_cfg2.x { case 0u: { bump = t0; } case 1u: { bump = t1; } case 2u: { bump = t2; } default: {} }\n    \
             let lit = shade(i.quat, i.view, bump);\n    let fp = lit.primary;\n    let fs = lit.secondary;\n",
        );
    } else {
        s.push_str("    let fp = vec4<u32>(0u);\n    let fs = vec4<u32>(0u);\n");
    }
    s.push_str("    var prev = vec4<u32>(0u);\n    var buf = u.tev_buffer;\n    var nbuf = buf;\n");
    for (i, st) in key.stages.iter().enumerate() {
        let (rgb_mode, a_mode) = (st.comb & 0xF, (st.comb >> 16) & 0xF);
        let rgb_scale = 1u32 << (st.scale & 3).min(2);
        let a_scale = 1u32 << ((st.scale >> 16) & 3).min(2);
        let _ = writeln!(s, "    {{ // stage {i}");
        for k in 0..3 {
            let src = source((st.src >> (4 * k)) & 0xF, i);
            let _ = writeln!(s, "        let c{k} = {};", rgb_operand((st.opnd >> (4 * k)) & 0xF, &src));
            let src = source((st.src >> (16 + 4 * k)) & 0xF, i);
            let _ = writeln!(s, "        let a{k} = {};", alpha_operand((st.opnd >> (12 + 4 * k)) & 7, &src));
        }
        if rgb_mode == 6 || rgb_mode == 7 {
            let _ = writeln!(s, "        let d = min(dot3(c0, c1) * {rgb_scale}u, 255u);\n        var o = vec4<u32>(d, d, d, 0u);");
        } else {
            let _ = writeln!(
                s,
                "        var o = vec4<u32>(min(vec3<u32>(combine({m}u, c0.r, c1.r, c2.r), combine({m}u, c0.g, c1.g, c2.g), combine({m}u, c0.b, c1.b, c2.b)) * {rgb_scale}u, vec3<u32>(255u)), 0u);",
                m = rgb_mode
            );
        }
        if rgb_mode == 7 {
            s.push_str("        o.a = o.r;\n");
        } else {
            let _ = writeln!(s, "        o.a = min(combine({a_mode}u, a0, a1, a2) * {a_scale}u, 255u);");
        }
        s.push_str("        prev = o;\n        buf = nbuf;\n");
        if i < 4 {
            if key.update >> (8 + i) & 1 != 0 {
                s.push_str("        nbuf = vec4<u32>(o.rgb, nbuf.a);\n");
            }
            if key.update >> (12 + i) & 1 != 0 {
                s.push_str("        nbuf.a = o.a;\n");
            }
        }
        s.push_str("    }\n");
    }
    s.push_str(
        "    if !pass_test(u.alpha.x, prev.a, u.alpha.y) { discard; }\n    \
         var res: FsOut;\n    \
         res.color = vec4<f32>(quantize(prev, u.scissor2.w)) / 255.0;\n    \
         res.depth = floor(clamp(i.z, 0.0, 1.0) * f32(u.scissor2.z)) / 16777216.0;\n    \
         return res;\n}\n",
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use eonrs_pica::lighting::Luts;
    use eonrs_pica::regs::FramebufferConfig;

    fn view<'a>(regs: &'a [u32], luts: &'a Luts) -> BatchView<'a> {
        BatchView {
            fb: FramebufferConfig::from_regs(regs),
            regs,
            units: [None, None, None],
            tex0_projective: false,
            lighting: None,
            luts,
            vertices: Vec::new(),
        }
    }

    #[test]
    fn blending_depth_and_stencil_translate() {
        let luts = Luts::default();
        let mut regs = vec![0u32; eonrs_pica::regs::COUNT];
        regs[id::COLOR_OPERATION as usize] = 1 << 8;
        regs[id::BLEND_FUNC as usize] = (6 << 16) | (7 << 20) | (1 << 24) | (0 << 28);
        regs[id::DEPTH_COLOR_MASK as usize] = 1 | (4 << 4) | (0xF << 8) | (1 << 12);
        regs[id::DEPTHBUFFER_READ as usize] = 2;
        regs[id::DEPTHBUFFER_WRITE as usize] = 2;
        regs[id::COLORBUFFER_WRITE as usize] = 0xF;
        regs[id::DEPTHBUFFER_FORMAT as usize] = 3;
        let caps = TargetCaps { depth: true, stencil: true };
        let t = translate(&view(&regs, &luts), caps);
        let (rgb, alpha) = t.key.blend.unwrap();
        assert_eq!((rgb.src, rgb.dst, rgb.equation), (Factor::SrcAlpha, Factor::OneMinusSrcAlpha, Equation::Add));
        assert_eq!((alpha.src, alpha.dst), (Factor::One, Factor::Zero));
        assert_eq!((t.key.depth_compare, t.key.depth_write, t.key.color_mask), (Compare::Less, true, 0xF));
        assert!(t.unsupported.0.is_empty(), "{:?}", t.unsupported);
        assert_eq!(t.uniforms.len(), UNIFORM_ROWS * 4);
        // Stencil: stored < reference (PICA) is reference > stored (GPU).
        regs[id::STENCIL_TEST as usize] = 1 | (4 << 4) | (0xFF << 8) | (0x80 << 16) | (0x0F << 24);
        regs[id::STENCIL_OP as usize] = 2 << 8;
        let t = translate(&view(&regs, &luts), caps);
        let s = t.key.stencil.unwrap();
        assert_eq!((s.compare, s.pass, s.read_mask, t.stencil_ref), (Compare::Greater, 2, 0x0F, 0x80));
        let t = translate(&view(&regs, &luts), TargetCaps { depth: true, stencil: false });
        assert_eq!(t.unsupported.0, vec!["stencil test (no GPU stencil format)"]);
        // No depth buffer: no depth test, no writes.
        let t = translate(&view(&regs, &luts), TargetCaps { depth: false, stencil: true });
        assert_eq!((t.key.depth_compare, t.key.depth_write, t.key.stencil), (Compare::Always, false, None));
    }

    #[test]
    fn constant_alpha_factor_uses_a_replicated_constant() {
        let luts = Luts::default();
        let mut regs = vec![0u32; eonrs_pica::regs::COUNT];
        regs[id::COLOR_OPERATION as usize] = 1 << 8;
        regs[id::BLEND_FUNC as usize] = (12 << 16) | (13 << 20) | (1 << 24);
        regs[id::BLEND_COLOR as usize] = 0x8000_00FF;
        let t = translate(&view(&regs, &luts), TargetCaps { depth: false, stencil: false });
        assert!((t.blend_constant[0] - 128.0 / 255.0).abs() < 1e-9 && t.blend_constant[0] == t.blend_constant[3]);
    }

    #[test]
    fn window_corners_map_to_clip_space_corners() {
        let v = |x, y, inv_w| BatchVertex { x, y, z: 0.5, inv_w, color: [1.0; 4], tc0: [0.25, 0.0], tc1: [0.0; 2], tc2: [0.0; 2], tc0_w: 0.0, quat: [0.0; 4], view: [0.0; 3] };
        let out = vertices(&[v(0.0, 0.0, 1.0), v(400.0, 240.0, 0.5)], 400, 240);
        assert_eq!(&out[0..4], &[-1.0, -1.0, 0.5, 1.0]);
        assert_eq!(&out[VERTEX_WORDS..VERTEX_WORDS + 4], &[2.0, 2.0, 1.0, 2.0], "times w = 2");
        assert_eq!(&out[8..10], &[0.25, 0.0], "texture coordinates as the PICA has them");
        assert_eq!(out[15], 0.5, "depth");
    }

    #[test]
    fn generated_shader_names_each_stage_once() {
        let mut key = ShaderKey { stages: [TevStage::default(); 6], update: 0x0100, units: 1, tex0_projective: false, lighting: true };
        key.stages[0] = TevStage { src: 0x0030_0030, opnd: 0, comb: 0x0001_0001, scale: 0 };
        key.stages[1] = TevStage { src: 0x00F1_00F1, opnd: 0, comb: 0x0006_0006, scale: 1 };
        let s = wgsl(&key);
        for i in 0..6 {
            assert!(s.contains(&format!("// stage {i}")));
        }
        assert!(s.contains("dot3(c0, c1) * 2u"));
        assert!(s.contains("shade(i.quat"));
        assert!(s.contains("nbuf = vec4<u32>(o.rgb, nbuf.a)"));
    }
}
