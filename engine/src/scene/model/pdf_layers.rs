//! PDF layers (optional-content groups): what a file declares, and a source
//! whose layer visibility is overridden for an underlay.
//!
//! The override is an incremental update that replaces the catalog's default
//! optional-content configuration, so the rasteriser and the vector reader
//! both skip the hidden layers without any change to how they read a page.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use hayro::hayro_syntax::object::{Array, Dict, Name, ObjectIdentifier};
use hayro::hayro_syntax::Pdf;

use super::pdf_raster::{register_derived_source, source_bytes};

/// An optional-content group (layer) of a PDF.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfLayer {
    pub name: String,
    /// Shown by the file's default configuration.
    pub on_by_default: bool,
    object: (i32, i32),
}

fn text_string(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let units: Vec<u16> = bytes[2..]
            .chunks_exact(2)
            .map(|c| u16::from_be_bytes([c[0], c[1]]))
            .collect();
        return String::from_utf16_lossy(&units);
    }
    // PDF 2.0 text strings may be UTF-8 behind their own byte order mark (PT1-025).
    if let Some(utf8) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(utf8).into_owned();
    }
    bytes.iter().map(|&b| pdf_doc_char(b)).collect()
}

/// One byte of a PDFDocEncoding string (ISO 32000 Annex D): ASCII for the
/// seven-bit codes except the diacritic codes 0x18–0x1F, Latin-1 for 0xA1–0xFF
/// except 0xA0 (the euro sign) and 0xAD (undefined), and the typographic
/// punctuation and letters of 0x80–0x9E. The undefined codes read as U+FFFD.
fn pdf_doc_char(byte: u8) -> char {
    const HIGH: [u32; 31] = [
        0x2022, 0x2020, 0x2021, 0x2026, 0x2014, 0x2013, 0x0192, 0x2044, 0x2039, 0x203A, 0x2212, 0x2030, 0x201E,
        0x201C, 0x201D, 0x2018, 0x2019, 0x201A, 0x2122, 0xFB01, 0xFB02, 0x0141, 0x0152, 0x0160, 0x0178, 0x017D,
        0x0131, 0x0142, 0x0153, 0x0161, 0x017E,
    ];
    const DIACRITICS: [u32; 8] = [0x02D8, 0x02C7, 0x02C6, 0x02D9, 0x02DD, 0x02DB, 0x02DA, 0x02DC];
    let code = match byte {
        0x18..=0x1F => DIACRITICS[usize::from(byte - 0x18)],
        0x80..=0x9E => HIGH[usize::from(byte - 0x80)],
        0x9F | 0x7F | 0xAD => 0xFFFD,
        0xA0 => 0x20AC,
        other => u32::from(other),
    };
    char::from_u32(code).unwrap_or('\u{FFFD}')
}

type LayerCache = Mutex<HashMap<String, Arc<Vec<PdfLayer>>>>;

fn layer_cache() -> &'static LayerCache {
    static CACHE: OnceLock<LayerCache> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The layers a PDF declares, in file order. Read once per source: every
/// rebuild of an underlay with hidden layers asks for them.
pub fn layers(path: &str) -> Vec<PdfLayer> {
    if let Some(hit) = layer_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(path)
        .cloned()
    {
        return hit.to_vec();
    }
    let Some(bytes) = source_bytes(path) else {
        return Vec::new();
    };
    let found = read_layers(bytes);
    layer_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(path.to_string(), Arc::new(found.clone()));
    found
}

/// Drop the remembered layers of a source whose bytes were replaced.
pub(crate) fn forget(path: &str) {
    layer_cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .remove(path);
}

