// Compiled AutoCAD shape-file (.SHX) reader + shape tessellator.
//
// Parses the classic `AutoCAD-86 shapes 1.0/1.1` container (the format SHAPE
// entities and complex-linetype shapes reference) and interprets a shape's
// bytecode into unit-space polylines. The same reader draws SHX text fonts
// (shape, unifont and bigfont containers); a font key is an on-disk path or a
// bundled font (`bundled:<name>`, see `io::font_repo`).
//
// Bytecode reference (each item, pen starts DOWN at the origin):
//   0            end of shape
//   1 / 2        pen down / pen up
//   3 n / 4 n    divide / multiply the vector scale by n
//   5 / 6        push / pop the current position (4-deep stack)
//   7 n          draw subshape n
//   8 dx dy      signed byte displacement
//   9 …          repeated signed (dx,dy) pairs until (0,0)
//   0xA r f      octant arc: radius, flags (sign|start-octant|octant-count)
//   0xB s e hr r f  fractional arc
//   0xC dx dy b  bulge segment; 0xD … repeated until (0,0)
//   0xE          vertical-text-only flag: skip the NEXT item horizontally
//   else         vector: high nibble = length, low nibble = one of 16
//                predefined directions
//
// Results are cached per (file, shape-number); parse tables per file.

use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

use crate::io::font_repo::{bundled_font_bytes, BUNDLED_FONT_PREFIX};

/// One shape's tessellation in unit space: polylines of XY points.
pub type ShapePolylines = Arc<Vec<Vec<[f64; 2]>>>;

/// The 16 SHX vector directions. Diagonal-ish entries deliberately use the
/// classic half-steps (not normalized) — lengths scale per direction exactly
/// as AutoCAD draws them.
const DIRS: [[f64; 2]; 16] = [
    [1.0, 0.0],
    [1.0, 0.5],
    [1.0, 1.0],
    [0.5, 1.0],
    [0.0, 1.0],
    [-0.5, 1.0],
    [-1.0, 1.0],
    [-1.0, 0.5],
    [-1.0, 0.0],
    [-1.0, -0.5],
    [-1.0, -1.0],
    [-0.5, -1.0],
    [0.0, -1.0],
    [0.5, -1.0],
    [1.0, -1.0],
    [1.0, -0.5],
];

/// Which `AutoCAD-86` container a file is; decides how glyphs are keyed and
/// how a `7` (subshape) opcode is encoded.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum ShxKind {
    /// `shapes 1.0/1.1`: keyed by 8-bit code (or shape number).
    Shapes,
    /// `unifont 1.0`: keyed by Unicode code point.
    Unifont,
    /// `bigfont 1.0`: keyed by a double-byte legacy code (Big5, GBK, …).
    Bigfont,
}

struct ShxFile {
    kind: ShxKind,
    /// shape number → (name, spec bytes)
    shapes: HashMap<u16, (String, Vec<u8>)>,
}

fn file_cache() -> &'static Mutex<HashMap<String, Option<Arc<ShxFile>>>> {
    static C: OnceLock<Mutex<HashMap<String, Option<Arc<ShxFile>>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn shape_cache() -> &'static Mutex<HashMap<(String, u16), Option<(ShapePolylines, f64)>>> {
    static C: OnceLock<Mutex<HashMap<(String, u16), Option<(ShapePolylines, f64)>>>> =
        OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

fn load_file(path: &str) -> Option<Arc<ShxFile>> {
    if let Ok(c) = file_cache().lock() {
        if let Some(hit) = c.get(path) {
            return hit.clone();
        }
    }
    let parsed = parse_file(path).map(Arc::new);
    if let Ok(mut c) = file_cache().lock() {
        c.insert(path.to_string(), parsed.clone());
    }
    parsed
}

/// The bytes of a font key: a bundled font (`bundled:<name>`, see
/// `io::font_repo`) or an on-disk file.
fn read_font_bytes(key: &str) -> Option<std::borrow::Cow<'static, [u8]>> {
    match key.strip_prefix(BUNDLED_FONT_PREFIX) {
        Some(name) => bundled_font_bytes(name).map(std::borrow::Cow::Borrowed),
        None => std::fs::read(key).ok().map(std::borrow::Cow::Owned),
    }
}

/// True when `key` names a font this module can load: a bundled font or an
/// existing file.
pub fn is_font_key(key: &str) -> bool {
    match key.strip_prefix(BUNDLED_FONT_PREFIX) {
        Some(name) => bundled_font_bytes(name).is_some(),
        None => std::path::Path::new(key).is_file(),
    }
}

fn parse_file(path: &str) -> Option<ShxFile> {
    let bytes = read_font_bytes(path)?;
    // Header line: `AutoCAD-86 <kind> 1.x` + CR LF SUB.
    let head_end = bytes.iter().position(|&b| b == 0x1A)?;
    let header = String::from_utf8_lossy(&bytes[..head_end]);
    let kind = if header.contains("shapes") {
        ShxKind::Shapes
    } else if header.contains("unifont") {
        ShxKind::Unifont
    } else if header.contains("bigfont") {
        ShxKind::Bigfont
    } else {
        return None;
    };
    let mut p = head_end + 1;
    let rd_u16 = |p: &mut usize| -> Option<u16> {
        let v = u16::from_le_bytes([*bytes.get(*p)?, *bytes.get(*p + 1)?]);
        *p += 2;
        Some(v)
    };
    let rd_u32 = |p: &mut usize| -> Option<u32> {
        let v = u32::from_le_bytes([
            *bytes.get(*p)?,
            *bytes.get(*p + 1)?,
            *bytes.get(*p + 2)?,
            *bytes.get(*p + 3)?,
        ]);
        *p += 4;
        Some(v)
    };
    // Glyph data = leading NUL-terminated ASCII name, spec follows. A record
    // with no terminator has no name: all of it is spec.
    let split_named = |blob: &[u8]| -> (String, Vec<u8>) {
        match blob.iter().position(|&b| b == 0) {
            Some(name_end) => (
                String::from_utf8_lossy(&blob[..name_end]).into_owned(),
                blob[name_end + 1..].to_vec(),
            ),
            None => (String::new(), blob.to_vec()),
        }
    };
    let mut shapes = HashMap::new();
    match kind {
        ShxKind::Shapes => {
            let _first = rd_u16(&mut p)?;
            let _last = rd_u16(&mut p)?;
            let count = rd_u16(&mut p)? as usize;
            let mut dir: Vec<(u16, usize)> = Vec::with_capacity(count);
            for _ in 0..count {
                let num = rd_u16(&mut p)?;
                let len = rd_u16(&mut p)? as usize;
                dir.push((num, len));
            }
            for (num, len) in dir {
                let end = p.checked_add(len)?.min(bytes.len());
                let blob = &bytes[p..end];
                p = end;
                shapes.insert(num, split_named(blob));
            }
        }
        ShxKind::Unifont => {
            // u32 glyph count (including the font header), then the header
            // entry (u16 length + name NUL above below modes encoding
            // embedded 0), then `count - 1` × (u16 code, u16 length, data).
            let count = rd_u32(&mut p)? as usize;
            let head_len = rd_u16(&mut p)? as usize;
            let end = p.checked_add(head_len)?.min(bytes.len());
            shapes.insert(0, split_named(&bytes[p..end]));
            p = end;
            for _ in 1..count {
                let Some(code) = rd_u16(&mut p) else { break };
                let Some(len) = rd_u16(&mut p) else { break };
                let end = p.checked_add(len as usize)?.min(bytes.len());
                shapes.insert(code, split_named(&bytes[p..end]));
                p = end;
            }
        }
        ShxKind::Bigfont => {
            // u16 bytes per table entry (8), u16 table entries, u16 range
            // count, ranges × (u16 lo, u16 hi) of lead bytes, then the entry
            // table — a sparse hash table of (u16 code, u16 length, u32 file
            // offset); empty slots are all zero. Shape 0 (name NUL above
            // below modes) is the font header.
            let entry_size = rd_u16(&mut p)? as usize;
            let entries = rd_u16(&mut p)? as usize;
            let ranges = rd_u16(&mut p)? as usize;
            p = p.checked_add(ranges * 4)?;
            if entry_size < 8 {
                return None;
            }
            for i in 0..entries {
                let mut q = p.checked_add(i * entry_size)?;
                let Some(code) = rd_u16(&mut q) else { break };
                let Some(len) = rd_u16(&mut q) else { break };
                let Some(off) = rd_u32(&mut q) else { break };
                if off == 0 && len == 0 {
                    continue;
                }
                let start = off as usize;
                let end = start.saturating_add(len as usize).min(bytes.len());
                if start >= end {
                    continue;
                }
                shapes.insert(code, split_named(&bytes[start..end]));
            }
        }
    }
    Some(ShxFile { kind, shapes })
}

