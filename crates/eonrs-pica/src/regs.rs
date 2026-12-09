//! PICA200 internal register ids and the field accessors the renderer uses.
//!
//! Register ids index `Pica::regs` (the register at `0x1EF01000 + 4 * id`). Field layouts
//! follow GBATEK's GPU register pages; the x/y naming is the GPU's own (a 3DS screen's
//! framebuffer is 240 pixels wide and 400 or 320 tall, rotated on the way to the LCD).

use crate::float24::f24_to_f32;

pub const COUNT: usize = 0x300;

pub mod id {
    pub const FINALIZE: u32 = 0x010;
    pub const FACECULLING_CONFIG: u32 = 0x040;
    pub const VIEWPORT_WIDTH: u32 = 0x041;
    pub const VIEWPORT_HEIGHT: u32 = 0x043;
    pub const DEPTHMAP_SCALE: u32 = 0x04D;
    pub const DEPTHMAP_OFFSET: u32 = 0x04E;
    pub const SH_OUTMAP_TOTAL: u32 = 0x04F;
    pub const SH_OUTMAP_O0: u32 = 0x050;
    pub const SCISSORTEST_MODE: u32 = 0x065;
    pub const SCISSORTEST_POS1: u32 = 0x066;
    pub const SCISSORTEST_POS2: u32 = 0x067;
    pub const VIEWPORT_XY: u32 = 0x068;
    pub const DEPTHMAP_ENABLE: u32 = 0x06D;
    pub const TEXUNIT_CONFIG: u32 = 0x080;
    pub const TEXUNIT0_BORDER_COLOR: u32 = 0x081;
    pub const TEXUNIT1_BORDER_COLOR: u32 = 0x091;
    pub const TEXUNIT2_BORDER_COLOR: u32 = 0x099;
    pub const LIGHTING_ENABLE: u32 = 0x08F;
    pub const PROCTEX_CONFIG: u32 = 0x0A8;
    pub const TEXENV_UPDATE_BUFFER: u32 = 0x0E0;
    pub const TEXENV_BUFFER_COLOR: u32 = 0x0FD;
    pub const COLOR_OPERATION: u32 = 0x100;
    pub const BLEND_FUNC: u32 = 0x101;
    pub const LOGIC_OP: u32 = 0x102;
    pub const BLEND_COLOR: u32 = 0x103;
    pub const ALPHA_TEST: u32 = 0x104;
    pub const STENCIL_TEST: u32 = 0x105;
    pub const STENCIL_OP: u32 = 0x106;
    pub const DEPTH_COLOR_MASK: u32 = 0x107;
    pub const RENDERBUFFER_INVALIDATE: u32 = 0x110;
    pub const RENDERBUFFER_FLUSH: u32 = 0x111;
    pub const COLORBUFFER_READ: u32 = 0x112;
    pub const COLORBUFFER_WRITE: u32 = 0x113;
    pub const DEPTHBUFFER_READ: u32 = 0x114;
    pub const DEPTHBUFFER_WRITE: u32 = 0x115;
    pub const DEPTHBUFFER_FORMAT: u32 = 0x116;
    pub const COLORBUFFER_FORMAT: u32 = 0x117;
    pub const RENDERBUFFER_BLOCK32: u32 = 0x11B;
    pub const DEPTHBUFFER_LOC: u32 = 0x11C;
    pub const COLORBUFFER_LOC: u32 = 0x11D;
    pub const FRAMEBUFFER_DIM: u32 = 0x11E;
    pub const ATTRIBBUFFERS_LOC: u32 = 0x200;
    pub const ATTRIBBUFFERS_FORMAT_LOW: u32 = 0x201;
    pub const ATTRIBBUFFERS_FORMAT_HIGH: u32 = 0x202;
    pub const ATTRIBBUFFER0_OFFSET: u32 = 0x203;
    pub const INDEXBUFFER_CONFIG: u32 = 0x227;
    pub const NUMVERTICES: u32 = 0x228;
    pub const GEOSTAGE_CONFIG: u32 = 0x229;
    pub const VERTEX_OFFSET: u32 = 0x22A;
    pub const DRAWARRAYS: u32 = 0x22E;
    pub const DRAWELEMENTS: u32 = 0x22F;
    pub const FIXEDATTRIB_INDEX: u32 = 0x232;
    pub const FIXEDATTRIB_DATA0: u32 = 0x233;
    pub const FIXEDATTRIB_DATA2: u32 = 0x235;
    pub const VSH_NUM_ATTR: u32 = 0x242;
    pub const PRIMITIVE_CONFIG: u32 = 0x25E;
    pub const RESTART_PRIMITIVE: u32 = 0x25F;
    pub const VSH_BOOLUNIFORM: u32 = 0x2B0;
    pub const VSH_INTUNIFORM_I0: u32 = 0x2B1;
    pub const VSH_INTUNIFORM_I3: u32 = 0x2B4;
    pub const VSH_ENTRYPOINT: u32 = 0x2BA;
    pub const VSH_ATTRIBUTES_PERMUTATION_LOW: u32 = 0x2BB;
    pub const VSH_ATTRIBUTES_PERMUTATION_HIGH: u32 = 0x2BC;
    pub const VSH_OUTMAP_MASK: u32 = 0x2BD;
    pub const VSH_FLOATUNIFORM_INDEX: u32 = 0x2C0;
    pub const VSH_FLOATUNIFORM_DATA0: u32 = 0x2C1;
    pub const VSH_FLOATUNIFORM_DATA7: u32 = 0x2C8;
    pub const VSH_CODETRANSFER_INDEX: u32 = 0x2CB;
    pub const VSH_CODETRANSFER_DATA0: u32 = 0x2CC;
    pub const VSH_CODETRANSFER_DATA7: u32 = 0x2D3;
    pub const VSH_OPDESCS_INDEX: u32 = 0x2D5;
    pub const VSH_OPDESCS_DATA0: u32 = 0x2D6;
    pub const VSH_OPDESCS_DATA7: u32 = 0x2DD;

