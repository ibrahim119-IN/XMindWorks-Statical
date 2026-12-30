//! Binary DXF writer

use super::stream_writer::DxfStreamWriter;
use crate::error::{DxfError, Result};
use crate::types::Handle;
use byteorder::{LittleEndian, WriteBytesExt};
use std::io::Write;

/// Binary DXF sentinel
const BINARY_DXF_SENTINEL: &[u8] = b"AutoCAD Binary DXF\r\n\x1a\x00";

/// The largest magnitude a real group holds exactly (2^53): an integer past it
/// cannot be written to a real group without a change of value.
const MAX_EXACT_INTEGER: u64 = 1 << 53;

/// Binary DXF stream writer
pub struct DxfBinaryWriter<W: Write> {
    writer: W,
    /// Stack buffer for formatting handles without heap allocation.
    hex_buf: [u8; 17],
    /// Non-ASCII text is written as `\U+XXXX` escapes (pre-2007 output).
    unicode_escapes: bool,
}

impl<W: Write> DxfBinaryWriter<W> {
    /// Create a new binary DXF writer
    pub fn new(mut writer: W) -> Result<Self> {
        // Write the binary sentinel at the start
        writer.write_all(BINARY_DXF_SENTINEL)?;
        Ok(Self {
            writer,
            hex_buf: [0u8; 17],
            unicode_escapes: false,
        })
    }

    /// Write a DXF code as 16-bit little-endian
    fn write_code(&mut self, code: i32) -> Result<()> {
        self.writer.write_i16::<LittleEndian>(code as i16)?;
        Ok(())
    }

    /// Write a null-terminated string
    /// Write a null-terminated string. Pre-2007 output escapes non-ASCII text
    /// as `\U+XXXX`, as the text writer does, so the reader gets the same
    /// characters whatever code page the file declares.
    fn write_text_or_escapes(&mut self, value: &str) -> Result<()> {
        if self.unicode_escapes && !value.is_ascii() {
            let escaped = super::text_writer::escape_unicode(value);
            return self.write_null_string(&escaped);
        }
        self.write_null_string(value)
    }

    fn write_null_string(&mut self, value: &str) -> Result<()> {
        self.writer.write_all(value.as_bytes())?;
        self.writer.write_u8(0)?;
        Ok(())
    }

    /// A value of a text-typed group, written as its null-terminated text.
    fn write_null_string_value(&mut self, code: i32, value: &str) -> Result<()> {
        self.write_code(code)?;
        self.write_null_string(value)
    }

    /// Writes an integer in the width its group code's type implies, the width the
    /// reader takes for that code: one byte for the logical groups 290-299, two for
    /// the 16-bit groups (60-79, 170-179, 270-289, 370-409), four for 90-99 and
    /// 420-459, eight for 160-169. A value the group cannot hold is an error, not a
    /// truncated value.
    fn write_integer(&mut self, code: i32, value: i64) -> Result<()> {
        use crate::io::dxf::GroupCodeValueType;

        match GroupCodeValueType::from_raw_code(code) {
            GroupCodeValueType::Bool => {
                self.write_code(code)?;
                self.writer.write_u8(u8::from(value != 0))?;
            }
            GroupCodeValueType::Byte | GroupCodeValueType::Int16 => {
                let narrow = i16::try_from(value).map_err(|_| {
                    DxfError::Custom(format!(
                        "value {value} does not fit the 16-bit binary DXF group {code}"
                    ))
                })?;
                self.write_code(code)?;
                self.writer.write_i16::<LittleEndian>(narrow)?;
            }
            GroupCodeValueType::Int32 => {
                let wide = i32::try_from(value).map_err(|_| {
                    DxfError::Custom(format!(
                        "value {value} does not fit the 32-bit binary DXF group {code}"
                    ))
                })?;
                self.write_code(code)?;
                self.writer.write_i32::<LittleEndian>(wide)?;
            }
            GroupCodeValueType::Int64 => {
                self.write_code(code)?;
                self.writer.write_i64::<LittleEndian>(value)?;
            }
            GroupCodeValueType::Double => {
                if value.unsigned_abs() > MAX_EXACT_INTEGER {
                    return Err(DxfError::Custom(format!(
                        "value {value} is not exact in the binary DXF real group {code}"
                    )));
                }
                self.write_double(code, value as f64)?;
            }
            GroupCodeValueType::BinaryData => {
                return Err(DxfError::Custom(format!(
                    "value {value} cannot be written to the binary DXF chunk group {code}"
                )));
            }
            _ => self.write_null_string_value(code, &value.to_string())?,
        }
        Ok(())
    }

