// Random ARMv6 media/DSP sequences shared by build.rs (lifted at build time) and
// tests/diff_media.rs (run against arm_ref). Deterministic; independent of game assets.
// The same instruction mix is cross-checked against Unicorn by
// `scripts/verify_arm_ref_unicorn.py --parts media`.
#![allow(dead_code)]

pub const MEDIA_SEQUENCES: usize = 200;

pub struct Lcg(pub u64);

impl Lcg {
    pub fn next_u32(&mut self) -> u32 {
        self.0 = self.0.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        (self.0 >> 32) as u32
    }
    pub fn below(&mut self, n: u32) -> u32 {
        self.next_u32() % n
    }
    pub fn pick<T: Copy>(&mut self, xs: &[T]) -> T {
        xs[self.below(xs.len() as u32) as usize]
    }
}

/// Register values biased toward lane boundaries so saturation and GE edges are hit.
pub fn media_reg(rng: &mut Lcg) -> u32 {
    match rng.below(5) {
        0 | 1 => rng.next_u32(),
        2 => rng.pick(&[0, 1, 0x7F, 0x80, 0xFF, 0x7FFF, 0x8000, 0xFFFF, 0x7FFF_FFFF, 0x8000_0000, 0xFFFF_FFFF]),
        3 => {
            let h = [0x0000u32, 0x0001, 0x7FFF, 0x8000, 0xFFFF, 0x8001];
            (rng.pick(&h) << 16) | rng.pick(&[0x0000, 0x0001, 0x7FFF, 0x8000, 0xFFFF, 0x7FFE])
        }
        _ => {
            let b = [0x00u32, 0x01, 0x7F, 0x80, 0xFF, 0xFE];
            (0..4).fold(0, |acc, i| acc | rng.pick(&b) << (8 * i))
        }
    }
}

/// One random sequence on r0..r8 ending in `bx lr`.
pub fn media_sequence(rng: &mut Lcg) -> Vec<u32> {
    let len = 8 + rng.below(9);
    let mut words = Vec::new();
    let r = |rng: &mut Lcg| rng.below(9);
    let two = |rng: &mut Lcg| {
        let a = rng.below(9);
        let mut b = rng.below(9);
        while b == a {
            b = rng.below(9);
        }
        (a, b)
    };
    for _ in 0..len {
        let cond = if rng.below(4) < 3 { 0xE } else { rng.below(14) };
        let c = cond << 28;
        let w = match rng.below(17) {
            0 => {
                let prefix = rng.pick(&[1, 2, 3, 5, 6, 7]);
                let op = rng.pick(&[0, 1, 2, 3, 4, 7]);
                c | 0x0600_0F10 | prefix << 20 | r(rng) << 16 | r(rng) << 12 | op << 5 | r(rng)
            }
            1 => c | 0x0680_0FB0 | r(rng) << 16 | r(rng) << 12 | r(rng),
            2 => c | 0x0680_0010 | r(rng) << 16 | r(rng) << 12 | rng.below(32) << 7 | rng.below(2) << 6 | r(rng),
            3 => c | 0x06A0_0010 | rng.below(2) << 22 | rng.below(32) << 16 | r(rng) << 12 | rng.below(32) << 7 | rng.below(2) << 6 | r(rng),
            4 => c | 0x06A0_0F30 | rng.below(2) << 22 | rng.below(16) << 16 | r(rng) << 12 | r(rng),
            5 => c | rng.pick(&[0x06BF_0F30, 0x06BF_0FB0, 0x06FF_0FB0]) | r(rng) << 12 | r(rng),
            6 => {
                let rn = if rng.below(2) == 0 { 15 } else { r(rng) };
                c | 0x0680_0070 | rng.pick(&[0, 2, 3, 4, 6, 7]) << 20 | rn << 16 | r(rng) << 12 | rng.below(4) << 10 | r(rng)
            }
            7 => {
                let ra = if rng.below(2) == 0 { 15 } else { r(rng) };
                c | 0x0780_0010 | r(rng) << 16 | ra << 12 | r(rng) << 8 | r(rng)
            }
            8 => {
                let op = rng.below(4);
                let x = rng.below(2);
                let (hi, lo) = if op == 2 { two(rng) } else { (r(rng), if op == 3 || (op == 1 && x == 1) { 0 } else { r(rng) }) };
                c | 0x0100_0080 | op << 21 | hi << 16 | lo << 12 | r(rng) << 8 | rng.below(2) << 6 | x << 5 | r(rng)
            }
            9 => {
                let long = rng.below(2);
                let (hi, lo) = if long == 1 { two(rng) } else { (r(rng), if rng.below(2) == 0 { 15 } else { r(rng) }) };
                c | 0x0700_0010 | long << 22 | hi << 16 | lo << 12 | r(rng) << 8 | rng.below(2) << 6 | rng.below(2) << 5 | r(rng)
            }
            10 => {
                let sub = rng.below(2);
                let ra = if sub == 1 || rng.below(2) == 0 { r(rng) } else { 15 };
                c | 0x0750_0010 | r(rng) << 16 | ra << 12 | r(rng) << 8 | if sub == 1 { 0xC0 } else { 0 } | rng.below(2) << 5 | r(rng)
            }
            11 => c | 0x0100_0050 | rng.below(4) << 21 | r(rng) << 16 | r(rng) << 12 | r(rng),
            12 => {
                let (hi, lo) = two(rng);
                c | 0x0040_0090 | hi << 16 | lo << 12 | r(rng) << 8 | r(rng)
            }
            13 => {
                let mask = rng.pick(&[8, 4, 12]);
                if rng.below(2) == 0 {
                    c | 0x0120_F000 | mask << 16 | r(rng)
                } else {
                    c | 0x0320_F000 | mask << 16 | rng.below(16) << 8 | rng.below(256)
                }
            }
            14 => {
                let rd = r(rng);
                words.push(c | 0x010F_0000 | rd << 12); // MRS rd, APSR
                0xE1A0_0820 | rd << 12 | rd // LSR #16
            }
            15 => {
                let (hi, lo) = two(rng);
                c | 0x0080_0090 | rng.below(4) << 21 | rng.below(2) << 20 | hi << 16 | lo << 12 | r(rng) << 8 | r(rng)
            }
            _ => {
                let op = rng.pick(&[0x4, 0x2, 0xA]);
                0xE010_0000 | op << 21 | r(rng) << 16 | if op == 0xA { 0 } else { r(rng) } << 12 | r(rng)
            }
        };
        words.push(w);
    }
    words.push(0xE12F_FF1E);
    words
}

/// All sequences, seeded deterministically.
pub fn media_sequences() -> Vec<Vec<u32>> {
    let mut rng = Lcg(0x5EED_0008);
    (0..MEDIA_SEQUENCES).map(|_| media_sequence(&mut rng)).collect()
}
