//! The same command list, shaded by the software renderer and on the GPU (feature `wgpu`,
//! replacing software shading and writing its targets back to guest memory at the end),
//! gives the same colour, depth and stencil bytes, up to edge pixels.
//! Skipped (with a note) on a machine without a GPU adapter.
#![cfg(feature = "wgpu")]

use eonrs_gpu::device::{GpuRenderer, SharedGpu};
use eonrs_pica::{GpuMem, Pica};

const FB: u32 = 0x1_0000;
const DB: u32 = 0x2_0000;
const TEX0: u32 = 0x3_0000;
const TEX1: u32 = 0x3_4000;
const W: u32 = 64;
const H: u32 = 64;

#[derive(Clone)]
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

/// float1.5.10 for light vectors.
fn f16(v: f32) -> u32 {
    if v == 0.0 {
        return 0;
    }
    let b = v.to_bits();
    let exp = ((b >> 23) & 0xFF) as i32 - 127 + 15;
    ((b >> 31) << 15) | ((exp as u32 & 0x1F) << 10) | ((b >> 13) & 0x3FF)
}

fn vec4_words(v: [f32; 4]) -> [u32; 3] {
    let [x, y, z, w] = v.map(f24);
    [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x]
}

struct List(Vec<u32>);

impl List {
    fn w(&mut self, reg: u32, v: u32) {
        self.0.extend([v, 0x000F_0000 | reg]);
    }

    /// Shader `mov o0..o3, v0..v3`, output map `outmap` (4 words), render target setup.
    fn setup(color_format: u32, outmap: [u32; 4]) -> Self {
        let mut l = List(Vec::new());
        l.w(0x2D5, 0);
        l.w(0x2D6, 0xF | (0x1B << 5) | (0x1B << 14) | (0x1B << 23));
        l.w(0x2CB, 0);
        for r in 0..4 {
            l.w(0x2CC, (0x13 << 26) | (r << 21) | (r << 12));
        }
        l.w(0x2CC, 0x22 << 26);
        l.w(0x2BA, 0x7FFF_0000);
        l.w(0x2BD, 0xF);
        l.w(0x04F, 4);
        for (i, m) in outmap.iter().enumerate() {
            l.w(0x050 + i as u32, *m);
        }
        l.w(0x2BB, 0x3210);
        l.w(0x242, 3);
        l.w(0x11D, FB / 8);
        l.w(0x11C, DB / 8);
        l.w(0x117, color_format << 16);
        l.w(0x116, 3);
        l.w(0x11E, W | ((H - 1) << 12));
        l.w(0x041, f24(W as f32 / 2.0));
        l.w(0x043, f24(H as f32 / 2.0));
        l.w(0x04D, f24(-1.0));
        l.w(0x112, 0xF);
        l.w(0x113, 0xF);
        l.w(0x114, 3);
        l.w(0x115, 3);
        l.w(0x107, 1 | (4 << 4) | (0xF << 8) | (1 << 12)); // depth less, RGBA + depth writes
        l.w(0x100, 1 << 8);
        l.w(0x101, (1 << 16) | (1 << 24)); // src * 1 + dst * 0
        l.w(0x0C0, 0);
        for r in [0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8] {
            l.w(r, 0x000F_000F);
        }
        l.w(0x25E, 0);
        l
    }

    /// Immediate-mode triangles, four attributes per vertex.
    fn triangles(&mut self, verts: &[[[f32; 4]; 4]]) {
        self.w(0x232, 0xF);
        for v in verts {
            for a in v {
                for x in vec4_words(*a) {
                    self.w(0x233, x);
                }
            }
        }
        self.w(0x25F, 1);
    }

    fn end(mut self) -> Vec<u32> {
        self.w(0x010, 0x1234_5678);
        self.0
    }
}

const POS_COLOR_TC: [u32; 4] = [0x0302_0100, 0x0B0A_0908, 0x0F0E_0D0C, 0x1F1F_1F1F];