/// True when the file is an Asian big font (`AutoCAD-86 bigfont 1.0`).
pub fn is_bigfont(path: &str) -> bool {
    load_file(path).is_some_and(|f| f.kind == ShxKind::Bigfont)
}

/// The code page a drawing names (`$DWGCODEPAGE`) when it is one that transcodes;
/// `None` for no name, Unicode, or a name the codec does not know.
fn drawing_page(code_page: Option<&str>) -> Option<codec::io::dxf::code_page::CodePage> {
    code_page.and_then(codec::io::dxf::code_page::known_code_page)
}

/// The page single-byte shape codes are read in: the drawing's own page, else
/// AutoCAD's default ANSI_1252 for a drawing that names none.
fn shape_page(code_page: Option<&str>) -> Option<codec::io::dxf::code_page::CodePage> {
    drawing_page(code_page).or_else(|| {
        codec::io::dxf::code_page::encoding_from_code_page("ANSI_1252")
    })
}

/// The code pages a big font's double-byte codes may be in, most likely
/// first, guessed from the file name. Used unless the drawing's own page is a
/// double-byte page in [`DOUBLE_BYTE_PAGES`] (see [`bigfont_code`]). The codec maps a name to its encoding
/// (`ansi_950` Big5, `ansi_936` GBK, `ansi_932` Shift_JIS, `ansi_949` EUC-KR).
fn bigfont_code_pages(path: &str) -> [&'static str; 4] {
    let path = path.strip_prefix(BUNDLED_FONT_PREFIX).unwrap_or(path);
    let name = path
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(path)
        .to_ascii_lowercase();
    if name.contains("gb") || name.contains("hz") || name.contains("china") {
        ["ansi_936", "ansi_950", "ansi_932", "ansi_949"]
    } else if name.contains("bigfont") || name.contains("extfont") || name.contains("jp") {
        ["ansi_932", "ansi_950", "ansi_936", "ansi_949"]
    } else if name.contains("whg") || name.contains("kor") || name.contains("han") {
        ["ansi_949", "ansi_950", "ansi_936", "ansi_932"]
    } else {
        // `chineset.shx` and most Taiwanese fonts.
        ["ansi_950", "ansi_936", "ansi_932", "ansi_949"]
    }
}

/// Look up `ch` in a big font: encode it to the font's double-byte code in the
/// drawing's code page and fetch that shape, normalised like [`font_glyph`].
/// `None` when the file is not a big font or has no glyph for the character.
pub fn bigfont_glyph(
    path: &str,
    ch: char,
    code_page: Option<&str>,
) -> Option<Arc<crate::scene::text::lff::Glyph>> {
    font_glyph(path, bigfont_code(path, ch, code_page)?)
}

/// The metric extent (see [`font_glyph_extent`]) of the big-font glyph for `ch`.
pub fn bigfont_glyph_extent(path: &str, ch: char, code_page: Option<&str>) -> Option<[f32; 4]> {
    font_glyph_extent(path, bigfont_code(path, ch, code_page)?)
}

/// The East Asian double-byte pages: a drawing on one of them reads a big font's
/// codes in that page alone, with no file-name guess.
const DOUBLE_BYTE_PAGES: [&str; 4] = ["ANSI_932", "ANSI_936", "ANSI_949", "ANSI_950"];

/// The double-byte code of the big font's glyph for `ch`, if the font has one.
/// A drawing on one of [`DOUBLE_BYTE_PAGES`] encodes the character in that page
/// alone: a character with no byte pair there is undefined in the font (AutoCAD
/// draws the primary font's placeholder for it). Any other page (a single-byte
/// page such as ANSI_1252, UTF-8, or none) leaves the font's own encoding to the
/// file-name guess: AutoCAD draws `あ` with `extfont.shx` under ANSI_1252.
fn bigfont_code(path: &str, ch: char, code_page: Option<&str>) -> Option<u16> {
    let file = load_file(path)?;
    if file.kind != ShxKind::Bigfont {
        return None;
    }
    let mut buf = [0u8; 4];
    let s = ch.encode_utf8(&mut buf);
    let double_byte = code_page.is_some_and(|name| {
        DOUBLE_BYTE_PAGES
            .iter()
            .any(|d| name.eq_ignore_ascii_case(d))
    });
    let pages: Vec<codec::io::dxf::code_page::CodePage> = if double_byte {
        drawing_page(code_page).into_iter().collect()
    } else {
        bigfont_code_pages(path)
            .iter()
            .filter_map(|name| codec::io::dxf::code_page::encoding_from_code_page(name))
            .collect()
    };
    for page in pages {
        let (bytes, unmappable) = page.encode(s);
        if unmappable || bytes.len() != 2 {
            continue;
        }
        let code = u16::from_be_bytes([bytes[0], bytes[1]]);
        if file.shapes.contains_key(&code) {
            return Some(code);
        }
    }
    None
}

