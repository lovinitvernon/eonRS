//! End to end: a command list uploads a pass-through vertex shader, configures a 16x16
//! RGBA8 colour buffer and draws one immediate-mode triangle in a flat colour.

use eonrs_pica::{GpuMem, Pica};

struct Ram(Vec<u8>);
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

fn f24(v: f32) -> u32 {
    if v == 0.0 {
        return 0;
    }
    let b = v.to_bits();
    ((b >> 31) << 23) | (((((b >> 23) & 0xFF) as i32 - 64) as u32 & 0x7F) << 16) | ((b >> 7) & 0xFFFF)
}

/// Three FIXEDATTRIB_DATA words for (x, y, z, w).
fn vec4_words(v: [f32; 4]) -> [u32; 3] {
    let [x, y, z, w] = v.map(f24);
    [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x]
}

struct List(Vec<u32>);
impl List {
    fn write(&mut self, reg: u32, value: u32) {
        self.0.extend([value, 0x000F_0000 | reg]);
    }
}

#[test]
fn immediate_triangle_fills_its_pixels() {
    const FB: u32 = 0x1000;
    let mut ram = Ram(vec![0u8; 0x2000]);
    let mut l = List(Vec::new());
    // Shader: mov o0, v0; mov o1, v1; end. Descriptor 0: xyzw mask, identity swizzle.
    l.write(0x2D5, 0);
    l.write(0x2D6, 0xF | (0x1B << 5) | (0x1B << 14) | (0x1B << 23));
    l.write(0x2CB, 0);
    l.write(0x2CC, (0x13 << 26) | (0x00 << 21) | (0x00 << 12));
    l.write(0x2CC, (0x13 << 26) | (0x01 << 21) | (0x01 << 12));
    l.write(0x2CC, 0x22 << 26);
    l.write(0x2BA, 0x7FFF_0000);
    l.write(0x2BD, 0b11); // o0, o1 enabled
    l.write(0x04F, 2);
    l.write(0x050, 0x0302_0100); // position
    l.write(0x051, 0x0B0A_0908); // colour
    l.write(0x2BB, 0x10); // attribute 0 -> v0, 1 -> v1
    l.write(0x242, 1); // two input attributes
    // 16x16 RGBA8 at FB, viewport covering it.
    l.write(0x11D, FB / 8);
    l.write(0x117, 2);
    l.write(0x11E, 16 | ((16 - 1) << 12));
    l.write(0x041, f24(8.0));
    l.write(0x043, f24(8.0));
    l.write(0x113, 0xF);
    l.write(0x107, 0xF << 8);
    l.write(0x100, 1 << 8);
    l.write(0x101, (1 << 16) | (1 << 24)); // src * 1 + dst * 0
    // TEV stage 0: replace with the primary colour; later stages pass "previous".
    l.write(0x0C0, 0);
    for r in [0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8] {
        l.write(r, 0x000F_000F);
    }
    // Triangle covering the lower-left half, colour (1, 0.5, 0, 1).
    l.write(0x25E, 0);
    l.write(0x232, 0xF);
    for p in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]] {
        for w in vec4_words([p[0], p[1], -0.5, 1.0]) {
            l.write(0x233, w);
        }
        for w in vec4_words([1.0, 0.5, 0.0, 1.0]) {
            l.write(0x233, w);
        }
    }
    l.write(0x010, 0x1234_5678);

    let mut pica = Pica::new();
    pica.run_command_list(&l.0, &mut ram);
    assert_eq!(pica.stats.triangles, 1, "{:?}", pica.stats);
    // Window pixel (1, 1) is inside. Rows are stored top-down (row 15 - y), pixels as
    // A, B, G, R.
    let px = |x: u32, y: u32| {
        let y = 15 - y;
        let m = eonrs_pica::texture::morton(x & 7, y & 7);
        let off = (FB + ((y & !7) * 16 + (x & !7) * 8 + m) * 4) as usize;
        [ram.0[off + 3], ram.0[off + 2], ram.0[off + 1], ram.0[off]]
    };
    assert_eq!(px(1, 1), [255, 128, 0, 255]);
    assert_eq!(px(14, 14), [0, 0, 0, 0]);
    assert!(pica.stats.fragments > 100 && pica.stats.fragments < 156, "{}", pica.stats.fragments);
}