fn tri(p: [[f32; 2]; 3], z: f32, color: [f32; 4], tc: [[f32; 4]; 3], extra: [f32; 4]) -> [[[f32; 4]; 4]; 3] {
    std::array::from_fn(|i| [[p[i][0], p[i][1], z, 1.0], color, tc[i], extra])
}

/// Run `list` in software and on the GPU from the same memory; return (differing colour
/// pixels, differing depth/stencil pixels, GPU unsupported features).
fn compare(name: &str, list: &[u32], ram: &Ram, color_format: u32) -> Option<(u32, u32)> {
    let color_bpp = eonrs_gpu::formats::color_bpp(color_format);
    // One step of the format's narrowest channel, in 8-bit terms.
    let step = match color_format {
        0 | 1 => 2,
        4 => 17,
        _ => 9,
    };
    let gpu = match GpuRenderer::new() {
        Ok(g) => g,
        Err(e) => {
            eprintln!("{name}: skipped: {e}");
            return None;
        }
    };
    let adapter = gpu.adapter_name.clone();
    let shared = SharedGpu(std::sync::Arc::new(std::sync::Mutex::new(gpu)));
    let mut sw_ram = ram.clone();
    let mut sw = Pica::new();
    sw.run_command_list(list, &mut sw_ram);

    let mut hw_ram = ram.clone();
    let mut hw = Pica::new();
    hw.sink = Some(Box::new(shared.clone()));
    hw.run_command_list(list, &mut hw_ram);
    assert_eq!(hw.stats.fragments, 0, "{name}: the software renderer shaded nothing");
    shared.0.lock().unwrap().write_back_all(&mut hw_ram);
    let unsupported = shared.0.lock().unwrap().unsupported.clone();
    assert!(unsupported.is_empty(), "{name}: {unsupported:?}");

    let px = |r: &Ram, base: u32, bpp: u32, i: u32| r.0[(base + i * bpp) as usize..(base + (i + 1) * bpp) as usize].to_vec();
    let (mut dc, mut dd, mut max_dz, mut max_dc) = (0, 0, 0, 0);
    for i in 0..W * H {
        let decode = |r: &Ram| eonrs_gpu::formats::decode_pixel(color_format, &px(r, FB, color_bpp, i));
        let (a, b) = (decode(&sw_ram), decode(&hw_ram));
        let worst = a.iter().zip(&b).map(|(x, y)| x.abs_diff(*y)).max().unwrap_or(0);
        max_dc = max_dc.max(worst);
        if worst > step {
            if dc < 12 && std::env::var_os("EONRS_GPU_TEST_DUMP").is_some() {
                eprintln!("  {name} pixel {i} (tiled index): software {a:?} gpu {b:?}");
            }
            dc += 1;
        }
        // D24S8: stencil exact, depth within 1/4096 of the range (interpolation rounding).
        let word = |r: &Ram| u32::from_le_bytes(px(r, DB, 4, i).try_into().unwrap());
        let (s, h) = (word(&sw_ram), word(&hw_ram));
        let dz = (s & 0xFF_FFFF).abs_diff(h & 0xFF_FFFF);
        max_dz = max_dz.max(dz);
        if s >> 24 != h >> 24 || dz > 0x1000 {
            dd += 1;
        }
    }
    eprintln!("{name} on {adapter}: {dc} of {} colour and {dd} depth/stencil pixels differ (largest colour difference {max_dc}, depth {max_dz})", W * H);
    Some((dc, dd))
}

fn base_ram() -> Ram {
    let mut ram = Ram(vec![0u8; 0x4_0000]);
    ram.0[DB as usize..(DB + W * H * 4) as usize].fill(0xFF); // depth far, stencil 0xFF
    ram.0[(DB + 3) as usize..(DB + W * H * 4) as usize].iter_mut().step_by(4).for_each(|s| *s = 0);
    // Texture 0: 16x16 RGBA8 checks; texture 1: 8x8 gradient.
    for i in 0..16 * 16u32 {
        let o = (TEX0 + i * 4) as usize;
        let v = if (i / 8) % 2 == 0 { [0xFF, 0x40, 0xC0, 0x20] } else { [0x80, 0xF0, 0x10, 0x90] };
        ram.0[o..o + 4].copy_from_slice(&v);
    }
    for i in 0..8 * 8u32 {
        let o = (TEX1 + i * 4) as usize;
        ram.0[o..o + 4].copy_from_slice(&[0xFF, (i * 4) as u8, (255 - i * 4) as u8, (i * 3) as u8]);
    }
    ram
}

