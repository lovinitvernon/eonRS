//! From shader outputs to fragments: output semantics, primitive assembly, clipping,
//! the viewport transform, face culling, scissoring and triangle rasterization with
//! perspective-correct interpolation.
//!
//! Clip space: a vertex is inside when -w <= x, y <= w, -w <= z <= 0 and w > 0. Window
//! coordinates are `(ndc + 1) * half_size + corner`; depth is `z / w * DEPTHMAP_SCALE +
//! DEPTHMAP_OFFSET`. Pixels are sampled at their centres with a top-left fill rule.

use crate::fragment::{write_fragment, Band, Fate};
use crate::regs::{f24, id, s10, FramebufferConfig, PrimitiveMode};
use crate::shader::Vec4;
use crate::tev::{self, Inputs};
use crate::texture::{self, Unit};
use crate::{Frame, Pica};

/// Output attribute semantics (`SH_OUTMAP_Oi` component values).
pub mod sem {
    pub const POS: usize = 0x00;
    pub const QUAT: usize = 0x04;
    pub const COLOR: usize = 0x08;
    pub const TC0: usize = 0x0C;
    pub const TC1: usize = 0x0E;
    pub const TC0_W: usize = 0x10;
    pub const VIEW: usize = 0x12;
    pub const TC2: usize = 0x16;
    pub const COUNT: usize = 0x18;
}

/// A shaded vertex: every output semantic, indexed by its semantic value.
#[derive(Debug, Clone, Copy)]
pub struct OutputVertex {
    pub attr: [f32; sem::COUNT],
}

impl Default for OutputVertex {
    fn default() -> Self {
        let mut attr = [0.0; sem::COUNT];
        attr[sem::POS + 3] = 1.0;
        attr[sem::COLOR..sem::COLOR + 4].copy_from_slice(&[1.0; 4]);
        Self { attr }
    }
}

impl OutputVertex {
    fn pos(&self) -> Vec4 {
        [self.attr[0], self.attr[1], self.attr[2], self.attr[3]]
    }
    fn lerp(&self, other: &Self, t: f32) -> Self {
        Self { attr: std::array::from_fn(|i| self.attr[i] + (other.attr[i] - self.attr[i]) * t) }
    }
}

/// Map shader output registers to semantics. `SH_OUTMAP_Oi` describes the i-th output
/// register enabled in `mask` (the last shader stage's `OUTMAP_MASK`: the vertex shader's
/// 0x2BD, or the geometry shader's 0x28D when it is in use), one semantic per component.
pub fn map_outputs(regs: &[u32], mask: u16, out: &[Vec4; 16]) -> OutputVertex {
    let mut v = OutputVertex::default();
    let total = (regs[id::SH_OUTMAP_TOTAL as usize] & 7) as usize;
    let enabled = (0..16).filter(|r| mask >> r & 1 != 0);
    for (i, reg) in enabled.enumerate().take(total) {
        let map = regs[(id::SH_OUTMAP_O0 as usize) + i];
        for (c, value) in out[reg].iter().enumerate() {
            let s = ((map >> (8 * c)) & 0x1F) as usize;
            if s < sem::COUNT {
                v.attr[s] = *value;
            }
        }
    }
    v
}

/// Triangle list, strip and fan assembly. Geometry mode groups vertices in threes like a
/// list; a pending winding request (from a geometry shader's SETEMIT) swaps the first two
/// vertices of the next triangle.
#[derive(Default)]
pub struct PrimitiveAssembler {
    buf: [OutputVertex; 2],
    count: usize,
    flip: bool,
    winding: bool,
}

impl PrimitiveAssembler {
    pub fn restart(&mut self) {
        self.count = 0;
        self.flip = false;
        self.winding = false;
    }

    /// Reverse the winding of the next triangle completed in geometry mode.
    pub fn set_winding(&mut self) {
        self.winding = true;
    }

