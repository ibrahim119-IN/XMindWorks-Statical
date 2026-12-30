//! DWG Handles section reader
//!
//! Reads the AcDb:Handles section from a DWG file, producing a
//! `HashMap<u64, i64>` mapping handles to file offsets. This is used
//! by the object reader to locate individual objects in the AcDb:AcDbObjects
//! section.
//!
//! Mirrors the reference `DwgHandleReader`.
//!
//! ## Section layout
//!
//! The Handles section consists of multiple chunks, each up to 2032 bytes:
//!
//! ```text
//! ┌─────────────────────────────────────┐
//! │ Chunk:                              │
//! │   Chunk size (RS big-endian)        │
//! │   Handle-offset pairs (MC/SMC)      │
//! │   CRC-16 (RS big-endian)            │
//! └─────────────────────────────────────┘
//! ```

use std::collections::HashMap;

use crate::error::Result;
use crate::io::dwg::crc::{crc16, CRC16_SEED};

/// Read the Handles section from raw section bytes (already decompressed).
///
/// The handle section is byte-aligned (not bitstream), consisting of
/// size-delimited chunks with modular-char encoded handle/offset pairs.
///
/// # Arguments
/// * `data` - Complete section buffer (just the handle data, no sentinels)
///
/// # Returns
/// `HashMap<u64, i64>` mapping object handles to their file offsets within
/// the AcDb:AcDbObjects section.
pub fn read_handles(data: &[u8]) -> Result<HashMap<u64, i64>> {
    Ok(read_handles_checked(data)?.offsets)
}

/// What reading the Handles section had to skip or could not verify.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HandleReadReport {
    /// Index and size of a chunk whose size is out of range or runs past the
    /// section. Reading stops there, since the next chunk cannot be located.
    pub bad_size_chunk: Option<(usize, usize)>,
    /// Bytes at the end of the section that were not read as handle pairs.
    pub unread_bytes: usize,
    /// Indexes of chunks whose CRC-16 does not match their contents. Their
    /// handles are kept.
    pub crc_mismatch_chunks: Vec<usize>,
    /// Indexes of chunks holding a handle or offset longer than 64 bits. The
    /// rest of such a chunk is not read.
    pub malformed_chunks: Vec<usize>,
}

/// Handle map plus the report of what was skipped while reading it.
#[derive(Debug, Default, Clone)]
pub struct HandleSection {
    /// Object handle to its offset within the AcDb:AcDbObjects section.
    pub offsets: HashMap<u64, i64>,
    /// Damage found while reading the section.
    pub report: HandleReadReport,
}