/// Edge pixels may differ: the GPU's fill rule and sample positions are its own.
fn assert_close(name: &str, r: Option<(u32, u32)>) {
    let Some((dc, dd)) = r else { return };
    let limit = W * H * 4 / 100;
    assert!(dc <= limit && dd <= limit, "{name}: {dc} colour, {dd} depth pixels differ");
}

#[test]
fn depth_tested_triangles() {
    let mut l = List::setup(0, POS_COLOR_TC);
    let z = [0.0; 4];
    let mut v = Vec::new();
    v.extend(tri([[-0.9, -0.9], [0.8, -0.7], [-0.6, 0.9]], -0.5, [1.0, 0.0, 0.0, 1.0], [z; 3], z));
    v.extend(tri([[-0.2, -1.0], [1.0, 0.2], [0.1, 0.95]], -0.3, [0.0, 0.5, 1.0, 1.0], [z; 3], z));
    v.extend(tri([[-1.0, 0.1], [0.9, -0.2], [0.0, 1.0]], -0.7, [0.2, 1.0, 0.2, 1.0], [z; 3], z));
    l.triangles(&v);
    assert_close("depth", compare("depth", &l.end(), &base_ram(), 0));
}

#[test]
fn textures_and_six_combiner_stages_into_rgb565() {
    let mut l = List::setup(3, POS_COLOR_TC);
    l.w(0x080, 0b11);
    // Unit 0: 16x16 RGBA8, nearest, repeat. Unit 1: 8x8 RGBA8, bilinear, mirror / clamp.
    l.w(0x082, (16 << 16) | 16);
    l.w(0x083, (2 << 8) | (2 << 12));
    l.w(0x085, TEX0 / 8);
    l.w(0x08E, 0);
    l.w(0x092, (8 << 16) | 8);
    l.w(0x093, (1 << 1) | (1 << 2) | (3 << 8) | (0 << 12));
    l.w(0x095, TEX1 / 8);
    l.w(0x096, 0);
    // Stage 0: tex0 * primary, update the buffer. Stage 1: prev * tex1 + const (mode 8).
    // Stage 2: lerp(prev, buffer, const alpha). Stage 3: dot3 of prev and tex1, scaled x2.
    // Stage 4: add-signed of prev and inverted tex0 alpha. Stage 5: subtract.
    let st = |l: &mut List, i: usize, src: u32, opnd: u32, comb: u32, c: u32, scale: u32| {
        let b = [0x0C0, 0x0C8, 0x0D0, 0x0D8, 0x0F0, 0x0F8][i];
        l.w(b, src);
        l.w(b + 1, opnd);
        l.w(b + 2, comb);
        l.w(b + 3, c);
        l.w(b + 4, scale);
    };
    st(&mut l, 0, 0x0003_0030, 0, 0x0001_0001, 0, 0);
    st(&mut l, 1, 0x0E4F_0E4F, 0, 0x0008_0008, 0x8030_6090, 0);
    st(&mut l, 2, 0x0EDF_0EDF, 0x0000_0200, 0x0004_0004, 0x40C0_2080, 0);
    st(&mut l, 3, 0x004F_004F, 0, 0x0000_0006, 0, 1);
    st(&mut l, 4, 0x003F_003F, 0x0000_0030, 0x0003_0003, 0, 0);
    st(&mut l, 5, 0x00EF_00EF, 0, 0x0005_0005, 0x1010_1010, 0x0001_0000);
    l.w(0x0E0, 0x1100);
    l.w(0x0FD, 0x2040_6080);
    // Alpha blending over a first opaque triangle.
    let mut v = Vec::new();
    let tc = [[-0.3, -0.2, 0.0, 0.0], [2.5, 0.1, 1.4, -0.3], [0.2, 2.0, 0.5, 1.2]];
    v.extend(tri([[-0.9, -0.9], [0.9, -0.8], [-0.1, 0.9]], -0.5, [1.0, 0.8, 0.6, 1.0], tc, [0.0; 4]));
    l.triangles(&v);
    l.w(0x101, (6 << 16) | (7 << 20) | (1 << 24));
    v.clear();
    v.extend(tri([[-1.0, 0.0], [1.0, -0.4], [0.3, 1.0]], -0.4, [0.3, 0.9, 0.5, 0.6], tc, [0.0; 4]));
    l.triangles(&v);
    assert_close("tev", compare("tev", &l.end(), &base_ram(), 3));
}