fn read_layers(bytes: Arc<Vec<u8>>) -> Vec<PdfLayer> {
    let Ok(pdf) = Pdf::new(bytes) else {
        return Vec::new();
    };
    let xref = pdf.xref();
    let Some(catalog) = xref.get::<Dict<'_>>(xref.root_id()) else {
        return Vec::new();
    };
    let Some(props) = catalog.get::<Dict<'_>>(b"OCProperties") else {
        return Vec::new();
    };
    let config = props.get::<Dict<'_>>(b"D").unwrap_or_default();
    let ids = |key: &[u8]| -> Vec<(i32, i32)> {
        config
            .get::<Array<'_>>(key)
            .map(|a| {
                a.raw_iter()
                    .filter_map(|item| item.as_obj_ref())
                    .map(|r| (r.obj_number, r.gen_number))
                    .collect()
            })
            .unwrap_or_default()
    };
    let base_off = config
        .get::<Name<'_>>(b"BaseState")
        .is_some_and(|n| n.as_ref() == b"OFF");
    let (on, off) = (ids(b"ON"), ids(b"OFF"));
    let Some(ocgs) = props.get::<Array<'_>>(b"OCGs") else {
        return Vec::new();
    };
    ocgs.raw_iter()
        .filter_map(|item| item.as_obj_ref())
        .filter_map(|r| {
            let id = (r.obj_number, r.gen_number);
            let dict = xref.get::<Dict<'_>>(ObjectIdentifier::from(r))?;
            let name = dict
                .get::<hayro::hayro_syntax::object::String<'_>>(b"Name")
                .map(|s| text_string(s.as_bytes()))
                .unwrap_or_default();
            let on_by_default = if base_off {
                on.contains(&id)
            } else {
                !off.contains(&id)
            };
            Some(PdfLayer {
                name,
                on_by_default,
                object: id,
            })
        })
        .collect()
}

/// A source whose `hidden` layers are off and every other layer on: the
/// original path when that is the file's own state, else a derived source
/// name registered with the updated bytes. Falls back to the original path
/// when the file cannot be updated (encrypted, unreadable catalog).
pub fn source_with_layers(path: &str, hidden: &[String]) -> String {
    let all = layers(path);
    if all.is_empty() {
        return path.to_string();
    }
    // A layer is off when the user hid it or the file shows it off by
    // default: hiding one layer must not switch on the file's other off layers.
    let off: Vec<&PdfLayer> = all
        .iter()
        .filter(|l| !l.on_by_default || hidden.iter().any(|h| *h == l.name))
        .collect();
    let defaults_off = all.iter().filter(|l| !l.on_by_default).count();
    if off.len() == defaults_off {
        return path.to_string();
    }
    let mut names: Vec<&str> = off.iter().map(|l| l.name.as_str()).collect();
    names.sort_unstable();
    let key = format!("{path}#layers-off={}", names.join("|"));
    if source_bytes(&key).is_some() {
        return key;
    }
    let Some(updated) = source_bytes(path).and_then(|bytes| with_layer_config(&bytes, &all, &off))
    else {
        return path.to_string();
    };
    register_derived_source(&key, Arc::new(updated));
    key
}

