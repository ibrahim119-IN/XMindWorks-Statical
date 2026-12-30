//! DXF code page ($DWGCODEPAGE) to encoding mapping.
//!
//! Maps DXF code page names to the legacy encodings the codec reads and writes
//! text with. Most pages are `encoding_rs` encodings. The DOS and Macintosh
//! single-byte pages `encoding_rs` does not carry use the tables in
//! `code_page_tables`, and both directions of a page read the same table.

use super::code_page_tables as tables;
use encoding_rs::Encoding;
use std::borrow::Cow;

/// A legacy code page the DXF and DWG text codecs decode and encode with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CodePage {
    /// A code page `encoding_rs` decodes.
    Rs(&'static Encoding),
    /// A single-byte page: its name, and the character of each byte 0x80..=0xFF.
    Table {
        name: &'static str,
        upper: &'static [u16; 128],
    },
}

impl From<&'static Encoding> for CodePage {
    fn from(encoding: &'static Encoding) -> Self {
        CodePage::Rs(encoding)
    }
}

impl PartialEq<&'static Encoding> for CodePage {
    fn eq(&self, other: &&'static Encoding) -> bool {
        matches!(self, CodePage::Rs(encoding) if encoding == other)
    }
}

impl CodePage {
    /// Decode `bytes`. The flag is set when a byte has no character in the page.
    pub fn decode<'a>(&self, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
        match self {
            CodePage::Rs(encoding) => {
                let (text, _, had_errors) = encoding.decode(bytes);
                (text, had_errors)
            }
            CodePage::Table { upper, .. } => {
                let mut text = String::with_capacity(bytes.len());
                let mut had_errors = false;
                for &byte in bytes {
                    if byte < 0x80 {
                        text.push(char::from(byte));
                        continue;
                    }
                    match char::from_u32(u32::from(upper[usize::from(byte - 0x80)])) {
                        Some(ch) => text.push(ch),
                        None => {
                            had_errors = true;
                            text.push('\u{FFFD}');
                        }
                    }
                }
                (Cow::Owned(text), had_errors)
            }
        }
    }

    /// Decode `bytes` without looking for a byte order mark, as the DWG readers do.
    pub fn decode_without_bom_handling<'a>(&self, bytes: &'a [u8]) -> (Cow<'a, str>, bool) {
        match self {
            CodePage::Rs(encoding) => encoding.decode_without_bom_handling(bytes),
            CodePage::Table { .. } => self.decode(bytes),
        }
    }

    /// Encode `text`. The flag is set when a character is not in the page; such
    /// a character is written as `?` by a table page, and an `encoding_rs` page
    /// writes its own substitution.
    pub fn encode<'a>(&self, text: &'a str) -> (Cow<'a, [u8]>, bool) {
        match self {
            CodePage::Rs(encoding) => {
                let (bytes, _, unmappable) = encoding.encode(text);
                (bytes, unmappable)
            }
            CodePage::Table { upper, .. } => {
                let mut bytes = Vec::with_capacity(text.len());
                let mut unmappable = false;
                for ch in text.chars() {
                    if (ch as u32) < 0x80 {
                        bytes.push(ch as u8);
                        continue;
                    }
                    match upper.iter().position(|&unit| u32::from(unit) == ch as u32) {
                        Some(index) => bytes.push(0x80 + index as u8),
                        None => {
                            unmappable = true;
                            bytes.push(b'?');
                        }
                    }
                }
                (Cow::Owned(bytes), unmappable)
            }
        }
    }
}

fn table(name: &'static str, upper: &'static [u16; 128]) -> Option<Option<CodePage>> {
    Some(Some(CodePage::Table { name, upper }))
}

/// Get the code page for a DXF `$DWGCODEPAGE` string.
///
/// Returns `None` if the encoding is UTF-8 or ASCII (no transcoding needed).
/// An unrecognised name falls back to Windows-1252, the common DXF default.
///
/// # Rules
/// - If the DXF version is AC1021 (AutoCAD 2007+) or later, UTF-8 is always
///   used regardless of $DWGCODEPAGE — callers should not call this function.
/// - Otherwise, the code page string (case-insensitive) is looked up in the
///   mapping table.
pub fn encoding_from_code_page(code_page: &str) -> Option<CodePage> {
    match page_for(code_page) {
        Some(page) => page,
        // An unrecognised name: the common DXF default.
        None => Some(CodePage::Rs(encoding_rs::WINDOWS_1252)),
    }
}