#[test]
fn stencil_masks_a_second_draw() {
    let mut l = List::setup(0, POS_COLOR_TC);
    let z = [0.0; 4];
    // First: colour off, depth always, stencil always replace with 0x5A.
    l.w(0x107, 1 | (1 << 4) | (0 << 8));
    l.w(0x105, 1 | (1 << 4) | (0xFF << 8) | (0x5A << 16) | (0xFF << 24));
    l.w(0x106, 2 << 8);
    l.triangles(&tri([[-0.8, -0.8], [0.8, -0.8], [0.0, 0.8]], -0.5, [1.0; 4], [z; 3], z));
    // Second: full-screen quad where stencil == 0x5A, no depth test.
    l.w(0x107, (0xF << 8) | (1 << 12));
    l.w(0x105, 1 | (2 << 4) | (0x5A << 16) | (0xFF << 24));
    l.w(0x106, 0);
    let mut v = Vec::new();
    v.extend(tri([[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0]], -0.2, [0.1, 0.9, 0.3, 1.0], [z; 3], z));
    v.extend(tri([[-1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]], -0.2, [0.1, 0.9, 0.3, 1.0], [z; 3], z));
    l.triangles(&v);
    assert_close("stencil", compare("stencil", &l.end(), &base_ram(), 0));
}

#[test]
fn fragment_lighting_with_a_lut() {
    // o2: quaternion, o3: view vector.
    let mut l = List::setup(0, [0x0302_0100, 0x0B0A_0908, 0x0706_0504, 0x1F14_1312]);
    l.w(0x08F, 1);
    l.w(0x1C2, 0);
    l.w(0x1D9, 0);
    let b = 0x140;
    l.w(b, (200 << 20) | (180 << 10) | 160); // specular 0
    l.w(b + 2, (220 << 20) | (120 << 10) | 40); // diffuse
    l.w(b + 3, (20 << 20) | (20 << 10) | 30); // ambient
    l.w(b + 4, f16(0.3) | (f16(0.4) << 16));
    l.w(b + 5, f16(0.866));
    l.w(b + 9, 1); // directional
    l.w(0x1C0, 10 << 10);
    l.w(0x1C3, 0); // configuration 0: D0, RR, SP, DA
    // Keep D0 only; no spot, distance attenuation or other LUTs.
    l.w(0x1C4, 0xFF00_FF00 | (0x7E << 16));
    l.w(0x1D0, 0); // abs inputs
    l.w(0x1D1, 0); // D0 from N.H
    l.w(0x1D2, 0);
    l.w(0x1C5, 0); // D0, entry 0
    for i in 0..256u32 {
        let v = (i * 16).min(0xFFF);
        l.w(0x1C8, v | (16 << 12));
    }
    // Stage 0: fragment primary + fragment secondary.
    l.w(0x0C0, 0x0021_0021);
    l.w(0x0C1, 0);
    l.w(0x0C2, 0x0002_0002);
    let q = |a: f32| [(a / 2.0).sin() * 0.6, (a / 2.0).sin() * 0.8, 0.0, (a / 2.0).cos()];
    let p = [[-0.9, -0.9], [0.9, -0.7], [0.0, 0.9]];
    let v: Vec<[[f32; 4]; 4]> = (0..3).map(|i| [[p[i][0], p[i][1], -0.5, 1.0], [1.0; 4], q(i as f32 * 0.7 - 0.6), [0.1 * i as f32, -0.2, 1.0, 0.0]]).collect();
    l.triangles(&v);
    assert_close("lighting", compare("lighting", &l.end(), &base_ram(), 0));
}

