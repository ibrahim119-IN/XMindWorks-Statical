//! LZ77 decompressor for DWG AC18 (R2004+) format
//!
//! This reverses the compression performed by [`super::compression::DwgLZ77AC18Compressor`].
//!
//! ## Encoding format
//!
//! The compressed stream consists of:
//! - **Initial literal run** (length prefix 0x01–0x0F or 0x00+extended)
//! - **Match references** interleaved with trailing literals:
//!   - Short match (0x40–0xFF): offset ≤ 0x400, length 3–14
//!   - Medium match (0x20–0x3F): offset ≤ 0x4000
//!   - Long match (0x10, 0x12–0x1F): offset > 0x4000
//!   - Each match encodes 0–3 trailing literal bytes in its lower bits
//!   - If trailing count is 0, additional literals may follow (prefixed 0x00–0x0F)
//! - **Terminator**: opcode 0x11
//!
//! Based on the ODA (Open Design Alliance) specification and matched against
//! the compressor in [`super::compression`].

use crate::error::DxfError;

/// Largest output reserved before decoding starts. A declared size above this
/// still decodes; the buffer grows as real output arrives.
const MAX_UP_FRONT_OUTPUT: usize = 16 * 1024 * 1024;

/// Decompress AC18 LZ77-compressed data.
///
/// # Arguments
/// * `source` – Compressed byte stream
/// * `decompressed_size` – Output size limit (the section's maximum page size)
///
/// # Returns
/// At most `decompressed_size` bytes. A stream that is cut short before its
/// end marker, or refers back before the start of its own output, is an error.
pub fn decompress_ac18(source: &[u8], decompressed_size: usize) -> Result<Vec<u8>, DxfError> {
    let mut output = Vec::with_capacity(decompressed_size.min(MAX_UP_FRONT_OUTPUT));
    let mut si = 0; // source index
    let mut saw_end = false;

    if decompressed_size == 0 {
        return Ok(output);
    }
    if source.is_empty() {
        return Err(DxfError::InvalidFormat(format!(
            "AC18 page is empty but declares {} decompressed bytes",
            decompressed_size
        )));
    }

    // ── Initial literal run ──
    // The compressor always starts with a literal prefix (>= 4 bytes).
    let first = source[si];
    si += 1;

    let lit_count = if first == 0x00 {
        // Extended literal length: read_ext_length() + 0x0F + 3
        read_ext_length(source, &mut si) + 0x0F + 3
    } else if first < 0x10 {
        // Short literal length: opcode + 3
        first as usize + 3
    } else {
        // Not a literal prefix — put back and read as opcode
        si -= 1;
        0
    };

    copy_literals(source, &mut si, &mut output, lit_count, decompressed_size);

    // ── Main decompression loop ──
    loop {
        if si >= source.len() || output.len() >= decompressed_size {
            break;
        }

        let opcode = source[si];
        si += 1;

        if opcode >= 0x40 {
            // ── Short match ──
            // Offset ≤ 0x400, length 3–14
            let length = ((opcode >> 4) as usize) - 1;
            if si >= source.len() {
                break;
            }
            let b1 = source[si] as usize;
            si += 1;
            let offset = (((opcode as usize) & 0x0C) >> 2 | (b1 << 2)) + 1;
            let trailing = (opcode & 0x03) as usize;

            copy_match(&mut output, offset, length, decompressed_size)?;
            copy_literals(source, &mut si, &mut output, trailing, decompressed_size);
        } else if opcode >= 0x21 {
            // ── Medium match, short length (0x21–0x3F) ──
            let length = (opcode & 0x1F) as usize + 2;
            if si + 1 >= source.len() {
                break;
            }
            let b1 = source[si] as usize;
            si += 1;
            let b2 = source[si] as usize;
            si += 1;
            let offset = ((b1 >> 2) | (b2 << 6)) + 1;
            let trailing = b1 & 0x03;

            copy_match(&mut output, offset, length, decompressed_size)?;
            copy_literals(source, &mut si, &mut output, trailing, decompressed_size);
        } else if opcode == 0x20 {
            // ── Medium match, extended length ──
            let length = read_ext_length(source, &mut si) + 0x21;
            if si + 1 >= source.len() {
                break;
            }
            let b1 = source[si] as usize;
            si += 1;
            let b2 = source[si] as usize;
            si += 1;
            let offset = ((b1 >> 2) | (b2 << 6)) + 1;
            let trailing = b1 & 0x03;

            copy_match(&mut output, offset, length, decompressed_size)?;
            copy_literals(source, &mut si, &mut output, trailing, decompressed_size);
        } else if opcode == 0x11 {
            // ── END marker ──
            saw_end = true;
            break;
        } else if opcode >= 0x10 {
            // ── Long match (0x10, 0x12–0x1F) ──
            // Offset > 0x4000
            let len_bits = (opcode & 0x07) as usize;
            let length = if len_bits == 0 {
                read_ext_length(source, &mut si) + 0x09
            } else {
                len_bits + 2
            };
            if si + 1 >= source.len() {
                break;
            }
            let b1 = source[si] as usize;
            si += 1;
            let b2 = source[si] as usize;
            si += 1;
            let offset = ((b1 >> 2) | (b2 << 6) | ((opcode as usize & 0x08) << 11)) + 0x4000;
            let trailing = b1 & 0x03;

            copy_match(&mut output, offset, length, decompressed_size)?;
            copy_literals(source, &mut si, &mut output, trailing, decompressed_size);
        } else {
            // ── Literal run (0x00–0x0F, after match with trailing=0) ──
            let count = if opcode == 0x00 {
                read_ext_length(source, &mut si) + 0x0F + 3
            } else {
                opcode as usize + 3
            };
            copy_literals(source, &mut si, &mut output, count, decompressed_size);
        }
    }

    // A stream that stops before the expected size without its end marker was
    // cut short. A terminated stream may decode shorter than the partition size.
    if output.len() < decompressed_size && !saw_end {
        return Err(DxfError::InvalidFormat(format!(
            "AC18 stream ends after {} of {} decompressed bytes, without its end marker",
            output.len(),
            decompressed_size
        )));
    }
    output.truncate(decompressed_size);
    Ok(output)
}