/// The code page a `$DWGCODEPAGE` name stands for, or `None` when the name is
/// not one this codec knows (a drawing with such a name is read as Windows-1252
/// by [`encoding_from_code_page`]). Unicode and ASCII names are known pages with
/// no transcoding, so they give `None` too: check with [`known_code_page`] when
/// the difference matters.
pub fn known_code_page(code_page: &str) -> Option<CodePage> {
    page_for(code_page).flatten()
}

/// Outer `None`: the name is not a known page. `Some(None)`: a known name with
/// no transcoding (ASCII, UTF-8). `Some(Some(page))`: the page.
fn page_for(code_page: &str) -> Option<Option<CodePage>> {
    let rs = |encoding: &'static Encoding| Some(Some(CodePage::Rs(encoding)));
    // `ANSI_1256` and `ANSI1256` name one page: the underscore is not significant.
    let name: String = code_page
        .to_ascii_lowercase()
        .chars()
        .filter(|&c| c != '_')
        .collect();
    match name.as_str() {
        // Asian encodings
        "gb2312" | "ansi936" => rs(encoding_rs::GBK),
        "big5" | "ansi950" => rs(encoding_rs::BIG5),
        // Johab has no decoder here; it is read as EUC-KR, which is wrong for it.
        "korean" | "ansi949" | "johab" => rs(encoding_rs::EUC_KR),
        "ansi932" => rs(encoding_rs::SHIFT_JIS),

        // DOS/OEM code pages: the tables in `code_page_tables`.
        "dos437" => table("DOS437", &tables::DOS437),
        "dos850" => table("DOS850", &tables::DOS850),
        "dos852" => table("DOS852", &tables::DOS852),
        "dos855" => table("DOS855", &tables::DOS855),
        "dos857" => table("DOS857", &tables::DOS857),
        "dos860" => table("DOS860", &tables::DOS860),
        "dos861" => table("DOS861", &tables::DOS861),
        "dos863" => table("DOS863", &tables::DOS863),
        "dos864" => table("DOS864", &tables::DOS864),
        "dos865" => table("DOS865", &tables::DOS865),
        "dos869" => table("DOS869", &tables::DOS869),
        "dos866" => rs(encoding_rs::IBM866),

        // Macintosh Roman
        "mac-roman" | "macintosh" => table("MAC-ROMAN", &tables::MAC_ROMAN),

        // Windows/ANSI code pages
        "ansi874" => rs(encoding_rs::WINDOWS_874),
        "ansi1250" => rs(encoding_rs::WINDOWS_1250),
        "ansi1251" => rs(encoding_rs::WINDOWS_1251),
        "ansi1252" => rs(encoding_rs::WINDOWS_1252),
        "ansi1253" => rs(encoding_rs::WINDOWS_1253),
        "ansi1254" => rs(encoding_rs::WINDOWS_1254),
        "ansi1255" => rs(encoding_rs::WINDOWS_1255),
        "ansi1256" => rs(encoding_rs::WINDOWS_1256),
        "ansi1257" => rs(encoding_rs::WINDOWS_1257),
        "ansi1258" => rs(encoding_rs::WINDOWS_1258),

        // ISO encodings
        "iso8859-1" => rs(encoding_rs::WINDOWS_1252),
        "iso8859-2" => rs(encoding_rs::ISO_8859_2),
        "iso8859-3" => rs(encoding_rs::ISO_8859_3),
        "iso8859-4" => rs(encoding_rs::ISO_8859_4),
        "iso8859-5" => rs(encoding_rs::ISO_8859_5),
        "iso8859-6" => rs(encoding_rs::ISO_8859_6),
        "iso8859-7" => rs(encoding_rs::ISO_8859_7),
        "iso8859-8" => rs(encoding_rs::ISO_8859_8),
        "iso8859-9" => rs(encoding_rs::WINDOWS_1254),
        "iso8859-10" => rs(encoding_rs::ISO_8859_10),
        "iso8859-13" => rs(encoding_rs::ISO_8859_13),
        "iso8859-14" => rs(encoding_rs::ISO_8859_14),
        "iso8859-15" => rs(encoding_rs::ISO_8859_15),

        // KOI8-R (Russian)
        "koi8-r" => rs(encoding_rs::KOI8_R),
        "koi8-u" => rs(encoding_rs::KOI8_U),

        // ASCII / UTF-8 / no fallback needed
        "ascii" | "utf-8" | "utf8" | "unicode" => Some(None),

        _ => None,
    }
}