    /// Preserved DXF pairs store their values as text, but their binary
    /// representation still follows the group code's numeric or chunk type.
    /// Return false only for values that retain the null-string layout.
    fn write_typed_text(&mut self, code: i32, value: &str) -> Result<bool> {
        use crate::error::DxfError;
        use crate::io::dxf::GroupCodeValueType;

        let invalid = || DxfError::Parse(format!("Invalid text value for binary DXF group {code}"));
        let text = value.trim();
        match GroupCodeValueType::from_raw_code(code) {
            GroupCodeValueType::String | GroupCodeValueType::Handle => return Ok(false),
            GroupCodeValueType::Bool => {
                self.write_bool(code, text.parse::<i64>().map_err(|_| invalid())? != 0)?
            }
            GroupCodeValueType::Byte | GroupCodeValueType::Int16 => {
                self.write_i16(code, text.parse().map_err(|_| invalid())?)?
            }
            GroupCodeValueType::Int32 => {
                self.write_i32(code, text.parse().map_err(|_| invalid())?)?
            }
            GroupCodeValueType::Int64 => {
                self.write_i64(code, text.parse().map_err(|_| invalid())?)?
            }
            GroupCodeValueType::Double | GroupCodeValueType::Point3D => {
                self.write_double(code, text.parse().map_err(|_| invalid())?)?
            }
            GroupCodeValueType::BinaryData => {
                if text.len() % 2 != 0 {
                    return Err(invalid());
                }
                let data = text
                    .as_bytes()
                    .chunks_exact(2)
                    .map(|pair| {
                        let high = (pair[0] as char).to_digit(16).ok_or_else(invalid)?;
                        let low = (pair[1] as char).to_digit(16).ok_or_else(invalid)?;
                        Ok(((high << 4) | low) as u8)
                    })
                    .collect::<Result<Vec<_>>>()?;
                self.write_binary(code, &data)?;
            }
            GroupCodeValueType::None => return Err(DxfError::InvalidDxfCode(code)),
        }
        Ok(true)
    }

    /// Get the inner writer
    pub fn into_inner(self) -> W {
        self.writer
    }
}

impl<W: Write> DxfStreamWriter for DxfBinaryWriter<W> {
    fn is_binary(&self) -> bool {
        true
    }

    fn write_string(&mut self, code: i32, value: &str) -> Result<()> {
        if self.write_typed_text(code, value)? {
            return Ok(());
        }
        self.write_code(code)?;
        // Sanitize embedded newlines to DXF paragraph markers, matching the
        // ASCII writer.  While binary DXF uses null-terminated strings (so raw
        // newlines won't structurally break the file), many AutoCAD consumers
        // still expect \P instead of literal line breaks in string values.
        let text = if value.contains('\n') || value.contains('\r') {
            value
                .replace("\r\n", "\\P")
                .replace('\r', "\\P")
                .replace('\n', "\\P")
        } else {
            value.to_string()
        };
        self.write_text_or_escapes(&text)
    }

    fn write_xrecord_string(&mut self, code: i32, value: &str) -> Result<()> {
        if self.write_typed_text(code, value)? {
            return Ok(());
        }
        self.write_code(code)?;
        self.write_text_or_escapes(value)
    }

    fn set_unicode_escapes(&mut self, enabled: bool) {
        self.unicode_escapes = enabled;
    }

    fn write_byte(&mut self, code: i32, value: u8) -> Result<()> {
        self.write_integer(code, i64::from(value))
    }

    fn write_i16(&mut self, code: i32, value: i16) -> Result<()> {
        self.write_integer(code, i64::from(value))
    }

    fn write_i32(&mut self, code: i32, value: i32) -> Result<()> {
        self.write_integer(code, i64::from(value))
    }

    fn write_i64(&mut self, code: i32, value: i64) -> Result<()> {
        self.write_integer(code, value)
    }