const FB2: u32 = 0x3_8000;

#[test]
fn a_texture_reads_what_the_gpu_drew_earlier_in_the_list() {
    let mut l = List::setup(0, POS_COLOR_TC);
    let z = [0.0; 4];
    // Draw into an offscreen colour buffer at FB2 (no depth buffer)...
    l.w(0x11D, FB2 / 8);
    l.w(0x11C, 0);
    l.triangles(&tri([[-0.9, -0.9], [0.9, -0.6], [-0.2, 0.9]], -0.5, [0.9, 0.2, 0.1, 1.0], [z; 3], z));
    // ...then sample it as texture 0 on the main target.
    l.w(0x11D, FB / 8);
    l.w(0x11C, DB / 8);
    l.w(0x080, 1);
    l.w(0x082, (W << 16) | H);
    l.w(0x083, 0);
    l.w(0x085, FB2 / 8);
    l.w(0x08E, 0);
    l.w(0x0C0, 0x0003_0003);
    let tc = [[0.0, 0.0, 0.0, 0.0], [1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0]];
    let mut v = Vec::new();
    v.extend(tri([[-1.0, -1.0], [1.0, -1.0], [-1.0, 1.0]], -0.3, [1.0; 4], tc, z));
    l.triangles(&v);
    assert_close("render to texture", compare("render to texture", &l.end(), &base_ram(), 0));
}

#[test]
fn memory_changed_between_lists_reaches_the_gpu_target() {
    let Ok(gpu) = GpuRenderer::new() else {
        eprintln!("skipped: no GPU");
        return;
    };
    let shared = SharedGpu(std::sync::Arc::new(std::sync::Mutex::new(gpu)));
    let z = [0.0; 4];
    let first = {
        let mut l = List::setup(0, POS_COLOR_TC);
        l.triangles(&tri([[-0.9, -0.9], [0.9, -0.9], [0.0, 0.9]], -0.5, [0.2, 0.4, 0.8, 1.0], [z; 3], z));
        l.end()
    };
    let second = {
        let mut l = List::setup(0, POS_COLOR_TC);
        l.triangles(&tri([[-0.3, -0.3], [0.3, -0.3], [0.0, 0.3]], -0.6, [1.0, 1.0, 0.0, 1.0], [z; 3], z));
        l.end()
    };
    let run = |ram: &mut Ram, pica: &mut Pica| {
        pica.run_command_list(&first, ram);
        // Between lists: a fill over the top half of the colour buffer, as a GX memory
        // fill would do it (the runtime syncs the range first).
        pica.sync_for_read(ram, FB, W * H * 4 / 2);
        ram.0[FB as usize..(FB + W * H * 2) as usize].iter_mut().enumerate().for_each(|(i, b)| *b = [0xFF, 0x10, 0x80, 0x40][i % 4]);
        pica.run_command_list(&second, ram);
    };
    let (mut sw_ram, mut hw_ram) = (base_ram(), base_ram());
    run(&mut sw_ram, &mut Pica::new());
    let mut hw = Pica::new();
    hw.sink = Some(Box::new(shared.clone()));
    run(&mut hw_ram, &mut hw);
    shared.0.lock().unwrap().write_back_all(&mut hw_ram);
    let range = FB as usize..(FB + W * H * 4) as usize;
    let differ = sw_ram.0[range.clone()].chunks(4).zip(hw_ram.0[range].chunks(4)).filter(|(a, b)| a.iter().zip(b.iter()).any(|(x, y)| x.abs_diff(*y) > 2)).count();
    eprintln!("memory between lists: {differ} of {} pixels differ", W * H);
    assert!(differ < (W * H / 50) as usize, "{differ} pixels differ");
}
