//! ARMv6 media / DSP instruction semantics called from lifted code: parallel
//! add/subtract with GE flags, SEL, saturation, sum of absolute differences, signed
//! halfword and dual multiplies, Q-flag arithmetic. Lane and kind selectors are the raw
//! encoding fields so generated code passes constants and LLVM folds the matches.

use crate::CpuState;

/// Parallel add/subtract `kind` (bits 22:20 of the ARM encoding).
pub mod kind {
    pub const S: u8 = 1;
    pub const Q: u8 = 2;
    pub const SH: u8 = 3;
    pub const U: u8 = 5;
    pub const UQ: u8 = 6;
    pub const UH: u8 = 7;
}

/// Parallel add/subtract operation (bits 7:5 of the ARM encoding).
pub mod op {
    pub const ADD16: u8 = 0;
    pub const ASX: u8 = 1;
    pub const SAX: u8 = 2;
    pub const SUB16: u8 = 3;
    pub const ADD8: u8 = 4;
    pub const SUB8: u8 = 7;
}

#[inline]
fn lane(x: u32, i: u32, bits: u32, signed: bool) -> i64 {
    let v = (x >> (i * bits)) & ((1u32 << bits) - 1);
    if signed {
        let sh = 32 - bits;
        (((v << sh) as i32) >> sh) as i64
    } else {
        v as i64
    }
}

/// `{S,Q,SH,U,UQ,UH}{ADD16,ASX,SAX,SUB16,ADD8,SUB8} Rd, Rn, Rm`. Only the plain `S`/`U`
/// forms write the GE flags.
#[inline]
pub fn parallel(cpu: &mut CpuState, kind: u8, op: u8, n: u32, m: u32) -> u32 {
    let bits = if op >= op::ADD8 { 8 } else { 16 };
    let lanes = 32 / bits;
    let signed = kind & 4 == 0;
    let mode = kind & 3; // 1 = modular + GE, 2 = saturating, 3 = halving
    let mut result = 0u32;
    let mut ge = 0u8;
    for i in 0..lanes {
        // ASX: lane 0 = Rn.lo - Rm.hi, lane 1 = Rn.hi + Rm.lo; SAX the opposite.
        let (a, b, add) = match op {
            op::ASX => (lane(n, i, 16, signed), lane(m, 1 - i, 16, signed), i == 1),
            op::SAX => (lane(n, i, 16, signed), lane(m, 1 - i, 16, signed), i == 0),
            op::ADD16 | op::ADD8 => (lane(n, i, bits, signed), lane(m, i, bits, signed), true),
            _ => (lane(n, i, bits, signed), lane(m, i, bits, signed), false),
        };
        let r = if add { a + b } else { a - b };
        let out = match mode {
            1 => {
                let set = if signed || !add { r >= 0 } else { r >= 1i64 << bits };
                if set {
                    ge |= if bits == 8 { 1 << i } else { 0b11 << (2 * i) };
                }
                r
            }
            2 => {
                let (lo, hi) = if signed { (-(1i64 << (bits - 1)), (1i64 << (bits - 1)) - 1) } else { (0, (1i64 << bits) - 1) };
                r.clamp(lo, hi)
            }
            _ => r >> 1,
        };
        result |= ((out as u32) & ((1u32 << bits) - 1)) << (i * bits);
    }
    if mode == 1 {
        cpu.ge = ge;
    }
    result
}

/// `SEL Rd, Rn, Rm`: byte `i` from `Rn` when `GE[i]` is set, else from `Rm`.
#[inline]
pub fn sel(cpu: &CpuState, n: u32, m: u32) -> u32 {
    let mut mask = 0u32;
    for i in 0..4 {
        if cpu.ge & (1 << i) != 0 {
            mask |= 0xFF << (8 * i);
        }
    }
    (n & mask) | (m & !mask)
}

#[inline]
fn signed_sat(cpu: &mut CpuState, v: i64, bits: u32) -> i64 {
    let hi = (1i64 << (bits - 1)) - 1;
    let lo = -(1i64 << (bits - 1));
    if v > hi || v < lo {
        cpu.q = true;
    }
    v.clamp(lo, hi)
}

#[inline]
fn unsigned_sat(cpu: &mut CpuState, v: i64, bits: u32) -> i64 {
    let hi = (1i64 << bits) - 1;
    if v > hi || v < 0 {
        cpu.q = true;
    }
    v.clamp(0, hi)
}

/// `SSAT Rd, #bits, <shifted Rn>` (`bits` in 1..=32).
#[inline]
pub fn ssat(cpu: &mut CpuState, v: u32, bits: u32) -> u32 {
    signed_sat(cpu, v as i32 as i64, bits) as u32
}

/// `USAT Rd, #bits, <shifted Rn>` (`bits` in 0..=31).
#[inline]
pub fn usat(cpu: &mut CpuState, v: u32, bits: u32) -> u32 {
    unsigned_sat(cpu, v as i32 as i64, bits) as u32
}

/// `SSAT16 Rd, #bits, Rn` (`bits` in 1..=16).
#[inline]
pub fn ssat16(cpu: &mut CpuState, v: u32, bits: u32) -> u32 {
    let lo = signed_sat(cpu, v as u16 as i16 as i64, bits) as u32 & 0xFFFF;
    let hi = signed_sat(cpu, (v >> 16) as u16 as i16 as i64, bits) as u32 & 0xFFFF;
    lo | (hi << 16)
}

/// `USAT16 Rd, #bits, Rn` (`bits` in 0..=15).
#[inline]
pub fn usat16(cpu: &mut CpuState, v: u32, bits: u32) -> u32 {
    let lo = unsigned_sat(cpu, v as u16 as i16 as i64, bits) as u32 & 0xFFFF;
    let hi = unsigned_sat(cpu, (v >> 16) as u16 as i16 as i64, bits) as u32 & 0xFFFF;
    lo | (hi << 16)
}