/// Read the Handles section and report any damaged chunk.
///
/// Each chunk is `size (BE u16, includes itself) | pairs | CRC-16 (BE u16)`,
/// with the CRC over the size and pair bytes. A size of 2 is the empty
/// terminator chunk. Pairs from a chunk whose CRC fails are kept.
pub fn read_handles_checked(data: &[u8]) -> Result<HandleSection> {
    let mut handle_map: HashMap<u64, i64> = HashMap::new();
    let mut report = HandleReadReport::default();
    let mut pos: usize = 0;
    let mut chunk_index: usize = 0;

    while pos + 2 <= data.len() {
        let chunk_start = pos;
        // Read big-endian u16 chunk size.
        // Per ODA spec §5.5, the size includes the 2-byte size header itself
        // but NOT the trailing 2-byte CRC.  A size of 2 means an empty
        // terminator chunk (no data, only the size header).
        let size = ((data[pos] as usize) << 8) | (data[pos + 1] as usize);
        if size == 2 {
            break;
        }
        if size < 2 || size > 2048 {
            report.bad_size_chunk = Some((chunk_index, size));
            report.unread_bytes = data.len() - chunk_start;
            break;
        }

        let body_start = chunk_start + 2;
        let body_end = chunk_start + size;
        let truncated = body_end + 2 > data.len();
        let parse_end = body_end.min(data.len());

        // Delta-decode handle + offset pairs
        let mut last_handle: u64 = 0;
        let mut last_offset: i64 = 0;
        let mut p = body_start;
        let mut malformed = false;

        while p < parse_end {
            // Handle delta (MC — unsigned modular char)
            let (handle_delta, bytes_read) = read_mc(&data[p..parse_end]);
            p += bytes_read;
            if bytes_read > 10 {
                malformed = true;
                break;
            }

            // Offset delta (SMC — signed modular char)
            let (offset_delta, bytes_read) = read_smc(&data[p..parse_end]);
            p += bytes_read;
            if bytes_read > 10 {
                malformed = true;
                break;
            }

            last_handle = last_handle.wrapping_add(handle_delta);
            last_offset = last_offset.wrapping_add(offset_delta);

            handle_map.insert(last_handle, last_offset);
        }
        if malformed {
            report.malformed_chunks.push(chunk_index);
        }

        if truncated {
            report.bad_size_chunk = Some((chunk_index, size));
            report.unread_bytes = data.len() - parse_end;
            break;
        }

        // Verify the chunk CRC (BE u16 over the size and pair bytes).
        let stored_crc = u16::from_be_bytes([data[body_end], data[body_end + 1]]);
        if stored_crc != crc16(CRC16_SEED, &data[chunk_start..body_end]) {
            report.crc_mismatch_chunks.push(chunk_index);
        }

        pos = body_end + 2;
        chunk_index += 1;
    }

    Ok(HandleSection {
        offsets: handle_map,
        report,
    })
}

/// Read unsigned Modular Char (MC) from byte slice.
/// Returns (value, bytes_consumed). A run longer than 64 bits is consumed
/// but its extra bits are dropped; the caller sees it as more than 10 bytes.
fn read_mc(data: &[u8]) -> (u64, usize) {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    let mut i: usize = 0;

    loop {
        if i >= data.len() {
            break;
        }
        let b = data[i];
        i += 1;
        if shift < 64 {
            value |= ((b & 0x7F) as u64) << shift;
        }
        if (b & 0x80) == 0 {
            break;
        }
        shift += 7;
    }

    (value, i)
}

/// Read signed Modular Char (SMC) from byte slice.
/// Returns (value, bytes_consumed). See [`read_mc`] for over-long runs.
fn read_smc(data: &[u8]) -> (i64, usize) {
    let mut value: u64 = 0;
    let mut shift: u32 = 0;
    let mut i: usize = 0;
    let mut last_byte: u8 = 0;

    loop {
        if i >= data.len() {
            break;
        }
        let b = data[i];
        i += 1;
        last_byte = b;

        if (b & 0x80) == 0 {
            // Final byte: bits 0-5 = value, bit 6 = sign
            if shift < 64 {
                value |= ((b & 0x3F) as u64) << shift;
            }
            break;
        } else {
            if shift < 64 {
                value |= ((b & 0x7F) as u64) << shift;
            }
            shift += 7;
        }
    }

    let signed_value = value as i64;
    if (last_byte & 0x40) != 0 {
        (-signed_value, i)
    } else {
        (signed_value, i)
    }
}

// ════════════════════════════════════════════════════════════════════════════
//  Tests
// ════════════════════════════════════════════════════════════════════════════

#[cfg(test)]
mod tests {
    use super::*;

    /// One handle chunk: BE size (includes itself), pair bytes, BE CRC-16.
    fn chunk(pairs: &[u8]) -> Vec<u8> {
        let size = (2 + pairs.len()) as u16;
        let mut bytes = size.to_be_bytes().to_vec();
        bytes.extend_from_slice(pairs);
        let crc = crc16(CRC16_SEED, &bytes);
        bytes.extend_from_slice(&crc.to_be_bytes());
        bytes
    }

    const TWO_PAIRS: &[u8] = &[0x05, 0xE4, 0x00, 0x03, 0x32];

    #[test]
    fn valid_chunk_with_matching_crc_reports_nothing() {
        let section = read_handles_checked(&chunk(TWO_PAIRS)).unwrap();
        assert_eq!(section.offsets.len(), 2);
        assert_eq!(section.report, HandleReadReport::default());
    }

