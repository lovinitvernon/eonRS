//! Vertex attribute loading: the twelve attribute buffer loaders and fixed attributes.
//!
//! `ATTRIBBUFFERS_FORMAT_LOW/HIGH` give each attribute's component type and count, which
//! attributes are fixed (taken from the default attribute values) and how many attributes
//! there are. Each loader (`ATTRIBBUFFERi_OFFSET/CONFIG1/CONFIG2`) lists the attributes
//! interleaved in its buffer, with padding entries 0xC-0xF for 4/8/12/16 bytes. Elements
//! are aligned to their own size inside a vertex. Integer components load as their plain
//! value (scaling is the shader's job). Attribute `i` goes to the input register the
//! permutation registers name.

use crate::regs::{id, input_register};
use crate::GpuMem;

#[derive(Debug, Clone, Copy, Default)]
struct Source {
    addr: u32,
    stride: u32,
    /// Component type: 0 s8, 1 u8, 2 s16, 3 f32.
    kind: u32,
    count: u32,
}

pub struct Loader {
    pub base: u32,
    sources: [Option<Source>; 12],
    fixed: [Option<[f32; 4]>; 12],
    attributes: usize,
}

fn element_size(kind: u32) -> u32 {
    match kind {
        0 | 1 => 1,
        2 => 2,
        _ => 4,
    }
}

impl Loader {
    pub fn new(regs: &[u32], defaults: &[[f32; 4]; 16]) -> Self {
        let base = ((regs[id::ATTRIBBUFFERS_LOC as usize] >> 1) & 0x0FFF_FFFF) * 16;
        let low = regs[id::ATTRIBBUFFERS_FORMAT_LOW as usize];
        let high = regs[id::ATTRIBBUFFERS_FORMAT_HIGH as usize];
        let format = u64::from(low) | (u64::from(high & 0xFFFF) << 32);
        let attributes = ((high >> 28) + 1) as usize;
        let kind = |a: u32| ((format >> (4 * a)) & 3) as u32;
        let count = |a: u32| (((format >> (4 * a + 2)) & 3) + 1) as u32;

        let mut sources = [None; 12];
        for l in 0..12u32 {
            let r = (id::ATTRIBBUFFER0_OFFSET + 3 * l) as usize;
            let (offset, cfg_lo, cfg_hi) = (regs[r] & 0x0FFF_FFFF, regs[r + 1], regs[r + 2]);
            let components = cfg_hi >> 28;
            let stride = (cfg_hi >> 16) & 0xFF;
            let list = u64::from(cfg_lo) | (u64::from(cfg_hi & 0xFFFF) << 32);
            let mut at = 0u32;
            for c in 0..components.min(12) {
                let a = ((list >> (4 * c)) & 0xF) as u32;
                if a < 12 {
                    let size = element_size(kind(a));
                    at = at.div_ceil(size) * size;
                    sources[a as usize] = Some(Source { addr: base.wrapping_add(offset).wrapping_add(at), stride, kind: kind(a), count: count(a) });
                    at += size * count(a);
                } else {
                    at = at.div_ceil(4) * 4 + (a - 11) * 4;
                }
            }
        }
        let fixed_mask = (high >> 16) & 0xFFF;
        let fixed = std::array::from_fn(|a| (fixed_mask >> a & 1 != 0 || sources[a].is_none()).then(|| defaults[a]));
        Self { base, sources, fixed, attributes }
    }

    /// Input registers v0-v15 for vertex `index`.
    pub fn load(&self, index: u32, regs: &[u32], mem: &mut dyn GpuMem) -> [[f32; 4]; 16] {
        let mut input = [[0.0, 0.0, 0.0, 1.0]; 16];
        for a in 0..self.attributes.min(12) {
            let value = match (self.fixed[a], self.sources[a]) {
                (Some(v), _) => v,
                (None, Some(s)) => {
                    let mut v = [0.0, 0.0, 0.0, 1.0];
                    let size = element_size(s.kind);
                    let mut raw = [0u8; 16];
                    let n = (size * s.count) as usize;
                    if mem.read(s.addr.wrapping_add(index.wrapping_mul(s.stride)), &mut raw[..n]) {
                        for (c, slot) in v.iter_mut().enumerate().take(s.count as usize) {
                            let b = &raw[c * size as usize..];
                            *slot = match s.kind {
                                0 => f32::from(b[0] as i8),
                                1 => f32::from(b[0]),
                                2 => f32::from(i16::from_le_bytes([b[0], b[1]])),
                                _ => f32::from_le_bytes([b[0], b[1], b[2], b[3]]),
                            };
                        }
                    }
                    v
                }
                (None, None) => [0.0, 0.0, 0.0, 1.0],
            };
            input[input_register(regs, a)] = value;
        }
        input
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>);
    impl GpuMem for Ram {
        fn read(&mut self, paddr: u32, out: &mut [u8]) -> bool {
            let a = paddr as usize;
            match self.0.get(a..a + out.len()) {
                Some(s) => {
                    out.copy_from_slice(s);
                    true
                }
                None => false,
            }
        }
        fn write(&mut self, _: u32, _: &[u8]) -> bool {
            false
        }
    }

    #[test]
    fn interleaved_float_and_byte_attributes() {
        // Vertex: float xyz at 0, padding 4, u8 rgba at 16; stride 20. Two vertices.
        let mut ram = vec![0u8; 0x200];
        for (v, base) in [(0usize, 0x100usize), (1, 0x114)] {
            for c in 0..3 {
                ram[base + 4 * c..base + 4 * c + 4].copy_from_slice(&((v * 10 + c) as f32).to_le_bytes());
            }
            ram[base + 16..base + 20].copy_from_slice(&[1, 2, 3, 4]);
        }
        let mut regs = vec![0u32; crate::regs::COUNT];
        regs[id::ATTRIBBUFFERS_LOC as usize] = (0x100 / 16) << 1;
        // attr0: f32 x3 (type 3, count-1 = 2 -> 0xB); attr1: u8 x4 (type 1, 3 -> 0xD)
        regs[id::ATTRIBBUFFERS_FORMAT_LOW as usize] = 0xDB;
        regs[id::ATTRIBBUFFERS_FORMAT_HIGH as usize] = 1 << 28;
        let r = id::ATTRIBBUFFER0_OFFSET as usize;
        regs[r] = 0;
        regs[r + 1] = 0x1C0; // attr0, pad 4, attr1
        regs[r + 2] = (3 << 28) | (20 << 16);
        regs[id::VSH_ATTRIBUTES_PERMUTATION_LOW as usize] = 0x10;
        let loader = Loader::new(&regs, &[[0.0, 0.0, 0.0, 1.0]; 16]);
        let v1 = loader.load(1, &regs, &mut Ram(ram));
        assert_eq!(v1[0], [10.0, 11.0, 12.0, 1.0]);
        assert_eq!(v1[1], [1.0, 2.0, 3.0, 4.0]);
    }
}
