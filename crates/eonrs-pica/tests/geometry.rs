//! End to end: geometry shader draws, one per input mode (point, fixed, variable), the
//! SETEMIT winding flag, and the shared VS/GS configuration mode. Each test uploads a
//! pass-through vertex shader and a geometry shader through their register blocks and
//! renders into a 16x16 RGBA8 buffer.

mod common;

use common::{mov, op1, pixel, setemit, List, Ram, EMIT, END};
use eonrs_pica::Pica;

const FB: u32 = 0x1000;
const GSH: u32 = 0x280;
const VSH: u32 = 0x2B0;
/// Registers: v0-v15 are 0x00-0x0F, c0-c95 from 0x20.
const C: u32 = 0x20;
const ORANGE: [u8; 4] = [255, 128, 0, 255];

/// Common state: separate GS configuration, VS `mov o0, v0; mov o1, v1`, its two
/// outputs feeding the GS, the target, and geometry primitive mode with the GS enabled.
fn setup(l: &mut List, gs_code: &[u32], gs_mode: u32, gs_inputs: u32) {
    l.write(0x244, 1);
    l.shader(VSH, &[mov(0, 0), mov(1, 1), END]);
    l.write(0x2BD, 0b11);
    l.write(0x2BB, 0x10);
    l.write(0x242, 1);
    l.write(0x24A, 1); // two VS outputs reach the GS
    l.shader(GSH, gs_code);
    l.write(0x289, (1 << 27) | (gs_inputs - 1));
    l.write(0x28B, 0x10);
    l.write(0x28D, 0b11);
    l.pos_color_outmap();
    l.target(FB);
    l.write(0x252, gs_mode);
    l.write(0x229, 2);
    l.write(0x25E, 3 << 8);
}

/// Point-mode GS: expand the input point v0 into a triangle at v0 + c0, c1, c2, in
/// colour v1. `winding` sets SETEMIT's winding flag on the primitive.
fn point_program(winding: bool) -> Vec<u32> {
    vec![
        setemit(0, false, false),
        op1(0x00, 0, C, 0), // add o0, c0, v0
        mov(1, 1),
        EMIT,
        setemit(1, false, false),
        op1(0x00, 0, C + 1, 0),
        EMIT,
        setemit(2, true, winding),
        op1(0x00, 0, C + 2, 0),
        EMIT,
        END,
    ]
}

fn point_list(winding: bool, cull: u32) -> List {
    let mut l = List::new();
    setup(&mut l, &point_program(winding), 0, 2);
    l.uniform(GSH, 0, [0.0; 4]);
    l.uniform(GSH, 1, [2.0, 0.0, 0.0, 0.0]);
    l.uniform(GSH, 2, [0.0, 2.0, 0.0, 0.0]);
    l.write(0x040, cull);
    // One immediate-mode point at the lower-left corner.
    l.write(0x232, 0xF);
    l.immediate([-1.0, -1.0, -0.5, 1.0]);
    l.immediate([1.0, 0.5, 0.0, 1.0]);
    l.finish();
    l
}

#[test]
fn point_mode_expands_a_vertex_into_a_triangle() {
    let mut ram = Ram(vec![0u8; 0x2000]);
    let mut pica = Pica::new();
    pica.run_command_list(&point_list(false, 0).0, &mut ram);
    assert!(pica.stats.unsupported.is_empty(), "{:?}", pica.stats.unsupported);
    assert_eq!((pica.stats.gs_invocations, pica.stats.gs_triangles, pica.stats.triangles), (1, 1, 1));
    assert_eq!(pixel(&ram, FB, 1, 1), ORANGE);
    assert_eq!(pixel(&ram, FB, 14, 14), [0; 4]);
}

#[test]
fn setemit_winding_flag_reverses_the_triangle() {
    // With culling on, exactly one of the two windings survives.
    let drawn = |winding: bool| {
        let mut ram = Ram(vec![0u8; 0x2000]);
        let mut pica = Pica::new();
        pica.run_command_list(&point_list(winding, 1).0, &mut ram);
        assert_eq!(pica.stats.gs_triangles, 1);
        pixel(&ram, FB, 1, 1) == ORANGE
    };
    assert_ne!(drawn(false), drawn(true));
}