    #[test]
    fn bad_size_chunk_keeps_earlier_handles_and_reports_where_it_stopped() {
        let mut data = chunk(TWO_PAIRS);
        data.extend_from_slice(&[0xFF, 0xFF, 0x01, 0x02, 0x03]);
        let section = read_handles_checked(&data).unwrap();
        assert_eq!(section.offsets.len(), 2, "the first chunk's handles are kept");
        assert_eq!(section.report.bad_size_chunk, Some((1, 0xFFFF)));
        assert_eq!(section.report.unread_bytes, 5);
    }

    #[test]
    fn chunk_crc_mismatch_keeps_handles_and_is_reported() {
        let mut data = chunk(TWO_PAIRS);
        let last = data.len() - 1;
        data[last] ^= 0x55;
        let section = read_handles_checked(&data).unwrap();
        assert_eq!(section.offsets.len(), 2);
        assert_eq!(section.report.crc_mismatch_chunks, vec![0]);
        assert_eq!(section.report.bad_size_chunk, None);
    }

    #[test]
    fn over_long_handle_run_is_reported_without_panicking() {
        let mut pairs = vec![0xFFu8; 12];
        pairs.push(0x00);
        pairs.extend_from_slice(&[0x03, 0x32]);
        let section = read_handles_checked(&chunk(&pairs)).unwrap();
        assert_eq!(section.report.malformed_chunks, vec![0]);
    }

    #[test]
    fn test_mc_encoding() {
        // Single byte: 5 → 0x05
        let (val, len) = read_mc(&[0x05]);
        assert_eq!(val, 5);
        assert_eq!(len, 1);

        // Two bytes: 200 = 0b11001000
        // byte0: (200 & 0x7F) | 0x80 = 0xC8
        // byte1: (200 >> 7) = 1 → 0x01
        let (val, len) = read_mc(&[0xC8, 0x01]);
        assert_eq!(val, 200);
        assert_eq!(len, 2);
    }

    #[test]
    fn test_smc_encoding() {
        // Single byte positive: 36 → 0x24 (bit 6 = 0 = positive)
        let (val, _) = read_smc(&[0x24]);
        assert_eq!(val, 36);

        // Single byte negative: -36 → 0x64 (36 | 0x40)
        let (val, _) = read_smc(&[0x64]);
        assert_eq!(val, -36);

        // Multi-byte positive: 100 → first byte 0xE4 (100|0x80), second byte 0x00
        let (val, len) = read_smc(&[0xE4, 0x00]);
        assert_eq!(val, 100);
        assert_eq!(len, 2);
    }

    #[test]
    fn test_handle_reader_basic() {
        // Build a chunk with 2 handle-offset pairs using correct MC/SMC encoding
        let mut chunk_data = Vec::new();

        // Handle 1: MC delta=5 (0x05), SMC offset=100 (0xE4, 0x00)
        chunk_data.push(0x05); // MC: 5
        chunk_data.push(0xE4); // SMC: 100 (multi-byte)
        chunk_data.push(0x00);

        // Handle 2: MC delta=3 (0x03), SMC offset=50 (0x32, positive, single byte)
        chunk_data.push(0x03); // MC: 3
        chunk_data.push(0x32); // SMC: 50

        // Build full section: big-endian size + chunk + CRC
        // Size includes the 2-byte size header itself (matching writer convention)
        let mut data = Vec::new();
        let size = (2 + chunk_data.len()) as u16;
        data.push((size >> 8) as u8);
        data.push((size & 0xFF) as u8);
        data.extend_from_slice(&chunk_data);
        data.push(0x00); // CRC dummy
        data.push(0x00);

        let handles = read_handles(&data).unwrap();
        assert_eq!(handles.len(), 2);
        assert_eq!(handles[&5_u64], 100_i64);
        assert_eq!(handles[&8_u64], 150_i64); // 5+3=8, 100+50=150
    }
}