/// The shape key of `ch` in the font at `path`: its code point in a unifont,
/// the drawing code page's single byte in a shapes font (AutoCAD keys a shapes
/// font by the code-page byte, so `А` in ANSI_1251 is byte 0xC0). `None` when
/// the character has no key: beyond the key space, not encodable in the page,
/// or key 0, which is the font header.
fn char_key(path: &str, ch: char, code_page: Option<&str>) -> Option<u16> {
    let file = load_file(path)?;
    let key = match file.kind {
        ShxKind::Unifont => u16::try_from(u32::from(ch)).ok()?,
        ShxKind::Shapes => {
            let page = shape_page(code_page)?;
            let mut buf = [0u8; 4];
            let (bytes, unmappable) = page.encode(ch.encode_utf8(&mut buf));
            if unmappable || bytes.len() != 1 {
                return None;
            }
            u16::from(bytes[0])
        }
        ShxKind::Bigfont => return None,
    };
    (key != 0).then_some(key)
}

/// The glyph of `ch` in the SHX font at `path`, or `None` when the font has none
/// for it (see [`char_key`]).
pub fn font_glyph_for(
    path: &str,
    ch: char,
    code_page: Option<&str>,
) -> Option<Arc<crate::scene::text::lff::Glyph>> {
    font_glyph(path, char_key(path, ch, code_page)?)
}

/// Tessellate the shape named `name` (case-insensitive) from the SHX at
/// `path` — the `.lin` catalog references linetype shapes by name.
pub fn shape_polylines_by_name(path: &str, name: &str) -> Option<ShapePolylines> {
    shape_polylines(path, shape_number_by_name(path, name)?)
}

/// The number of the shape named `name` (case-insensitive) in the SHX at
/// `path`; `None` when the file is missing, is not a shapes file, or has no
/// shape of that name.
pub fn shape_number_by_name(path: &str, name: &str) -> Option<u16> {
    let file = load_file(path)?;
    file.shapes
        .iter()
        .find(|(_, (n, _))| n.eq_ignore_ascii_case(name))
        .map(|(&num, _)| num)
}

/// Tessellate `shape_number` from the SHX at `path` into unit-space
/// polylines. `None` when the file/shape is missing or not a shapes file.
pub fn shape_polylines(path: &str, shape_number: u16) -> Option<ShapePolylines> {
    shape_with_advance(path, shape_number).map(|(p, _)| p)
}

/// Like [`shape_polylines`], plus the pen's final X — a font glyph's advance.
pub fn shape_with_advance(path: &str, shape_number: u16) -> Option<(ShapePolylines, f64)> {
    let key = (path.to_string(), shape_number);
    if let Ok(c) = shape_cache().lock() {
        if let Some(hit) = c.get(&key) {
            return hit.clone();
        }
    }
    let built = build_shape(path, shape_number);
    if let Ok(mut c) = shape_cache().lock() {
        c.insert(key, built.clone());
    }
    built
}

fn build_shape(path: &str, shape_number: u16) -> Option<(ShapePolylines, f64)> {
    build_shape_full(path, shape_number).map(|(polys, advance, _)| (polys, advance))
}

