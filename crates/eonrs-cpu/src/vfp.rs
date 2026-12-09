//! Bit-exact VFPv2 IEEE-754 arithmetic primitives (ARM11 MPCore / VFP11 semantics).
//!
//! Every operation takes raw bit patterns plus `&mut fpscr` and returns raw bits, honouring:
//! - FPSCR.RMode (bits 23:22: RN, RP, RM, RZ),
//! - FPSCR.FZ (bit 24): denormal inputs are flushed to signed zero (sets IDC, bit 7) and
//!   results that are tiny *before rounding* are flushed to signed zero (sets UFC only),
//! - FPSCR.DN (bit 25): every NaN result becomes the default NaN (`0x7FC00000` /
//!   `0x7FF8000000000000`),
//! - ARM NaN propagation (`FPProcessNaNs`): first signalling NaN of (op1, op2), then first
//!   quiet NaN; signalling NaNs are quietened,
//! - cumulative exception flags IOC/DZC/OFC/UFC/IXC/IDC (bits 0/1/2/3/4/7), with tininess
//!   detected before rounding.
//!
//! Exceptions are never trapped (the trap-enable bits are not implemented, matching the
//! Unicorn/QEMU ARM1176 model used for cross-checking). Short-vector mode (FPSCR.LEN /
//! STRIDE) is not modelled: all operations are scalar.
//!
//! This module is shared by lifted code and by `eonrs-diff::arm_ref`; instruction decoding
//! and register/memory plumbing are implemented independently in each, and this core is
//! cross-checked bit-for-bit against Unicorn by `scripts/verify_arm_ref_unicorn.py`.

pub const FPSCR_IOC: u32 = 1 << 0;
pub const FPSCR_DZC: u32 = 1 << 1;
pub const FPSCR_OFC: u32 = 1 << 2;
pub const FPSCR_UFC: u32 = 1 << 3;
pub const FPSCR_IXC: u32 = 1 << 4;
pub const FPSCR_IDC: u32 = 1 << 7;
pub const FPSCR_FZ: u32 = 1 << 24;
pub const FPSCR_DN: u32 = 1 << 25;
/// Bits writable through `VMSR FPSCR, Rt` (NZCV, QC, AHP, DN, FZ, RMode, STRIDE, LEN,
/// cumulative flags). Trap enables and reserved bits read as zero.
pub const FPSCR_WRITE_MASK: u32 = 0xFFF7_009F;

pub const DEFAULT_NAN32: u32 = 0x7FC0_0000;
pub const DEFAULT_NAN64: u64 = 0x7FF8_0000_0000_0000;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Rounding {
    Nearest,
    PlusInf,
    MinusInf,
    Zero,
}

fn rounding(fpscr: u32) -> Rounding {
    match (fpscr >> 22) & 3 {
        0 => Rounding::Nearest,
        1 => Rounding::PlusInf,
        2 => Rounding::MinusInf,
        _ => Rounding::Zero,
    }
}

#[derive(Clone, Copy)]
struct Fmt {
    frac: u32,
    exp_bits: u32,
}

const F32: Fmt = Fmt { frac: 23, exp_bits: 8 };
const F64: Fmt = Fmt { frac: 52, exp_bits: 11 };