    pub fn push(&mut self, v: OutputVertex, mode: PrimitiveMode) -> Option<[OutputVertex; 3]> {
        match mode {
            PrimitiveMode::Triangles | PrimitiveMode::Geometry => {
                if self.count < 2 {
                    self.buf[self.count] = v;
                    self.count += 1;
                    None
                } else {
                    self.count = 0;
                    if mode == PrimitiveMode::Geometry && self.winding {
                        self.winding = false;
                        Some([self.buf[1], self.buf[0], v])
                    } else {
                        Some([self.buf[0], self.buf[1], v])
                    }
                }
            }
            PrimitiveMode::Strip => {
                if self.count < 2 {
                    self.buf[self.count] = v;
                    self.count += 1;
                    return None;
                }
                let tri = if self.flip { [self.buf[1], self.buf[0], v] } else { [self.buf[0], self.buf[1], v] };
                self.buf = [self.buf[1], v];
                self.flip = !self.flip;
                Some(tri)
            }
            PrimitiveMode::Fan => {
                if self.count < 2 {
                    self.buf[self.count] = v;
                    self.count += 1;
                    return None;
                }
                let tri = [self.buf[0], self.buf[1], v];
                self.buf[1] = v;
                Some(tri)
            }
        }
    }
}

const EPSILON: f32 = 1e-5;

/// Sutherland-Hodgman against the PICA clip volume.
const CLIP_PLANES: [fn(&Vec4) -> f32; 7] = [
    |p| p[3] - p[0],
    |p| p[3] + p[0],
    |p| p[3] - p[1],
    |p| p[3] + p[1],
    |p| -p[2],
    |p| p[3] + p[2],
    |p| p[3] - EPSILON,
];

/// Each clip plane adds at most one vertex to a convex polygon: 3 + 7.
const CLIP_MAX: usize = 10;

/// A clipped polygon, on the stack.
pub(crate) struct Poly {
    v: [OutputVertex; CLIP_MAX],
    n: usize,
}

impl std::ops::Deref for Poly {
    type Target = [OutputVertex];
    fn deref(&self) -> &[OutputVertex] {
        &self.v[..self.n]
    }
}

fn clip(tri: &[OutputVertex; 3]) -> Poly {
    let mut poly = Poly { v: [tri[0]; CLIP_MAX], n: 3 };
    poly.v[..3].copy_from_slice(tri);
    // Most triangles are wholly inside or wholly outside one plane: those need no
    // intersections (the same result the loop below gives them).
    let d: [[f32; 3]; 7] = CLIP_PLANES.map(|plane| tri.map(|v| plane(&v.pos())));
    if d.iter().all(|d| d.iter().all(|&x| x >= 0.0)) {
        return poly;
    }
    if d.iter().any(|d| d.iter().all(|&x| !(x >= 0.0))) {
        poly.n = 0;
        return poly;
    }
    let mut next = Poly { v: [tri[0]; CLIP_MAX], n: 0 };
    for plane in CLIP_PLANES {
        if poly.n == 0 {
            break;
        }
        if poly.iter().all(|v| plane(&v.pos()) >= 0.0) {
            continue;
        }
        next.n = 0;
        for i in 0..poly.n {
            let (a, b) = (&poly.v[i], &poly.v[(i + 1) % poly.n]);
            let (da, db) = (plane(&a.pos()), plane(&b.pos()));
            if da >= 0.0 {
                next.v[next.n] = *a;
                next.n += 1;
            }
            if (da >= 0.0) != (db >= 0.0) {
                next.v[next.n] = a.lerp(b, da / (da - db));
                next.n += 1;
            }
        }
        std::mem::swap(&mut poly, &mut next);
    }
    poly
}

/// A vertex in window space with attributes pre-divided by w.
#[derive(Clone, Copy)]
pub(crate) struct Screen {
    x: f32,
    y: f32,
    z: f32,
    pub(crate) inv_w: f32,
    pub(crate) attr: [f32; sem::COUNT],
}