/// Resolve the compact code-page index stored in DWG file metadata.
pub fn dwg_code_page_name(index: u16) -> &'static str {
    match index {
        1 => "ASCII",
        2 => "ISO8859-1",
        3 => "ISO8859-2",
        4 => "ISO8859-3",
        5 => "ISO8859-4",
        6 => "ISO8859-5",
        7 => "ISO8859-6",
        8 => "ISO8859-7",
        9 => "ISO8859-8",
        10 => "ISO8859-9",
        11 => "DOS437",
        12 => "DOS850",
        13 => "DOS852",
        14 => "DOS855",
        15 => "DOS857",
        16 => "DOS860",
        17 => "DOS861",
        18 => "DOS863",
        19 => "DOS864",
        20 => "DOS865",
        21 => "DOS869",
        22 | 38 => "ANSI_932",
        23 => "MAC-ROMAN",
        24 | 41 => "BIG5",
        25 | 40 => "KOREAN",
        26 | 42 => "JOHAB",
        27 => "DOS866",
        28 => "ANSI_1250",
        29 => "ANSI_1251",
        30 => "ANSI_1252",
        31 | 39 => "GB2312",
        32 => "ANSI_1253",
        33 => "ANSI_1254",
        34 => "ANSI_1255",
        35 => "ANSI_1256",
        36 => "ANSI_1257",
        37 => "ANSI_874",
        43 => "UTF-8",
        44 => "ANSI_1258",
        _ => "ANSI_1252",
    }
}

/// Convert a DXF `$DWGCODEPAGE` name to the compact DWG metadata index.
pub fn dwg_code_page_index(code_page: &str) -> u16 {
    match code_page.to_ascii_lowercase().as_str() {
        "ascii" => 1,
        "iso8859-1" | "iso_8859-1" => 2,
        "iso8859-2" | "iso_8859-2" => 3,
        "iso8859-3" | "iso_8859-3" => 4,
        "iso8859-4" | "iso_8859-4" => 5,
        "iso8859-5" | "iso_8859-5" => 6,
        "iso8859-6" | "iso_8859-6" => 7,
        "iso8859-7" | "iso_8859-7" => 8,
        "iso8859-8" | "iso_8859-8" => 9,
        "iso8859-9" | "iso_8859-9" => 10,
        "dos437" => 11,
        "dos850" => 12,
        "dos852" => 13,
        "dos855" => 14,
        "dos857" => 15,
        "dos860" => 16,
        "dos861" => 17,
        "dos863" => 18,
        "dos864" => 19,
        "dos865" => 20,
        "dos869" => 21,
        "ansi_932" | "dos932" => 22,
        "mac-roman" | "macintosh" => 23,
        "big5" | "ansi_950" | "dos950" => 24,
        "korean" | "ansi_949" => 25,
        "johab" => 26,
        "dos866" => 27,
        "ansi_1250" | "ansi1250" => 28,
        "ansi_1251" | "ansi1251" => 29,
        "ansi_1252" | "ansi1252" => 30,
        "gb2312" | "ansi_936" => 31,
        "ansi_1253" | "ansi1253" => 32,
        "ansi_1254" | "ansi1254" => 33,
        "ansi_1255" | "ansi1255" => 34,
        "ansi_1256" | "ansi1256" => 35,
        "ansi_1257" | "ansi1257" => 36,
        "ansi_874" => 37,
        "utf-8" | "utf8" | "unicode" => 43,
        "ansi_1258" | "ansi1258" => 44,
        _ => 30,
    }
}