    fn write_double(&mut self, code: i32, value: f64) -> Result<()> {
        use crate::io::dxf::GroupCodeValueType;

        if !value.is_finite() {
            return Err(DxfError::NonFiniteValue {
                code,
                location: String::new(),
            });
        }
        match GroupCodeValueType::from_raw_code(code) {
            GroupCodeValueType::Double => {
                self.write_code(code)?;
                self.writer.write_f64::<LittleEndian>(value)?;
                Ok(())
            }
            GroupCodeValueType::Bool
            | GroupCodeValueType::Byte
            | GroupCodeValueType::Int16
            | GroupCodeValueType::Int32
            | GroupCodeValueType::Int64 => {
                // An integer group takes only a whole number; a fraction would be lost.
                if value.fract() != 0.0 || value.abs() > MAX_EXACT_INTEGER as f64 {
                    return Err(DxfError::Custom(format!(
                        "value {value} is not a whole number for the binary DXF group {code}"
                    )));
                }
                self.write_integer(code, value as i64)
            }
            GroupCodeValueType::BinaryData => Err(DxfError::Custom(format!(
                "value {value} cannot be written to the binary DXF chunk group {code}"
            ))),
            _ => self.write_null_string_value(code, &value.to_string()),
        }
    }


    fn write_bool(&mut self, code: i32, value: bool) -> Result<()> {
        use crate::io::dxf::GroupCodeValueType;

        // Logical flags also occur in integer groups, including history
        // flags 280/281. Their binary width follows the group code, not the
        // Rust value type; only groups 290-299 use a single byte.
        let value = u8::from(value);
        match GroupCodeValueType::from_raw_code(code) {
            GroupCodeValueType::Bool => {
                self.write_code(code)?;
                self.writer.write_u8(value)?;
                Ok(())
            }
            GroupCodeValueType::Byte | GroupCodeValueType::Int16 => {
                self.write_i16(code, i16::from(value))
            }
            GroupCodeValueType::Int32 => self.write_i32(code, i32::from(value)),
            GroupCodeValueType::Int64 => self.write_i64(code, i64::from(value)),
            GroupCodeValueType::Double => self.write_double(code, f64::from(value)),
            _ => Err(crate::error::DxfError::InvalidDxfCode(code)),
        }
    }

    fn write_handle(&mut self, code: i32, handle: Handle) -> Result<()> {
        self.write_code(code)?;
        // Handles are written as hex strings even in binary DXF
        // Format directly into stack buffer to avoid heap allocation
        let val = handle.value();
        if val == 0 {
            self.writer.write_all(b"0\0")?;
        } else {
            let mut pos = 16usize;
            let mut v = val;
            while v > 0 {
                pos -= 1;
                let digit = (v & 0xF) as u8;
                self.hex_buf[pos] = if digit < 10 {
                    b'0' + digit
                } else {
                    b'A' + digit - 10
                };
                v >>= 4;
            }
            let hex_len = 16 - pos;
            self.hex_buf.copy_within(pos..16, 0);
            self.hex_buf[hex_len] = 0; // null terminator
            self.writer.write_all(&self.hex_buf[..hex_len + 1])?;
        }
        Ok(())
    }

    fn write_binary(&mut self, code: i32, data: &[u8]) -> Result<()> {
        // Each binary group has a one-byte length. Repeat the group instead
        // of truncating the length when a caller supplies a larger payload.
        if data.is_empty() {
            self.write_code(code)?;
            self.writer.write_u8(0)?;
        }
        for chunk in data.chunks(255) {
            self.write_code(code)?;
            self.writer.write_u8(chunk.len() as u8)?;
            self.writer.write_all(chunk)?;
        }
        Ok(())
    }