/// Read an extended length value from the compressed stream.
///
/// The format uses run-length encoding: each 0x00 byte adds 0xFF to the total,
/// and the first non-zero byte adds its value and terminates the sequence.
///
/// This reverses [`DwgLZ77AC18Compressor::write_len()`].
fn read_ext_length(source: &[u8], si: &mut usize) -> usize {
    let mut total = 0usize;
    loop {
        if *si >= source.len() {
            break;
        }
        let b = source[*si];
        *si += 1;
        if b == 0 {
            total += 0xFF;
        } else {
            total += b as usize;
            break;
        }
    }
    total
}

/// Copy literal bytes from the compressed source to the output.
#[inline]
fn copy_literals(
    source: &[u8],
    si: &mut usize,
    output: &mut Vec<u8>,
    count: usize,
    max_size: usize,
) {
    for _ in 0..count {
        if *si >= source.len() || output.len() >= max_size {
            break;
        }
        output.push(source[*si]);
        *si += 1;
    }
}

/// Copy a match from earlier in the output buffer (back-reference).
///
/// The offset is at least 1; an offset past the start of the output is an error.
#[inline]
fn copy_match(
    output: &mut Vec<u8>,
    offset: usize,
    length: usize,
    max_size: usize,
) -> Result<(), DxfError> {
    if offset > output.len() {
        return Err(DxfError::InvalidFormat(format!(
            "AC18 back-reference of {} bytes at output {} reaches before the start of the output",
            offset,
            output.len()
        )));
    }
    let start = output.len() - offset;
    for i in 0..length {
        if output.len() >= max_size {
            break;
        }
        // Must index one-at-a-time because the output grows during the copy
        // (overlapping matches, e.g., run-length encoding of repeating bytes).
        // `start + i < output.len()` holds because offset >= 1.
        let byte = output[start + i];
        output.push(byte);
    }
    Ok(())
}

