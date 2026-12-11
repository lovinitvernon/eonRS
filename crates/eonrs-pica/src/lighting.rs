//! Fragment lighting (registers 0x140-0x1D9, enabled by `LIGHTING_ENABLE` 0x08F).
//!
//! Per fragment the unit computes a primary (diffuse) and secondary (specular) colour
//! that the TEV reads as sources 1 and 2. Register layouts follow GBATEK "3DS GPU
//! Internal Registers - Fragment Lighting Registers"; GBATEK does not give the equation,
//! so the shading model follows the conventions of Citra/Azahar's software rasterizer
//! (re-derived and written here, not copied):
//!
//! - The surface normal is (0, 0, 1) rotated by the interpolated vertex quaternion
//!   (output semantics 4-7); bump mode 1 replaces (0, 0, 1) by a texture's RGB mapped to
//!   [-1, 1] (z recomputed unless CONFIG0 bit 30), mode 2 uses it as the tangent.
//! - V is the interpolated view vector (semantics 0x12-0x14). L is the light vector for
//!   a directional light, else light position + view. H = normalize(L + V).
//! - Each LUT input (N.H, V.H, N.V, L.N, -L.P, cos phi) is either taken as |x| in [0, 1]
//!   and indexed 0..255, or as a signed x in [-1, 1] indexed as a two's complement byte;
//!   the entry plus the fractional part times its difference is scaled by the LUT scale.
//! - Distance attenuation looks up DA(clamp(bias + scale * |light position + view|)).
//! - Per light: diffuse += (diffuse * max(L.N, 0) + ambient) * DA * SP and
//!   specular += (specular0 * D0 * G0 + specular1 * D1 * reflection * G1) * DA * SP,
//!   with G = L.N / |L + V|^2 (clamped to 1) when the geometric factor is enabled; the
//!   global ambient is added to the diffuse sum; both sums clamp to [0, 1].
//! - The Fresnel LUT replaces the primary and/or secondary alpha (CONFIG0 bits 2-3).
//!
//! Not implemented: shadow attenuation (needs shadow textures), counted by the caller.

use crate::regs::id;
use crate::tev::Rgba;

/// LUT numbers as selected by `LIGHTING_LUT_INDEX` bits 8-12.
pub mod lut {
    pub const D0: usize = 0x00;
    pub const D1: usize = 0x01;
    pub const FR: usize = 0x03;
    pub const RB: usize = 0x04;
    pub const RG: usize = 0x05;
    pub const RR: usize = 0x06;
    pub const SP0: usize = 0x08;
    pub const DA0: usize = 0x10;
    pub const COUNT: usize = 0x18;
}

/// The lighting LUTs: 24 tables of 256 entries, filled through `LIGHTING_LUT_DATA`, and
/// a count of writes (another renderer re-uploads the tables when it changes).
pub struct Luts(pub Box<[[u32; 256]; lut::COUNT]>, pub u64);

impl Default for Luts {
    fn default() -> Self {
        Self(Box::new([[0; 256]; lut::COUNT]), 0)
    }
}

impl Luts {
    /// A write to `LIGHTING_LUT_DATA0-7`: store at the index register's position and step
    /// its low 8 bits (no carry into the LUT number).
    pub fn write(&mut self, index_reg: &mut u32, value: u32) {
        let table = ((*index_reg >> 8) & 0x1F) as usize;
        let i = (*index_reg & 0xFF) as usize;
        if let Some(t) = self.0.get_mut(table) {
            t[i] = value;
            self.1 += 1;
        }
        *index_reg = (*index_reg & !0xFF) | ((*index_reg + 1) & 0xFF);
    }

    /// Entry `i` of `table` interpolated by `frac` in [0, 1): value bits 0-11
    /// (unsigned, /4095) plus frac times the difference, bits 12-23 (signed, /4095).
    fn sample(&self, table: usize, i: usize, frac: f32) -> f32 {
        let e = self.0[table][i];
        let value = (e & 0xFFF) as f32 / 4095.0;
        let diff = (((e >> 12) & 0xFFF) as i32) << 20 >> 20;
        value + frac * diff as f32 / 4095.0
    }
}