/// A shape's polylines, its advance, and the metric extent its arcs add (see
/// [`extend_for_arc`]); `None` when it has neither ink nor an advance.
fn build_shape_full(path: &str, shape_number: u16) -> Option<(ShapePolylines, f64, [f64; 4])> {
    let file = load_file(path)?;
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur: Vec<[f64; 2]> = vec![[0.0, 0.0]];
    let mut st = InterpState {
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        pen_down: true,
        stack: Vec::new(),
        ext: [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        overflow: false,
    };
    interpret(&file, shape_number, &mut st, &mut cur, &mut out, 0);
    if st.overflow {
        return None;
    }
    if cur.len() > 1 {
        out.push(cur);
    }
    let advance = st.x;
    if out.is_empty() {
        // A pen-up-only glyph (space) still carries its advance.
        if advance.abs() < 1e-12 {
            return None;
        }
        return Some((Arc::new(Vec::new()), advance, st.ext));
    }
    Some((Arc::new(out), advance, st.ext))
}

// ── SHX text fonts ────────────────────────────────────────────────────────────
//
// A classic SHX *font* is the same container with glyphs keyed by character
// code and shape #0 holding the font header: `above, below, modes, 0` (the
// cap height above the baseline and the descender depth).

/// Font metrics: (above, below). `None` when the file has no shape #0 header.
pub fn font_metrics(path: &str) -> Option<(f64, f64)> {
    let file = load_file(path)?;
    let (_, spec) = file.shapes.get(&0)?;
    let above = *spec.first()? as f64;
    let below = *spec.get(1)? as f64;
    if above <= 0.0 {
        return None;
    }
    Some((above, below))
}

/// The line feed of an SHX font: how far its shape 10 moves the pen down, in font units (the units of
/// `above`). `None` when the font has no line feed shape, that shape moves the pen nowhere, or it
/// cannot be read.
pub fn line_feed_step(path: &str) -> Option<f64> {
    let file = load_file(path)?;
    let mut out: Vec<Vec<[f64; 2]>> = Vec::new();
    let mut cur: Vec<[f64; 2]> = vec![[0.0, 0.0]];
    let mut st = InterpState {
        x: 0.0,
        y: 0.0,
        scale: 1.0,
        pen_down: true,
        stack: Vec::new(),
        ext: [
            f64::INFINITY,
            f64::INFINITY,
            f64::NEG_INFINITY,
            f64::NEG_INFINITY,
        ],
        overflow: false,
    };
    interpret(&file, 10, &mut st, &mut cur, &mut out, 0);
    if st.overflow || !st.y.is_finite() || st.y.abs() < 1e-12 {
        return None;
    }
    Some(st.y.abs())
}

fn glyph_cache(
) -> &'static Mutex<HashMap<(String, u16), Option<Arc<crate::scene::text::lff::Glyph>>>> {
    static C: OnceLock<
        Mutex<HashMap<(String, u16), Option<Arc<crate::scene::text::lff::Glyph>>>>,
    > = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Look up character `code` as a font glyph, normalised so the font's
/// `above` (cap height) maps to 9 units — the scale every stroke-font
/// consumer in the text pipeline expects.
pub fn font_glyph(path: &str, code: u16) -> Option<Arc<crate::scene::text::lff::Glyph>> {
    let key = (path.to_string(), code);
    if let Ok(c) = glyph_cache().lock() {
        if let Some(hit) = c.get(&key) {
            return hit.clone();
        }
    }
    let built = (|| {
        // Key 0 is the font header (`above below modes`), never a glyph.
        if code == 0 {
            return None;
        }
        let (above, _) = font_metrics(path)?;
        let (polys, advance) = shape_with_advance(path, code)?;
        // A glyph whose points or advance are not finite is refused: the
        // placeholder draws instead, never NaN geometry.
        if !advance.is_finite()
            || polys.iter().flatten().any(|p| !p[0].is_finite() || !p[1].is_finite())
        {
            return None;
        }
        let k = 9.0 / above;
        let strokes: Vec<Vec<[f32; 2]>> = polys
            .iter()
            .filter(|p| p.len() > 1)
            .map(|p| {
                p.iter()
                    .map(|&[x, y]| [(x * k) as f32, (y * k) as f32])
                    .collect()
            })
            .collect();
        Some(Arc::new(crate::scene::text::lff::Glyph {
            strokes,
            advance: (advance * k) as f32,
            fill_tris: Vec::new(),
        }))
    })();
    if let Ok(mut c) = glyph_cache().lock() {
        c.insert(key, built.clone());
    }
    built
}

/// The shape a character of an SHX font is drawn with: the character's own shape,
/// else the font's `?` shape. AutoCAD 2027 draws that placeholder for a character
/// the font lacks (measured on a4, ar and arab-iso: `ABA` and `A?A` box alike). A
/// font without a `?` shape draws nothing for it and advances by nothing (a-rb).
pub fn font_glyph_or_placeholder(
    path: &str,
    ch: char,
    code_page: Option<&str>,
) -> Arc<crate::scene::text::lff::Glyph> {
    font_glyph_for(path, ch, code_page)
        .or_else(|| font_glyph(path, u16::from(b'?')))
        .unwrap_or_else(|| {
            static EMPTY: OnceLock<Arc<crate::scene::text::lff::Glyph>> = OnceLock::new();
            EMPTY
                .get_or_init(|| {
                    Arc::new(crate::scene::text::lff::Glyph {
                        strokes: Vec::new(),
                        advance: 0.0,
                        fill_tris: Vec::new(),
                    })
                })
                .clone()
        })
}

/// The text-box extent of the glyph [`font_glyph_or_placeholder`] draws for `ch`.
pub fn font_glyph_or_placeholder_extent(
    path: &str,
    ch: char,
    code_page: Option<&str>,
) -> Option<[f32; 4]> {
    match char_key(path, ch, code_page) {
        Some(key) if font_glyph(path, key).is_some() => font_glyph_extent(path, key),
        _ => font_glyph_extent(path, u16::from(b'?')),
    }
}

fn extent_cache() -> &'static Mutex<HashMap<(String, u16), Option<[f32; 4]>>> {
    static C: OnceLock<Mutex<HashMap<(String, u16), Option<[f32; 4]>>>> = OnceLock::new();
    C.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The text-box extent of character `code` of the SHX font at `path`, normalised
/// like [`font_glyph`] (cap height `above` maps to 9 units): the box of the drawn
/// strokes grown by the arcs' metric extent. This is what AutoCAD's `textbox`
/// reports for the glyph, which can reach beyond the drawn arcs.
pub fn font_glyph_extent(path: &str, code: u16) -> Option<[f32; 4]> {
    let key = (path.to_string(), code);
    if let Ok(c) = extent_cache().lock() {
        if let Some(hit) = c.get(&key) {
            return *hit;
        }
    }
    let built = (|| {
        if code == 0 {
            return None;
        }
        let (above, _) = font_metrics(path)?;
        let (polys, _advance, ext) = build_shape_full(path, code)?;
        let mut b = ext;
        for stroke in polys.iter() {
            for &[x, y] in stroke {
                b[0] = b[0].min(x);
                b[1] = b[1].min(y);
                b[2] = b[2].max(x);
                b[3] = b[3].max(y);
            }
        }
        if !b.iter().all(|v| v.is_finite()) || b[0] > b[2] || b[1] > b[3] {
            return None;
        }
        let k = 9.0 / above;
        Some([
            (b[0] * k) as f32,
            (b[1] * k) as f32,
            (b[2] * k) as f32,
            (b[3] * k) as f32,
        ])
    })();
    if let Ok(mut c) = extent_cache().lock() {
        c.insert(key, built);
    }
    built
}

struct InterpState {
    x: f64,
    y: f64,
    scale: f64,
    pen_down: bool,
    stack: Vec<(f64, f64)>,
    /// The metric extent the arcs add, `[min x, min y, max x, max y]` in
    /// interpreter units: AutoCAD's text box takes it beside the drawn ink.
    ext: [f64; 4],
    /// Set when the bytecode drives the vector scale out of range (a repeated
    /// `4` past f64's range): the shape is rejected, never drawn with NaN.
    overflow: bool,
}

/// Grows the metric extent by an arc from `p` to `q` with bulge `b` (tan of a
/// quarter of its sweep; positive turns counter-clockwise). The box grows to the
/// bulge side by half the other chord extent times `|b|`: x by `|dy|/2·|b|`
/// beyond the chord on the side the arc bulges towards, y by `|dx|/2·|b|`. This
/// is AutoCAD 2027's text box (measured on a-rb, a4, ar and arab-iso glyphs), not
/// the drawn circle's own box.
fn extend_for_arc(ext: &mut [f64; 4], p: [f64; 2], q: [f64; 2], b: f64) {
    let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
    let chord = dx.hypot(dy);
    if chord < 1e-12 || b.abs() < 1e-12 {
        return;
    }
    let sign = if b > 0.0 { 1.0 } else { -1.0 };
    let (side_x, side_y) = (dy / chord * sign, -dx / chord * sign);
    let grow_x = dy.abs() / 2.0 * b.abs();
    let grow_y = dx.abs() / 2.0 * b.abs();
    if side_x > 1e-12 {
        ext[2] = ext[2].max(p[0].max(q[0]) + grow_x);
    } else if side_x < -1e-12 {
        ext[0] = ext[0].min(p[0].min(q[0]) - grow_x);
    }
    if side_y > 1e-12 {
        ext[3] = ext[3].max(p[1].max(q[1]) + grow_y);
    } else if side_y < -1e-12 {
        ext[1] = ext[1].min(p[1].min(q[1]) - grow_y);
    }
}

/// The metric extent of an arc of more than a half turn: its whole circle's box.
fn extend_for_circle(ext: &mut [f64; 4], cx: f64, cy: f64, r: f64) {
    ext[0] = ext[0].min(cx - r);
    ext[1] = ext[1].min(cy - r);
    ext[2] = ext[2].max(cx + r);
    ext[3] = ext[3].max(cy + r);
}

/// Append a straight segment / move in interpreter space.
fn advance(
    st: &mut InterpState,
    cur: &mut Vec<[f64; 2]>,
    out: &mut Vec<Vec<[f64; 2]>>,
    dx: f64,
    dy: f64,
) {
    st.x += dx * st.scale;
    st.y += dy * st.scale;
    if st.pen_down {
        cur.push([st.x, st.y]);
    } else {
        if cur.len() > 1 {
            out.push(std::mem::take(cur));
        }
        cur.clear();
        cur.push([st.x, st.y]);
    }
}

/// Arc from the current point: `start`/`sweep` in radians over `r` (already
/// scale-applied). Sampled into short segments.
fn emit_arc(
    st: &mut InterpState,
    cur: &mut Vec<[f64; 2]>,
    out: &mut Vec<Vec<[f64; 2]>>,
    r: f64,
    start: f64,
    sweep: f64,
) {
    if r <= 0.0 || sweep == 0.0 {
        return;
    }
    let cx = st.x - r * start.cos();
    let cy = st.y - r * start.sin();
    if sweep.abs() > std::f64::consts::PI {
        extend_for_circle(&mut st.ext, cx, cy, r);
    } else {
        let end = [
            cx + r * (start + sweep).cos(),
            cy + r * (start + sweep).sin(),
        ];
        extend_for_arc(&mut st.ext, [st.x, st.y], end, (sweep / 4.0).tan());
    }
    let steps = ((sweep.abs() / std::f64::consts::TAU * 32.0).ceil() as usize).max(2);
    for i in 1..=steps {
        let a = start + sweep * i as f64 / steps as f64;
        let nx = cx + r * a.cos();
        let ny = cy + r * a.sin();
        if st.pen_down {
            cur.push([nx, ny]);
        } else if i == steps {
            if cur.len() > 1 {
                out.push(std::mem::take(cur));
            }
            cur.clear();
            cur.push([nx, ny]);
        }
        st.x = nx;
        st.y = ny;
    }
}

/// Bulge segment (like LWPOLYLINE bulge, in ±127 units).
fn emit_bulge(
    st: &mut InterpState,
    cur: &mut Vec<[f64; 2]>,
    out: &mut Vec<Vec<[f64; 2]>>,
    dx: f64,
    dy: f64,
    bulge: f64,
) {
    let (sx, sy) = (st.x, st.y);
    let (ex, ey) = (sx + dx * st.scale, sy + dy * st.scale);
    let b = bulge / 127.0;
    extend_for_arc(&mut st.ext, [sx, sy], [ex, ey], b);
    if b.abs() < 1e-6 || !st.pen_down {
        advance(st, cur, out, dx, dy);
        return;
    }
    // The kernel's bulge arc through the chord, sampled at this font's density
    // (DU1-007).
    let chord = ((ex - sx).powi(2) + (ey - sy).powi(2)).sqrt();
    if chord < 1e-12 {
        return;
    }
    let Some(arc) = kernel::geom2d::BulgeArc::from_bulge([sx, sy], [ex, ey], b) else {
        return;
    };
    let steps = ((arc.sweep.abs() / std::f64::consts::TAU * 32.0).ceil() as usize).max(2);
    for i in 1..=steps {
        let [px, py] = arc.sample(i as f64 / steps as f64);
        cur.push([px, py]);
        st.x = px;
        st.y = py;
    }
    st.x = ex;
    st.y = ey;
    if let Some(last) = cur.last_mut() {
        *last = [ex, ey];
    }
}

fn interpret(
    file: &ShxFile,
    shape_number: u16,
    st: &mut InterpState,
    cur: &mut Vec<[f64; 2]>,
    out: &mut Vec<Vec<[f64; 2]>>,
    depth: usize,
) {
    if depth > 4 {
        return;
    }
    let Some((_, spec)) = file.shapes.get(&shape_number) else {
        return;
    };
    let b = spec.as_slice();
    let mut i = 0usize;
    let mut skip_next = false;
    while i < b.len() {
        let code = b[i];
        i += 1;
        // 0xE: the next item applies to vertical text only — decode it to
        // know its length, but discard its effect.
        let skipping = skip_next;
        skip_next = false;
        match code {
            0 => return,
            1 => {
                if !skipping {
                    st.pen_down = true;
                }
            }
            2 => {
                if !skipping {
                    st.pen_down = false;
                }
            }
            3 | 4 => {
                let n = *b.get(i).unwrap_or(&1) as f64;
                i += 1;
                if !skipping && n > 0.0 {
                    let scale = if code == 3 { st.scale / n } else { st.scale * n };
                    if scale.is_finite() {
                        st.scale = scale;
                    } else {
                        st.overflow = true;
                        return;
                    }
                }
            }
            5 => {
                if !skipping && st.stack.len() < 4 {
                    st.stack.push((st.x, st.y));
                }
            }
            6 => {
                if !skipping {
                    if let Some((px, py)) = st.stack.pop() {
                        st.x = px;
                        st.y = py;
                        if cur.len() > 1 {
                            out.push(std::mem::take(cur));
                        }
                        cur.clear();
                        cur.push([px, py]);
                    }
                }
            }
            7 => {
                let two_bytes = |i: usize| {
                    ((*b.get(i).unwrap_or(&0) as u16) << 8) | *b.get(i + 1).unwrap_or(&0) as u16
                };
                // A unifont names its subshape by a two-byte code point
                // (`7, hi, lo`); read as one byte, the low byte ran on as an
                // opcode and the glyph came out mangled (ISOCP's `9`, #1556).
                // A big font uses `7, 0, hi, lo`; a shape file one byte.
                let sub = if file.kind == ShxKind::Unifont {
                    i += 2;
                    two_bytes(i - 2)
                } else {
                    let sub = *b.get(i).unwrap_or(&0) as u16;
                    i += 1;
                    if file.kind == ShxKind::Bigfont && sub == 0 {
                        i += 2;
                        two_bytes(i - 2)
                    } else {
                        sub
                    }
                };
                if !skipping && sub != 0 && sub != shape_number {
                    interpret(file, sub, st, cur, out, depth + 1);
                }
            }
            8 => {
                let dx = *b.get(i).unwrap_or(&0) as i8 as f64;
                let dy = *b.get(i + 1).unwrap_or(&0) as i8 as f64;
                i += 2;
                if !skipping {
                    advance(st, cur, out, dx, dy);
                }
            }
            9 => loop {
                let dx = *b.get(i).unwrap_or(&0) as i8 as f64;
                let dy = *b.get(i + 1).unwrap_or(&0) as i8 as f64;
                i += 2;
                if dx == 0.0 && dy == 0.0 {
                    break;
                }
                if !skipping {
                    advance(st, cur, out, dx, dy);
                }
            },
            0xA => {
                let r = *b.get(i).unwrap_or(&0) as f64;
                let f = *b.get(i + 1).unwrap_or(&0);
                i += 2;
                // An octant count of 0 draws nothing (AutoCAD 2027 measured): it is
                // not a full circle.
                if !skipping && f & 7 != 0 {
                    let cw = f & 0x80 != 0;
                    let start_oct = ((f >> 4) & 7) as f64;
                    let n_oct = (f & 7) as f64;
                    let start = start_oct * std::f64::consts::FRAC_PI_4;
                    let sweep = n_oct * std::f64::consts::FRAC_PI_4 * if cw { -1.0 } else { 1.0 };
                    emit_arc(st, cur, out, r * st.scale, start, sweep);
                }
            }
            0xB => {
                let so = *b.get(i).unwrap_or(&0) as f64;
                let eo = *b.get(i + 1).unwrap_or(&0) as f64;
                let hr = *b.get(i + 2).unwrap_or(&0) as f64;
                let r = *b.get(i + 3).unwrap_or(&0) as f64;
                let f = *b.get(i + 4).unwrap_or(&0);
                i += 5;
                if !skipping {
                    let radius = (hr * 256.0 + r) * st.scale;
                    let dir = if f & 0x80 != 0 { -1.0 } else { 1.0 };
                    let start_oct = ((f >> 4) & 7) as f64;
                    let mut n_oct = (f & 7) as f64;
                    if n_oct == 0.0 {
                        n_oct = 8.0;
                    }
                    // Degrees: an octant is 45, and a byte is 1/256 of one.
                    let so_deg = so * 45.0 / 256.0;
                    let sweep_mag = n_oct * 45.0 - so_deg - (255.0 - eo) * 45.0 / 256.0;
                    if sweep_mag > 0.0 {
                        let start_exact = start_oct * 45.0 + dir * so_deg;
                        let end_exact = start_exact + dir * sweep_mag;
                        // AutoCAD keeps both ends of a fractional arc at a whole degree
                        // (measured on HELVETIC 'C' at height 75: its textbox matches
                        // only with the rounded ends). The arc is drawn and measured
                        // from the same rounded ends.
                        let start = start_exact.round();
                        let end = end_exact.round();
                        emit_arc(
                            st,
                            cur,
                            out,
                            radius,
                            start.to_radians(),
                            (end - start).to_radians(),
                        );
                    }
                }
            }
            0xC => {
                let dx = *b.get(i).unwrap_or(&0) as i8 as f64;
                let dy = *b.get(i + 1).unwrap_or(&0) as i8 as f64;
                let bu = *b.get(i + 2).unwrap_or(&0) as i8 as f64;
                i += 3;
                if !skipping {
                    emit_bulge(st, cur, out, dx, dy, bu);
                }
            }
            0xD => loop {
                let dx = *b.get(i).unwrap_or(&0) as i8 as f64;
                let dy = *b.get(i + 1).unwrap_or(&0) as i8 as f64;
                i += 2;
                if dx == 0.0 && dy == 0.0 {
                    break;
                }
                let bu = *b.get(i).unwrap_or(&0) as i8 as f64;
                i += 1;
                if !skipping {
                    emit_bulge(st, cur, out, dx, dy, bu);
                }
            },
            0xE => {
                skip_next = true;
            }
            v => {
                let len = (v >> 4) as f64;
                let dir = DIRS[(v & 0xF) as usize];
                if !skipping {
                    advance(st, cur, out, dir[0] * len, dir[1] * len);
                }
            }
        }
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Shape bytecode for a glyph: a horizontal 6-unit stroke, then end.
    /// (`0x60` = length 6, direction 0.)
    const BAR: [u8; 2] = [0x60, 0x00];

    fn tmp(name: &str, bytes: &[u8]) -> String {
        let dir = std::env::temp_dir().join(format!("ocs-shx-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(name);
        std::fs::write(&path, bytes).unwrap();
        path.to_string_lossy().into_owned()
    }

    /// A one-glyph `bigfont 1.0` keyed by the Big5 code of `中` (0xA4A4),
    /// laid out like `chineset.shx`: header, 8-byte entries in a sparse
    /// table, font header shape 0 (`name NUL above below modes`).
    fn synthetic_bigfont() -> Vec<u8> {
        let mut b = b"AutoCAD-86 bigfont 1.0\r\n\x1a".to_vec();
        let entries: u16 = 4;
        b.extend_from_slice(&8u16.to_le_bytes());
        b.extend_from_slice(&entries.to_le_bytes());
        b.extend_from_slice(&1u16.to_le_bytes()); // one lead-byte range
        b.extend_from_slice(&0x80u16.to_le_bytes());
        b.extend_from_slice(&0xFFu16.to_le_bytes());
        let table_at = b.len();
        b.resize(table_at + 8 * entries as usize, 0);
        let head_data: Vec<u8> = [b"BIG\x00".as_slice(), &[48u8, 0, 2]].concat();
        let glyph_data: Vec<u8> = [b"\x00".as_slice(), &BAR].concat();
        let head_off = b.len() as u32;
        b.extend_from_slice(&head_data);
        let glyph_off = b.len() as u32;
        b.extend_from_slice(&glyph_data);
        // Slot 0 = shape 0; slot 2 = the glyph (slots 1 and 3 stay empty).
        let mut entry = |slot: usize, code: u16, len: u16, off: u32| {
            let at = table_at + slot * 8;
            b[at..at + 2].copy_from_slice(&code.to_le_bytes());
            b[at + 2..at + 4].copy_from_slice(&len.to_le_bytes());
            b[at + 4..at + 8].copy_from_slice(&off.to_le_bytes());
        };
        entry(0, 0, head_data.len() as u16, head_off);
        entry(2, 0xA4A4, glyph_data.len() as u16, glyph_off);
        b
    }

    /// A `unifont 1.0` with the font header and one glyph for `A` (U+0041).
    fn synthetic_unifont() -> Vec<u8> {
        let mut b = b"AutoCAD-86 unifont 1.0\r\n\x1a".to_vec();
        b.extend_from_slice(&2u32.to_le_bytes()); // header + 1 glyph
        let head: Vec<u8> = [b"UNI\x00".as_slice(), &[6u8, 2, 2, 0, 0, 0]].concat();
        b.extend_from_slice(&(head.len() as u16).to_le_bytes());
        b.extend_from_slice(&head);
        let glyph: Vec<u8> = [b"\x00".as_slice(), &BAR].concat();
        b.extend_from_slice(&0x41u16.to_le_bytes());
        b.extend_from_slice(&(glyph.len() as u16).to_le_bytes());
        b.extend_from_slice(&glyph);
        b
    }

    #[test]
    fn bigfont_glyph_is_found_by_big5_code_and_scaled_to_cap_height() {
        let path = tmp("cjk.shx", &synthetic_bigfont());
        assert!(is_bigfont(&path));
        let (above, below) = font_metrics(&path).expect("font header");
        assert_eq!((above, below), (48.0, 0.0));
        // `中` → Big5 A4A4 → the glyph; `A` is not in a big font.
        let g = bigfont_glyph(&path, '中', None).expect("glyph for 中");
        // 6 font units at above = 48 → 6 * 9 / 48 = 1.125 text units.
        assert!((g.advance - 1.125).abs() < 1e-4, "advance {}", g.advance);
        assert_eq!(g.strokes.len(), 1);
        assert!(bigfont_glyph(&path, 'A', None).is_none());
        assert!(bigfont_glyph(&path, '國', None).is_none(), "unknown code must miss, not alias");
    }

    /// `AutoCAD-86 shapes 1.0` holding `shapes` as (shape number, blob) pairs; a
    /// blob is the name NUL-terminated followed by the spec bytes.
    fn shapes_file(shapes: &[(u16, Vec<u8>)]) -> Vec<u8> {
        let mut b = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        let first = shapes.iter().map(|s| s.0).min().unwrap_or(0);
        let last = shapes.iter().map(|s| s.0).max().unwrap_or(0);
        b.extend_from_slice(&first.to_le_bytes());
        b.extend_from_slice(&last.to_le_bytes());
        b.extend_from_slice(&(shapes.len() as u16).to_le_bytes());
        for (num, blob) in shapes {
            b.extend_from_slice(&num.to_le_bytes());
            b.extend_from_slice(&(blob.len() as u16).to_le_bytes());
        }
        for (_, blob) in shapes {
            b.extend_from_slice(blob);
        }
        b
    }

    /// A named shape record: `name NUL spec`.
    fn named(name: &str, spec: &[u8]) -> Vec<u8> {
        [name.as_bytes(), &[0u8], spec].concat()
    }

    /// The font header (shape 0, `above below`) of a 9-unit-high test font.
    fn header() -> (u16, Vec<u8>) {
        (0, named("", &[9, 0]))
    }

    #[test]
    fn fractional_arc_ends_are_whole_degrees_as_autocad_measures_them() {
        // The three fractional arcs that set the textbox of a helvetic 'C' at
        // height 75 (its other arcs lie inside). AutoCAD 2027 measured the box
        // (0.887401, -3.29764) to (66.9303, 74.9766); with the cap at 75 the
        // shape units are the text units.
        let spec = [
            0x02, 0x08, 0x03, 0x34, // pen up, to (3, 52)
            0x01, 0x05, 0x0B, 0xA8, 0x53, 0x00, 0x3E, 0x32, 0x06, // arc r 62, pop
            0x02, 0x08, 0x3C, 0x00, // to (63, 52)
            0x01, 0x05, 0x0B, 0x53, 0xA8, 0x00, 0x1F, 0x04, 0x06, // arc r 31, pop
            0x02, 0x08, 0xC4, 0xE0, // to (3, 20)
            0x01, 0x05, 0x0B, 0x7B, 0xCA, 0x00, 0x20, 0x44, 0x06, // arc r 32, pop
            0x00,
        ];
        let path = tmp(
            "helvetic-c-arcs.shx",
            &shapes_file(&[(0, named("", &[75, 25])), (0x43, named("C", &spec))]),
        );
        let e = font_glyph_extent(&path, 0x43).expect("extent of C");
        // Normalised to a 9-unit cap; back to text units at a cap of 75.
        let to_text = 75.0 / 9.0;
        for (got, want) in e.iter().zip([0.887401, -3.29764, 66.9303, 74.9766]) {
            let got = f64::from(*got) * to_text;
            assert!(
                (got - want).abs() < 1e-4,
                "textbox edge {got}, AutoCAD {want}"
            );
        }
    }

    #[test]
    fn line_feed_step_is_the_pen_move_of_shape_ten_in_font_units() {
        // Above 6 with a line feed of 10, and above 21 with one of 34 (two 15-unit moves and one of 4):
        // the steps are 10 and 34 font units, which Face::line_pitch turns into 10 / 6 and 34 / 21 of a
        // text height, 8.333333 and 8.095238 at height 5.
        let six = tmp(
            "lf-six.shx",
            &shapes_file(&[
                (0, named("", &[6, 0])),
                (10, named("", &[0x02, 0xAC, 0x00])),
            ]),
        );
        assert_eq!(line_feed_step(&six), Some(10.0));
        let twenty_one = tmp(
            "lf-twenty-one.shx",
            &shapes_file(&[
                (0, named("", &[21, 0])),
                (10, named("", &[0x02, 0xFC, 0xFC, 0x4C, 0x00])),
            ]),
        );
        assert_eq!(line_feed_step(&twenty_one), Some(34.0));
        let pitch = crate::scene::text::font_face::Face::resolve(&twenty_one)
            .line_pitch()
            .expect("the line feed reads");
        assert!((f64::from(pitch) * 5.0 - 8.095238).abs() < 1e-5, "{pitch}");
        let no_feed = tmp("lf-none.shx", &shapes_file(&[header()]));
        assert_eq!(line_feed_step(&no_feed), None, "a font without shape 10 has no line feed");
    }

    #[test]
    #[ignore = "needs AutoCAD's txt.shx"]
    fn autocad_txt_shx_line_feed_is_ten_units_above_six() {
        let path = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\txt.shx";
        assert_eq!(font_metrics(path), Some((6.0, 2.0)));
        assert_eq!(line_feed_step(path), Some(10.0));
    }

    #[test]
    fn shapes_font_is_keyed_by_the_drawing_code_page_byte() {
        // 0xC0 is Cyrillic А in ANSI_1251 (3 units wide); 0x41 is A (6 units).
        let path = tmp(
            "cyr-shapes.shx",
            &shapes_file(&[
                header(),
                (0x3F, named("Q", &[0x10, 0])),
                (0x41, named("A", &BAR)),
                (0xC0, named("CYR", &[0x30, 0])),
            ]),
        );
        let cyr = font_glyph_or_placeholder(&path, 'А', Some("ANSI_1251"));
        assert!((cyr.advance - 3.0).abs() < 1e-4, "shape 0xC0, got {}", cyr.advance);
        let a = font_glyph_or_placeholder(&path, 'A', Some("ANSI_1251"));
        assert!((a.advance - 6.0).abs() < 1e-4, "a Latin-1 letter keeps its own byte");
        // ANSI_1252 has no byte for А: the font's '?' placeholder (1 unit).
        let none = font_glyph_or_placeholder(&path, 'А', Some("ANSI_1252"));
        assert!((none.advance - 1.0).abs() < 1e-4, "placeholder, got {}", none.advance);
    }

    #[test]
    fn characters_beyond_the_key_space_draw_the_placeholder() {
        // Shape 0xF600 is a real glyph: U+1F600 truncated to 16 bits would find it.
        let path = tmp(
            "astral-shapes.shx",
            &shapes_file(&[
                header(),
                (0x3F, named("Q", &[0x10, 0])),
                (0xF600, named("TRAP", &BAR)),
            ]),
        );
        let placeholder = font_glyph_or_placeholder(&path, '?', None);
        for ch in ['\u{1F600}', '\u{10000}', '\u{0}'] {
            let g = font_glyph_or_placeholder(&path, ch, Some("ANSI_1252"));
            assert_eq!(g.advance, placeholder.advance, "{ch:?}");
            assert_eq!(g.strokes, placeholder.strokes, "{ch:?}");
        }
    }

    #[test]
    fn a_glyph_whose_scale_overflows_is_refused_not_drawn_with_nan() {
        // 200 × (4, 255) multiplies the vector scale past f64's range.
        let mut spec = Vec::new();
        for _ in 0..200 {
            spec.extend_from_slice(&[4, 255]);
        }
        spec.extend_from_slice(&BAR);
        let path = tmp(
            "scale-shapes.shx",
            &shapes_file(&[
                header(),
                (0x3F, named("Q", &BAR)),
                (1, named("BLOW", &spec)),
            ]),
        );
        assert!(font_glyph(&path, 1).is_none(), "an overflowing glyph is refused");
        let g = font_glyph_or_placeholder(&path, '\u{1}', Some("ANSI_1252"));
        assert!(g.advance.is_finite());
        assert!(g.strokes.iter().flatten().all(|p| p[0].is_finite() && p[1].is_finite()));
        assert!((g.advance - 6.0).abs() < 1e-4, "the '?' placeholder drew");
    }

    #[test]
    fn a_record_without_a_name_terminator_keeps_its_first_spec_byte() {
        // A 6-unit stroke with no end byte: no NUL anywhere in the record.
        let path = tmp(
            "noname-shapes.shx",
            &shapes_file(&[header(), (1, vec![0x60])]),
        );
        let g = font_glyph(&path, 1).expect("the spec is read from its first byte");
        assert!((g.advance - 6.0).abs() < 1e-4, "advance {}", g.advance);
    }

    #[test]
    fn big_font_codes_follow_the_drawing_code_page() {
        let path = tmp("cjk-page.shx", &synthetic_bigfont());
        // The file holds Big5 A4A4 only: a GBK drawing has no byte pair for 中.
        assert!(bigfont_glyph(&path, '中', Some("ANSI_936")).is_none());
        assert!(bigfont_glyph(&path, '中', Some("ANSI_950")).is_some());
        // A Unicode drawing names no code page, so the name guess applies.
        assert!(bigfont_glyph(&path, '中', Some("UTF-8")).is_some());
    }

    #[test]
    fn a_single_byte_page_reads_a_big_font_in_the_fonts_own_encoding() {
        let path = tmp("cjk-1252.shx", &synthetic_bigfont());
        // ANSI_1252 encodes 中 to no byte pair, yet AutoCAD draws it from the
        // font's own encoding (measured with extfont.shx under ANSI_1252).
        assert!(bigfont_glyph(&path, '中', Some("ANSI_1252")).is_some());
        // The East Asian pages keep their own rule: 936 has no such code here.
        assert!(bigfont_glyph(&path, '中', Some("ANSI_936")).is_none());
    }

    /// AutoCAD 2027's HELVETIC.SHX, the font the round-3 measurements were made with.
    const AUTOCAD_HELVETIC: &str = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\HELVETIC.SHX";

    #[test]
    #[ignore = "needs AutoCAD 2027's HELVETIC.SHX"]
    fn autocad_helvetic_c_textbox_matches_autocad_2027() {
        // TEXT "C" at height 75: TEXTBOX (0.887401, -3.29764) to (66.9303, 74.9766).
        let e = font_glyph_extent(AUTOCAD_HELVETIC, 0x43).expect("extent of C");
        for (got, want) in e.iter().zip([0.887401, -3.29764, 66.9303, 74.9766]) {
            let got = f64::from(*got) * 75.0 / 9.0;
            assert!(
                (got - want).abs() < 1e-4,
                "textbox edge {got}, AutoCAD {want}"
            );
        }
    }

    #[test]
    #[ignore = "needs AutoCAD 2027's bold.shx"]
    fn autocad_bold_c_textbox_matches_autocad_2027() {
        // TEXT "C" at height 60 (the font's cap): TEXTBOX (-6.78861, -5.25871) to
        // (55.6151, 65.2587). Its arc run is clockwise, which HELVETIC's is not.
        let path = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\bold.shx";
        let e = font_glyph_extent(path, 0x43).expect("extent of C");
        for (got, want) in e.iter().zip([-6.78861, -5.25871, 55.6151, 65.2587]) {
            let got = f64::from(*got) * 60.0 / 9.0;
            assert!(
                (got - want).abs() < 1e-4,
                "textbox edge {got}, AutoCAD {want}"
            );
        }
    }

    #[test]
    #[ignore = "needs AutoCAD 2027's extfont.shx"]
    fn autocad_extfont_hiragana_under_ansi_1252_matches_autocad_2027() {
        // TEXT "\U+3042" (あ) at height 10 with txt.shx,extfont.shx under ANSI_1252:
        // TEXTBOX (0.666667, 0.666667) to (8.66667, 9.33333), not the '?' box.
        let path = r"L:\Autodesk\Autocad2027\AutoCAD 2027\Fonts\extfont.shx";
        let e = bigfont_glyph_extent(path, 'あ', Some("ANSI_1252")).expect("extent of あ");
        for (got, want) in e.iter().zip([0.666667, 0.666667, 8.66667, 9.33333]) {
            let got = f64::from(*got) * 10.0 / 9.0;
            assert!(
                (got - want).abs() < 1e-4,
                "textbox edge {got}, AutoCAD {want}"
            );
        }
    }

    #[test]
    fn unifont_glyph_is_keyed_by_unicode() {
        let path = tmp("uni.shx", &synthetic_unifont());
        assert!(!is_bigfont(&path));
        assert_eq!(font_metrics(&path), Some((6.0, 2.0)));
        let g = font_glyph(&path, 'A' as u16).expect("glyph for A");
        assert!((g.advance - 9.0).abs() < 1e-4, "6 units at above 6 → 9: {}", g.advance);
        assert!(font_glyph(&path, 'B' as u16).is_none());
    }
}
