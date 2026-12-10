//! The same command list, shaded by the software renderer and on the GPU (feature `wgpu`),
//! gives the same picture: flat-coloured, overlapping triangles with a depth test.
//! Skipped (with a note) on a machine without a GPU adapter.
#![cfg(feature = "wgpu")]

use eonrs_gpu::device::{GpuRenderer, SharedGpu};
use eonrs_pica::{GpuMem, Pica};

const FB: u32 = 0x1_0000;
const DB: u32 = 0x2_0000;
const W: u32 = 64;
const H: u32 = 64;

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

fn vec4_words(v: [f32; 4]) -> [u32; 3] {
    let [x, y, z, w] = v.map(f24);
    [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x]
}

fn scene() -> Vec<u32> {
    let mut l: Vec<u32> = Vec::new();
    let mut w = |reg: u32, v: u32| l.extend([v, 0x000F_0000 | reg]);
    // Vertex shader: mov o0, v0; mov o1, v1; end.
    w(0x2D5, 0);
    w(0x2D6, 0xF | (0x1B << 5) | (0x1B << 14) | (0x1B << 23));
    w(0x2CB, 0);
    w(0x2CC, (0x13 << 26) | (0x00 << 21) | (0x00 << 12));
    w(0x2CC, (0x13 << 26) | (0x01 << 21) | (0x01 << 12));
    w(0x2CC, 0x22 << 26);
    w(0x2BA, 0x7FFF_0000);
    w(0x2BD, 0b11);
    w(0x04F, 2);
    w(0x050, 0x0302_0100);
    w(0x051, 0x0B0A_0908);
    w(0x2BB, 0x10);
    w(0x242, 1);
    w(0x11D, FB / 8);
    w(0x11C, DB / 8);
    w(0x117, 2);
    w(0x116, 3);
    w(0x11E, W | ((H - 1) << 12));
    w(0x041, f24(W as f32 / 2.0));
    w(0x043, f24(H as f32 / 2.0));
    w(0x04D, f24(-1.0));
    w(0x112, 0xF);
    w(0x113, 0xF);
    w(0x114, 2);
    w(0x115, 2);
    w(0x107, 1 | (4 << 4) | (0xF << 8) | (1 << 12)); // depth less, RGBA + depth writes
    w(0x100, 1 << 8);
    w(0x101, (1 << 16) | (1 << 24)); // src * 1 + dst * 0
    w(0x0C0, 0);
    for r in [0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8] {
        w(r, 0x000F_000F);
    }
    w(0x25E, 0);
    w(0x232, 0xF);
    let tris: [([[f32; 2]; 3], f32, [f32; 4]); 3] = [
        ([[-0.9, -0.9], [0.8, -0.7], [-0.6, 0.9]], -0.5, [1.0, 0.0, 0.0, 1.0]),
        ([[-0.2, -1.0], [1.0, 0.2], [0.1, 0.95]], -0.3, [0.0, 0.5, 1.0, 1.0]),
        ([[-1.0, 0.1], [0.9, -0.2], [0.0, 1.0]], -0.7, [0.2, 1.0, 0.2, 1.0]),
    ];
    for (pts, z, colour) in tris {
        for p in pts {
            for x in vec4_words([p[0], p[1], z, 1.0]).into_iter().chain(vec4_words(colour)) {
                w(0x233, x);
            }
        }
    }
    w(0x010, 0x1234_5678);
    l
}

#[test]
fn gpu_and_software_draw_the_same_pixels() {
    let gpu = match GpuRenderer::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("skipped: {e}");
            return;
        }
    };
    eprintln!("adapter: {}", gpu.adapter_name);
    let shared = SharedGpu(std::sync::Arc::new(std::sync::Mutex::new(gpu)));
    let mut ram = Ram(vec![0u8; 0x4_0000]);
    ram.0[DB as usize..(DB + W * H * 4) as usize].fill(0xFF); // depth starts far
    let mut pica = Pica::new();
    pica.sink = Some(Box::new(shared.clone()));
    pica.run_command_list(&scene(), &mut ram);
    assert_eq!(pica.stats.triangles, 3);

    let mut gpu = shared.0.lock().unwrap();
    assert!(gpu.unsupported.is_empty(), "{:?}", gpu.unsupported);
    let (w, h, px) = gpu.read_color(FB).expect("GPU target");
    assert_eq!((w, h), (W, H));
    let mut differ = 0;
    for row in 0..H {
        for x in 0..W {
            let m = eonrs_pica::texture::morton(x & 7, row & 7);
            let o = (FB + ((row & !7) * W + (x & !7) * 8 + m) * 4) as usize;
            let sw = [ram.0[o + 3], ram.0[o + 2], ram.0[o + 1], ram.0[o]];
            let hw = px[(row * W + x) as usize];
            if sw.iter().zip(hw).any(|(a, b)| a.abs_diff(b) > 2) {
                differ += 1;
            }
        }
    }
    // Edge pixels may differ: the GPU's fill rule and sample positions are its own.
    let total = W * H;
    assert!(differ * 100 < total * 3, "{differ} of {total} pixels differ");
    eprintln!("{differ} of {total} pixels differ (edges)");
}
