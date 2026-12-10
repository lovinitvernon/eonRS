//! PICA batch state to GPU pipeline state and vertices. No GPU needed.
//!
//! Register meanings as `eonrs_pica::fragment` implements them (GBATEK "3DS GPU Internal
//! Registers - Framebuffer registers").

use eonrs_pica::raster::BatchVertex;
use eonrs_pica::regs::id;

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

/// Depth (and alpha) test functions 0-7.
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
}

/// Everything that selects a GPU pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PipelineKey {
    /// `(colour, alpha)` blending; `None` = logic op mode (drawn as a plain copy).
    pub blend: Option<(BlendPart, BlendPart)>,
    pub depth_compare: Compare,
    pub depth_write: bool,
    /// Colour channels written, bits R, G, B, A = 0-3.
    pub color_mask: u8,
}

/// What TEV stage 0 computes, for the combiner setups translated so far.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Combine {
    /// The vertex (primary) colour.
    Primary,
    /// Texture 0.
    Texture,
    /// Vertex colour times texture 0.
    Modulate,
}

/// Per-batch values the fragment shader reads.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Uniforms {
    pub alpha_test: Compare,
    /// Alpha reference in [0, 1].
    pub alpha_ref: f32,
    pub combine: Combine,
    pub blend_color: [f32; 4],
}

/// Features a batch uses that this renderer does not translate yet.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Unsupported(pub Vec<&'static str>);

/// Pipeline state, uniforms and what is missing, from a batch's registers.
pub fn state(regs: &[u32]) -> (PipelineKey, Uniforms, Unsupported) {
    let r = |i: u32| regs[i as usize];
    let mut missing = Vec::new();
    let blend = if r(id::COLOR_OPERATION) >> 8 & 1 != 0 {
        let f = r(id::BLEND_FUNC);
        let eq = |e: u32| [Equation::Add, Equation::Subtract, Equation::ReverseSubtract, Equation::Min, Equation::Max][(e & 7).min(4) as usize];
        let rgb = BlendPart { equation: eq(f), src: Factor::from_bits((f >> 16) & 0xF), dst: Factor::from_bits((f >> 20) & 0xF) };
        let alpha = BlendPart { equation: eq(f >> 8), src: Factor::from_bits((f >> 24) & 0xF), dst: Factor::from_bits((f >> 28) & 0xF) };
        Some((rgb, alpha))
    } else {
        if r(id::LOGIC_OP) & 0xF != 3 {
            missing.push("logic op other than copy");
        }
        None
    };
    let dcm = r(id::DEPTH_COLOR_MASK);
    let depth_read = r(id::DEPTHBUFFER_READ) & 2 != 0;
    let depth_compare = if dcm & 1 != 0 && depth_read { Compare::from_bits(dcm >> 4) } else { Compare::Always };
    let depth_write = r(id::DEPTHBUFFER_WRITE) & 2 != 0 && dcm >> 12 & 1 != 0;
    let color_mask = if r(id::COLORBUFFER_WRITE) & 0xF == 0 { 0 } else { ((dcm >> 8) & 0xF) as u8 };
    if r(id::STENCIL_TEST) & 1 != 0 {
        missing.push("stencil test");
    }
    if r(id::LIGHTING_ENABLE) & 1 != 0 {
        missing.push("fragment lighting");
    }
    let combine = combine(regs).unwrap_or_else(|| {
        missing.push("TEV beyond vertex colour x texture 0");
        Combine::Primary
    });
    let tex = r(id::TEXUNIT_CONFIG);
    if tex & 0b110 != 0 {
        missing.push("texture units 1-2");
    }
    let alpha = r(id::ALPHA_TEST);
    let alpha_test = if alpha & 1 != 0 { Compare::from_bits(alpha >> 4) } else { Compare::Always };
    let uniforms = Uniforms {
        alpha_test,
        alpha_ref: ((alpha >> 8) & 0xFF) as f32 / 255.0,
        combine: if tex & 1 == 0 && combine != Combine::Primary { Combine::Primary } else { combine },
        blend_color: r(id::BLEND_COLOR).to_le_bytes().map(|b| f32::from(b) / 255.0),
    };
    (PipelineKey { blend, depth_compare, depth_write, color_mask }, uniforms, Unsupported(missing))
}