fn edge(a: &Screen, b: &Screen, x: f32, y: f32) -> f32 {
    (b.x - a.x) * (y - a.y) - (b.y - a.y) * (x - a.x)
}

/// What every triangle of one draw shares: the registers and everything derived from
/// them (render target, texture units, lighting, scissor). Registers do not change while
/// a batch is open: any register write other than immediate-mode vertex data flushes it.
pub(crate) struct DrawState {
    regs: Box<[u32; crate::regs::COUNT]>,
    pub(crate) fb: FramebufferConfig,
    units: [Option<(Unit, std::sync::Arc<texture::Texture>)>; 3],
    tex0_type: u32,
    tex2_coords: usize,
    lit: bool,
    lighting: Option<crate::lighting::Setup>,
    tev: tev::Config,
    scissor: (u32, u32, u32, u32, u32),
    /// Unsupported features this draw uses, counted once per triangle as before batching.
    unsupported: Vec<&'static str>,
    viewport: (f32, f32, f32, f32),
    depth_map: (f32, f32),
    cull: u32,
}

/// A triangle ready to rasterize: counter-clockwise, with its pixel bounding box.
pub(crate) struct Tri {
    pub(crate) v: [Screen; 3],
    area: f32,
    pub(crate) min_x: u32,
    pub(crate) max_x: u32,
    pub(crate) min_y: u32,
    pub(crate) max_y: u32,
}

/// One vertex of a batch as another renderer (`eonrs-gpu`) takes it: window position
/// (pixels, y up), depth after the depth map (not clamped), 1/w for perspective-correct
/// interpolation, and every output attribute the fragment stages read (not divided by w).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchVertex {
    pub x: f32,
    pub y: f32,
    pub z: f32,
    pub inv_w: f32,
    /// Vertex colour as the shader wrote it (the fragment stage takes |c| clamped to 1).
    pub color: [f32; 4],
    pub tc0: [f32; 2],
    pub tc1: [f32; 2],
    /// Texture 2 coordinates: `TC2`, or `TC1` when `TEXUNIT_CONFIG` bit 13 says so.
    pub tc2: [f32; 2],
    /// Texture 0 q (projective coordinates when texture 0 is a projection texture).
    pub tc0_w: f32,
    /// Normal quaternion (fragment lighting), already on the shorter arc per triangle.
    pub quat: [f32; 4],
    /// View vector (fragment lighting).
    pub view: [f32; 3],
}