/// The code page a DWG file of this index is read and written with.
pub fn encoding_from_dwg_code_page(index: u16) -> CodePage {
    encoding_from_code_page(dwg_code_page_name(index))
        .unwrap_or(CodePage::Rs(encoding_rs::WINDOWS_1252))
}

/// Encode a string to a legacy (pre-UTF-16) DWG code page.
///
/// Characters the code page cannot represent are emitted as AutoCAD CIF
/// `\U+XXXX` escapes (astral-plane characters as a surrogate pair of
/// escapes) instead of `encoding_rs`'s HTML `&#NNNNN;` references, which
/// no CAD application understands. Well-formed CIF escapes round-trip
/// through [`decode_cif_escapes`].
pub fn encode_legacy_string(text: &str, encoding: CodePage) -> Vec<u8> {
    let (encoded, unmappable) = encoding.encode(text);
    if !unmappable {
        return encoded.into_owned();
    }
    let mut out = Vec::with_capacity(text.len() + 6);
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        // Every DWG code page is stateless, so per-char encoding is safe.
        let (bytes, unmappable) = encoding.encode(ch.encode_utf8(&mut buf));
        if unmappable {
            let mut units = [0u16; 2];
            for unit in ch.encode_utf16(&mut units) {
                out.extend_from_slice(format!("\\U+{:04X}", unit).as_bytes());
            }
        } else {
            out.extend_from_slice(&bytes);
        }
    }
    out
}