/// `USAD8`: sum of absolute byte differences.
#[inline]
pub fn usad8(n: u32, m: u32) -> u32 {
    (0..4).map(|i| ((n >> (8 * i)) as u8).abs_diff((m >> (8 * i)) as u8) as u32).sum()
}

/// Add two signed words, setting Q on signed overflow (SMLAxy, SMLAWy, SMLAD, ...).
#[inline]
pub fn add_q(cpu: &mut CpuState, a: u32, b: u32) -> u32 {
    let (r, o) = (a as i32).overflowing_add(b as i32);
    if o {
        cpu.q = true;
    }
    r as u32
}

/// Signed 16-bit half of `x` (`top` selects bits 31:16).
#[inline]
pub fn half(x: u32, top: bool) -> i32 {
    (if top { x >> 16 } else { x }) as u16 as i16 as i32
}

/// `SMLAD`/`SMUAD`/`SMLSD`/`SMUSD`: `Rn.lo*Rm'.lo ± Rn.hi*Rm'.hi [+ Ra]` where
/// `Rm'` is `Rm` rotated by 16 when `swap` (the X suffix). Q is set when the infinitely
/// precise result does not fit in 32 bits; `SMUSD` cannot overflow.
#[inline]
pub fn dual_mul(cpu: &mut CpuState, n: u32, m: u32, acc: Option<u32>, sub: bool, swap: bool) -> u32 {
    let m = if swap { m.rotate_right(16) } else { m };
    let p1 = half(n, false) as i64 * half(m, false) as i64;
    let p2 = half(n, true) as i64 * half(m, true) as i64;
    let r = if sub { p1 - p2 } else { p1 + p2 } + acc.map_or(0, |a| a as i32 as i64);
    if r != r as i32 as i64 {
        cpu.q = true;
    }
    r as u32
}

/// `SMLALD`/`SMLSLD`: 64-bit accumulate of the dual products (no Q).
#[inline]
pub fn dual_mul_long(n: u32, m: u32, acc: u64, sub: bool, swap: bool) -> u64 {
    let m = if swap { m.rotate_right(16) } else { m };
    let p1 = half(n, false) as i64 * half(m, false) as i64;
    let p2 = half(n, true) as i64 * half(m, true) as i64;
    acc.wrapping_add((if sub { p1 - p2 } else { p1 + p2 }) as u64)
}

/// `SMMUL`/`SMMLA`/`SMMLS` (+R): top word of `(Ra << 32) ± Rn * Rm [+ 0x8000_0000]`.
#[inline]
pub fn most_sig_mul(n: u32, m: u32, acc: u32, sub: bool, round: bool) -> u32 {
    let p = (n as i32 as i64).wrapping_mul(m as i32 as i64);
    let a = ((acc as u64) << 32) as i64;
    let mut r = if sub { a.wrapping_sub(p) } else { a.wrapping_add(p) };
    if round {
        r = r.wrapping_add(0x8000_0000);
    }
    (r >> 32) as u32
}

/// `QADD`/`QSUB`/`QDADD`/`QDSUB Rd, Rm, Rn` (`op` = bits 22:21).
#[inline]
pub fn qarith(cpu: &mut CpuState, op: u8, m: u32, n: u32) -> u32 {
    let n = if op & 2 != 0 { signed_sat(cpu, 2 * (n as i32 as i64), 32) } else { n as i32 as i64 };
    let m = m as i32 as i64;
    signed_sat(cpu, if op & 1 != 0 { m - n } else { m + n }, 32) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parallel_ge_and_saturation() {
        let mut cpu = CpuState::default();
        // UADD8 carries set GE for lanes that overflow.
        assert_eq!(parallel(&mut cpu, kind::U, op::ADD8, 0xFF01_80FF, 0x0101_8001), 0x0002_0000);
        assert_eq!(cpu.ge, 0b1011);
        // SSUB16: GE per halfword when the result is >= 0.
        assert_eq!(parallel(&mut cpu, kind::S, op::SUB16, 0x0001_0000, 0x0002_0000), 0xFFFF_0000);
        assert_eq!(cpu.ge, 0b0011);
        assert_eq!(sel(&cpu, 0xAABB_CCDD, 0x1122_3344), 0x1122_CCDD);
        // UQSUB8 saturates at 0; QADD16 at the signed limits; no GE writes.
        assert_eq!(parallel(&mut cpu, kind::UQ, op::SUB8, 0x1020_3040, 0x2010_4030), 0x0010_0010);
        assert_eq!(parallel(&mut cpu, kind::Q, op::ADD16, 0x7FFF_8000, 0x0001_FFFF), 0x7FFF_8000);
        assert_eq!(cpu.ge, 0b0011);
        // SHASX halves.
        assert_eq!(parallel(&mut cpu, kind::SH, op::ASX, 0x0004_0006, 0x0002_0002), 0x0003_0002);
        assert!(!cpu.q);
        assert_eq!(ssat(&mut cpu, 0x0001_0000, 16), 0x7FFF);
        assert!(cpu.q);
        assert_eq!(usad8(0x0110_FF00, 0x0201_00FF), 1 + 15 + 255 + 255);
        assert_eq!(most_sig_mul(0x8000_0000, 0x8000_0000, 0, false, false), 0x4000_0000);
        cpu.q = false;
        assert_eq!(dual_mul(&mut cpu, 0x8000_8000, 0x8000_8000, None, false, false), 0x8000_0000);
        assert!(cpu.q);
    }
}