pub type V3 = [f32; 3];

fn dot(a: V3, b: V3) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn add(a: V3, b: V3) -> V3 {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: V3, s: f32) -> V3 {
    [a[0] * s, a[1] * s, a[2] * s]
}
fn normalize(a: V3) -> V3 {
    let l = dot(a, a).sqrt();
    if l > 0.0 {
        scale(a, 1.0 / l)
    } else {
        a
    }
}
fn cross(a: V3, b: V3) -> V3 {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Rotate `v` by the unit quaternion `q` (x, y, z, w).
pub fn rotate(q: [f32; 4], v: V3) -> V3 {
    let u = [q[0], q[1], q[2]];
    let t = add(cross(u, v), scale(v, q[3]));
    add(v, scale(cross(u, t), 2.0))
}

/// float1.5.10 to f32.
pub fn f16(v: u32) -> f32 {
    let v = v & 0xFFFF;
    let sign = if v & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exp = (v >> 10) & 0x1F;
    let man = (v & 0x3FF) as f32 / 1024.0;
    sign * match exp {
        0 => man * 2f32.powi(-14),
        0x1F => f32::INFINITY,
        e => (1.0 + man) * 2f32.powi(e as i32 - 15),
    }
}

/// float1.7.12 to f32 (bias 63, the float24 layout with 4 fewer mantissa bits).
pub fn f20(v: u32) -> f32 {
    let v = v & 0xF_FFFF;
    if v & 0x7_FFFF == 0 {
        return 0.0;
    }
    let sign = if v & 0x8_0000 != 0 { -1.0 } else { 1.0 };
    let exp = ((v >> 12) & 0x7F) as i32;
    let man = (v & 0xFFF) as f32 / 4096.0;
    sign * (1.0 + man) * 2f32.powi(exp - 63)
}

/// Signed fixed1.1.11 (13 bits) to f32.
fn fix13(v: u32) -> f32 {
    ((((v & 0x1FFF) as i32) << 19) >> 19) as f32 / 2048.0
}

/// A light colour register: blue bits 0-7, green 10-17, red 20-27.
fn color(v: u32) -> V3 {
    [((v >> 20) & 0xFF) as f32 / 255.0, ((v >> 10) & 0xFF) as f32 / 255.0, (v & 0xFF) as f32 / 255.0]
}

/// LUT input selectors (`LIGHTING_LUTINPUT_SELECT`).
#[derive(Debug, Clone, Copy)]
pub struct Input {
    pub select: u32,
    pub abs: bool,
    pub scale: f32,
}

#[derive(Debug)]
pub struct Light {
    pub specular0: V3,
    pub specular1: V3,
    pub diffuse: V3,
    pub ambient: V3,
    pub vector: V3,
    pub spot_dir: V3,
    pub directional: bool,
    pub two_sided: bool,
    pub geo0: bool,
    pub geo1: bool,
    pub atten_bias: f32,
    pub atten_scale: f32,
    /// Index of this light's SP/DA tables.
    pub id: usize,
    pub spot: bool,
    pub dist_atten: bool,
}

/// The lighting state of one draw, decoded from the registers. Public so another
/// renderer (`eonrs-gpu`) evaluates the same model.
#[derive(Debug)]
pub struct Setup {
    pub lights: Vec<Light>,
    pub global_ambient: V3,
    /// Fresnel LUT replaces the primary (bit 0) and/or secondary (bit 1) alpha.
    pub fresnel: u32,
    /// LUTs in use, by LUT number.
    pub enabled: [bool; lut::COUNT],
    /// Inputs of D0, D1, SP, FR, RB, RG, RR.
    pub inputs: [Input; 7],
    pub clamp_highlights: bool,
    pub bump_mode: u32,
    pub bump_unit: usize,
    pub bump_renorm: bool,
    /// CONFIG0 asks for shadow attenuation, which is not implemented.
    pub shadow: bool,
}

/// Which LUTs a light environment configuration (CONFIG0 bits 4-7) makes available.
fn available(config: u32, table: usize) -> bool {
    use lut::*;
    let set: &[usize] = match config {
        0 => &[D0, RR, SP0, DA0],
        1 => &[FR, RR, SP0, DA0],
        2 => &[D0, D1, RR, DA0],
        3 => &[D0, D1, FR, DA0],
        4 => &[D0, D1, RR, RG, RB, SP0, DA0],
        5 => &[D0, FR, RR, RG, RB, SP0, DA0],
        6 => &[D0, D1, FR, RR, SP0, DA0],
        _ => &[D0, D1, FR, RR, RG, RB, SP0, DA0],
    };
    let table = match table {
        t if t >= DA0 => DA0,
        t if t >= SP0 => SP0,
        t => t,
    };
    set.contains(&table)
}

impl Setup {
    pub fn from_regs(regs: &[u32]) -> Self {
        let r = |i: u32| regs[i as usize];
        let config0 = r(id::LIGHTING_CONFIG0);
        let config1 = r(id::LIGHTING_CONFIG1);
        let env = (config0 >> 4) & 0xF;
        let count = (r(id::LIGHTING_NUM_LIGHTS) & 7) as usize + 1;
        let perm = r(id::LIGHTING_LIGHT_PERMUTATION);
        let lights = (0..count)
            .map(|slot| {
                let n = ((perm >> (4 * slot)) & 7) as usize;
                let b = id::LIGHTING_LIGHT0 + 0x10 * n as u32;
                let cfg = r(b + 9);
                Light {
                    specular0: color(r(b)),
                    specular1: color(r(b + 1)),
                    diffuse: color(r(b + 2)),
                    ambient: color(r(b + 3)),
                    vector: [f16(r(b + 4)), f16(r(b + 4) >> 16), f16(r(b + 5))],
                    spot_dir: [fix13(r(b + 6)), fix13(r(b + 6) >> 16), fix13(r(b + 7))],
                    directional: cfg & 1 != 0,
                    two_sided: cfg & 2 != 0,
                    geo0: cfg & 4 != 0,
                    geo1: cfg & 8 != 0,
                    atten_bias: f20(r(b + 0xA)),
                    atten_scale: f20(r(b + 0xB)),
                    id: n,
                    spot: config1 >> (8 + n) & 1 == 0 && available(env, lut::SP0),
                    dist_atten: config1 >> (24 + n) & 1 == 0,
                }
            })
            .collect();
        let mut enabled = [false; lut::COUNT];
        for (t, bit) in [(lut::D0, 16), (lut::D1, 17), (lut::FR, 19), (lut::RB, 20), (lut::RG, 21), (lut::RR, 22)] {
            enabled[t] = config1 >> bit & 1 == 0 && available(env, t);
        }
        // Order of the 4-bit input fields: D0, D1, SP, FR, RB, RG, RR.
        let (abs, sel, scl) = (r(id::LIGHTING_LUTINPUT_ABS), r(id::LIGHTING_LUTINPUT_SELECT), r(id::LIGHTING_LUTINPUT_SCALE));
        let inputs = std::array::from_fn(|k| Input {
            select: (sel >> (4 * k)) & 7,
            abs: abs >> (4 * k + 1) & 1 == 0,
            scale: match (scl >> (4 * k)) & 7 {
                1 => 2.0,
                2 => 4.0,
                3 => 8.0,
                6 => 0.25,
                7 => 0.5,
                _ => 1.0,
            },
        });
        Self {
            lights,
            global_ambient: color(r(id::LIGHTING_AMBIENT)),
            fresnel: if available(env, lut::FR) && config1 >> 19 & 1 == 0 { (config0 >> 2) & 3 } else { 0 },
            enabled,
            inputs,
            clamp_highlights: config0 >> 27 & 1 != 0,
            bump_mode: (config0 >> 28) & 3,
            bump_unit: ((config0 >> 22) & 3) as usize,
            bump_renorm: config0 >> 30 & 1 == 0,
            shadow: config0 & 1 != 0 && config0 >> 16 & 0xF != 0,
        }
    }

    /// Shade one fragment. `quat` and `view` are the interpolated vertex outputs; `bump`
    /// is the bump/tangent texture colour when a bump mode is on.
    pub fn shade(&self, luts: &Luts, quat: [f32; 4], view: V3, bump: Rgba) -> (Rgba, Rgba) {
        let ql = (quat.iter().map(|c| c * c).sum::<f32>()).sqrt();
        let q = if ql > 0.0 { quat.map(|c| c / ql) } else { [0.0, 0.0, 0.0, 1.0] };
        let perturb = || {
            let c = |i: usize| f32::from(bump[i]) / 127.5 - 1.0;
            let (x, y) = (c(0), c(1));
            let z = if self.bump_renorm { (1.0 - x * x - y * y).max(0.0).sqrt() } else { c(2) };
            [x, y, z]
        };
        let (surface_n, surface_t) = match self.bump_mode {
            1 => (perturb(), [1.0, 0.0, 0.0]),
            2 => ([0.0, 0.0, 1.0], perturb()),
            _ => ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
        };
        let n = normalize(rotate(q, surface_n));
        let t = normalize(rotate(q, surface_t));
        let v = normalize(view);

        let mut diffuse_sum = [0.0f32; 3];
        let mut specular_sum = [0.0f32; 3];
        let mut fresnel = None;
        for light in &self.lights {
            let l_raw = if light.directional { light.vector } else { add(light.vector, view) };
            let l = normalize(l_raw);
            let h_raw = add(l, v);
            let h = normalize(h_raw);
            let input = |k: usize| -> (f32, Input) {
                let inp = self.inputs[k];
                let x = match inp.select {
                    0 => dot(n, h),
                    1 => dot(v, h),
                    2 => dot(n, v),
                    3 => dot(l, n),
                    4 => dot(l, light.spot_dir),
                    5 => {
                        // cos phi: the half vector projected onto the tangent plane,
                        // against the tangent.
                        let p = normalize(add(h, scale(n, -dot(n, h))));
                        dot(p, t)
                    }
                    _ => 1.0,
                };
                (x, inp)
            };
            let lookup = |table: usize, k: usize| -> f32 {
                let (x, inp) = input(k);
                let value = if inp.abs {
                    let x = x.abs().min(1.0) * 256.0;
                    let i = (x as usize).min(255);
                    luts.sample(table, i, x - i as f32)
                } else {
                    let x = x.clamp(-1.0, 1.0) * 128.0;
                    let i = x.floor().clamp(-128.0, 127.0);
                    luts.sample(table, (i as i32 as u8) as usize, x - i)
                };
                value * inp.scale
            };
            let lut_or_one = |table: usize, k: usize| if self.enabled[table] { lookup(table, k) } else { 1.0 };

            let dist_atten = if light.dist_atten {
                let d = dot(l_raw, l_raw).sqrt();
                let x = (light.atten_bias + light.atten_scale * d).clamp(0.0, 1.0) * 256.0;
                let i = (x as usize).min(255);
                luts.sample(lut::DA0 + light.id, i, x - i as f32)
            } else {
                1.0
            };
            let spot = if light.spot { lookup(lut::SP0 + light.id, 2) } else { 1.0 };
            let atten = dist_atten * spot;

            let nl = dot(l, n);
            let nl = if light.two_sided { nl.abs() } else { nl.max(0.0) };
            let geo = if nl == 0.0 { 0.0 } else { (dot(n, l) / dot(h_raw, h_raw)).clamp(0.0, 1.0) };
            let d0 = lut_or_one(lut::D0, 0) * if light.geo0 { geo } else { 1.0 };
            let d1 = lut_or_one(lut::D1, 1) * if light.geo1 { geo } else { 1.0 };
            let rr = lut_or_one(lut::RR, 6);
            let rg = if self.enabled[lut::RG] { lookup(lut::RG, 5) } else { rr };
            let rb = if self.enabled[lut::RB] { lookup(lut::RB, 4) } else { rr };
            if self.fresnel != 0 {
                fresnel = Some(lookup(lut::FR, 3));
            }
            let clamp = if self.clamp_highlights && nl == 0.0 { 0.0 } else { 1.0 };
            for c in 0..3 {
                diffuse_sum[c] += (light.diffuse[c] * nl + light.ambient[c]) * atten;
                let refl = [rr, rg, rb][c];
                specular_sum[c] += (light.specular0[c] * d0 + light.specular1[c] * d1 * refl) * clamp * atten;
            }
        }
        let to8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8;
        let mut primary = [0, 0, 0, 255];
        let mut secondary = [0, 0, 0, 255];
        for c in 0..3 {
            primary[c] = to8(diffuse_sum[c] + self.global_ambient[c]);
            secondary[c] = to8(specular_sum[c]);
        }
        if let Some(f) = fresnel {
            if self.fresnel & 1 != 0 {
                primary[3] = to8(f);
            }
            if self.fresnel & 2 != 0 {
                secondary[3] = to8(f);
            }
        }
        (primary, secondary)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn float_formats() {
        assert_eq!(f16(0x3C00), 1.0);
        assert_eq!(f16(0xC000), -2.0);
        assert_eq!(f20(63 << 12), 1.0);
        assert_eq!(f20((1 << 19) | (62 << 12) | 0x800), -0.75);
        assert_eq!(fix13(0x800), 1.0);
        assert_eq!(fix13(0x1800), -1.0);
    }

    #[test]
    fn identity_quaternion_keeps_the_vector() {
        assert_eq!(rotate([0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 1.0]), [0.0, 0.0, 1.0]);
        // 90 degrees about x takes +z to -y.
        let h = std::f32::consts::FRAC_1_SQRT_2;
        let r = rotate([h, 0.0, 0.0, h], [0.0, 0.0, 1.0]);
        assert!((r[1] + 1.0).abs() < 1e-6 && r[2].abs() < 1e-6);
    }

    #[test]
    fn lut_write_steps_the_low_byte_only() {
        let mut luts = Luts::default();
        let mut index = (lut::D1 as u32) << 8 | 0xFF;
        luts.write(&mut index, 0xFFF);
        assert_eq!(luts.0[lut::D1][0xFF], 0xFFF);
        assert_eq!(index, (lut::D1 as u32) << 8);
    }

    fn regs() -> Vec<u32> {
        let mut r = vec![0u32; crate::regs::COUNT];
        let b = id::LIGHTING_LIGHT0 as usize;
        r[b + 2] = (200 << 20) | (100 << 10) | 50; // diffuse r=200 g=100 b=50
        r[b + 1] = 255 << 20; // specular1 red only
        r[b + 4] = 0; // x = y = 0
        r[b + 5] = 0x3C00; // z = 1
        r[b + 9] = 1; // directional
        r[id::LIGHTING_AMBIENT as usize] = 10 << 10; // global ambient green 10
        // Configuration 2 (D0, D1, RR, DA); disable every LUT except D1, and all
        // spot and distance attenuation.
        r[id::LIGHTING_CONFIG0 as usize] = 2 << 4;
        r[id::LIGHTING_CONFIG1 as usize] = 0xFF00_FF00 | (1 << 16) | (0x7D << 18);
        r[id::LIGHTING_LUTINPUT_SELECT as usize] = 0 << 4; // D1 indexed by N.H
        r
    }

    #[test]
    fn directional_light_diffuse_and_d1_specular() {
        let regs = regs();
        let mut luts = Luts::default();
        // D1: constant 0.5 (0x800 of 4095).
        for e in luts.0[lut::D1].iter_mut() {
            *e = 0x800;
        }
        let setup = Setup::from_regs(&regs);
        // Normal +z (identity quaternion), viewer on +z: N.L = 1.
        let (p, s) = setup.shade(&luts, [0.0, 0.0, 0.0, 1.0], [0.0, 0.0, 2.0], [0; 4]);
        assert_eq!(p, [200, 110, 50, 255]);
        // specular1 (1, 0, 0) * D1 0.5 * RR (disabled: 1.0).
        assert_eq!(s, [128, 0, 0, 255]);
        // Light from behind: no diffuse, only the global ambient.
        let (p, _) = setup.shade(&luts, [1.0, 0.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0; 4]);
        assert_eq!(p, [0, 10, 0, 255]);
    }
}