/// Decode AutoCAD CIF `\U+XXXX` escapes (exactly four hex digits) into
/// Unicode characters.
///
/// A high-surrogate escape followed by a low-surrogate escape combines into
/// a scalar value. Malformed or unterminated escapes are left as literal
/// text, and invalid code points are dropped — matching the MTEXT
/// formatter's behavior for the same escapes.
pub fn decode_cif_escapes(text: &str) -> String {
    if !text.contains("\\U+") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let hex_at = |start: usize| -> Option<u16> {
        if start + 4 > len {
            return None;
        }
        let hex: String = chars[start..start + 4].iter().collect();
        u16::from_str_radix(&hex, 16).ok()
    };
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < len {
        if chars[i] == '\\' && i + 7 <= len && chars[i + 1] == 'U' && chars[i + 2] == '+' {
            if let Some(unit) = hex_at(i + 3) {
                i += 7;
                let mut units = [unit, 0];
                let mut count = 1usize;
                // Combine a following low-surrogate escape into one scalar.
                if (0xD800..0xDC00).contains(&unit)
                    && i + 7 <= len
                    && chars[i] == '\\'
                    && chars[i + 1] == 'U'
                    && chars[i + 2] == '+'
                {
                    if let Some(low) = hex_at(i + 3) {
                        if (0xDC00..0xE000).contains(&low) {
                            units[1] = low;
                            count = 2;
                            i += 7;
                        }
                    }
                }
                if let Some(Ok(ch)) = std::char::decode_utf16(units[..count].iter().copied()).next()
                {
                    out.push(ch);
                }
                continue;
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Decode AutoCAD MIF `\M+nxxyy` escapes into Unicode characters.
///
/// The digit `n` selects the legacy double-byte code page: 1 is Shift-JIS,
/// 2 is Big5, 3 is EUC-KR, 4 is Johab, and 5 is GB2312/GBK. The following
/// four hexadecimal digits are decoded as the two bytes in that code page.
/// Malformed escapes and byte sequences that the selected encoding cannot
/// decode are left as literal text.
pub fn decode_mif_escapes(text: &str) -> String {
    if !text.contains("\\M+") {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let len = chars.len();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < len {
        if i + 8 <= len && chars[i] == '\\' && chars[i + 1] == 'M' && chars[i + 2] == '+' {
            let encoding = match chars[i + 3] {
                '1' => Some(encoding_rs::SHIFT_JIS),
                '2' => Some(encoding_rs::BIG5),
                '3' => Some(encoding_rs::EUC_KR),
                // Johab: no decoder here, so the escape stays literal.
                '5' => Some(encoding_rs::GBK),
                _ => None,
            };
            if let Some(encoding) = encoding {
                let hex: String = chars[i + 4..i + 8].iter().collect();
                if let Ok(value) = u16::from_str_radix(&hex, 16) {
                    let bytes = value.to_be_bytes();
                    let (decoded, _, had_errors) = encoding.decode(&bytes);
                    if !had_errors {
                        out.push_str(&decoded);
                        i += 8;
                        continue;
                    }
                }
            }
        }
        out.push(chars[i]);
        i += 1;
    }
    out
}

/// Whether `text` holds a legacy escape (`\U+XXXX` or `\M+nXXXX`).
pub fn has_legacy_escape(text: &str) -> bool {
    text.contains("\\U+") || text.contains("\\M+")
}

/// Decode both legacy AutoCAD escape formats found in pre-Unicode strings.
pub fn decode_legacy_escapes(text: &str) -> String {
    decode_cif_escapes(&decode_mif_escapes(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_ansi_1252() {
        let enc = encoding_from_code_page("ANSI_1252");
        assert_eq!(enc, Some(CodePage::Rs(encoding_rs::WINDOWS_1252)));
    }

    #[test]
    fn test_case_insensitive() {
        assert_eq!(
            encoding_from_code_page("ansi_1251"),
            encoding_from_code_page("ANSI_1251")
        );
    }

    #[test]
    fn code_page_spellings_without_underscore_name_the_same_page() {
        assert_eq!(
            encoding_from_code_page("ANSI1256"),
            Some(CodePage::Rs(encoding_rs::WINDOWS_1256))
        );
        assert_eq!(encoding_from_code_page("ansi_1256"), encoding_from_code_page("ANSI1256"));
        assert_eq!(encoding_from_code_page("iso_8859-2"), encoding_from_code_page("ISO8859-2"));
    }

    #[test]
    fn known_code_page_tells_an_unknown_name_from_a_known_one() {
        assert_eq!(known_code_page("ANSI_1251"), Some(CodePage::Rs(encoding_rs::WINDOWS_1251)));
        assert_eq!(known_code_page("ansi1251"), Some(CodePage::Rs(encoding_rs::WINDOWS_1251)));
        assert_eq!(known_code_page("UTF-8"), None, "Unicode has no transcoding page");
        assert_eq!(known_code_page("SOMETHING_UNKNOWN"), None);
        // The lenient lookup still reads an unknown name as Windows-1252.
        assert_eq!(
            encoding_from_code_page("SOMETHING_UNKNOWN"),
            Some(CodePage::Rs(encoding_rs::WINDOWS_1252))
        );
    }

    #[test]
    fn dos437_is_us_oem_not_cyrillic() {
        // CP437 0x80 is C-cedilla (U+00C7); IBM866, the old alias, reads it as а.
        let page = encoding_from_code_page("DOS437").expect("dos437");
        assert_eq!(page.decode(&[0x80]).0, "\u{C7}");
    }

    #[test]
    fn mac_roman_decodes_with_its_own_table() {
        // Mac Roman 0x8E is e-acute; Windows-1252 would read it as Ž.
        let page = encoding_from_code_page("MAC-ROMAN").expect("mac roman");
        assert_eq!(page.decode(&[0x8E]).0, "é");
    }

    #[test]
    fn test_ascii_returns_none() {
        assert_eq!(encoding_from_code_page("ASCII"), None);
    }

    #[test]
    fn test_utf8_returns_none() {
        assert_eq!(encoding_from_code_page("UTF-8"), None);
    }

    #[test]
    fn test_unknown_returns_windows1252() {
        let enc = encoding_from_code_page("SOMETHING_UNKNOWN");
        assert_eq!(enc, Some(CodePage::Rs(encoding_rs::WINDOWS_1252)));
    }

    #[test]
    fn test_asian_encodings() {
        assert_eq!(encoding_from_code_page("GB2312"), Some(CodePage::Rs(encoding_rs::GBK)));
        assert_eq!(encoding_from_code_page("BIG5"), Some(CodePage::Rs(encoding_rs::BIG5)));
        assert_eq!(
            encoding_from_code_page("ANSI_932"),
            Some(CodePage::Rs(encoding_rs::SHIFT_JIS))
        );
        assert_eq!(encoding_from_code_page("KOREAN"), Some(CodePage::Rs(encoding_rs::EUC_KR)));
    }

    #[test]
    fn unsupported_dwg_pages_use_the_declared_fallback_encoding() {
        for page in [
            "KOI8-R",
            "KOI8-U",
            "ISO8859-10",
            "ISO8859-13",
            "ISO8859-14",
            "ISO8859-15",
        ] {
            let index = dwg_code_page_index(page);
            assert_eq!(index, 30);
            assert_eq!(encoding_from_dwg_code_page(index), encoding_rs::WINDOWS_1252);
        }
    }

    #[test]
    fn test_decode_cif_escapes() {
        assert_eq!(decode_cif_escapes("ab\\U+4E2Dcd"), "ab中cd");
        assert_eq!(decode_cif_escapes("\\U+0041\\U+0042"), "AB");
        // Exactly four hex digits: a fifth character stays literal.
        assert_eq!(decode_cif_escapes("\\U+00412"), "A2");
        // Malformed escapes stay literal.
        assert_eq!(decode_cif_escapes("\\U+GGGG"), "\\U+GGGG");
        assert_eq!(decode_cif_escapes("\\U+4E"), "\\U+4E");
        assert_eq!(decode_cif_escapes("no escapes here"), "no escapes here");
        // Invalid code points are dropped.
        assert_eq!(decode_cif_escapes("\\U+D800"), "");
        // Surrogate pair combines into a scalar.
        assert_eq!(decode_cif_escapes("\\U+D83D\\U+DE00"), "😀");
    }

    #[test]
    fn test_decode_mif_escapes() {
        assert_eq!(decode_mif_escapes(r"\M+5BCFE\M+5BAC5"), "件号");
        assert_eq!(decode_legacy_escapes(r"\M+5BCFE\U+0021"), "件!");
        assert_eq!(decode_mif_escapes(r"\M+9BCFE"), r"\M+9BCFE");
        assert_eq!(decode_mif_escapes(r"\M+5GGGG"), r"\M+5GGGG");
        // Shift-JIS as SolidWorks writes it, mixed with literal text.
        assert_eq!(decode_mif_escapes("\\M+18B5A术\\M+19776\\M+18B81"), "技术要求");
        // Johab has no decoder: the escape stays literal.
        assert_eq!(decode_mif_escapes("\\M+4ABCD"), "\\M+4ABCD");
    }

    #[test]
    fn test_encode_legacy_string_cif_escapes() {
        // Mappable chars encode directly.
        assert_eq!(encode_legacy_string("AB", encoding_rs::WINDOWS_1252.into()), b"AB");
        // Unmappable chars become CIF escapes, not HTML references.
        let encoded = encode_legacy_string("中", encoding_rs::WINDOWS_1252.into());
        assert_eq!(String::from_utf8(encoded).unwrap(), "\\U+4E2D");
        // Astral-plane chars become a surrogate pair of escapes.
        let encoded = encode_legacy_string("😀", encoding_rs::WINDOWS_1252.into());
        assert_eq!(String::from_utf8(encoded).unwrap(), "\\U+D83D\\U+DE00");
        // GBK encodes Chinese directly with no escapes.
        assert_eq!(encode_legacy_string("中", encoding_rs::GBK.into()), &[0xD6, 0xD0]);
        // Round-trip through the decoder.
        let encoded = encode_legacy_string("a中b😀c", encoding_rs::WINDOWS_1252.into());
        let text = String::from_utf8(encoded).unwrap();
        assert_eq!(decode_cif_escapes(&text), "a中b😀c");
    }
}
