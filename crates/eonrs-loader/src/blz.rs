//! Nintendo 3DS Backwards-LZ (BLZ) decompressor used for compressed ExeFS `.code` binaries.

use crate::{read_u32_le, LoaderError, Result};

/// Decompress a 3DS BLZ-compressed `.code` buffer in memory.
pub fn decompress_blz(input: &[u8]) -> Result<Vec<u8>> {
    if input.len() < 8 {
        return Err(LoaderError::InvalidCodeBin(
            "BLZ buffer too short (< 8 bytes)".to_string(),
        ));
    }

    let len = input.len();
    let top_and_bottom = read_u32_le(input, len - 8).unwrap();
    let extra_size = read_u32_le(input, len - 4).unwrap() as usize;

    let header_size = (top_and_bottom >> 24) as usize;
    let compressed_len = (top_and_bottom & 0x00FF_FFFF) as usize;

    if compressed_len == 0 || extra_size == 0 {
        return Ok(input.to_vec());
    }
    if header_size < 8 || header_size > compressed_len || compressed_len > len {
        return Err(LoaderError::InvalidCodeBin(format!(
            "invalid BLZ footer: len=0x{len:X} compressed_len=0x{compressed_len:X} header_size=0x{header_size:X}"
        )));
    }

    let out_len = len
        .checked_add(extra_size)
        .ok_or_else(|| LoaderError::InvalidCodeBin("BLZ output size overflow".to_string()))?;
    // Guard against corrupt/malicious decompression bombs (> 64 MiB for 3DS code.bin).
    if out_len > 64 * 1024 * 1024 {
        return Err(LoaderError::InvalidCodeBin(format!(
            "implausible BLZ decompressed size: {out_len} bytes"
        )));
    }

    let prefix_len = len - compressed_len;
    let mut out = vec![0u8; out_len];
    out[..prefix_len].copy_from_slice(&input[..prefix_len]);

    let mut in_pos = len - header_size;
    let mut out_pos = out_len;

    while in_pos > prefix_len && out_pos > prefix_len {
        in_pos -= 1;
        let flags = input[in_pos];

        for bit in 0..8 {
            if in_pos <= prefix_len || out_pos <= prefix_len {
                break;
            }
            if (flags & (0x80 >> bit)) == 0 {
                in_pos -= 1;
                out_pos -= 1;
                out[out_pos] = input[in_pos];
            } else {
                if in_pos < prefix_len + 2 {
                    return Err(LoaderError::InvalidCodeBin(
                        "truncated BLZ back-reference".to_string(),
                    ));
                }
                in_pos -= 1;
                let b1 = input[in_pos];
                in_pos -= 1;
                let b2 = input[in_pos];

                let count = ((b1 >> 4) as usize) + 3;
                let disp = ((((b1 & 0x0F) as usize) << 8) | (b2 as usize)) + 3;

                if out_pos < prefix_len + count || out_pos + disp > out_len {
                    return Err(LoaderError::InvalidCodeBin(format!(
                        "BLZ back-reference out of range (out_pos=0x{out_pos:X} count={count} disp={disp})"
                    )));
                }
                for _ in 0..count {
                    let byte = out[out_pos + disp - 1];
                    out_pos -= 1;
                    out[out_pos] = byte;
                }
            }
        }
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decompresses_synthetic_blz_stream() {
        // Construct a minimal BLZ stream that decompresses to "ABCABCABC" (9 bytes):
        // Backwards output: last 3 bytes are raw 'A','B','C' (written in reverse: C, B, A),
        // followed by a 6-byte back-reference at disp=3 (copies C, B, A, C, B, A).
        // Flag byte = 0b0001_0000 = 0x10 (3 raw bytes, then 1 backref):
        //   bit 0 (0): raw 'C'
        //   bit 1 (0): raw 'B'
        //   bit 2 (0): raw 'A'
        //   bit 3 (1): backref count=6 => (6-3)=3 << 4 = 0x30; disp=3 => (3-3)=0 => b1=0x30, b2=0x00
        // Compressed stream (read backwards from end before 8-byte footer):
        //   [0x00, 0x30, b'A', b'B', b'C', 0x10] (6 bytes) + 8-byte footer = 14 bytes total.
        // Wait: output is 9 bytes, input is 14 bytes -> extra_size would be negative, so add a
        // 16-byte raw run via backref: let's do 18 bytes of "ABC" (6 repeats):
        //   raw 'C','B','A' (3 bytes) + backref count=15 (15-3=12 => 0xC0), disp=3 (0x00) => 18 bytes output!
        // Input = [0x00, 0xC0, b'A', b'B', b'C', 0x10] (6 bytes) + 8-byte footer = 14 bytes.
        // extra_size = 18 - 14 = 4. compressed_len = 14. header_size = 8.
        let mut buf = vec![0x00, 0xC0, b'A', b'B', b'C', 0x10];
        let top_bottom: u32 = (8u32 << 24) | 14u32;
        buf.extend_from_slice(&top_bottom.to_le_bytes());
        buf.extend_from_slice(&4u32.to_le_bytes());

        let out = decompress_blz(&buf).expect("BLZ should decompress");
        assert_eq!(out, b"ABCABCABCABCABCABC");
    }
}
