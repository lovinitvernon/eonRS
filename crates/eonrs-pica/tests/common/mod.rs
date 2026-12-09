//! Helpers shared by the end-to-end tests: guest RAM, float24 packing and a command list
//! builder.
#![allow(dead_code)]

use eonrs_pica::GpuMem;

pub struct Ram(pub Vec<u8>);
impl GpuMem for Ram {
    fn read(&mut self, paddr: u32, out: &mut [u8]) -> bool {
        let a = paddr as usize;
        self.0.get(a..a + out.len()).map(|s| out.copy_from_slice(s)).is_some()
    }
    fn write(&mut self, paddr: u32, data: &[u8]) -> bool {
        let a = paddr as usize;
        self.0.get_mut(a..a + data.len()).map(|s| s.copy_from_slice(data)).is_some()
    }
}

pub fn f24(v: f32) -> u32 {
    if v == 0.0 {
        return 0;
    }
    let b = v.to_bits();
    ((b >> 31) << 23) | (((((b >> 23) & 0xFF) as i32 - 64) as u32 & 0x7F) << 16) | ((b >> 7) & 0xFFFF)
}

/// Three float24 words for (x, y, z, w), as FIXEDATTRIB_DATA and float uniform uploads take them.
pub fn vec4_words(v: [f32; 4]) -> [u32; 3] {
    let [x, y, z, w] = v.map(f24);
    [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x]
}

/// Operand descriptor: xyzw write mask, identity swizzles.
pub const IDENT: u32 = 0xF | (0x1B << 5) | (0x1B << 14) | (0x1B << 23);

/// Format-1 instruction: `opcode dest, src1, src2` with descriptor 0.
pub fn op1(opcode: u32, dest: u32, src1: u32, src2: u32) -> u32 {
    (opcode << 26) | (dest << 21) | (src1 << 12) | (src2 << 7)
}
pub fn mov(dest: u32, src: u32) -> u32 {
    op1(0x13, dest, src, 0)
}
pub const END: u32 = 0x22 << 26;
pub const EMIT: u32 = 0x2A << 26;
pub fn setemit(vertex: u32, prim: bool, winding: bool) -> u32 {
    (0x2B << 26) | (vertex << 24) | (u32::from(prim) << 23) | (u32::from(winding) << 22)
}

pub struct List(pub Vec<u32>);
impl List {
    pub fn new() -> Self {
        Self(Vec::new())
    }
    pub fn write(&mut self, reg: u32, value: u32) {
        self.0.extend([value, 0x000F_0000 | reg]);
    }
    /// Upload `code` with descriptor 0 = [`IDENT`] to the shader block at `base`
    /// (0x280 geometry, 0x2B0 vertex).
    pub fn shader(&mut self, base: u32, code: &[u32]) {
        self.write(base + 0x25, 0);
        self.write(base + 0x26, IDENT);
        self.write(base + 0x1B, 0);
        for &w in code {
            self.write(base + 0x1C, w);
        }
        self.write(base + 0x0A, 0x7FFF_0000);
    }
    /// Float uniform `index` of the shader block at `base`.
    pub fn uniform(&mut self, base: u32, index: u32, v: [f32; 4]) {
        self.write(base + 0x10, index);
        for w in vec4_words(v) {
            self.write(base + 0x11, w);
        }
    }
    /// A 16x16 RGBA8 colour buffer at `fb` with a viewport covering it, blending off
    /// (src * 1 + dst * 0) and TEV stage 0 passing the primary colour.
    pub fn target(&mut self, fb: u32) {
        self.write(0x11D, fb / 8);
        self.write(0x117, 2);
        self.write(0x11E, 16 | ((16 - 1) << 12));
        self.write(0x041, f24(8.0));
        self.write(0x043, f24(8.0));
        self.write(0x113, 0xF);
        self.write(0x107, 0xF << 8);
        self.write(0x100, 1 << 8);
        self.write(0x101, (1 << 16) | (1 << 24));
        self.write(0x0C0, 0);
        for r in [0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8] {
            self.write(r, 0x000F_000F);
        }
    }
    /// Output semantics: o0 position, o1 colour (two output map registers).
    pub fn pos_color_outmap(&mut self) {
        self.write(0x04F, 2);
        self.write(0x050, 0x0302_0100);
        self.write(0x051, 0x0B0A_0908);
    }
    /// One immediate-mode attribute (FIXEDATTRIB_DATA after FIXEDATTRIB_INDEX = 0xF).
    pub fn immediate(&mut self, v: [f32; 4]) {
        for w in vec4_words(v) {
            self.write(0x233, w);
        }
    }
    /// Pad with a harmless write (an unused register) to a 16-byte multiple, as command
    /// buffer sizes require.
    pub fn pad16(&mut self) {
        while self.0.len() % 4 != 0 {
            self.write(0x2FF, 0);
        }
    }
    /// Little-endian bytes of the list, to place in guest RAM.
    pub fn bytes(&self) -> Vec<u8> {
        self.0.iter().flat_map(|w| w.to_le_bytes()).collect()
    }
    /// Point command buffer `n` at `addr` (16-byte aligned) holding `len` bytes, then jump.
    pub fn jump(&mut self, n: u32, addr: u32, len: usize) {
        self.write(0x238 + n, len as u32 / 8);
        self.write(0x23A + n, addr / 8);
        self.write(0x23C + n, 1);
    }
    pub fn finish(&mut self) {
        self.write(0x010, 0x1234_5678);
    }
}

/// Pixel (x, y) of a 16x16 RGBA8 buffer at `fb`, as [R, G, B, A]. Rows are stored
/// top-down (row 15 - y), pixels as A, B, G, R, in 8x8 Morton tiles.
pub fn pixel(ram: &Ram, fb: u32, x: u32, y: u32) -> [u8; 4] {
    let y = 15 - y;
    let m = eonrs_pica::texture::morton(x & 7, y & 7);
    let off = (fb + ((y & !7) * 16 + (x & !7) * 8 + m) * 4) as usize;
    [ram.0[off + 3], ram.0[off + 2], ram.0[off + 1], ram.0[off]]
}
