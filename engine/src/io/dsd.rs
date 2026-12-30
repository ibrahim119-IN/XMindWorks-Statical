//! Sheet list files (`.dsd`) for PUBLISH: the sheets in publish order and the
//! publish settings that go with them.
//!
//! The file is text in sections, like the other AutoCAD text files: an
//! `[Options]` section, then one `[Sheet n]` section per sheet (`Drawing=` and
//! `Layout=`, in order). Keys this build does not use are skipped on read.
//! Reading accepts a UTF-8 or UTF-16 text file with or without a byte-order
//! mark; writing produces UTF-8 with CRLF line ends.

/// One sheet of a sheet list: a layout of a drawing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DsdSheet {
    /// The drawing's path. Empty names the drawing that is open.
    pub drawing: String,
    /// The layout (or `Model`) the sheet publishes.
    pub layout: String,
}

/// A parsed sheet list: its sheets in order and its publish options.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DsdFile {
    pub sheets: Vec<DsdSheet>,
    /// Folder the output goes to; empty keeps the dialog's folder.
    pub output_folder: String,
    /// `1` publishes one multi-sheet file, `0` one file per sheet.
    pub multi_sheet: bool,
    /// Copies of each sheet, at least 1.
    pub copies: u32,
    /// Include the plot stamp on every sheet.
    pub plot_stamp: bool,
}

impl Default for DsdFile {
    fn default() -> Self {
        Self {
            sheets: Vec::new(),
            output_folder: String::new(),
            multi_sheet: true,
            copies: 1,
            plot_stamp: false,
        }
    }
}

/// Decode the bytes of a sheet list: UTF-16 when it starts with a byte-order
/// mark, otherwise UTF-8 (a UTF-8 mark is dropped).
pub fn decode_dsd_bytes(bytes: &[u8]) -> Result<String, String> {
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        let units: Vec<u16> = rest
            .chunks_exact(2)
            .map(|pair| u16::from_le_bytes([pair[0], pair[1]]))
            .collect();
        return String::from_utf16(&units).map_err(|_| "not a UTF-16 sheet list".to_string());
    }
    let bytes = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(bytes);
    String::from_utf8(bytes.to_vec()).map_err(|_| "not a text sheet list".to_string())
}

/// Parse the text of a sheet list.
pub fn parse_dsd(text: &str) -> Result<DsdFile, String> {
    let mut file = DsdFile::default();
    let mut section = String::new();
    // (drawing, layout) of each sheet section, in file order.
    let mut sheets: Vec<(usize, Option<String>, Option<String>)> = Vec::new();
    for raw in text.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
            continue;
        }
        if let Some(name) = line.strip_prefix('[').and_then(|rest| rest.strip_suffix(']')) {
            section = name.trim().to_ascii_lowercase();
            if let Some(number) = section.strip_prefix("sheet") {
                let number = number.trim();
                let index = number
                    .parse::<usize>()
                    .map_err(|_| format!("sheet section [{}] has no number", name.trim()))?;
                sheets.push((index, None, None));
            }
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        if section == "options" {
            match key.as_str() {
                "destinationfolder" => file.output_folder = value.to_string(),
                "multisheet" => file.multi_sheet = value != "0",
                "noofcopies" => {
                    file.copies = value
                        .parse::<u32>()
                        .map_err(|_| format!("NoOfCopies is not a number: {value}"))?
                        .max(1)
                }
                "plotstamp" => file.plot_stamp = value != "0",
                _ => {}
            }
        } else if section.starts_with("sheet") {
            let Some(current) = sheets.last_mut() else {
                continue;
            };
            match key.as_str() {
                "drawing" => current.1 = Some(value.to_string()),
                "layout" => current.2 = Some(value.to_string()),
                _ => {}
            }
        }
    }
    for (number, drawing, layout) in sheets {
        let layout = layout.ok_or_else(|| format!("sheet {number} names no layout"))?;
        file.sheets.push(DsdSheet {
            drawing: drawing.unwrap_or_default(),
            layout,
        });
    }
    Ok(file)
}

/// Write a sheet list as text: the options, then one section per sheet.
pub fn write_dsd(file: &DsdFile) -> String {
    let mut out = String::new();
    out.push_str("[Options]\r\n");
    out.push_str(&format!("NoOfCopies={}\r\n", file.copies.max(1)));
    out.push_str(&format!("MultiSheet={}\r\n", u8::from(file.multi_sheet)));
    out.push_str(&format!("PlotStamp={}\r\n", u8::from(file.plot_stamp)));
    if !file.output_folder.is_empty() {
        out.push_str(&format!("DestinationFolder={}\r\n", file.output_folder));
    }
    for (index, sheet) in file.sheets.iter().enumerate() {
        out.push_str("\r\n");
        out.push_str(&format!("[Sheet{}]\r\n", index + 1));
        out.push_str(&format!("Drawing={}\r\n", sheet.drawing));
        out.push_str(&format!("Layout={}\r\n", sheet.layout));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> DsdFile {
        DsdFile {
            sheets: vec![
                DsdSheet {
                    drawing: r"L:\drawings\plan.dwg".into(),
                    layout: "A1-Plan".into(),
                },
                DsdSheet {
                    drawing: String::new(),
                    layout: "Model".into(),
                },
            ],
            output_folder: r"L:\out".into(),
            multi_sheet: false,
            copies: 2,
            plot_stamp: true,
        }
    }

    #[test]
    fn a_sheet_list_round_trips_its_sheets_order_and_options() {
        let file = sample();
        let text = write_dsd(&file);
        assert_eq!(parse_dsd(&text).unwrap(), file);
    }

    #[test]
    fn sheets_keep_the_order_of_their_sections_and_unknown_keys_are_skipped() {
        let text = "[Options]\r\nSomethingElse=7\r\n\r\n[Sheet2]\r\nLayout=B\r\nDrawing=x.dwg\r\n\r\n[Sheet1]\r\nLayout=A\r\n";
        let file = parse_dsd(text).unwrap();
        let layouts: Vec<&str> = file.sheets.iter().map(|s| s.layout.as_str()).collect();
        assert_eq!(layouts, ["B", "A"], "sheets stay in file order");
        assert_eq!(file.sheets[0].drawing, "x.dwg");
        assert_eq!(file.sheets[1].drawing, "", "no drawing names the open drawing");
    }

    #[test]
    fn a_sheet_without_a_layout_is_refused_with_its_number() {
        let error = parse_dsd("[Sheet3]\r\nDrawing=x.dwg\r\n").unwrap_err();
        assert!(error.contains("sheet 3"), "names the sheet: {error}");
    }

    #[test]
    fn copies_below_one_are_read_as_one() {
        let file = parse_dsd("[Options]\r\nNoOfCopies=0\r\n").unwrap();
        assert_eq!(file.copies, 1);
        assert!(parse_dsd("[Options]\r\nNoOfCopies=many\r\n").is_err());
    }

    #[test]
    fn utf16_and_bom_encoded_lists_decode() {
        let text = write_dsd(&sample());
        let mut utf16 = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            utf16.extend_from_slice(&unit.to_le_bytes());
        }
        let decoded = decode_dsd_bytes(&utf16).unwrap();
        assert_eq!(parse_dsd(&decoded).unwrap(), sample());
        let mut utf8 = vec![0xEF, 0xBB, 0xBF];
        utf8.extend_from_slice(text.as_bytes());
        assert_eq!(parse_dsd(&decode_dsd_bytes(&utf8).unwrap()).unwrap(), sample());
    }
}
