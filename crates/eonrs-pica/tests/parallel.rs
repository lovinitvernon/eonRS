//! Shading a batch on several threads (bands of tile rows) must give exactly what one
//! thread gives: same colour and depth bytes, same counters.

mod common;

use common::{f24, List, Ram};
use eonrs_pica::Pica;

const FB: u32 = 0x1_0000;
const DB: u32 = 0x4_0000;
const W: u32 = 128;
const H: u32 = 96;

/// Many overlapping triangles with depth test (less), depth writes and alpha blending,
/// drawn as one immediate-mode run into a 128x96 RGBA8 + D24S8 target.
fn scene() -> Vec<u32> {
    let mut l = List::new();
    l.shader(0x2B0, &[common::mov(0, 0), common::mov(1, 1), common::END]);
    l.write(0x2BD, 0b11);
    l.pos_color_outmap();
    l.write(0x2BB, 0x10);
    l.write(0x242, 1);
    l.write(0x11D, FB / 8);
    l.write(0x11C, DB / 8);
    l.write(0x117, 2); // RGBA8
    l.write(0x116, 3); // D24S8
    l.write(0x11E, W | ((H - 1) << 12));
    l.write(0x041, f24(W as f32 / 2.0));
    l.write(0x043, f24(H as f32 / 2.0));
    l.write(0x04D, f24(-1.0)); // depth = -z
    l.write(0x112, 0xF);
    l.write(0x113, 0xF);
    l.write(0x114, 2);
    l.write(0x115, 2);
    // Depth test "less" (func 4), RGBA writes, depth writes.
    l.write(0x107, 1 | (4 << 4) | (0xF << 8) | (1 << 12));
    // Blend: src alpha / one minus src alpha.
    l.write(0x100, 1 << 8);
    l.write(0x101, (6 << 16) | (7 << 20) | (6 << 24) | (7 << 28));
    l.write(0x0C0, 0);
    for r in [0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8] {
        l.write(r, 0x000F_000F);
    }
    l.write(0x25E, 0);
    l.write(0x232, 0xF);
    // A small deterministic generator (xorshift).
    let mut seed = 0x2545_F491u32;
    let mut rnd = || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        (seed % 10_000) as f32 / 10_000.0
    };
    for _ in 0..300 {
        let (cx, cy) = (rnd() * 2.4 - 1.2, rnd() * 2.4 - 1.2);
        let size = 0.05 + rnd() * 0.8;
        let colour = [rnd(), rnd(), rnd(), 0.3 + rnd() * 0.7];
        for _ in 0..3 {
            let z = -(0.1 + rnd() * 0.8);
            l.immediate([cx + (rnd() - 0.5) * size * 2.0, cy + (rnd() - 0.5) * size * 2.0, z, 1.0]);
            l.immediate(colour);
        }
    }
    l.finish();
    l.0
}

fn render(threads: usize) -> (Vec<u8>, String) {
    let mut ram = Ram(vec![0x40u8; 0x8_0000]);
    let mut pica = Pica::new();
    pica.threads = threads;
    pica.run_command_list(&scene(), &mut ram);
    let s = &pica.stats;
    let d = &s.dropped;
    let counters = format!(
        "tris {} frags {} culled {} clipped {} depth {} alpha {} masked {} batches {}",
        s.triangles, s.fragments, d.culled_triangles, d.clipped_triangles, d.depth_test, d.alpha_test, d.masked, s.batches
    );
    if threads > 1 {
        assert_eq!(s.parallel_batches, s.batches, "the scene is large enough to split");
    }
    (ram.0, counters)
}

#[test]
fn threaded_shading_matches_one_thread_byte_for_byte() {
    let (one, c1) = render(1);
    assert!(one.iter().any(|&b| b != 0x40), "something was drawn");
    for threads in [2, 3, 8] {
        let (many, cn) = render(threads);
        assert_eq!(c1, cn, "{threads} threads");
        assert!(one == many, "{threads} threads: render targets differ");
    }
}
