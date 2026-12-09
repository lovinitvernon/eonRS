//! End to end: a command list uploads a pass-through vertex shader, configures a 16x16
//! RGBA8 colour buffer and draws one immediate-mode triangle in a flat colour.

mod common;

use common::{f24, vec4_words, List, Ram};
use eonrs_pica::Pica;

#[test]
fn immediate_triangle_fills_its_pixels() {
    const FB: u32 = 0x1000;
    let mut ram = Ram(vec![0u8; 0x2000]);
    let mut l = List::new();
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

#[test]
fn command_buffer_jumps_run_the_target_and_leave_the_caller() {
    const FB: u32 = 0x1000;
    const SUB: u32 = 0x1800;
    const TAIL: u32 = 0x1C00;
    let mut ram = Ram(vec![0u8; 0x2000]);
    // Tail: mark a register, finalize.
    let mut tail = List::new();
    tail.write(0x1C0, 0xABCD);
    tail.finish();
    tail.pad16();
    // Sub-buffer: the immediate triangle, then jump to the tail through buffer 1.
    let mut sub = List::new();
    sub.write(0x25E, 0);
    sub.write(0x232, 0xF);
    for p in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]] {
        sub.immediate([p[0], p[1], -0.5, 1.0]);
        sub.immediate([1.0, 0.5, 0.0, 1.0]);
    }
    sub.jump(1, TAIL, tail.0.len() * 4);
    sub.pad16();
    let mut main = List::new();
    main.shader(0x2B0, &[common::mov(0, 0), common::mov(1, 1), common::END]);
    main.write(0x2BD, 0b11);
    main.pos_color_outmap();
    main.write(0x2BB, 0x10);
    main.write(0x242, 1);
    main.target(FB);
    main.jump(0, SUB, sub.0.len() * 4);
    main.write(0x1C1, 0x1234); // after the jump: never runs
    main.finish();
    ram.0[SUB as usize..SUB as usize + sub.0.len() * 4].copy_from_slice(&sub.bytes());
    ram.0[TAIL as usize..TAIL as usize + tail.0.len() * 4].copy_from_slice(&tail.bytes());

    let mut pica = Pica::new();
    pica.run_command_list(&main.0, &mut ram);
    assert!(pica.stats.unsupported.is_empty(), "{:?}", pica.stats.unsupported);
    assert_eq!((pica.stats.cmdbuf_jumps, pica.stats.triangles), (2, 1));
    assert_eq!(pica.regs[0x1C0], 0xABCD);
    assert_eq!(pica.regs[0x1C1], 0);
    assert_eq!(common::pixel(&ram, FB, 1, 1), [255, 128, 0, 255]);
}

#[test]
fn a_texture_read_sees_what_an_earlier_draw_rendered_into_it() {
    const A: u32 = 0x1000;
    const B: u32 = 0x1400;
    let mut ram = Ram(vec![0u8; 0x2000]);
    let mut l = List::new();
    l.shader(0x2B0, &[common::mov(0, 0), common::mov(1, 1), common::END]);
    l.write(0x2BD, 0b11);
    l.write(0x2BB, 0x10);
    l.write(0x242, 1);
    // Full-screen triangle into B, textured with A (16x16 RGBA8, nearest, clamp):
    // o1 = texture coordinate 0; TEV stage 0 replaces with texture 0.
    let textured_pass = |l: &mut List| {
        l.target(B);
        l.write(0x04F, 2);
        l.write(0x050, 0x0302_0100);
        l.write(0x051, 0x1F1F_0D0C);
        l.write(0x080, 1);
        l.write(0x082, (16 << 16) | 16);
        l.write(0x083, 0);
        l.write(0x085, A / 8);
        l.write(0x08E, 0);
        l.write(0x0C0, 3 | (3 << 16));
        l.write(0x0C2, 0);
        l.write(0x25E, 0);
        l.write(0x232, 0xF);
        for (p, uv) in [([-1.0, -1.0], [0.0, 0.0]), ([3.0, -1.0], [2.0, 0.0]), ([-1.0, 3.0], [0.0, 2.0])] {
            l.immediate([p[0], p[1], -0.5, 1.0]);
            l.immediate([uv[0], uv[1], 0.0, 0.0]);
        }
    };
    // 1: sample A while it is still empty (the renderer caches its decode).
    textured_pass(&mut l);
    // 2: render the orange triangle into A, no flush.
    l.target(A);
    l.pos_color_outmap();
    l.write(0x080, 0);
    l.write(0x25E, 0);
    l.write(0x232, 0xF);
    for p in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]] {
        l.immediate([p[0], p[1], -0.5, 1.0]);
        l.immediate([1.0, 0.5, 0.0, 1.0]);
    }
    // 3: sample A again: it must show the triangle.
    textured_pass(&mut l);
    l.finish();

    let mut pica = Pica::new();
    pica.run_command_list(&l.0, &mut ram);
    assert!(pica.stats.unsupported.is_empty(), "{:?}", pica.stats.unsupported);
    assert_eq!(common::pixel(&ram, A, 1, 1), [255, 128, 0, 255]);
    assert_eq!(common::pixel(&ram, B, 1, 1), [255, 128, 0, 255]);
}