    /// TEV stage `i` (0-5): SOURCE, then OPERAND, COMBINER, COLOR, SCALE at +1..+4.
    pub const fn texenv(stage: usize) -> u32 {
        [0x0C0, 0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8][stage]
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrimitiveMode {
    Triangles,
    Strip,
    Fan,
    Geometry,
}

pub fn primitive_mode(regs: &[u32]) -> PrimitiveMode {
    match (regs[id::PRIMITIVE_CONFIG as usize] >> 8) & 3 {
        0 => PrimitiveMode::Triangles,
        1 => PrimitiveMode::Strip,
        2 => PrimitiveMode::Fan,
        _ => PrimitiveMode::Geometry,
    }
}

pub fn geometry_shader_enabled(regs: &[u32]) -> bool {
    regs[id::GEOSTAGE_CONFIG as usize] & 3 == 2
}

/// The vertex shader input register (v0-v15) that attribute `attr` is loaded into.
pub fn input_register(regs: &[u32], attr: usize) -> usize {
    let word = if attr < 8 { regs[id::VSH_ATTRIBUTES_PERMUTATION_LOW as usize] } else { regs[id::VSH_ATTRIBUTES_PERMUTATION_HIGH as usize] };
    ((word >> (4 * (attr % 8))) & 0xF) as usize
}

pub fn f24(regs: &[u32], reg: u32) -> f32 {
    f24_to_f32(regs[reg as usize] & 0xFF_FFFF)
}

/// A 10-bit signed field.
pub fn s10(v: u32) -> i32 {
    ((v & 0x3FF) as i32) << 22 >> 22
}

/// Colour buffer and depth buffer placement and size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FramebufferConfig {
    pub color_addr: u32,
    pub depth_addr: u32,
    pub width: u32,
    pub height: u32,
    pub color_format: u32,
    pub depth_format: u32,
    pub block32: bool,
}

impl FramebufferConfig {
    pub fn from_regs(regs: &[u32]) -> Self {
        let dim = regs[id::FRAMEBUFFER_DIM as usize];
        Self {
            color_addr: (regs[id::COLORBUFFER_LOC as usize] & 0x0FFF_FFFF) * 8,
            depth_addr: (regs[id::DEPTHBUFFER_LOC as usize] & 0x0FFF_FFFF) * 8,
            width: dim & 0x7FF,
            height: ((dim >> 12) & 0x3FF) + 1,
            color_format: (regs[id::COLORBUFFER_FORMAT as usize] >> 16) & 7,
            depth_format: regs[id::DEPTHBUFFER_FORMAT as usize] & 3,
            block32: regs[id::RENDERBUFFER_BLOCK32 as usize] & 1 != 0,
        }
    }
}