impl Fmt {
    fn bias(self) -> i32 {
        (1 << (self.exp_bits - 1)) - 1
    }
    fn exp_max(self) -> u64 {
        (1u64 << self.exp_bits) - 1
    }
    fn sign_bit(self) -> u64 {
        1u64 << (self.frac + self.exp_bits)
    }
    fn frac_mask(self) -> u64 {
        (1u64 << self.frac) - 1
    }
    fn quiet_bit(self) -> u64 {
        1u64 << (self.frac - 1)
    }
    fn default_nan(self) -> u64 {
        (self.exp_max() << self.frac) | self.quiet_bit()
    }
    fn inf(self, sign: bool) -> u64 {
        (if sign { self.sign_bit() } else { 0 }) | (self.exp_max() << self.frac)
    }
    fn max_finite(self, sign: bool) -> u64 {
        (if sign { self.sign_bit() } else { 0 }) | ((self.exp_max() - 1) << self.frac) | self.frac_mask()
    }
    fn zero(self, sign: bool) -> u64 {
        if sign {
            self.sign_bit()
        } else {
            0
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Class {
    Zero,
    Finite,
    Inf,
    QNaN,
    SNaN,
}

#[derive(Clone, Copy)]
struct Unpacked {
    bits: u64,
    sign: bool,
    class: Class,
    /// Finite non-zero value is `mant * 2^exp`.
    mant: u64,
    exp: i32,
}

impl Unpacked {
    fn is_nan(&self) -> bool {
        matches!(self.class, Class::QNaN | Class::SNaN)
    }
}

/// `FPUnpack`: classify `bits`, flushing denormal inputs to zero when FPSCR.FZ is set.
fn unpack(f: Fmt, bits: u64, fpscr: &mut u32) -> Unpacked {
    let sign = bits & f.sign_bit() != 0;
    let e = (bits >> f.frac) & f.exp_max();
    let frac = bits & f.frac_mask();
    let mut u = Unpacked { bits, sign, class: Class::Finite, mant: 0, exp: 0 };
    if e == 0 {
        if frac == 0 {
            u.class = Class::Zero;
        } else if *fpscr & FPSCR_FZ != 0 {
            *fpscr |= FPSCR_IDC;
            u.class = Class::Zero;
            u.bits = f.zero(sign);
        } else {
            u.mant = frac;
            u.exp = 1 - f.bias() - f.frac as i32;
        }
    } else if e == f.exp_max() {
        u.class = if frac == 0 {
            Class::Inf
        } else if frac & f.quiet_bit() != 0 {
            Class::QNaN
        } else {
            Class::SNaN
        };
    } else {
        u.mant = frac | (1u64 << f.frac);
        u.exp = e as i32 - f.bias() - f.frac as i32;
    }
    u
}

fn default_nan_or(f: Fmt, bits: u64, fpscr: u32) -> u64 {
    if fpscr & FPSCR_DN != 0 {
        f.default_nan()
    } else {
        bits
    }
}

/// `FPProcessNaN` for a single NaN operand.
fn process_nan(f: Fmt, a: &Unpacked, fpscr: &mut u32) -> u64 {
    let mut bits = a.bits;
    if a.class == Class::SNaN {
        *fpscr |= FPSCR_IOC;
        bits |= f.quiet_bit();
    }
    default_nan_or(f, bits, *fpscr)
}

/// `FPProcessNaNs`: returns `Some(result)` if either operand is a NaN.
fn process_nans(f: Fmt, a: &Unpacked, b: &Unpacked, fpscr: &mut u32) -> Option<u64> {
    if a.class == Class::SNaN {
        Some(process_nan(f, a, fpscr))
    } else if b.class == Class::SNaN {
        Some(process_nan(f, b, fpscr))
    } else if a.class == Class::QNaN {
        Some(process_nan(f, a, fpscr))
    } else if b.class == Class::QNaN {
        Some(process_nan(f, b, fpscr))
    } else {
        None
    }
}

fn shift_right_jam(v: u128, n: u32) -> u128 {
    if n == 0 {
        v
    } else if n >= 128 {
        u128::from(v != 0)
    } else {
        (v >> n) | u128::from(v & ((1u128 << n) - 1) != 0)
    }
}

/// `FPRound`: round `mant * 2^exp` (plus an infinitesimal if `sticky`) to format `f`.
fn round_pack(f: Fmt, sign: bool, mant: u128, exp: i32, sticky: bool, fpscr: &mut u32) -> u64 {
    debug_assert!(mant != 0);
    let frac = f.frac as i32;
    let msb = 127 - mant.leading_zeros() as i32;
    let e_lead = exp + msb;
    let biased = e_lead + f.bias();
    let tiny = biased <= 0;
    if tiny && *fpscr & FPSCR_FZ != 0 {
        *fpscr |= FPSCR_UFC;
        return f.zero(sign);
    }
    let min_lsb_exp = 1 - f.bias() - frac;
    let lsb_exp = (e_lead - frac).max(min_lsb_exp);
    let shift = lsb_exp - exp;
    let (mut q, rem_nonzero, above_half, at_half) = if shift <= 0 {
        (mant << (-shift) as u32, false, false, false)
    } else if shift >= 128 {
        (0u128, true, false, false)
    } else {
        let s = shift as u32;
        let rem = mant & ((1u128 << s) - 1);
        let half = 1u128 << (s - 1);
        (mant >> s, rem != 0, rem > half, rem == half)
    };
    let inexact = rem_nonzero || sticky;
    let round_up = match rounding(*fpscr) {
        Rounding::Nearest => above_half || (at_half && (sticky || q & 1 != 0)),
        Rounding::PlusInf => inexact && !sign,
        Rounding::MinusInf => inexact && sign,
        Rounding::Zero => false,
    };
    q += u128::from(round_up);
    let mut lsb_exp = lsb_exp;
    if q >> (frac + 1) != 0 {
        q >>= 1;
        lsb_exp += 1;
    }
    let out_sign = f.zero(sign);
    let bits = if q >> frac != 0 {
        let biased = lsb_exp + frac + f.bias();
        if biased as i64 >= f.exp_max() as i64 {
            *fpscr |= FPSCR_OFC | FPSCR_IXC;
            let to_inf = match rounding(*fpscr) {
                Rounding::Nearest => true,
                Rounding::PlusInf => !sign,
                Rounding::MinusInf => sign,
                Rounding::Zero => false,
            };
            return if to_inf { f.inf(sign) } else { f.max_finite(sign) };
        }
        out_sign | ((biased as u64) << f.frac) | (q as u64 & f.frac_mask())
    } else {
        out_sign | q as u64
    };
    if inexact {
        *fpscr |= FPSCR_IXC;
        if tiny {
            *fpscr |= FPSCR_UFC;
        }
    }
    bits
}

fn exact_zero_sign(fpscr: u32) -> bool {
    rounding(fpscr) == Rounding::MinusInf
}

fn add_impl(f: Fmt, a_bits: u64, b_bits: u64, negate_b: bool, fpscr: &mut u32) -> u64 {
    let a = unpack(f, a_bits, fpscr);
    let b = unpack(f, b_bits, fpscr);
    if let Some(n) = process_nans(f, &a, &b, fpscr) {
        return n;
    }
    let sa = a.sign;
    let sb = b.sign ^ negate_b;
    match (a.class, b.class) {
        (Class::Inf, Class::Inf) => {
            if sa != sb {
                *fpscr |= FPSCR_IOC;
                f.default_nan()
            } else {
                f.inf(sa)
            }
        }
        (Class::Inf, _) => f.inf(sa),
        (_, Class::Inf) => f.inf(sb),
        (Class::Zero, Class::Zero) => {
            if sa == sb {
                f.zero(sa)
            } else {
                f.zero(exact_zero_sign(*fpscr))
            }
        }
        (Class::Zero, _) => round_pack(f, sb, u128::from(b.mant), b.exp, false, fpscr),
        (_, Class::Zero) => round_pack(f, sa, u128::from(a.mant), a.exp, false, fpscr),
        _ => {
            // Align on the larger exponent with 64 guard bits; the smaller operand is
            // shifted right with a sticky (jam) bit, which is exact for rounding purposes.
            let (hi, lo, s_hi, s_lo) = if a.exp >= b.exp { (a, b, sa, sb) } else { (b, a, sb, sa) };
            let diff = (hi.exp - lo.exp) as u32;
            let big = u128::from(hi.mant) << 64;
            let small = if diff <= 64 {
                u128::from(lo.mant) << (64 - diff)
            } else {
                shift_right_jam(u128::from(lo.mant), diff - 64)
            };
            let exp = hi.exp - 64;
            if s_hi == s_lo {
                round_pack(f, s_hi, big + small, exp, false, fpscr)
            } else if big > small {
                round_pack(f, s_hi, big - small, exp, false, fpscr)
            } else if small > big {
                round_pack(f, s_lo, small - big, exp, false, fpscr)
            } else {
                f.zero(exact_zero_sign(*fpscr))
            }
        }
    }
}

fn mul_impl(f: Fmt, a_bits: u64, b_bits: u64, fpscr: &mut u32) -> u64 {
    let a = unpack(f, a_bits, fpscr);
    let b = unpack(f, b_bits, fpscr);
    if let Some(n) = process_nans(f, &a, &b, fpscr) {
        return n;
    }
    let sign = a.sign ^ b.sign;
    match (a.class, b.class) {
        (Class::Inf, Class::Zero) | (Class::Zero, Class::Inf) => {
            *fpscr |= FPSCR_IOC;
            f.default_nan()
        }
        (Class::Inf, _) | (_, Class::Inf) => f.inf(sign),
        (Class::Zero, _) | (_, Class::Zero) => f.zero(sign),
        _ => round_pack(
            f,
            sign,
            u128::from(a.mant) * u128::from(b.mant),
            a.exp + b.exp,
            false,
            fpscr,
        ),
    }
}

fn div_impl(f: Fmt, a_bits: u64, b_bits: u64, fpscr: &mut u32) -> u64 {
    let a = unpack(f, a_bits, fpscr);
    let b = unpack(f, b_bits, fpscr);
    if let Some(n) = process_nans(f, &a, &b, fpscr) {
        return n;
    }
    let sign = a.sign ^ b.sign;
    match (a.class, b.class) {
        (Class::Inf, Class::Inf) | (Class::Zero, Class::Zero) => {
            *fpscr |= FPSCR_IOC;
            f.default_nan()
        }
        (Class::Inf, _) => f.inf(sign),
        (_, Class::Inf) => f.zero(sign),
        (Class::Zero, _) => f.zero(sign),
        (_, Class::Zero) => {
            *fpscr |= FPSCR_DZC;
            f.inf(sign)
        }
        _ => {
            // Normalise both mantissas to 53 significant bits so the quotient keeps >= 73 bits.
            let (am, ae) = normalise53(a.mant, a.exp);
            let (bm, be) = normalise53(b.mant, b.exp);
            let num = u128::from(am) << 74;
            let den = u128::from(bm);
            let q = num / den;
            let r = num % den;
            round_pack(f, sign, q, ae - be - 74, r != 0, fpscr)
        }
    }
}

fn normalise53(mant: u64, exp: i32) -> (u64, i32) {
    let shift = mant.leading_zeros() as i32 - 11;
    (mant << shift, exp - shift)
}

fn isqrt_rem(v: u128) -> (u128, bool) {
    let mut rem = v;
    let mut root: u128 = 0;
    let mut bit: u128 = 1u128 << 126;
    while bit > v {
        bit >>= 2;
    }
    while bit != 0 {
        if rem >= root + bit {
            rem -= root + bit;
            root = (root >> 1) + bit;
        } else {
            root >>= 1;
        }
        bit >>= 2;
    }
    (root, rem != 0)
}

fn sqrt_impl(f: Fmt, a_bits: u64, fpscr: &mut u32) -> u64 {
    let a = unpack(f, a_bits, fpscr);
    if a.is_nan() {
        return process_nan(f, &a, fpscr);
    }
    match a.class {
        Class::Zero => f.zero(a.sign),
        _ if a.sign => {
            *fpscr |= FPSCR_IOC;
            f.default_nan()
        }
        Class::Inf => f.inf(false),
        _ => {
            let mut m = u128::from(a.mant);
            let mut e = a.exp;
            if e & 1 != 0 {
                m <<= 1;
                e -= 1;
            }
            let bits = 128 - m.leading_zeros();
            let k = (126 - bits) & !1;
            m <<= k;
            e -= k as i32;
            let (root, inexact) = isqrt_rem(m);
            round_pack(f, false, root, e / 2, inexact, fpscr)
        }
    }
}

fn cmp_impl(f: Fmt, a_bits: u64, b_bits: u64, signalling: bool, fpscr: &mut u32) -> u32 {
    let a = unpack(f, a_bits, fpscr);
    let b = unpack(f, b_bits, fpscr);
    if a.is_nan() || b.is_nan() {
        if signalling || a.class == Class::SNaN || b.class == Class::SNaN {
            *fpscr |= FPSCR_IOC;
        }
        return 0b0011;
    }
    let key = |u: &Unpacked| -> i128 {
        if u.class == Class::Zero {
            0
        } else {
            let mag = i128::from(u.bits & !f.sign_bit());
            if u.sign {
                -mag
            } else {
                mag
            }
        }
    };
    let (ka, kb) = (key(&a), key(&b));
    if ka == kb {
        0b0110
    } else if ka < kb {
        0b1000
    } else {
        0b0010
    }
}

fn convert_nan(from: Fmt, to: Fmt, a: &Unpacked, fpscr: &mut u32) -> u64 {
    if a.class == Class::SNaN {
        *fpscr |= FPSCR_IOC;
    }
    if *fpscr & FPSCR_DN != 0 {
        return to.default_nan();
    }
    let payload = a.bits & from.frac_mask();
    let payload = if to.frac >= from.frac {
        payload << (to.frac - from.frac)
    } else {
        payload >> (from.frac - to.frac)
    };
    to.zero(a.sign) | (to.exp_max() << to.frac) | to.quiet_bit() | payload
}

fn convert(from: Fmt, to: Fmt, bits: u64, fpscr: &mut u32) -> u64 {
    let a = unpack(from, bits, fpscr);
    match a.class {
        Class::QNaN | Class::SNaN => convert_nan(from, to, &a, fpscr),
        Class::Inf => to.inf(a.sign),
        Class::Zero => to.zero(a.sign),
        Class::Finite => round_pack(to, a.sign, u128::from(a.mant), a.exp, false, fpscr),
    }
}

fn to_int_impl(f: Fmt, bits: u64, signed: bool, round_to_zero: bool, fpscr: &mut u32) -> u32 {
    let a = unpack(f, bits, fpscr);
    let saturate = |neg: bool| -> u32 {
        match (signed, neg) {
            (true, false) => i32::MAX as u32,
            (true, true) => i32::MIN as u32,
            (false, false) => u32::MAX,
            (false, true) => 0,
        }
    };
    match a.class {
        Class::QNaN | Class::SNaN => {
            *fpscr |= FPSCR_IOC;
            0
        }
        Class::Zero => 0,
        Class::Inf => {
            *fpscr |= FPSCR_IOC;
            saturate(a.sign)
        }
        Class::Finite => {
            let mode = if round_to_zero { Rounding::Zero } else { rounding(*fpscr) };
            let (mag, inexact): (u128, bool) = if a.exp >= 0 {
                if a.exp > 40 {
                    *fpscr |= FPSCR_IOC;
                    return saturate(a.sign);
                }
                (u128::from(a.mant) << a.exp as u32, false)
            } else {
                let s = (-a.exp) as u32;
                let m = u128::from(a.mant);
                let (q, rem, half) = if s >= 100 {
                    (0u128, m, u128::MAX)
                } else {
                    (m >> s, m & ((1u128 << s) - 1), 1u128 << (s - 1))
                };
                let inexact = rem != 0;
                let up = match mode {
                    Rounding::Nearest => rem > half || (rem == half && q & 1 != 0),
                    Rounding::PlusInf => inexact && !a.sign,
                    Rounding::MinusInf => inexact && a.sign,
                    Rounding::Zero => false,
                };
                (q + u128::from(up), inexact)
            };
            let in_range = match (signed, a.sign) {
                (true, false) => mag <= i32::MAX as u128,
                (true, true) => mag <= 1u128 << 31,
                (false, false) => mag <= u32::MAX as u128,
                (false, true) => mag == 0,
            };
            if !in_range {
                *fpscr |= FPSCR_IOC;
                return saturate(a.sign);
            }
            if inexact {
                *fpscr |= FPSCR_IXC;
            }
            if a.sign {
                (mag as u32).wrapping_neg()
            } else {
                mag as u32
            }
        }
    }
}

fn from_int_impl(f: Fmt, v: u32, signed: bool, fpscr: &mut u32) -> u64 {
    let (sign, mag) = if signed && (v as i32) < 0 {
        (true, (v as i32).unsigned_abs())
    } else {
        (false, v)
    };
    if mag == 0 {
        return 0;
    }
    round_pack(f, sign, u128::from(mag), 0, false, fpscr)
}

macro_rules! fmt_ops {
    ($fmt:expr, $t:ty, $add:ident, $sub:ident, $mul:ident, $div:ident, $sqrt:ident, $cmp:ident, $to_int:ident, $from_int:ident, $neg:ident, $abs:ident) => {
        #[inline]
        pub fn $add(a: $t, b: $t, fpscr: &mut u32) -> $t {
            add_impl($fmt, a as u64, b as u64, false, fpscr) as $t
        }
        #[inline]
        pub fn $sub(a: $t, b: $t, fpscr: &mut u32) -> $t {
            add_impl($fmt, a as u64, b as u64, true, fpscr) as $t
        }
        #[inline]
        pub fn $mul(a: $t, b: $t, fpscr: &mut u32) -> $t {
            mul_impl($fmt, a as u64, b as u64, fpscr) as $t
        }
        #[inline]
        pub fn $div(a: $t, b: $t, fpscr: &mut u32) -> $t {
            div_impl($fmt, a as u64, b as u64, fpscr) as $t
        }
        #[inline]
        pub fn $sqrt(a: $t, fpscr: &mut u32) -> $t {
            sqrt_impl($fmt, a as u64, fpscr) as $t
        }
        /// `FPCompare` (`signalling` = VCMPE); returns the FPSCR NZCV nibble.
        #[inline]
        pub fn $cmp(a: $t, b: $t, signalling: bool, fpscr: &mut u32) -> u32 {
            cmp_impl($fmt, a as u64, b as u64, signalling, fpscr)
        }
        /// `FPToFixed` to a 32-bit integer (`round_to_zero` = VCVT, else VCVTR uses RMode).
        #[inline]
        pub fn $to_int(a: $t, signed: bool, round_to_zero: bool, fpscr: &mut u32) -> u32 {
            to_int_impl($fmt, a as u64, signed, round_to_zero, fpscr)
        }
        #[inline]
        pub fn $from_int(v: u32, signed: bool, fpscr: &mut u32) -> $t {
            from_int_impl($fmt, v, signed, fpscr) as $t
        }
        #[inline]
        pub fn $neg(a: $t) -> $t {
            a ^ ($fmt.sign_bit() as $t)
        }
        #[inline]
        pub fn $abs(a: $t) -> $t {
            a & !($fmt.sign_bit() as $t)
        }
    };
}

fmt_ops!(F32, u32, add32, sub32, mul32, div32, sqrt32, cmp32, to_int32_from_f32, f32_from_int, neg32, abs32);
fmt_ops!(F64, u64, add64, sub64, mul64, div64, sqrt64, cmp64, to_int32_from_f64, f64_from_int, neg64, abs64);

/// `VCVT.F64.F32`.
#[inline]
pub fn f32_to_f64(a: u32, fpscr: &mut u32) -> u64 {
    convert(F32, F64, u64::from(a), fpscr)
}

/// `VCVT.F32.F64`.
#[inline]
pub fn f64_to_f32(a: u64, fpscr: &mut u32) -> u32 {
    convert(F64, F32, a, fpscr) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Rng(u64);
    impl Rng {
        fn next(&mut self) -> u64 {
            self.0 ^= self.0 << 13;
            self.0 ^= self.0 >> 7;
            self.0 ^= self.0 << 17;
            self.0
        }
        fn f32_bits(&mut self) -> u32 {
            let r = self.next();
            match r % 8 {
                0 => (r >> 32) as u32 & 0x807F_FFFF, // denormal / zero
                1 => ((r >> 32) as u32 & 0x80FF_FFFF) | 0x3F00_0000,
                _ => (r >> 32) as u32,
            }
        }
        fn f64_bits(&mut self) -> u64 {
            let r = self.next();
            match r % 8 {
                0 => self.next() & 0x800F_FFFF_FFFF_FFFF,
                1 => (self.next() & 0x801F_FFFF_FFFF_FFFF) | 0x3FE0_0000_0000_0000,
                _ => self.next(),
            }
        }
    }

    fn same32(a: u32, b: f32) -> bool {
        a == b.to_bits() || (f32::from_bits(a).is_nan() && b.is_nan())
    }
    fn same64(a: u64, b: f64) -> bool {
        a == b.to_bits() || (f64::from_bits(a).is_nan() && b.is_nan())
    }

    #[test]
    fn round_to_nearest_matches_host_ieee() {
        let mut rng = Rng(0x1234_5678_9ABC_DEF1);
        for _ in 0..200_000 {
            let (a, b) = (rng.f32_bits(), rng.f32_bits());
            let (fa, fb) = (f32::from_bits(a), f32::from_bits(b));
            let mut s = 0;
            assert!(same32(add32(a, b, &mut s), fa + fb), "add32 {a:08X} {b:08X}");
            assert!(same32(sub32(a, b, &mut s), fa - fb), "sub32 {a:08X} {b:08X}");
            assert!(same32(mul32(a, b, &mut s), fa * fb), "mul32 {a:08X} {b:08X}");
            assert!(same32(div32(a, b, &mut s), fa / fb), "div32 {a:08X} {b:08X}");
            assert!(same32(sqrt32(a, &mut s), fa.sqrt()), "sqrt32 {a:08X}");
            assert!(same64(f32_to_f64(a, &mut s), f64::from(fa)), "cvt {a:08X}");

            let (c, d) = (rng.f64_bits(), rng.f64_bits());
            let (fc, fd) = (f64::from_bits(c), f64::from_bits(d));
            assert!(same64(add64(c, d, &mut s), fc + fd), "add64 {c:016X} {d:016X}");
            assert!(same64(sub64(c, d, &mut s), fc - fd), "sub64 {c:016X} {d:016X}");
            assert!(same64(mul64(c, d, &mut s), fc * fd), "mul64 {c:016X} {d:016X}");
            assert!(same64(div64(c, d, &mut s), fc / fd), "div64 {c:016X} {d:016X}");
            assert!(same64(sqrt64(c, &mut s), fc.sqrt()), "sqrt64 {c:016X}");
            assert!(same32(f64_to_f32(c, &mut s), fc as f32), "cvt {c:016X}");

            let i = rng.next() as u32;
            assert_eq!(f32_from_int(i, true, &mut s), (i as i32 as f32).to_bits());
            assert_eq!(f32_from_int(i, false, &mut s), (i as f32).to_bits());
            assert_eq!(f64_from_int(i, true, &mut s), (i as i32 as f64).to_bits());
            if !fa.is_nan() {
                assert_eq!(to_int32_from_f32(a, true, true, &mut s), fa as i32 as u32, "{a:08X}");
                assert_eq!(to_int32_from_f32(a, false, true, &mut s), fa as u32, "{a:08X}");
            }
        }
    }

    #[test]
    fn special_cases_and_flags() {
        let mut s = 0;
        assert_eq!(add32(0x7F80_0000, 0xFF80_0000, &mut s), DEFAULT_NAN32);
        assert_eq!(s, FPSCR_IOC);
        // SNaN in op2 wins over QNaN in op1 and is quietened.
        let mut s = 0;
        assert_eq!(add32(0x7FC0_0001, 0xFF80_0002, &mut s), 0xFFC0_0002);
        assert_eq!(s, FPSCR_IOC);
        // Flush-to-zero on input denormal sets IDC.
        let mut s = FPSCR_FZ;
        assert_eq!(add32(0x0000_0001, 0x8000_0000, &mut s), 0);
        assert_eq!(s, FPSCR_FZ | FPSCR_IDC);
        // Tiny result flushed with UFC and no IXC.
        let mut s = FPSCR_FZ;
        assert_eq!(mul32(0x0080_0000, 0x3F00_0000, &mut s), 0);
        assert_eq!(s, FPSCR_FZ | FPSCR_UFC);
        // Exact denormal result without FZ raises no flags.
        let mut s = 0;
        assert_eq!(mul32(0x0080_0000, 0x3F00_0000, &mut s), 0x0040_0000);
        assert_eq!(s, 0);
        // Round toward zero keeps max finite on overflow.
        let mut s = 3 << 22;
        assert_eq!(mul32(0x7F7F_FFFF, 0x4000_0000, &mut s), 0x7F7F_FFFF);
        assert_eq!(s & 0x1F, FPSCR_OFC | FPSCR_IXC);
        // x - x is -0 when rounding toward minus infinity.
        let mut s = 2 << 22;
        assert_eq!(sub32(0x3F80_0000, 0x3F80_0000, &mut s), 0x8000_0000);
        // Division by zero.
        let mut s = 0;
        assert_eq!(div32(0xBF80_0000, 0, &mut s), 0xFF80_0000);
        assert_eq!(s, FPSCR_DZC);
        // Saturating conversion sets only IOC.
        let mut s = 0;
        assert_eq!(to_int32_from_f32(0x4F80_0001, true, true, &mut s), i32::MAX as u32);
        assert_eq!(s, FPSCR_IOC);
        // VCVTR honours RMode (round to nearest even).
        let mut s = 0;
        assert_eq!(to_int32_from_f32(0x4020_0000, true, false, &mut s), 2);
        assert_eq!(s, FPSCR_IXC);
        // Compare: NaN unordered, VCMPE signals on QNaN.
        let mut s = 0;
        assert_eq!(cmp32(0x7FC0_0000, 0, false, &mut s), 0b0011);
        assert_eq!(s, 0);
        assert_eq!(cmp32(0x7FC0_0000, 0, true, &mut s), 0b0011);
        assert_eq!(s, FPSCR_IOC);
        let mut s = 0;
        assert_eq!(cmp64(0x8000_0000_0000_0000, 0, false, &mut s), 0b0110);
    }
}