/// What stage 0 computes when it takes the primary colour and/or texture 0 (replace or
/// modulate, plain operands, no scaling) and stages 1-5 pass the previous result on: the
/// combiner setups this renderer draws exactly. `None` for anything else.
fn combine(regs: &[u32]) -> Option<Combine> {
    let stage = |i: usize| {
        let b = id::texenv(i) as usize;
        (regs[b], regs[b + 1], regs[b + 2], regs[b + 4])
    };
    let passes = (1..6).all(|i| {
        let (src, op, comb, scale) = stage(i);
        src & 0xF == 0xF && (src >> 16) & 0xF == 0xF && op == 0 && comb == 0 && scale == 0
    });
    let (src, op, comb, scale) = stage(0);
    if !passes || op != 0 || scale != 0 {
        return None;
    }
    let (rgb_src, a_src) = (src & 0xFFF, (src >> 16) & 0xFFF);
    match (comb & 0xF, (comb >> 16) & 0xF) {
        (0, 0) if rgb_src & 0xF == a_src & 0xF => match rgb_src & 0xF {
            0 => Some(Combine::Primary),
            3 => Some(Combine::Texture),
            _ => None,
        },
        (1, 1) if matches!(rgb_src & 0xFF, 0x30 | 0x03) && matches!(a_src & 0xFF, 0x30 | 0x03) => Some(Combine::Modulate),
        _ => None,
    }
}

/// A vertex in clip space for the GPU: `(x, y, z, 1) * w`, so the GPU's divide by w
/// gives back the window position and interpolates attributes perspective-correctly.
#[derive(Debug, Clone, Copy, PartialEq)]
#[repr(C)]
pub struct GpuVertex {
    pub position: [f32; 4],
    pub color: [f32; 4],
    /// Texture 0 coordinates with t flipped (GPU textures store the top row first, which
    /// is t = 1 in PICA terms).
    pub uv: [f32; 2],
}

/// Window-space batch vertices to clip space for a `width` x `height` target. Window y
/// grows upwards like clip-space y, and the target's first stored row is the top one,
/// as the GPU's.
pub fn vertices(batch: &[BatchVertex], width: u32, height: u32) -> Vec<GpuVertex> {
    batch
        .iter()
        .map(|v| {
            let w = 1.0 / v.inv_w;
            let ndc = [v.x / width as f32 * 2.0 - 1.0, v.y / height as f32 * 2.0 - 1.0, v.z.clamp(0.0, 1.0)];
            GpuVertex {
                position: [ndc[0] * w, ndc[1] * w, ndc[2] * w, w],
                color: v.color.map(|c| c.abs().min(1.0)),
                uv: [v.tc0[0], 1.0 - v.tc0[1]],
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn alpha_blending_and_depth_less_translate() {
        let mut regs = vec![0u32; eonrs_pica::regs::COUNT];
        regs[id::COLOR_OPERATION as usize] = 1 << 8;
        regs[id::BLEND_FUNC as usize] = (6 << 16) | (7 << 20) | (1 << 24) | (0 << 28);
        regs[id::DEPTH_COLOR_MASK as usize] = 1 | (4 << 4) | (0xF << 8) | (1 << 12);
        regs[id::DEPTHBUFFER_READ as usize] = 2;
        regs[id::DEPTHBUFFER_WRITE as usize] = 2;
        regs[id::COLORBUFFER_WRITE as usize] = 0xF;
        for i in 1..6 {
            regs[id::texenv(i) as usize] = 0x000F_000F;
        }
        let (key, u, missing) = state(&regs);
        let (rgb, alpha) = key.blend.unwrap();
        assert_eq!((rgb.src, rgb.dst, rgb.equation), (Factor::SrcAlpha, Factor::OneMinusSrcAlpha, Equation::Add));
        assert_eq!((alpha.src, alpha.dst), (Factor::One, Factor::Zero));
        assert_eq!((key.depth_compare, key.depth_write, key.color_mask), (Compare::Less, true, 0xF));
        assert_eq!((u.alpha_test, u.combine), (Compare::Always, Combine::Primary));
        assert!(missing.0.is_empty(), "{missing:?}");
        regs[id::TEXUNIT_CONFIG as usize] = 1;
        regs[id::texenv(0) as usize] = 0x0030_0030; // sources: primary, texture 0
        regs[id::texenv(0) as usize + 2] = 1 | (1 << 16);
        assert_eq!(state(&regs).1.combine, Combine::Modulate);
        regs[id::LIGHTING_ENABLE as usize] = 1;
        regs[id::texenv(2) as usize] = 0x0003_0003;
        assert_eq!(state(&regs).2 .0, vec!["fragment lighting", "TEV beyond vertex colour x texture 0"]);
    }

    #[test]
    fn window_corners_map_to_clip_space_corners() {
        let v = |x, y, inv_w| BatchVertex { x, y, z: 0.5, inv_w, color: [1.0; 4], tc0: [0.25, 0.0] };
        let out = vertices(&[v(0.0, 0.0, 1.0), v(400.0, 240.0, 0.5)], 400, 240);
        assert_eq!(out[0].position, [-1.0, -1.0, 0.5, 1.0]);
        assert_eq!(out[1].position, [2.0, 2.0, 1.0, 2.0], "times w = 2");
        assert_eq!(out[0].uv, [0.25, 1.0]);
    }
}