// ════════════════════════════════════════════════════════════════════════════
//  Tests
// ════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;
    use crate::io::dwg::compression::DwgLZ77AC18Compressor;

    /// Roundtrip test: compress then decompress and verify.
    fn roundtrip(data: &[u8]) {
        let mut comp = DwgLZ77AC18Compressor::new();
        let compressed = comp.compress(data, 0, data.len());
        let decompressed = decompress_ac18(&compressed, data.len()).unwrap();
        assert_eq!(
            decompressed.len(),
            data.len(),
            "Length mismatch: expected {}, got {}",
            data.len(),
            decompressed.len()
        );
        assert_eq!(
            &decompressed[..],
            data,
            "Data mismatch after roundtrip (first diff at byte {})",
            decompressed
                .iter()
                .zip(data.iter())
                .position(|(a, b)| a != b)
                .unwrap_or(0)
        );
    }

    #[test]
    fn test_roundtrip_zeros() {
        roundtrip(&vec![0u8; 1000]);
    }

    #[test]
    fn test_roundtrip_small() {
        roundtrip(b"Hello, World! This is a test of the decompressor.");
    }

    #[test]
    fn test_roundtrip_repetitive() {
        let mut data = Vec::new();
        for _ in 0..100 {
            data.extend_from_slice(b"ABCDEFGH");
        }
        roundtrip(&data);
    }

    #[test]
    fn test_roundtrip_sequential() {
        let data: Vec<u8> = (0..=255).cycle().take(2000).collect();
        roundtrip(&data);
    }

    #[test]
    fn test_roundtrip_mixed() {
        let mut data = Vec::new();
        // Some unique data
        data.extend_from_slice(b"Unique header text 12345");
        // Followed by repetitive data
        for _ in 0..50 {
            data.extend_from_slice(b"REPEAT");
        }
        // More unique data
        data.extend_from_slice(b"Another unique section here");
        // More repetitive
        for _ in 0..30 {
            data.extend_from_slice(b"XY");
        }
        roundtrip(&data);
    }

    #[test]
    fn test_roundtrip_page_sized() {
        // Test with 0x7400 bytes (typical DWG page size)
        roundtrip(&vec![0xAA; 0x7400]);
    }

    #[test]
    fn test_roundtrip_page_sized_pattern() {
        let mut data = vec![0u8; 0x7400];
        for (i, byte) in data.iter_mut().enumerate() {
            *byte = (i % 256) as u8;
        }
        roundtrip(&data);
    }

    #[test]
    fn test_roundtrip_minimum_data() {
        // Minimum size that the compressor can handle (needs at least 4 bytes for hash)
        roundtrip(&[1, 2, 3, 4]);
    }

    #[test]
    fn test_roundtrip_large_repetitive() {
        // Large enough to trigger long matches
        roundtrip(&vec![42u8; 100_000]);
    }

    #[test]
    fn test_decompress_empty() {
        let result = decompress_ac18(&[], 0).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn test_decompress_zero_target() {
        let result =
            decompress_ac18(&[0x01, 0xAA, 0xBB, 0xCC, 0xDD, 0x11, 0x00, 0x00], 0).unwrap();
        assert!(result.is_empty());
    }

    #[test]
    fn absurd_declared_size_on_a_one_byte_stream_does_not_allocate_it() {
        // Would reserve usize::MAX bytes if the reservation were not capped.
        // The stream is terminated, so the short result is accepted.
        assert!(decompress_ac18(&[0x11], usize::MAX).unwrap().is_empty());
    }

    #[test]
    fn stream_cut_short_before_its_end_marker_is_an_error() {
        let data: Vec<u8> = (0..=255).cycle().take(2000).collect();
        let mut comp = DwgLZ77AC18Compressor::new();
        let compressed = comp.compress(&data, 0, data.len());
        let truncated = &compressed[..compressed.len() / 2];
        assert!(decompress_ac18(truncated, data.len()).is_err());
    }

    #[test]
    fn terminated_stream_shorter_than_the_limit_decodes_what_it_holds() {
        let data: Vec<u8> = (0..=255).cycle().take(2000).collect();
        let mut comp = DwgLZ77AC18Compressor::new();
        let compressed = comp.compress(&data, 0, data.len());
        assert_eq!(decompress_ac18(&compressed, 4096).unwrap(), data);
    }

    #[test]
    fn back_reference_before_the_output_start_is_an_error() {
        // Extended literal run of the 3 bytes "abc", then a short match whose
        // offset (253) is larger than the 3 bytes of output produced so far.
        let source = [0x00, 0x00, b'a', b'b', b'c', 0x40, 0x3F, 0x11];
        assert!(decompress_ac18(&source, 40).is_err());
    }

    #[test]
    fn test_read_ext_length_simple() {
        let data = [5u8];
        let mut si = 0;
        assert_eq!(read_ext_length(&data, &mut si), 5);
        assert_eq!(si, 1);
    }

    #[test]
    fn test_read_ext_length_extended() {
        // 0, 0, 3 → 0xFF + 0xFF + 3 = 0x201
        let data = [0u8, 0, 3];
        let mut si = 0;
        assert_eq!(read_ext_length(&data, &mut si), 0x201);
        assert_eq!(si, 3);
    }
}