/// The bytes with an incremental update whose catalog lists `off` layers
/// as off in the default configuration and all others on.
fn with_layer_config(source: &Arc<Vec<u8>>, all: &[PdfLayer], off: &[&PdfLayer]) -> Option<Vec<u8>> {
    let bytes: &[u8] = source.as_slice();
    let pdf = Pdf::new(source.clone()).ok()?;
    let xref = pdf.xref();
    let root = xref.root_id();
    let catalog = xref.get::<Dict<'_>>(root)?;
    let raw = std::str::from_utf8(catalog.data()).ok()?.trim().to_string();
    let tail = String::from_utf8_lossy(&bytes[bytes.len().saturating_sub(4096)..]).into_owned();
    if tail.contains("/Encrypt") {
        return None;
    }
    let prev: usize = tail
        .rfind("startxref")
        .and_then(|i| tail[i + 9..].split_whitespace().next()?.parse().ok())?;
    let size: usize = {
        let region = String::from_utf8_lossy(&bytes[prev.min(bytes.len())..]).into_owned();
        let region = if region.contains("/Size") { region } else { tail.clone() };
        let i = region.find("/Size")?;
        region[i + 5..]
            .trim_start()
            .split(|c: char| !c.is_ascii_digit())
            .next()?
            .parse()
            .ok()?
    };
    let body = without_key(&raw, "/OCProperties")?;
    let refs = |layers: Vec<&PdfLayer>| {
        layers
            .iter()
            .map(|l| format!("{} {} R", l.object.0, l.object.1))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let props = format!(
        "/OCProperties << /OCGs [{}] /D << /BaseState /ON /OFF [{}] >> >>",
        refs(all.iter().collect()),
        refs(off.to_vec()),
    );
    let open = body.trim_end().strip_suffix(">>")?.trim_end();
    let catalog_text = format!("{open} {props} >>");
    let mut out = bytes.to_vec();
    if !out.ends_with(b"\n") {
        out.push(b'\n');
    }
    let object_offset = out.len();
    out.extend_from_slice(
        format!(
            "{} {} obj\n{catalog_text}\nendobj\n",
            root.obj_number, root.gen_number
        )
        .as_bytes(),
    );
    let xref_offset = out.len();
    out.extend_from_slice(
        format!(
            "xref\n0 1\n0000000000 65535 f \n{} 1\n{:010} {:05} n \ntrailer\n<< /Size {size} /Root {} {} R /Prev {prev} >>\nstartxref\n{xref_offset}\n%%EOF\n",
            root.obj_number, object_offset, root.gen_number, root.obj_number, root.gen_number,
        )
        .as_bytes(),
    );
    Some(out)
}

/// A dictionary's text without one key and its value (a dictionary, an
/// array, a reference or a single token).
fn without_key(dict: &str, key: &str) -> Option<String> {
    let Some(start) = dict.find(key) else {
        return Some(dict.to_string());
    };
    let rest = &dict[start + key.len()..];
    let value = rest.trim_start();
    let lead = rest.len() - value.len();
    let length = if value.starts_with("<<") || value.starts_with('[') {
        let (open, close) = if value.starts_with('[') { ("[", "]") } else { ("<<", ">>") };
        let mut depth = 0i32;
        let mut i = 0;
        loop {
            if i >= value.len() {
                return None;
            }
            if value[i..].starts_with(open) {
                depth += 1;
                i += open.len();
            } else if value[i..].starts_with(close) {
                depth -= 1;
                i += close.len();
                if depth == 0 {
                    break i;
                }
            } else {
                i += value[i..].chars().next()?.len_utf8();
            }
        }
    } else {
        let parts: Vec<&str> = value.split_whitespace().take(3).collect();
        if parts.len() == 3 && parts[2].starts_with('R') {
            value.find('R')? + 1
        } else {
            value
                .find(|c: char| c.is_whitespace() || c == '/' || c == '>')
                .unwrap_or(value.len())
        }
    };
    Some(format!("{}{}", &dict[..start], &rest[lead + length..]))
}

/// Layer names an underlay has switched off: the strings of its
/// `AdeskUnderlayLayerOverrideData` extended data, as the reference stores
/// them.
pub const LAYER_OVERRIDE_APP: &str = "AdeskUnderlayLayerOverrideData";

/// The first string of a DGN underlay's layer overrides, before the names.
pub const DGN_OVERRIDE_PLACEHOLDER: &str = "???DGN_Placeholder???";

pub fn hidden_layers(u: &codec::entities::Underlay) -> Vec<String> {
    u.common
        .extended_data
        .records()
        .iter()
        .filter(|r| r.application_name.eq_ignore_ascii_case(LAYER_OVERRIDE_APP))
        .flat_map(|r| r.values.iter())
        .filter_map(|v| match v {
            codec::xdata::XDataValue::String(s) if s != DGN_OVERRIDE_PLACEHOLDER => Some(s.clone()),
            _ => None,
        })
        .collect()
}

/// The source an underlay's page is read from, with its layer overrides.
pub fn underlay_source(u: &codec::entities::Underlay, file_path: &str) -> String {
    let hidden = hidden_layers(u);
    if hidden.is_empty() {
        return file_path.to_string();
    }
    source_with_layers(file_path, &hidden)
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::scene::model::pdf_raster::{rasterize_page_display, register_source, PdfPage};

    /// PT1-025: a layer name keeps its characters whatever its encoding: UTF-16
    /// with its byte order mark, UTF-8 behind its own mark, and PDFDocEncoding
    /// (the typographic codes and the diacritic codes included).
    #[test]
    fn layer_names_keep_their_characters_in_every_encoding() {
        let arabic = "مرحبا";
        let mut utf8_with_mark = vec![0xEF, 0xBB, 0xBF];
        utf8_with_mark.extend_from_slice(arabic.as_bytes());
        assert_eq!(text_string(&utf8_with_mark), arabic);

        let mut utf16 = vec![0xFE, 0xFF];
        utf16.extend(arabic.encode_utf16().flat_map(|u| u.to_be_bytes()));
        assert_eq!(text_string(&utf16), arabic);

        assert_eq!(text_string(b"Plan \xE9\x80\x9E"), "Plan \u{e9}\u{2022}\u{017E}");
        assert_eq!(text_string(&[0x80, 0x18, 0xA0]), "\u{2022}\u{02D8}\u{20AC}");
        assert_eq!(text_string(&[0x9F]), "\u{FFFD}", "an undefined code reads as the replacement character");
    }

    /// A one-page PDF with two optional-content layers: "A" (on by default)
    /// draws a black square, "B" (off by default) a red one.
    fn two_layer_pdf() -> Vec<u8> {
        let content = "/OC /A BDC 0 0 0 rg 10 10 80 80 re f EMC /OC /B BDC 1 0 0 rg 110 110 80 80 re f EMC";
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R] /D << /OFF [6 0 R] >> >> >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources << /Properties << /A 5 0 R /B 6 0 R >> >> >>".to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            "<< /Type /OCG /Name (A) >>".to_string(),
            "<< /Type /OCG /Name (B) >>".to_string(),
        ];
        let mut out = b"%PDF-1.7\n".to_vec();
        let mut offsets = Vec::new();
        for (n, body) in bodies.iter().enumerate() {
            offsets.push(out.len());
            out.extend_from_slice(format!("{} 0 obj\n{body}\nendobj\n", n + 1).as_bytes());
        }
        let xref_at = out.len();
        out.extend_from_slice(format!("xref\n0 {}\n0000000000 65535 f \n", bodies.len() + 1).as_bytes());
        for offset in &offsets {
            out.extend_from_slice(format!("{offset:010} 00000 n \n").as_bytes());
        }
        out.extend_from_slice(
            format!(
                "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n",
                bodies.len() + 1
            )
            .as_bytes(),
        );
        out
    }

    /// Opaque red and black pixels of a display raster.
    fn red_and_black(page: &PdfPage) -> (usize, usize) {
        let (mut red, mut black) = (0, 0);
        for px in page.pixels.chunks_exact(4) {
            if px[3] < 128 {
                continue;
            }
            if px[0] > 200 && px[1] < 60 && px[2] < 60 {
                red += 1;
            }
            if px[0] < 60 && px[1] < 60 && px[2] < 60 {
                black += 1;
            }
        }
        (red, black)
    }

    /// PT1-005: a file's layers are read from disk once; later asks come from memory.
    #[test]
    fn a_files_layers_are_read_from_disk_once() {
        let dir = std::env::temp_dir().join(format!("tyrex-layers-once-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("layers.pdf");
        std::fs::write(&file, two_layer_pdf()).unwrap();
        let path = file.to_string_lossy().into_owned();
        assert_eq!(layers(&path).len(), 2);
        let reads = crate::scene::model::pdf_raster::file_reads(&path);
        assert!(reads >= 1, "the first ask reads the file");
        for _ in 0..3 {
            assert_eq!(layers(&path).len(), 2);
        }
        assert_eq!(
            crate::scene::model::pdf_raster::file_reads(&path),
            reads,
            "later asks come from memory"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// PT1-002: hiding one layer leaves the layer that the file hides by
    /// default off, and the file's own state is what shows with nothing hidden.
    #[test]
    fn hiding_one_layer_keeps_the_files_own_off_layer_off() {
        let key = "memory://pdf-layers-two.pdf";
        register_source(key, Arc::new(two_layer_pdf()));
        let states: Vec<(String, bool)> = layers(key).into_iter().map(|l| (l.name, l.on_by_default)).collect();
        assert_eq!(states, vec![("A".to_string(), true), ("B".to_string(), false)]);

        let hidden_a = source_with_layers(key, &["A".to_string()]);
        let page = rasterize_page_display(&hidden_a, "1").expect("page renders");
        assert_eq!(red_and_black(&page), (0, 0), "A is hidden and B is off by default");

        let own = rasterize_page_display(&source_with_layers(key, &[]), "1").expect("page renders");
        let (red, black) = red_and_black(&own);
        assert_eq!(red, 0, "B is off in the file's own state");
        assert!(black > 0, "A is on in the file's own state");
    }
}