    fn flush(&mut self) -> Result<()> {
        self.writer.flush()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_binary_sentinel() {
        let mut buf = Vec::new();
        {
            let _writer = DxfBinaryWriter::new(&mut buf).unwrap();
        }
        assert!(buf.starts_with(BINARY_DXF_SENTINEL));
    }

    #[test]
    fn test_write_string() {
        let mut buf = Vec::new();
        {
            let mut writer = DxfBinaryWriter::new(&mut buf).unwrap();
            writer.write_string(0, "LINE").unwrap();
        }
        let sentinel_len = BINARY_DXF_SENTINEL.len();
        // After sentinel: code (2 bytes) + string + null
        assert_eq!(buf[sentinel_len..sentinel_len + 2], [0, 0]); // code 0 as little-endian
        assert_eq!(&buf[sentinel_len + 2..sentinel_len + 6], b"LINE");
        assert_eq!(buf[sentinel_len + 6], 0); // null terminator
    }

    #[test]
    fn test_write_double() {
        let mut buf = Vec::new();
        {
            let mut writer = DxfBinaryWriter::new(&mut buf).unwrap();
            writer.write_double(10, 1.5).unwrap();
        }
        let sentinel_len = BINARY_DXF_SENTINEL.len();
        // code (2 bytes) + f64 (8 bytes)
        assert_eq!(buf[sentinel_len..sentinel_len + 2], [10, 0]); // code 10 as little-endian
                                                                  // 1.5 as f64 little-endian
        let expected: [u8; 8] = 1.5f64.to_le_bytes();
        assert_eq!(&buf[sentinel_len + 2..sentinel_len + 10], &expected);
    }

    #[test]
    fn test_write_i16() {
        let mut buf = Vec::new();
        {
            let mut writer = DxfBinaryWriter::new(&mut buf).unwrap();
            writer.write_i16(62, 7).unwrap();
        }
        let sentinel_len = BINARY_DXF_SENTINEL.len();
        assert_eq!(buf[sentinel_len..sentinel_len + 2], [62, 0]); // code 62
        assert_eq!(buf[sentinel_len + 2..sentinel_len + 4], [7, 0]); // value 7
    }

    #[test]
    fn test_write_string_newline_sanitization() {
        let mut buf = Vec::new();
        {
            let mut writer = DxfBinaryWriter::new(&mut buf).unwrap();
            writer.write_string(1, "Hello\r\nWorld\nFoo\rBar").unwrap();
        }
        let sentinel_len = BINARY_DXF_SENTINEL.len();
        // code (2 bytes) + sanitized string + null
        let str_start = sentinel_len + 2;
        let str_end = buf[str_start..].iter().position(|&b| b == 0).unwrap() + str_start;
        let written = std::str::from_utf8(&buf[str_start..str_end]).unwrap();
        assert_eq!(written, "Hello\\PWorld\\PFoo\\PBar");
    }

    #[test]
    fn each_group_is_written_in_the_width_its_code_type_implies() {
        use crate::io::dxf::reader::{DxfBinaryReader, DxfStreamReader};
        use std::io::{BufReader, Cursor};

        let mut buf = Vec::new();
        {
            let mut writer = DxfBinaryWriter::new(&mut buf).unwrap();
            writer.write_i16(70, -5).unwrap(); // 16-bit: 2 bytes
            writer.write_i32(90, 70_000).unwrap(); // 32-bit: 4 bytes
            writer.write_i64(160, 1 << 40).unwrap(); // 64-bit: 8 bytes
            writer.write_byte(280, 3).unwrap(); // 16-bit: 2 bytes
            writer.write_bool(291, true).unwrap(); // logical: 1 byte
            writer.write_i16(290, 0).unwrap(); // a logical group written as an integer: 1 byte
            writer.write_double(40, 2.5).unwrap(); // real: 8 bytes
            writer.write_i16(40, 3).unwrap(); // a whole number in a real group: 8 bytes
            writer.write_i32(70, 9).unwrap(); // a 32-bit value in a 16-bit group: 2 bytes
            writer.write_i16(160, 4).unwrap(); // a 16-bit value in a 64-bit group: 8 bytes
            writer.write_i16(290, 1).unwrap(); // 1 byte
            // A fraction cannot go to an integer group, and a value too wide for
            // its group is refused: neither writes any bytes.
            assert!(writer.write_double(70, 1.5).is_err());
            assert!(writer.write_i64(70, 70_000).is_err());
        }
        // Each group is a 2-byte code plus its value width: 67 bytes in all.
        assert_eq!(
            buf.len(),
            BINARY_DXF_SENTINEL.len() + 67,
            "every group takes the width its code type implies"
        );

        let mut reader = DxfBinaryReader::new(BufReader::new(Cursor::new(buf))).unwrap();
        let mut read = Vec::new();
        while let Some(pair) = reader.read_pair().unwrap() {
            read.push((pair.code, pair.as_int(), pair.as_double(), pair.as_bool()));
        }
        assert_eq!(
            read,
            vec![
                (70, Some(-5), None, None),
                (90, Some(70_000), None, None),
                (160, Some(1 << 40), None, None),
                (280, Some(3), None, None),
                (291, None, None, Some(true)),
                (290, None, None, Some(false)),
                (40, None, Some(2.5), None),
                (40, None, Some(3.0), None),
                (70, Some(9), None, None),
                (160, Some(4), None, None),
                (290, None, None, Some(true)),
            ]
        );
    }
}
