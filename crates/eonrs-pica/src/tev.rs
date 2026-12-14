//! The six texture environment (TEV) combiner stages.
//!
//! Each stage picks three RGB and three alpha sources, applies an operand (channel select
//! or inversion) to each, combines them, scales and clamps. The combiner buffer carries a
//! value between stages: it starts as `TEXENV_BUFFER_COLOR`, and stage i's output becomes
//! the buffer seen by stage i + 2 when `TEXENV_UPDATE_BUFFER` bit 8+i (RGB) or 12+i
//! (alpha) is set (i = 0..3). Arithmetic is on 8-bit channels.

use crate::regs::id;

pub type Rgba = [u8; 4];

/// The colours a fragment can feed into the combiners.
pub struct Inputs {
    pub primary: Rgba,
    pub frag_primary: Rgba,
    pub frag_secondary: Rgba,
    pub textures: [Rgba; 4],
}

fn source(n: u32, inp: &Inputs, previous: Rgba, buffer: Rgba, constant: Rgba) -> Rgba {
    match n {
        0 => inp.primary,
        1 => inp.frag_primary,
        2 => inp.frag_secondary,
        3..=6 => inp.textures[(n - 3) as usize],
        0xD => buffer,
        0xE => constant,
        _ => previous,
    }
}

fn rgb_operand(op: u32, c: Rgba) -> [u8; 3] {
    let inv = |v: u8| 255 - v;
    match op {
        0 => [c[0], c[1], c[2]],
        1 => [inv(c[0]), inv(c[1]), inv(c[2])],
        2 => [c[3]; 3],
        3 => [inv(c[3]); 3],
        4 => [c[0]; 3],
        5 => [inv(c[0]); 3],
        8 => [c[1]; 3],
        9 => [inv(c[1]); 3],
        0xC => [c[2]; 3],
        0xD => [inv(c[2]); 3],
        _ => [c[0], c[1], c[2]],
    }
}

fn alpha_operand(op: u32, c: Rgba) -> u8 {
    let ch = [c[3], c[0], c[1], c[2]][(op >> 1) as usize & 3];
    if op & 1 != 0 {
        255 - ch
    } else {
        ch
    }
}

fn combine(mode: u32, a: u32, b: u32, c: u32) -> u32 {
    match mode {
        0 => a,
        1 => a * b / 255,
        2 => (a + b).min(255),
        3 => (a + b).saturating_sub(128).min(255),
        4 => (a * c + b * (255 - c)) / 255,
        5 => a.saturating_sub(b),
        8 => (a * b / 255 + c).min(255),
        9 => (a + b).min(255) * c / 255,
        _ => a,
    }
}

fn dot3(a: [u8; 3], b: [u8; 3]) -> u8 {
    let s: i32 = (0..3).map(|i| (i32::from(a[i]) * 2 - 255) * (i32::from(b[i]) * 2 - 255)).sum();
    (s / 255).clamp(0, 255) as u8
}

/// One combiner stage's registers.
#[derive(Debug, Clone, Copy)]
struct Stage {
    src: u32,
    opnd: u32,
    comb: u32,
    constant: Rgba,
    scale: u32,
}

/// The combiner registers, read once per batch instead of once per fragment.
#[derive(Debug, Clone, Copy)]
pub struct Config {
    update: u32,
    buffer: Rgba,
    stages: [Stage; 6],
}

impl Config {
    pub fn from_regs(regs: &[u32]) -> Self {
        Self {
            update: regs[id::TEXENV_UPDATE_BUFFER as usize],
            buffer: regs[id::TEXENV_BUFFER_COLOR as usize].to_le_bytes(),
            stages: std::array::from_fn(|stage| {
                let r = id::texenv(stage) as usize;
                Stage { src: regs[r], opnd: regs[r + 1], comb: regs[r + 2], constant: regs[r + 3].to_le_bytes(), scale: regs[r + 4] }
            }),
        }
    }
}

/// Run the combiner stages for one fragment.
pub fn run(regs: &[u32], inp: &Inputs) -> Rgba {
    run_config(&Config::from_regs(regs), inp)
}

/// Run the combiner stages for one fragment with registers already read.
pub fn run_config(cfg: &Config, inp: &Inputs) -> Rgba {
    let update = cfg.update;
    let mut previous: Rgba = [0; 4];
    let mut buffer: Rgba = cfg.buffer;
    let mut next_buffer = buffer;
    for (stage, st) in cfg.stages.iter().enumerate() {
        let (src, opnd, comb, constant, scale) = (st.src, st.opnd, st.comb, st.constant, st.scale);
        let rgb_src = |k: u32| source((src >> (4 * k)) & 0xF, inp, previous, buffer, constant);
        let a_src = |k: u32| source((src >> (16 + 4 * k)) & 0xF, inp, previous, buffer, constant);
        let rgb_in: [[u8; 3]; 3] = std::array::from_fn(|k| rgb_operand((opnd >> (4 * k)) & 0xF, rgb_src(k as u32)));
        let a_in: [u8; 3] = std::array::from_fn(|k| alpha_operand((opnd >> (12 + 4 * k)) & 7, a_src(k as u32)));
        let rgb_mode = comb & 0xF;
        let a_mode = (comb >> 16) & 0xF;
        let rgb_scale = 1u32 << ((scale & 3).min(2));
        let a_scale = 1u32 << (((scale >> 16) & 3).min(2));
        let mut out = [0u8; 4];
        if rgb_mode == 6 || rgb_mode == 7 {
            let d = dot3(rgb_in[0], rgb_in[1]);
            out[0] = (u32::from(d) * rgb_scale).min(255) as u8;
            out[1] = out[0];
            out[2] = out[0];
        } else {
            for c in 0..3 {
                let v = combine(rgb_mode, u32::from(rgb_in[0][c]), u32::from(rgb_in[1][c]), u32::from(rgb_in[2][c]));
                out[c] = (v * rgb_scale).min(255) as u8;
            }
        }
        out[3] = if rgb_mode == 7 {
            out[0]
        } else {
            (combine(a_mode, u32::from(a_in[0]), u32::from(a_in[1]), u32::from(a_in[2])) * a_scale).min(255) as u8
        };
        previous = out;
        buffer = next_buffer;
        if stage < 4 {
            if update >> (8 + stage) & 1 != 0 {
                next_buffer[..3].copy_from_slice(&out[..3]);
            }
            if update >> (12 + stage) & 1 != 0 {
                next_buffer[3] = out[3];
            }
        }
    }
    previous
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modulate_texture_by_vertex_colour_then_pass_through() {
        let mut regs = vec![0u32; crate::regs::COUNT];
        let r = id::texenv(0) as usize;
        // rgb and alpha: tex0 (3) modulated by the primary colour (0).
        regs[r] = 0x03 | (0x03 << 16);
        regs[r + 2] = 1 | (1 << 16);
        for s in 1..6 {
            let r = id::texenv(s) as usize;
            regs[r] = 0x000F_000F; // previous
        }
        let inp = Inputs { primary: [255, 128, 0, 255], frag_primary: [0; 4], frag_secondary: [0; 4], textures: [[200, 200, 200, 100], [0; 4], [0; 4], [0; 4]] };
        assert_eq!(run(&regs, &inp), [200, 100, 0, 100]);
    }
}
