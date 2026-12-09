//! The PICA200's 24-bit float (1 sign, 7 exponent, 16 mantissa bits, bias 63) and the
//! packing of four of them into three command words.

/// Convert a float1.7.16 value to f32. Zero mantissa and exponent is zero (the PICA has no
/// negative zero); otherwise the exponent is rebiased and the mantissa widened.
pub fn f24_to_f32(raw: u32) -> f32 {
    let raw = raw & 0xFF_FFFF;
    if raw & 0x7F_FFFF == 0 {
        return 0.0;
    }
    let sign = (raw >> 23) & 1;
    let exp = (raw >> 16) & 0x7F;
    let mant = raw & 0xFFFF;
    f32::from_bits((sign << 31) | ((exp + 64) << 23) | (mant << 7))
}

/// Unpack four float24 values written as three words (as `FIXEDATTRIB_DATA` and 24-bit
/// `FLOATUNIFORM_DATA` are): the first word holds w and the top of z, the last word x.
/// Returns `[x, y, z, w]`.
pub fn unpack_vec4(w: &[u32; 3]) -> [f32; 4] {
    let ww = w[0] >> 8;
    let z = ((w[0] & 0xFF) << 16) | (w[1] >> 16);
    let y = ((w[1] & 0xFFFF) << 8) | (w[2] >> 24);
    let x = w[2] & 0xFF_FFFF;
    [f24_to_f32(x), f24_to_f32(y), f24_to_f32(z), f24_to_f32(ww)]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// f32 -> float24 by truncation, for building test words.
    fn f32_to_f24(v: f32) -> u32 {
        if v == 0.0 {
            return 0;
        }
        let b = v.to_bits();
        let exp = ((b >> 23) & 0xFF) as i32 - 64;
        ((b >> 31) << 23) | ((exp as u32 & 0x7F) << 16) | ((b >> 7) & 0xFFFF)
    }

    #[test]
    fn converts_common_values() {
        for v in [1.0f32, -1.0, 0.5, 2.0, 255.0, -0.25, 1.0 / 3.0] {
            let back = f24_to_f32(f32_to_f24(v));
            assert!((back - v).abs() <= v.abs() / 65536.0, "{v} -> {back}");
        }
        assert_eq!(f24_to_f32(0x80_0000), 0.0);
        assert_eq!(f24_to_f32(0x3F_0000), 1.0);
    }

    #[test]
    fn unpacks_three_words() {
        let (x, y, z, w) = (f32_to_f24(1.0), f32_to_f24(2.0), f32_to_f24(3.0), f32_to_f24(4.0));
        let words = [(w << 8) | (z >> 16), ((z & 0xFFFF) << 16) | (y >> 8), ((y & 0xFF) << 24) | x];
        assert_eq!(unpack_vec4(&words), [1.0, 2.0, 3.0, 4.0]);
    }
}