#[test]
fn fixed_mode_buffers_vertices_into_uniforms() {
    // GSH_MISC0: mode 2, 3 vertices, stride 2, from c4. The GS re-emits the three
    // buffered vertices (position, colour) as one triangle.
    let mode = 2 | (2 << 8) | (1 << 12) | (4 << 16);
    let mut code = Vec::new();
    for v in 0..3 {
        code.extend([mov(0, C + 4 + 2 * v), mov(1, C + 5 + 2 * v), setemit(v, v == 2, false), EMIT]);
    }
    code.push(END);
    let mut l = List::new();
    setup(&mut l, &code, mode, 1);
    l.write(0x232, 0xF);
    for p in [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]] {
        l.immediate([p[0], p[1], -0.5, 1.0]);
        l.immediate([1.0, 0.5, 0.0, 1.0]);
    }
    l.finish();
    let mut ram = Ram(vec![0u8; 0x2000]);
    let mut pica = Pica::new();
    pica.run_command_list(&l.0, &mut ram);
    assert!(pica.stats.unsupported.is_empty(), "{:?}", pica.stats.unsupported);
    assert_eq!((pica.stats.gs_invocations, pica.stats.gs_triangles), (1, 1));
    assert_eq!(pica.gs.floats[8], [-1.0, 1.0, -0.5, 1.0]);
    assert_eq!(pixel(&ram, FB, 1, 1), ORANGE);
    assert_eq!(pixel(&ram, FB, 14, 14), [0; 4]);
}

#[test]
fn variable_mode_reads_a_count_then_a_batch() {
    // Indexed draw; each batch starts with its extra vertex count. GSH_MISC1 = 2: three
    // main vertices. Batch 1: count 0, vertices 0-2 (lower-left half). Batch 2: count 1,
    // vertices 3-6 (upper-right half from 3-5; vertex 6 lands in c4 and is unused).
    const VB: u32 = 0x400;
    let mut ram = Ram(vec![0u8; 0x2000]);
    let verts: [[f32; 2]; 7] = [[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0], [5.0, 5.0]];
    for (i, p) in verts.iter().enumerate() {
        for (c, x) in [p[0], p[1], -0.5, 1.0].iter().enumerate() {
            let at = VB as usize + 16 * i + 4 * c;
            ram.0[at..at + 4].copy_from_slice(&x.to_le_bytes());
        }
    }
    let indices = [0u8, 0, 1, 2, 1, 3, 4, 5, 6];
    ram.0[0x500..0x500 + indices.len()].copy_from_slice(&indices);

    let mut code = vec![mov(1, C + 10)];
    for v in 0..3 {
        code.extend([mov(0, C + 1 + v), setemit(v, v == 2, false), EMIT]);
    }
    code.push(END);
    let mut l = List::new();
    l.write(0x244, 1);
    l.shader(VSH, &[mov(0, 0), END]);
    l.write(0x2BD, 0b1);
    l.write(0x2BB, 0);
    l.write(0x242, 0);
    l.write(0x24A, 0);
    l.shader(GSH, &code);
    l.write(0x289, 1 << 27);
    l.write(0x28D, 0b11);
    l.uniform(GSH, 10, [1.0, 0.5, 0.0, 1.0]);
    l.pos_color_outmap();
    l.target(FB);
    l.write(0x252, 1);
    l.write(0x254, 2);
    l.write(0x229, 2);
    l.write(0x25E, 3 << 8);
    // One f32 x4 attribute, stride 16, from VB; 8-bit indices at VB + 0x100.
    l.write(0x200, (VB / 16) << 1);
    l.write(0x201, 0xF);
    l.write(0x202, 0);
    l.write(0x203, 0);
    l.write(0x204, 0);
    l.write(0x205, (1 << 28) | (16 << 16));
    l.write(0x227, 0x100);
    l.write(0x228, indices.len() as u32);
    l.write(0x22F, 1);
    l.finish();

    let mut pica = Pica::new();
    pica.run_command_list(&l.0, &mut ram);
    assert!(pica.stats.unsupported.is_empty(), "{:?}", pica.stats.unsupported);
    assert_eq!((pica.stats.gs_invocations, pica.stats.gs_triangles), (2, 2));
    assert_eq!(pica.gs.floats[0], [1.0; 4], "c0 holds the last batch's count");
    assert_eq!(pica.gs.floats[4], [5.0, 5.0, -0.5, 1.0]);
    assert_eq!(pixel(&ram, FB, 1, 1), ORANGE);
    assert_eq!(pixel(&ram, FB, 14, 14), ORANGE);
}

#[test]
fn shared_mode_mirrors_vertex_shader_config_into_the_gs_unit() {
    let mut ram = Ram(vec![0u8; 0x100]);
    let mut pica = Pica::new();
    // VSH_COM_MODE 0, no GS in use: the VS upload also lands in the GS unit.
    let mut l = List::new();
    l.write(0x244, 0);
    l.shader(VSH, &[mov(0, 0), END]);
    l.uniform(VSH, 3, [1.0; 4]);
    l.finish();
    pica.run_command_list(&l.0, &mut ram);
    assert_eq!(pica.gs.program[..2], [mov(0, 0), END]);
    assert_eq!(pica.gs.floats[3], [1.0; 4]);
    // VSH_COM_MODE 1: the GS keeps its own.
    let mut l = List::new();
    l.write(0x244, 1);
    l.shader(VSH, &[mov(1, 1), END]);
    l.finish();
    pica.run_command_list(&l.0, &mut ram);
    assert_eq!(pica.vs.program[0], mov(1, 1));
    assert_eq!(pica.gs.program[0], mov(0, 0));
}