/// A batch as another renderer sees it: the render target, the registers every triangle
/// shares, the texture units in use (decoded), the lighting setup and LUTs, and three
/// vertices per triangle, counter-clockwise, already clipped and culled.
pub struct BatchView<'a> {
    pub fb: FramebufferConfig,
    pub regs: &'a [u32],
    pub units: [Option<(Unit, &'a std::sync::Arc<texture::Texture>)>; 3],
    /// Texture 0 is a projection texture: divide its coordinates by `tc0_w`.
    pub tex0_projective: bool,
    pub lighting: Option<&'a crate::lighting::Setup>,
    pub luts: &'a crate::lighting::Luts,
    pub vertices: Vec<BatchVertex>,
}

/// Another renderer for batches (`eonrs-gpu`, see `Pica::sink`). As an observer
/// ([`BatchSink::replaces_shading`] false) it sees every batch before the software
/// renderer shades it. As a replacement it shades batches itself and owns the render
/// targets: it must keep guest memory in step at the calls below, since the software
/// targets are then never loaded.
pub trait BatchSink: Send {
    /// Draw one batch. `true` when it was drawn here, so software shading is skipped.
    fn batch(&mut self, batch: &BatchView, mem: &mut dyn crate::GpuMem) -> bool;
    /// Whether this sink shades in place of the software renderer.
    fn replaces_shading(&self) -> bool {
        false
    }
    /// A command list starts: guest memory may have changed since the last one.
    fn begin_list(&mut self) {}
    /// A command list ended.
    fn end_list(&mut self, _mem: &mut dyn crate::GpuMem) {}
    /// Something is about to read `[addr, addr + len)` (physical) in guest memory: write
    /// back what the sink rendered there.
    fn sync_for_read(&mut self, _mem: &mut dyn crate::GpuMem, _addr: u32, _len: u32) {}
    /// Something is about to completely overwrite `[addr, addr + len)` (physical) in guest
    /// memory (e.g. `GX::MemoryFill`): discard any dirty targets fully contained in the
    /// range, and only write back targets that partially overlap it.
    fn sync_for_overwrite(&mut self, mem: &mut dyn crate::GpuMem, addr: u32, len: u32) {
        self.sync_for_read(mem, addr, len);
    }
    /// `RENDERBUFFER_FLUSH`/`INVALIDATE`: write every rendered target back.
    fn flush(&mut self, _mem: &mut dyn crate::GpuMem) {}
    /// Ranges written back to guest memory since the last call.
    fn take_written(&mut self) -> Vec<(u32, u32)> {
        Vec::new()
    }
    /// Counters for the boot report.
    fn stats(&self) -> SinkStats {
        SinkStats::default()
    }
}

/// What a [`BatchSink`] reports.
#[derive(Debug, Default, Clone)]
pub struct SinkStats {
    /// Which renderer (e.g. the GPU adapter).
    pub name: String,
    pub batches: u64,
    /// Batch features the sink does not translate, with use counts (in batches).
    pub unsupported: std::collections::BTreeMap<&'static str, u64>,
    /// Free-form counters (uploads, write-backs, pipelines...), in a stable order.
    pub counters: Vec<(&'static str, u64)>,
    /// Host time spent waiting for the device (write-backs).
    pub wait: std::time::Duration,
}

pub(crate) fn export<'a>(state: &'a DrawState, tris: &[Tri], luts: &'a crate::lighting::Luts) -> BatchView<'a> {
    let tc2 = state.tex2_coords;
    let vertex = |s: &Screen| {
        let w = 1.0 / s.inv_w;
        let a = |i: usize| s.attr[i] * w;
        BatchVertex {
            x: s.x,
            y: s.y,
            z: s.z,
            inv_w: s.inv_w,
            color: [a(sem::COLOR), a(sem::COLOR + 1), a(sem::COLOR + 2), a(sem::COLOR + 3)],
            tc0: [a(sem::TC0), a(sem::TC0 + 1)],
            tc1: [a(sem::TC1), a(sem::TC1 + 1)],
            tc2: [a(tc2), a(tc2 + 1)],
            tc0_w: a(sem::TC0_W),
            quat: [a(sem::QUAT), a(sem::QUAT + 1), a(sem::QUAT + 2), a(sem::QUAT + 3)],
            view: [a(sem::VIEW), a(sem::VIEW + 1), a(sem::VIEW + 2)],
        }
    };
    BatchView {
        fb: state.fb,
        regs: &state.regs[..],
        units: std::array::from_fn(|n| state.units[n].as_ref().map(|(u, t)| (*u, t))),
        tex0_projective: state.tex0_type == 3,
        lighting: state.lighting.as_ref(),
        luts,
        vertices: tris.iter().flat_map(|t| t.v.iter().map(vertex)).collect(),
    }
}

/// Fragments a band shaded, by fate.
#[derive(Debug, Default, Clone, Copy)]
pub(crate) struct FragCounts {
    pub(crate) written: u64,
    pub(crate) scissor: u64,
    pub(crate) alpha_test: u64,
    pub(crate) stencil_test: u64,
    pub(crate) depth_test: u64,
    pub(crate) masked: u64,
}

impl FragCounts {
    pub(crate) fn add(&mut self, o: &Self) {
        self.written += o.written;
        self.scissor += o.scissor;
        self.alpha_test += o.alpha_test;
        self.stencil_test += o.stencil_test;
        self.depth_test += o.depth_test;
        self.masked += o.masked;
    }
}

/// Start a batch for the current registers: bind the render target, make textures see
/// what earlier draws rendered, look textures up. `None` when the draw cannot write
/// anything (no or oversized colour buffer).
pub(crate) fn begin_batch(pica: &mut Pica, frame: &mut Frame) -> Option<DrawState> {
    let regs = pica.regs;
    let fb = FramebufferConfig::from_regs(&regs);
    if fb.width == 0 || fb.height == 0 || fb.width > 1024 || fb.height > 1024 {
        return None;
    }
    let mut unsupported = Vec::new();
    if fb.block32 {
        unsupported.push("32x32 block render target");
    }
    let replaced = pica.sink.as_ref().is_some_and(|s| s.replaces_shading());
    // A sink that shades in place of this renderer owns the targets: nothing to load.
    let t0 = std::time::Instant::now();
    if !replaced {
        let (has_color, _) = frame.targets.bind(&fb, frame.mem);
        if !has_color {
            pica.unsupported("unmapped colour buffer");
            return None;
        }
    }
    let lit = regs[id::LIGHTING_ENABLE as usize] & 1 != 0;
    let tex_config = regs[id::TEXUNIT_CONFIG as usize];
    if tex_config >> 10 & 1 != 0 {
        unsupported.push("procedural texture (unit 3)");
    }
    let lighting = lit.then(|| crate::lighting::Setup::from_regs(&regs));
    if lighting.as_ref().is_some_and(|l| l.shadow) {
        unsupported.push("lighting shadow attenuation");
    }
    if regs[id::TEXENV_UPDATE_BUFFER as usize] & 7 != 0 {
        unsupported.push("fog/gas");
    }
    let tex0_type = (regs[0x083] >> 28) & 7;
    if tex_config & 1 != 0 && !matches!(tex0_type, 0 | 3) {
        unsupported.push("cube/shadow texture");
    }
    let t1 = std::time::Instant::now();
    pica.stats.time.batch_bind += t1 - t0;
    // Textures read what earlier draws rendered: write back targets they overlap first.
    for n in (0..3).filter(|n| tex_config >> n & 1 != 0) {
        let u = Unit::from_regs(&regs, n);
        let len = u.width * u.height * texture::bits_per_texel(u.format) / 8;
        match pica.sink.as_mut().filter(|s| s.replaces_shading()) {
            Some(sink) => sink.sync_for_read(frame.mem, u.addr, len),
            None => frame.targets.sync_for_read(frame.mem, u.addr, len),
        }
    }
    pica.evict_written(frame);
    let t2 = std::time::Instant::now();
    pica.stats.time.batch_sync += t2 - t1;
    let units = std::array::from_fn(|n| {
        if tex_config >> n & 1 == 0 {
            return None;
        }
        let u = Unit::from_regs(&regs, n);
        pica.textures.get(frame.mem, u.addr, u.width, u.height, u.format).map(|t| (u, t))
    });
    pica.stats.time.batch_textures += t2.elapsed();
    let tex2_coords = if tex_config >> 13 & 1 != 0 { sem::TC1 } else { sem::TC2 };
    // Scissor (inclusive corners; mode 3 keeps the inside, mode 1 the outside).
    let (p1, p2) = (regs[id::SCISSORTEST_POS1 as usize], regs[id::SCISSORTEST_POS2 as usize]);
    let scissor = (regs[id::SCISSORTEST_MODE as usize] & 3, p1 & 0x3FF, (p1 >> 16) & 0x3FF, p2 & 0x3FF, (p2 >> 16) & 0x3FF);
    let xy = regs[id::VIEWPORT_XY as usize];
    let viewport = (f24(&regs, id::VIEWPORT_WIDTH), f24(&regs, id::VIEWPORT_HEIGHT), s10(xy) as f32, s10(xy >> 16) as f32);
    let depth_map = (f24(&regs, id::DEPTHMAP_SCALE), f24(&regs, id::DEPTHMAP_OFFSET));
    let cull = regs[id::FACECULLING_CONFIG as usize] & 3;
    let tev = tev::Config::from_regs(&regs);
    Some(DrawState { regs: Box::new(regs), fb, units, tex0_type, tex2_coords, lit, lighting, tev, scissor, unsupported, viewport, depth_map, cull })
}

/// Clip, project and cull one triangle; the pieces that survive go to `out`.
pub(crate) fn setup_triangle(pica: &mut Pica, state: &DrawState, tri: &[OutputVertex; 3], out: &mut Vec<Tri>) {
    for &what in &state.unsupported {
        pica.unsupported(what);
    }
    // Quaternions q and -q are the same rotation; interpolate along the shorter arc.
    let mut tri = *tri;
    if state.lit {
        let q = |v: &OutputVertex| [v.attr[sem::QUAT], v.attr[sem::QUAT + 1], v.attr[sem::QUAT + 2], v.attr[sem::QUAT + 3]];
        let q0 = q(&tri[0]);
        for v in &mut tri[1..] {
            if q(v).iter().zip(q0).map(|(a, b)| a * b).sum::<f32>() < 0.0 {
                v.attr[sem::QUAT..sem::QUAT + 4].iter_mut().for_each(|c| *c = -*c);
            }
        }
    }
    let poly = clip(&tri);
    if poly.len() < 3 {
        if pica.probe_clipped > 0 {
            pica.probe_clipped -= 1;
            let p: Vec<Vec4> = tri.iter().map(|v| v.pos()).collect();
            eprintln!(
                "pica clipped: pos {p:?} vs entry 0x{:X} outmask 0x{:X} outmap {:08X?} attrs fmt {:08X} {:08X} perm {:08X}",
                pica.vs.entry,
                pica.regs[id::VSH_OUTMAP_MASK as usize],
                &pica.regs[id::SH_OUTMAP_O0 as usize..id::SH_OUTMAP_O0 as usize + 7],
                pica.regs[id::ATTRIBBUFFERS_FORMAT_LOW as usize],
                pica.regs[id::ATTRIBBUFFERS_FORMAT_HIGH as usize],
                pica.regs[id::VSH_ATTRIBUTES_PERMUTATION_LOW as usize],
            );
        }
        pica.stats.dropped.clipped_triangles += 1;
        return;
    }
    let (sx, sy, cx, cy) = state.viewport;
    let (dscale, doffset) = state.depth_map;
    let project = |v: &OutputVertex| {
        let p = v.pos();
        let inv_w = 1.0 / p[3];
        Screen {
            x: (p[0] * inv_w + 1.0) * sx + cx,
            y: (p[1] * inv_w + 1.0) * sy + cy,
            z: p[2] * inv_w * dscale + doffset,
            inv_w,
            attr: v.attr.map(|a| a * inv_w),
        }
    };
    let first = project(&poly[0]);
    let mut screen = [first; CLIP_MAX];
    for (s, v) in screen.iter_mut().zip(poly.iter()).skip(1) {
        *s = project(v);
    }
    let screen = &screen[..poly.len()];

    // Face culling on the original triangle's winding (clipping keeps it).
    let area = edge(&screen[0], &screen[1], screen[2].x, screen[2].y);
    let cull = state.cull;
    if (cull == 1 && area > 0.0) || (cull == 2 && area < 0.0) || area == 0.0 {
        pica.stats.dropped.culled_triangles += 1;
        return;
    }
    let fb = &state.fb;
    for k in 1..screen.len() - 1 {
        let (mut a, mut b, c) = (screen[0], screen[k], screen[k + 1]);
        let mut area = edge(&a, &b, c.x, c.y);
        if area == 0.0 {
            continue;
        }
        if area < 0.0 {
            std::mem::swap(&mut a, &mut b);
            area = -area;
        }
        let min_x = a.x.min(b.x).min(c.x).floor().max(0.0) as u32;
        let max_x = (a.x.max(b.x).max(c.x).ceil() as i64).clamp(0, i64::from(fb.width)) as u32;
        let min_y = a.y.min(b.y).min(c.y).floor().max(0.0) as u32;
        let max_y = (a.y.max(b.y).max(c.y).ceil() as i64).clamp(0, i64::from(fb.height)) as u32;
        if min_x >= max_x || min_y >= max_y {
            continue;
        }
        out.push(Tri { v: [a, b, c], area, min_x, max_x, min_y, max_y });
    }
}

/// Shade the triangles `tris` (in order) where they cover the band's rows.
pub(crate) fn rasterize<'t>(state: &DrawState, luts: &crate::lighting::Luts, tris: impl Iterator<Item = &'t Tri>, band: &mut Band) -> FragCounts {
    let regs = &state.regs[..];
    let fb = &state.fb;
    let (scissor_mode, sx0, sy0, sx1, sy1) = state.scissor;
    let scissored = |x: u32, y: u32| {
        let inside = x >= sx0 && x <= sx1 && y >= sy0 && y <= sy1;
        match scissor_mode {
            3 => !inside,
            1 => inside,
            _ => false,
        }
    };
    let coords = [sem::TC0, sem::TC1, state.tex2_coords];
    let mut n = FragCounts::default();
    for t in tris {
        let [a, b, c] = &t.v;
        let area = t.area;
        let (y_lo, y_hi) = (t.min_y.max(band.y0), t.max_y.min(band.y1));
        // Top-left rule: an edge owns the pixels exactly on it only if it is a top or left
        // edge (in this counter-clockwise orientation).
        let owns = |p: &Screen, q: &Screen| (q.y < p.y) || (q.y == p.y && q.x > p.x);
        let (own_bc, own_ca, own_ab) = (owns(b, c), owns(c, a), owns(a, b));
        for y in y_lo..y_hi {
            for x in t.min_x..t.max_x {
                let (px, py) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = edge(b, c, px, py);
                let w1 = edge(c, a, px, py);
                let w2 = edge(a, b, px, py);
                let inside = |w: f32, own: bool| w > 0.0 || (w == 0.0 && own);
                if !(inside(w0, own_bc) && inside(w1, own_ca) && inside(w2, own_ab)) {
                    continue;
                }
                if scissored(x, y) {
                    n.scissor += 1;
                    continue;
                }
                let (l0, l1, l2) = (w0 / area, w1 / area, w2 / area);
                let inv_w = l0 * a.inv_w + l1 * b.inv_w + l2 * c.inv_w;
                let attr = |i: usize| (l0 * a.attr[i] + l1 * b.attr[i] + l2 * c.attr[i]) / inv_w;
                let depth = l0 * a.z + l1 * b.z + l2 * c.z;
                let to8 = |v: f32| (v.abs().min(1.0) * 255.0 + 0.5) as u8;
                let primary = [to8(attr(sem::COLOR)), to8(attr(sem::COLOR + 1)), to8(attr(sem::COLOR + 2)), to8(attr(sem::COLOR + 3))];
                let mut textures = [[0u8; 4]; 4];
                for (k, unit) in state.units.iter().enumerate() {
                    if let Some((u, tex)) = unit {
                        let (mut s, mut tt) = (attr(coords[k]), attr(coords[k] + 1));
                        if k == 0 && state.tex0_type == 3 {
                            let q = attr(sem::TC0_W);
                            if q != 0.0 {
                                s /= q;
                                tt /= q;
                            }
                        }
                        textures[k] = texture::sample(u, tex, s, tt);
                    }
                }
                let (frag_primary, frag_secondary) = match &state.lighting {
                    Some(l) => {
                        let quat = [attr(sem::QUAT), attr(sem::QUAT + 1), attr(sem::QUAT + 2), attr(sem::QUAT + 3)];
                        let view = [attr(sem::VIEW), attr(sem::VIEW + 1), attr(sem::VIEW + 2)];
                        l.shade(luts, quat, view, textures[l.bump_unit])
                    }
                    None => ([0; 4], [0; 4]),
                };
                let color = tev::run_config(&state.tev, &Inputs { primary, frag_primary, frag_secondary, textures });
                match write_fragment(regs, fb, band, x, y, depth, color) {
                    Fate::Written => n.written += 1,
                    Fate::AlphaTest => n.alpha_test += 1,
                    Fate::StencilTest => n.stencil_test += 1,
                    Fate::DepthTest => n.depth_test += 1,
                    Fate::Masked => n.masked += 1,
                }
            }
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vtx(x: f32, y: f32) -> OutputVertex {
        let mut v = OutputVertex::default();
        v.attr[0] = x;
        v.attr[1] = y;
        v.attr[2] = -0.5;
        v
    }

    /// The clipper before its fast paths and stack arrays, kept to check them.
    fn clip_reference(tri: &[OutputVertex; 3]) -> Vec<OutputVertex> {
        let mut poly: Vec<OutputVertex> = tri.to_vec();
        for plane in CLIP_PLANES {
            if poly.is_empty() {
                break;
            }
            if poly.iter().all(|v| plane(&v.pos()) >= 0.0) {
                continue;
            }
            let mut next = Vec::with_capacity(poly.len() + 2);
            for i in 0..poly.len() {
                let (a, b) = (&poly[i], &poly[(i + 1) % poly.len()]);
                let (da, db) = (plane(&a.pos()), plane(&b.pos()));
                if da >= 0.0 {
                    next.push(*a);
                }
                if (da >= 0.0) != (db >= 0.0) {
                    next.push(a.lerp(b, da / (da - db)));
                }
            }
            poly = next;
        }
        poly
    }

    #[test]
    fn clip_fast_paths_match_the_reference_bit_for_bit() {
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut rnd = |scale: f32| {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            ((seed >> 40) as f32 / (1u64 << 24) as f32 * 2.0 - 1.0) * scale
        };
        for n in 0..1_000_000 {
            let scale = [0.5, 1.5, 4.0, 40.0][n % 4];
            let tri: [OutputVertex; 3] = std::array::from_fn(|_| {
                let mut v = OutputVertex::default();
                for a in v.attr.iter_mut() {
                    *a = rnd(scale);
                }
                v.attr[3] = rnd(scale).abs() + if n % 3 == 0 { 0.0 } else { 0.25 };
                v
            });
            let (got, want) = (clip(&tri), clip_reference(&tri));
            assert_eq!(got.len(), want.len(), "triangle {n}");
            for (g, w) in got.iter().zip(&want) {
                assert!(g.attr.iter().zip(&w.attr).all(|(a, b)| a.to_bits() == b.to_bits()), "triangle {n}");
            }
        }
    }

    #[test]
    fn clip_keeps_inside_triangle_and_cuts_outside_one() {
        let inside = clip(&[vtx(0.0, 0.0), vtx(0.5, 0.0), vtx(0.0, 0.5)]);
        assert_eq!(inside.len(), 3);
        let crossing = clip(&[vtx(0.0, 0.0), vtx(2.0, 0.0), vtx(0.0, 0.5)]);
        assert_eq!(crossing.len(), 4);
        assert!(crossing.iter().all(|v| v.attr[0] <= 1.0 + 1e-6));
    }

    #[test]
    fn strip_alternates_winding() {
        let mut asm = PrimitiveAssembler::default();
        let vs: Vec<_> = (0..4).map(|i| vtx(i as f32, 0.0)).collect();
        assert!(asm.push(vs[0], PrimitiveMode::Strip).is_none());
        assert!(asm.push(vs[1], PrimitiveMode::Strip).is_none());
        let t0 = asm.push(vs[2], PrimitiveMode::Strip).unwrap();
        let t1 = asm.push(vs[3], PrimitiveMode::Strip).unwrap();
        assert_eq!([t0[0].attr[0], t0[1].attr[0], t0[2].attr[0]], [0.0, 1.0, 2.0]);
        assert_eq!([t1[0].attr[0], t1[1].attr[0], t1[2].attr[0]], [2.0, 1.0, 3.0]);
    }
}
