//! OpenCADStudio linetype catalog — loaded from `assets/linetypes/OpenCADStudio.lin`.
//!
//! Call [`populate_document`] to add all standard linetypes to a new document.
//! Linetypes that already exist in the document are skipped.
//!
//! [`complex_lt`] returns the complex segment catalog for CPU-side rendering.

use rustc_hash::FxHashMap as HashMap;
use std::sync::OnceLock;

use codec::tables::linetype::{LineType, LineTypeComplexContent, LineTypeElement};
use codec::{CadDocument, TableEntry};

// ── Complex linetype types ────────────────────────────────────────────────

/// One element in a complex linetype pattern.
#[derive(Clone, Debug)]
pub enum LtSegment {
    /// Draw a dash of this length (world units).
    Dash(f32),
    /// Skip a gap of this length (world units).
    Space(f32),
    /// Draw a dot (zero-length element, rendered as a tiny mark).
    Dot,
    /// Draw a shape at the current pen position.
    Shape {
        /// Shape name (`.lin` catalog reference; empty for document shapes).
        name: String,
        /// Resolved .SHX shape-file path ("" when none resolved — the LFF
        /// substitute set is the fallback for catalog names).
        shx_file: String,
        /// Shape number inside the file (0 = look up by name).
        number: u16,
        /// X offset along the linetype direction (can be negative).
        x: f32,
        /// Y offset perpendicular to the linetype direction.
        y: f32,
        /// Scale factor applied to the CXF coordinates.
        scale: f32,
        /// Optional rotation in degrees (0 = along the line).
        rot_deg: f32,
    },
    /// Draw a text string at the current pen position.
    Text {
        /// The string to render.
        text: String,
        /// Text style / font name.
        style: String,
        /// X offset along the linetype direction.
        x: f32,
        /// Y offset perpendicular to the linetype direction.
        y: f32,
        /// Height scale factor.
        scale: f32,
        /// Rotation in degrees (0 = along the line).
        rot_deg: f32,
    },
}

/// A complex linetype — ordered elements for one pattern repeat.
#[derive(Clone, Debug)]
pub struct ComplexLt {
    pub segments: Vec<LtSegment>,
}

static COMPLEX_CATALOG: OnceLock<HashMap<String, ComplexLt>> = OnceLock::new();

/// Look up a complex linetype by name (case-insensitive).
/// Returns `None` for simple (dash-only) linetypes or unknown names.
pub fn complex_lt(name: &str) -> Option<&'static ComplexLt> {
    COMPLEX_CATALOG
        .get_or_init(|| parse_complex(LIN_SOURCE))
        .get(&name.to_ascii_uppercase())
}

/// Build the full segment list — dashes, spaces, dots **and** embedded
/// text / shape — for a linetype defined in the loaded **document**, whether it
/// is simple or complex.
///
/// Returns `None` when the linetype is missing or continuous (no pattern). Used
/// by the MLINE renderer: every element is CPU-dashed by the same walker so the
/// parallel lines (and any embedded text) stay in phase with each other. Ordinary
/// entities keep the cheaper shader dash for simple linetypes; see
/// [`document_complex_lt`] / [`resolve_complex_lt`].
/// Walks kept by [`document_lt_segments`], keyed by the linetype's name and
/// [`segment_key`].
type SegmentCache = HashMap<(String, u64), Option<ComplexLt>>;
static SEGMENT_CACHE: std::sync::Mutex<Option<SegmentCache>> = std::sync::Mutex::new(None);
/// Walks kept before the cache starts over, which bounds its memory.
const SEGMENT_CACHE_LIMIT: usize = 512;

#[cfg(test)]
thread_local! {
    /// Test-only count of walks built (not served from the cache).
    static SEGMENT_BUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
fn count_segment_build() {
    SEGMENT_BUILDS.with(|count| count.set(count.get() + 1));
}

#[cfg(not(test))]
fn count_segment_build() {}

/// What a walk of `lt` depends on besides the record's own elements: the drawing's
/// folder, the font folders the shape files are searched in, and the text styles
/// the glyphs name (V1-015).
fn segment_key(document: &CadDocument, lt: &LineType) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    document.source_path.hash(&mut hasher);
    crate::io::font_repo::font_generation().hash(&mut hasher);
    for element in &lt.elements {
        element.length.to_bits().hash(&mut hasher);
        let Some(complex) = &element.complex else {
            continue;
        };
        complex.scale.to_bits().hash(&mut hasher);
        complex.rotation.to_bits().hash(&mut hasher);
        complex.absolute_rotation.hash(&mut hasher);
        complex.offset.map(f64::to_bits).hash(&mut hasher);
        match &complex.content {
            LineTypeComplexContent::Text { text } => text.hash(&mut hasher),
            LineTypeComplexContent::Shape { shape_number } => shape_number.hash(&mut hasher),
        }
        if let Some(style) = document
            .text_styles
            .iter()
            .find(|s| s.handle == complex.style_handle)
        {
            style.name.hash(&mut hasher);
            style.font_file.hash(&mut hasher);
            style.is_shape_file.hash(&mut hasher);
        }
    }
    hasher.finish()
}

/// The walk segments of the drawing's own linetype `name`, or `None` when it is
/// simple. Built once per linetype record: a redraw reuses the walk instead of
/// rebuilding it and probing its shape files for every entity (V1-015).
pub fn document_lt_segments(document: &CadDocument, name: &str) -> Option<ComplexLt> {
    let lt = document
        .line_types
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(name))?;
    let key = (lt.name.to_ascii_lowercase(), segment_key(document, lt));
    if let Ok(mut guard) = SEGMENT_CACHE.lock() {
        if let Some(hit) = guard.get_or_insert_with(HashMap::default).get(&key) {
            return hit.clone();
        }
    }
    let built = build_document_lt_segments(document, lt);
    if let Ok(mut guard) = SEGMENT_CACHE.lock() {
        let cache = guard.get_or_insert_with(HashMap::default);
        if cache.len() >= SEGMENT_CACHE_LIMIT {
            cache.clear();
        }
        cache.insert(key, built.clone());
    }
    built
}

fn build_document_lt_segments(document: &CadDocument, lt: &LineType) -> Option<ComplexLt> {
    count_segment_build();
    let mut segments: Vec<LtSegment> = Vec::with_capacity(lt.elements.len() + 1);
    let mut has_length = false;
    for e in &lt.elements {
        // Emit the dash / space for this element FIRST, then any embedded
        // text / shape — the pen advances across the element's length before the
        // glyph is placed, so the text lands at the element's *end* (inside the
        // gap), matching the `.lin` token order (`dash, -space, ["TEXT"], …`) and
        // AutoCAD's placement. Putting the text first drops it onto the preceding
        // dash, so the dash strikes through the glyphs.
        let len = e.length as f32;
        if len > 1e-9 {
            segments.push(LtSegment::Dash(len));
            has_length = true;
        } else if len < -1e-9 {
            segments.push(LtSegment::Space(-len));
            has_length = true;
        } else if e.complex.is_none() {
            // A zero-length *non-complex* element is a dot; a zero-length complex
            // element only contributes its text/shape (pushed below).
            segments.push(LtSegment::Dot);
            has_length = true;
        }

        if let Some(c) = &e.complex {
            match &c.content {
                LineTypeComplexContent::Text { text } => {
                    let style_name = document
                        .text_styles
                        .iter()
                        .find(|s| s.handle == c.style_handle)
                        .map(|s| s.name.as_str())
                        .unwrap_or("");
                    let font = crate::entities::text_support::resolve_text_style(
                        style_name, document,
                    )
                    .font_name;
                    let scale = c.scale as f32;
                    segments.push(LtSegment::Text {
                        text: text.clone(),
                        style: font,
                        x: c.offset[0] as f32,
                        y: c.offset[1] as f32,
                        scale: if scale.abs() < 1e-6 { 1.0 } else { scale },
                        // DWG stores the element rotation in RADIANS; the
                        // segment field carries degrees (the `.lin` unit).
                        rot_deg: (c.rotation as f32).to_degrees(),
                    });
                }
                LineTypeComplexContent::Shape { shape_number } => {
                    // Resolve the style's shape file with the shared path
                    // fallbacks (as stored / next to the drawing) so the real
                    // SHX glyph draws; unresolved files simply skip.
                    let font = document
                        .text_styles
                        .iter()
                        .find(|s| s.handle == c.style_handle)
                        .map(|s| s.font_file.trim().to_string())
                        .unwrap_or_default();
                    if *shape_number <= 0 {
                        continue;
                    }
                    // The file is looked up here only to know the shape can draw. The
                    // walk keeps the name the drawing stores and the display resolves
                    // it (`shapes_at_display`), so a drawing moved beside its shape
                    // file still draws it.
                    let found = (!font.is_empty())
                        .then(|| {
                            crate::io::font_repo::find_shx_font(&font, drawing_folder(document))
                        })
                        .flatten();
                    // The standard ltypeshp.shx numbers (and the bundled
                    // catalog's own) map to the LFF substitute shapes, so the
                    // glyph still draws when the shape file isn't on disk
                    // (the usual case — traded drawings rarely ship their .shx).
                    let sub_name = bundled_shape_name(&font, *shape_number).unwrap_or("");
                    if found.is_none() && sub_name.is_empty() {
                        continue;
                    }
                    let scale = c.scale as f32;
                    segments.push(LtSegment::Shape {
                        name: sub_name.to_string(),
                        shx_file: font.clone(),
                        number: *shape_number as u16,
                        x: c.offset[0] as f32,
                        y: c.offset[1] as f32,
                        scale: if scale.abs() < 1e-6 { 1.0 } else { scale },
                        rot_deg: (c.rotation as f32).to_degrees(),
                    });
                }
            }
        }
    }

    // No dash/space/dot means "continuous" — let the caller draw a solid line.
    if !has_length {
        return None;
    }
    Some(ComplexLt { segments })
}

/// Complex (embedded text/shape) segments for a **document** linetype, or `None`
/// when it is simple (dash-only) — simple dashes are handled by the ordinary
/// `resolve_pattern` shader path, so ordinary entities don't pay the CPU-dash
/// cost. This is the gate used by [`resolve_complex_lt`].
pub fn document_complex_lt(document: &CadDocument, name: &str) -> Option<ComplexLt> {
    let lt = document
        .line_types
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(name))?;
    // Treat the linetype as complex only when an element carries *renderable*
    // embedded content — a non-empty text string, or a shape backed by a shape
    // file. Some DWGs store dash elements with a placeholder `complex` (shape
    // #0, null style handle, zero scale) that draws nothing; routing those
    // through the CPU complex-linetype path needlessly skips the normal dash
    // shader — and with it the "A"-type endpoint alignment. Fall through to the
    // ordinary `resolve_pattern` path for them.
    let has_real_complex = lt.elements.iter().any(|e| {
        e.complex.as_ref().is_some_and(|cx| match &cx.content {
            LineTypeComplexContent::Text { text } => !text.trim().is_empty(),
            LineTypeComplexContent::Shape { .. } => !cx.style_handle.is_null(),
        })
    });
    if !has_real_complex {
        return None;
    }
    document_lt_segments(document, name)
}

/// Resolve a complex linetype honouring "**document first, bundled catalog
/// second**": if the drawing defines the linetype, its own definition wins
/// (embedded text/shape, or `None` when the drawing's version is simple); only a
/// linetype absent from the drawing falls back to the bundled `.lin` catalog.
pub fn resolve_complex_lt(document: &CadDocument, name: &str) -> Option<ComplexLt> {
    let in_document = document
        .line_types
        .iter()
        .any(|l| l.name.eq_ignore_ascii_case(name));
    if in_document {
        document_complex_lt(document, name).map(|walk| shapes_at_display(document, walk))
    } else {
        complex_lt(name).cloned()
    }
}

/// The walk a linetype takes on the CPU: its complex walk, or for a simple linetype
/// with more elements than the GPU pattern holds, the long-simple walk (V1-008).
pub fn walked_lt(document: &CadDocument, name: &str) -> Option<ComplexLt> {
    resolve_complex_lt(document, name).or_else(|| long_simple_lt(document, name))
}

/// The folder the drawing sits in. A shape file beside the drawing is found there.
fn drawing_folder(document: &CadDocument) -> Option<&std::path::Path> {
    document
        .source_path
        .as_deref()
        .map(std::path::Path::new)
        .and_then(|p| p.parent())
}

/// A walk ready to draw: each shape names its `.shx` as the drawing stores it, and
/// that name resolves now, through the folder the drawing sits in and the support
/// paths. A drawing moved beside its shape file therefore still draws the shape. A
/// name nothing finds stays as written, and draws the bundled substitute.
fn shapes_at_display(document: &CadDocument, mut walk: ComplexLt) -> ComplexLt {
    let folder = drawing_folder(document);
    for segment in &mut walk.segments {
        if let LtSegment::Shape { shx_file, .. } = segment {
            if let Some(path) = crate::io::font_repo::find_shx_font(shx_file, folder) {
                *shx_file = path;
            }
        }
    }
    walk
}

/// Elements the eight-slot GPU dash pattern holds. A simple linetype with more
/// is drawn by the CPU walker instead.
pub const GPU_PATTERN_SLOTS: usize = 8;

/// A simple document linetype with more elements than [`GPU_PATTERN_SLOTS`],
/// as dashes, gaps and dots for the CPU walker, so every element keeps its own
/// length and the period is the sum of all of them (V1-008).
pub fn long_simple_lt(document: &CadDocument, name: &str) -> Option<ComplexLt> {
    let lt = document
        .line_types
        .iter()
        .find(|l| l.name.eq_ignore_ascii_case(name))?;
    if lt.elements.len() <= GPU_PATTERN_SLOTS {
        return None;
    }
    let segments = lt
        .elements
        .iter()
        .map(|e| {
            let len = e.length as f32;
            if len > 1e-9 {
                LtSegment::Dash(len)
            } else if len < -1e-9 {
                LtSegment::Space(-len)
            } else {
                LtSegment::Dot
            }
        })
        .collect();
    Some(ComplexLt { segments })
}

const LIN_SOURCE: &str = include_str!("../../assets/linetypes/OpenCADStudio.lin");

// ── Pattern art extraction ────────────────────────────────────────────────

/// Extract the ASCII-art portion of a LIN description.
///
/// LIN descriptions look like `"Dashed __ __ __ __"` or `"ISO dot . . . ."`.
/// This function returns the trailing pattern string (e.g. `"__ __ __ __"`).
pub fn extract_pattern(desc: &str) -> String {
    // Patterns that use dashes start with `__`.
    if let Some(pos) = desc.find("__") {
        let start = desc[..pos].rfind(' ').map(|p| p + 1).unwrap_or(0);
        return desc[start..].trim().to_string();
    }
    // Dot-only patterns: look for `. .` sequence.
    if let Some(pos) = desc.find(". .") {
        let start = desc[..pos].rfind(' ').map(|p| p + 1).unwrap_or(0);
        return desc[start..].trim().to_string();
    }
    // Fallback: return the whole description.
    desc.trim().to_string()
}

// ── Public API ────────────────────────────────────────────────────────────

/// Add all standard OpenCADStudio linetypes to `doc`, skipping existing ones.
pub fn populate_document(doc: &mut CadDocument) {
    populate_document_from_source(doc, LIN_SOURCE);
}

/// Load one bundled definition, preserving a definition the drawing already has.
pub(crate) fn ensure_named(doc: &mut CadDocument, name: &str) -> Result<(), String> {
    if is_builtin_name(name) || doc.line_types.contains(name) {
        return Ok(());
    }
    let source = LIN_SOURCE
        .lines()
        .skip_while(|line| {
            line.trim().strip_prefix('*').is_none_or(|header| {
                !header
                    .split(',')
                    .next()
                    .unwrap_or("")
                    .trim()
                    .eq_ignore_ascii_case(name)
            })
        })
        .enumerate()
        .take_while(|(index, line)| *index == 0 || !line.trim().starts_with('*'))
        .map(|(_, line)| line)
        .collect::<Vec<_>>()
        .join("\n");
    if source.is_empty() {
        return Err(format!("Linetype \"{name}\" is not loaded and is not in the linetype library."));
    }
    let report = populate_document_from_source(doc, &source);
    if !report.skipped.is_empty() {
        return Err(report.skipped.join("\n"));
    }
    if !doc.line_types.contains(name) {
        return Err(format!("Linetype \"{name}\" is not loaded and is not in the linetype library."));
    }
    Ok(())
}

fn is_builtin_name(name: &str) -> bool {
    ["Continuous", "ByLayer", "ByBlock"]
        .iter()
        .any(|builtin| name.eq_ignore_ascii_case(builtin))
}

pub(crate) fn in_library(name: &str) -> bool {
    is_builtin_name(name) || LIN_SOURCE.lines().any(|line| {
        line.trim().strip_prefix('*').is_some_and(|header| {
            header.split(',').next().is_some_and(|entry| entry.trim().eq_ignore_ascii_case(name))
        })
    })
}

/// Add the linetypes of a caller-supplied `.lin` source, embedded shapes and
/// text included, so the drawing draws them and a saved file carries them.
/// Returns the number of definitions newly registered in the drawing.
///
/// A linetype the drawing already has keeps its own definition, with one
/// repair: a copy stripped to its dashes (as this loader used to add them,
/// and so saved) gets its shapes and text back when its dashes match the
/// source's exactly.
/// What loading a `.lin` source did: how many linetypes were added, and one
/// message for each definition whose shapes or text could not be stored (those
/// load as their plain dashes).
#[derive(Debug, Default)]
pub struct LinetypeLoadReport {
    pub added: usize,
    /// Existing simple linetypes that gained their complex elements.
    pub updated: usize,
    pub skipped: Vec<String>,
}

pub fn populate_document_from_source(doc: &mut CadDocument, source: &str) -> LinetypeLoadReport {
    let complex = parse_complex(source);
    let mut report = LinetypeLoadReport::default();
    for mut lt in parse(source) {
        let segments = complex.get(&lt.name.to_ascii_uppercase());
        let mut store = |doc: &mut CadDocument, lt_name: &str, plain: &[LineTypeElement]| {
            let Some(segments) = segments else {
                return None;
            };
            match complex_elements(doc, segments, plain) {
                Ok(elements) => Some(elements),
                Err(reason) => {
                    report.skipped.push(format!("{lt_name}: {reason}"));
                    None
                }
            }
        };
        if let Some(existing) = doc.line_types.get(&lt.name) {
            let stripped = segments.is_some()
                && !existing.is_complex()
                && existing.elements.len() == lt.elements.len()
                && existing
                    .elements
                    .iter()
                    .zip(&lt.elements)
                    .all(|(a, b)| (a.length - b.length).abs() <= 1e-9 * b.length.abs().max(1.0));
            if stripped {
                if let Some(elements) = store(doc, &lt.name, &lt.elements) {
                    if let Some(existing) = doc.line_types.get_mut(&lt.name) {
                        existing.elements = elements;
                        report.updated += 1;
                    }
                }
            }
            continue;
        }
        if let Some(elements) = store(doc, &lt.name, &lt.elements) {
            lt.elements = elements;
        }
        lt.set_handle(doc.allocate_handle());
        doc.line_types.add(lt).ok();
        report.added += 1;
    }
    report
}

/// Shape numbers for the shape files the bundled catalog references,
/// keyed by file stem and shape name. The `ltypeshp` 130–134 are the
/// standard ones; the rest exist only in the bundled LFF substitutes, so
/// their numbers are this application's own.
const BUNDLED_SHAPES: &[(&str, &str, i16)] = &[
    ("ltypeshp", "TRACK1", 130),
    ("ltypeshp", "ZIG", 131),
    ("ltypeshp", "BOX", 132),
    ("ltypeshp", "CIRC1", 133),
    ("ltypeshp", "BAT", 134),
    ("ltypeshp", "PT1", 135),
    ("ltypeshp", "PT2", 136),
    ("ltypeshp", "PLANT1", 137),
    ("ltypeshp", "PLANT2", 138),
    ("ltypeshp", "PLANT3", 139),
    ("ltypeshp", "PLANT4", 140),
    ("ltypeshp", "PLANT5", 141),
    ("ltypeshp", "PLANT6", 142),
    ("qcadshp", "RIGHT_ARROW", 130),
];

/// A catalog value as the decimal it was written as: 2.54 stays 2.54, not
/// the 2.5399999618… an `f32` widens to.
fn decimal(value: f32) -> f64 {
    value.to_string().parse().unwrap_or(value as f64)
}

fn shape_file_stem(file: &str) -> String {
    let name = file.rsplit(['/', '\\']).next().unwrap_or(file);
    name.split('.').next().unwrap_or(name).to_ascii_lowercase()
}

/// The bundled shape a stored shape number names in `file` (an empty file
/// reads as `ltypeshp`).
fn bundled_shape_name(file: &str, number: i16) -> Option<&'static str> {
    let stem = shape_file_stem(file);
    let stem = if stem.is_empty() { "ltypeshp".to_string() } else { stem };
    BUNDLED_SHAPES
        .iter()
        .find(|(file, _, n)| *file == stem && *n == number)
        .map(|(_, name, _)| *name)
}

/// Whether `file` is a shape file the bundled LFF substitutes stand in for,
/// so its absence on disk never needs reporting.
pub fn is_bundled_shape_file(file: &str) -> bool {
    let stem = shape_file_stem(file);
    BUNDLED_SHAPES.iter().any(|(f, _, _)| *f == stem)
}

/// The drawing's shape-file STYLE for `file`, added when missing (an empty
/// name, as shape files are stored).
fn shape_file_style(doc: &mut CadDocument, file: &str) -> codec::Handle {
    if let Some(style) = doc
        .text_styles
        .iter()
        .find(|s| s.is_shape_file && s.font_file.eq_ignore_ascii_case(file))
    {
        return style.handle;
    }
    let mut style = codec::tables::TextStyle::new("");
    style.handle = doc.allocate_handle();
    style.is_shape_file = true;
    style.font_file = file.to_string();
    let handle = style.handle;
    doc.text_styles.add_allow_duplicate(style);
    handle
}

/// The shape file and shape number a `.lin` shape element stores. The file is
/// looked up as a text style's font is: as written, in the drawing's folder,
/// then on the support paths. A file found there supplies the shape's number.
/// The drawing stores the file name as the `.lin` gives it, not the path it was
/// found at, and the display resolves the name again (`shapes_at_display`). Only
/// when no file is found is the shape refused by name, unless it is one of the
/// bundled substitutes, which draw without a file.
fn lin_shape(doc: &CadDocument, name: &str, shx_file: &str) -> Result<(String, i16), String> {
    if let Some(path) = crate::io::font_repo::find_shx_font(shx_file, drawing_folder(doc)) {
        let number = crate::scene::text::shx::shape_number_by_name(&path, name)
            .ok_or_else(|| format!("shape {name} is not in {shx_file}"))?;
        let stored = i16::try_from(number)
            .ok()
            .filter(|&n| n > 0)
            .ok_or_else(|| {
                format!("shape {name} in {shx_file} is numbered {number}, past the range a linetype can store")
            })?;
        return Ok((shx_file.trim().to_string(), stored));
    }
    let stem = shape_file_stem(shx_file);
    if let Some(entry) = BUNDLED_SHAPES
        .iter()
        .find(|(file, shape, _)| *file == stem && shape.eq_ignore_ascii_case(name))
    {
        return Ok((shx_file.to_string(), entry.2));
    }
    Err(if shx_file.trim().is_empty() {
        format!("shape {name} names no shape file")
    } else {
        format!(
            "shape {name} needs {shx_file}, which cannot be found beside the drawing or on the support paths"
        )
    })
}

/// Document elements for catalog segments: each shape or text rides on the
/// element before it, as in the `.lin` token order. `None` when a piece
/// cannot be stored (an unknown shape or text style), so the caller keeps
/// the plain dashes rather than a half-built pattern.
///
/// The lengths come from `plain` — the same pattern parsed at full
/// precision — rather than the catalog's `f32` segments.
/// Build the stored elements of a complex definition. `Err` names the first
/// element that cannot be stored, so the caller can tell the user.
fn complex_elements(
    doc: &mut CadDocument,
    lt: &ComplexLt,
    plain: &[LineTypeElement],
) -> Result<Vec<LineTypeElement>, String> {
    use codec::tables::linetype::LineTypeComplexData;
    let mut out: Vec<LineTypeElement> = Vec::new();
    let mut lengths = plain.iter();
    for segment in &lt.segments {
        let complex = match segment {
            LtSegment::Dash(_) | LtSegment::Space(_) | LtSegment::Dot => {
                let element = lengths
                    .next()
                    .ok_or_else(|| "the element lengths do not match the definition".to_string())?;
                out.push(element.clone());
                continue;
            }
            LtSegment::Shape { name, shx_file, x, y, scale, rot_deg, .. } => {
                let (file, number) = lin_shape(doc, name, shx_file)?;
                LineTypeComplexData {
                    content: LineTypeComplexContent::Shape { shape_number: number },
                    style_handle: shape_file_style(doc, &file),
                    scale: decimal(*scale),
                    rotation: decimal(*rot_deg).to_radians(),
                    absolute_rotation: false,
                    offset: [decimal(*x), decimal(*y)],
                }
            }
            LtSegment::Text { text, style, x, y, scale, rot_deg } => {
                // A text style the drawing lacks falls back to its Standard style.
                let style_handle = doc
                    .text_styles
                    .iter()
                    .find(|s| !s.is_shape_file && s.name.eq_ignore_ascii_case(style))
                    .or_else(|| {
                        doc.text_styles
                            .iter()
                            .find(|s| !s.is_shape_file && s.name.eq_ignore_ascii_case("Standard"))
                    })
                    .map(|s| s.handle)
                    .ok_or_else(|| format!("text {text:?} needs text style {style}, which the drawing does not have"))?;
                LineTypeComplexData {
                    content: LineTypeComplexContent::Text { text: text.clone() },
                    style_handle,
                    scale: decimal(*scale),
                    rotation: decimal(*rot_deg).to_radians(),
                    absolute_rotation: false,
                    offset: [decimal(*x), decimal(*y)],
                }
            }
        };
        // A complex element takes the last element's place. One that comes
        // before any dash or gap is carried by a zero-length element, which
        // stores no length of its own.
        match out.last_mut() {
            Some(last) => last.complex = Some(complex),
            None => out.push(LineTypeElement { length: 0.0, complex: Some(complex) }),
        }
    }
    if lengths.next().is_some() {
        return Err("the element lengths do not match the definition".to_string());
    }
    Ok(out)
}


// ── Parser ────────────────────────────────────────────────────────────────

/// Parse a `.lin` file and return all simple linetypes found.
fn parse(src: &str) -> Vec<LineType> {
    let mut result = Vec::new();
    let mut current: Option<(String, String)> = None; // (name, description)

    for raw in src.lines() {
        let line = raw.trim();

        // Skip comments and blank lines.
        if line.is_empty() || line.starts_with(";;") {
            continue;
        }

        if let Some(rest) = line.strip_prefix('*') {
            // New pattern header: *NAME[,Description]. The description is
            // optional, and the comma goes with it.
            let (name, desc) = rest.split_once(',').unwrap_or((rest, ""));
            current = Some((name.trim().to_string(), desc.trim().to_string()));
        } else if line.to_ascii_uppercase().starts_with('A') {
            // Element line: A,v1,v2,...
            let Some((name, desc)) = current.take() else {
                continue;
            };

            let after_a = match line[1..].trim_start().strip_prefix(',') {
                Some(s) => s,
                None => continue,
            };

            let elements = parse_elements(after_a);
            let pattern_length: f64 = elements.iter().map(|e| e.length.abs()).sum();

            let mut lt = LineType::new(&name);
            lt.description = desc;
            lt.pattern_length = pattern_length;
            for e in elements {
                lt.add_element(e);
            }
            result.push(lt);
        }
    }

    result
}

/// Parse the comma-separated element values after `A,`.
/// Complex elements `[...]` are skipped; only plain numbers are used.
fn parse_elements(s: &str) -> Vec<LineTypeElement> {
    let mut elements = Vec::new();
    let mut chars = s.chars().peekable();
    let mut token = String::new();

    while let Some(&c) = chars.peek() {
        if c == '[' {
            // Skip entire complex element including nested brackets.
            let mut depth = 0usize;
            for ch in chars.by_ref() {
                if ch == '[' {
                    depth += 1;
                } else if ch == ']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                }
            }
            // Consume trailing comma if present.
            if chars.peek() == Some(&',') {
                chars.next();
            }
            continue;
        }

        if c == ',' {
            chars.next();
            push_element(&token, &mut elements);
            token.clear();
        } else {
            token.push(c);
            chars.next();
        }
    }
    push_element(&token, &mut elements);

    elements
}

fn push_element(token: &str, out: &mut Vec<LineTypeElement>) {
    let t = token.trim();
    if t.is_empty() {
        return;
    }
    if let Ok(v) = t.parse::<f64>() {
        let elem = if v > 0.0 {
            LineTypeElement::dash(v)
        } else if v < 0.0 {
            LineTypeElement::space(v.abs())
        } else {
            LineTypeElement::dot()
        };
        out.push(elem);
    }
}

// ── Complex linetype parser ───────────────────────────────────────────────

/// Parse the LIN source and return a catalog of complex linetypes.
/// A linetype is "complex" when its A-line contains at least one `[SHAPE,...]`
/// element.  Simple (dash-only) linetypes are excluded.
fn parse_complex(src: &str) -> HashMap<String, ComplexLt> {
    let mut catalog: HashMap<String, ComplexLt> = HashMap::default();
    let mut current: Option<(String, String)> = None; // (name, description)

    for raw in src.lines() {
        let line = raw.trim();
        if line.is_empty() || line.starts_with(";;") {
            continue;
        }

        if let Some(rest) = line.strip_prefix('*') {
            // Same header split as `parse`: the description is optional.
            let (name, desc) = rest.split_once(',').unwrap_or((rest, ""));
            current = Some((name.trim().to_string(), desc.trim().to_string()));
        } else if line.to_ascii_uppercase().starts_with('A') {
            let Some((name, _desc)) = current.take() else {
                continue;
            };

            let after_a = match line[1..].trim_start().strip_prefix(',') {
                Some(s) => s,
                None => continue,
            };

            // Only collect linetypes that contain a shape element.
            if !after_a.contains('[') {
                continue;
            }

            let segments = parse_complex_elements(after_a);
            if segments.is_empty() {
                continue;
            }

            catalog.insert(name.to_ascii_uppercase(), ComplexLt { segments });
        }
    }
    catalog
}

/// Parse complex A-line elements into `LtSegment`s.
/// Shape elements: `[SHAPENAME,fontfile,x=v,y=v,s=v,r=v]`
/// Text elements:  `["TEXT",font,...]` — skipped (returns no segment).
fn parse_complex_elements(s: &str) -> Vec<LtSegment> {
    let mut segs = Vec::new();
    let mut chars = s.chars().peekable();
    let mut token = String::new();

    while let Some(&c) = chars.peek() {
        if c == '[' {
            // Flush any pending numeric token.
            push_lt_segment(&token, &mut segs);
            token.clear();

            // Read the entire bracketed element.
            let mut depth = 0usize;
            let mut inner = String::new();
            for ch in chars.by_ref() {
                if ch == '[' {
                    depth += 1;
                    if depth > 1 {
                        inner.push(ch);
                    }
                } else if ch == ']' {
                    depth -= 1;
                    if depth == 0 {
                        break;
                    }
                    inner.push(ch);
                } else {
                    inner.push(ch);
                }
            }
            // Consume trailing comma.
            if chars.peek() == Some(&',') {
                chars.next();
            }

            if let Some(seg) = parse_shape_element(&inner) {
                segs.push(seg);
            }
        } else if c == ',' {
            chars.next();
            push_lt_segment(&token, &mut segs);
            token.clear();
        } else {
            token.push(c);
            chars.next();
        }
    }
    push_lt_segment(&token, &mut segs);
    segs
}

/// Parse a bracketed linetype element.
/// Handles both shape (`SHAPENAME,...`) and text (`"string",...`) elements.
fn parse_shape_element(inner: &str) -> Option<LtSegment> {
    let inner = inner.trim();
    if inner.starts_with('"') {
        return parse_text_element(inner);
    }

    let mut parts = inner.split(',');
    let name = parts.next()?.trim().to_string();
    if name.is_empty() {
        return None;
    }

    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut scale = 1.0f32;
    let mut rot_deg = 0.0f32;
    let mut shx_file = String::new();

    for part in parts {
        let p = part.trim();
        if let Some(v) = p.strip_prefix("x=").or_else(|| p.strip_prefix("X=")) {
            x = v.parse().unwrap_or(0.0);
        } else if let Some(v) = p.strip_prefix("y=").or_else(|| p.strip_prefix("Y=")) {
            y = v.parse().unwrap_or(0.0);
        } else if let Some(v) = p.strip_prefix("s=").or_else(|| p.strip_prefix("S=")) {
            scale = v.parse().unwrap_or(1.0);
        } else if let Some(v) = p
            .strip_prefix("r=")
            .or_else(|| p.strip_prefix("R="))
            .or_else(|| p.strip_prefix("u="))
            .or_else(|| p.strip_prefix("U="))
        {
            rot_deg = v.parse().unwrap_or(0.0);
        } else if p.to_ascii_lowercase().ends_with(".shx") {
            // `[NAME,ltypeshp.shx,…]` — the shape file reference.
            shx_file = p.to_string();
        }
    }

    Some(LtSegment::Shape {
        name,
        shx_file,
        number: 0,
        x,
        y,
        scale,
        rot_deg,
    })
}

/// Parse `"TEXT",STYLE,x=v,y=v,s=v,r=v` into an `LtSegment::Text`.
fn parse_text_element(inner: &str) -> Option<LtSegment> {
    // Find the closing quote.
    let rest = inner.strip_prefix('"')?;
    let end = rest.find('"')?;
    let text = rest[..end].to_string();
    let after = rest[end + 1..].trim().trim_start_matches(',');

    let mut parts = after.split(',');
    let style = parts
        .next()
        .map(|s| s.trim().to_string())
        .unwrap_or_default();
    let style = if style.is_empty() {
        "Standard".to_string()
    } else {
        style
    };

    let mut x = 0.0f32;
    let mut y = 0.0f32;
    let mut scale = 1.0f32;
    let mut rot_deg = 0.0f32;

    for part in parts {
        let p = part.trim();
        if let Some(v) = p.strip_prefix("x=").or_else(|| p.strip_prefix("X=")) {
            x = v.parse().unwrap_or(0.0);
        } else if let Some(v) = p.strip_prefix("y=").or_else(|| p.strip_prefix("Y=")) {
            y = v.parse().unwrap_or(0.0);
        } else if let Some(v) = p.strip_prefix("s=").or_else(|| p.strip_prefix("S=")) {
            scale = v.parse().unwrap_or(1.0);
        } else if let Some(v) = p
            .strip_prefix("r=")
            .or_else(|| p.strip_prefix("R="))
            .or_else(|| p.strip_prefix("u="))
            .or_else(|| p.strip_prefix("U="))
        {
            rot_deg = v.parse().unwrap_or(0.0);
        }
    }

    Some(LtSegment::Text {
        text,
        style,
        x,
        y,
        scale,
        rot_deg,
    })
}

fn push_lt_segment(token: &str, out: &mut Vec<LtSegment>) {
    let t = token.trim();
    if t.is_empty() {
        return;
    }
    if let Ok(v) = t.parse::<f32>() {
        let seg = if v > 0.0 {
            LtSegment::Dash(v)
        } else if v < 0.0 {
            LtSegment::Space(v.abs())
        } else {
            LtSegment::Dot
        };
        out.push(seg);
    }
}

#[cfg(test)]
mod header_tests {
    use super::{
        document_lt_segments, parse, populate_document_from_source, resolve_complex_lt, LtSegment,
    };
    use codec::tables::linetype::LineTypeComplexContent;
    use codec::CadDocument;

    /// A `.lin` header's description is optional, and without one the comma
    /// goes too: `*PLAIN` followed by its `A,` line is a whole definition.
    #[test]
    fn a_linetype_without_a_description_is_loaded() {
        let mut doc = CadDocument::new();
        let report = populate_document_from_source(&mut doc, "*PLAIN\nA,.5,-.25\n");
        assert_eq!(report.added, 1, "the definition was dropped");
        assert!(doc.line_types.contains("PLAIN"));

        let types = parse("*PLAIN\nA,.5,-.25\n");
        assert_eq!(types[0].description, "");
        let lengths: Vec<f64> = types[0].elements.iter().map(|e| e.length).collect();
        assert_eq!(lengths, vec![0.5, -0.25]);
    }

    /// A header with a description still splits at the first comma.
    #[test]
    fn a_description_after_the_comma_is_kept() {
        let types = parse("*DASHED,Dashed __ __\nA,.5,-.25\n");
        assert_eq!(types[0].name, "DASHED");
        assert_eq!(types[0].description, "Dashed __ __");
    }

    /// The complex parser reads a header the same way: a description-less
    /// `*HW` followed by an `A` line with a text element stays complex.
    #[test]
    fn a_complex_linetype_without_a_description_keeps_its_text_element() {
        let mut doc = CadDocument::new();
        let source = "*HW\nA,12.7,-5.08,[\"HW\",STANDARD,S=2.54,R=0.0,X=-2.54,Y=-1.27],-5.08\n";
        let report = populate_document_from_source(&mut doc, source);
        assert_eq!(report.added, 1);
        let lt = doc.line_types.get("HW").expect("HW is stored");
        assert!(lt.is_complex(), "the text element is kept, not dropped to dashes");
    }

    /// A custom shape whose .shx is nowhere to be found is named in the report
    /// instead of dropped silently.
    #[test]
    fn a_custom_shape_whose_file_is_missing_is_named_in_the_report() {
        let mut doc = CadDocument::new();
        let report =
            populate_document_from_source(&mut doc, "*GATE\nA,.5,[GATE,gate.shx,S=1],-.25\n");
        assert!(
            report
                .skipped
                .iter()
                .any(|m| m.starts_with("GATE:") && m.contains("gate.shx")),
            "the dropped shape is named: {:?}",
            report.skipped
        );
    }

    /// A shapes file holding one shape `name`, numbered `number`, drawn as one
    /// octant arc: the layout `shx.rs` reads.
    fn shape_file_bytes(name: &str, number: u16) -> Vec<u8> {
        let mut blob = name.as_bytes().to_vec();
        blob.push(0);
        blob.extend_from_slice(&[0x0A, 10, 0x01, 0x00]);
        let mut bytes = b"AutoCAD-86 shapes 1.0\r\n\x1a".to_vec();
        bytes.extend_from_slice(&number.to_le_bytes());
        bytes.extend_from_slice(&number.to_le_bytes());
        bytes.extend_from_slice(&1u16.to_le_bytes());
        bytes.extend_from_slice(&number.to_le_bytes());
        bytes.extend_from_slice(&(blob.len() as u16).to_le_bytes());
        bytes.extend_from_slice(&blob);
        bytes
    }

    /// The shape number stored on the first shape element of linetype `name`.
    fn stored_shape_number(doc: &CadDocument, name: &str) -> Option<i16> {
        doc.line_types
            .get(name)?
            .elements
            .iter()
            .filter_map(|e| e.complex.as_ref())
            .find_map(|c| match c.content {
                LineTypeComplexContent::Shape { shape_number } => Some(shape_number),
                _ => None,
            })
    }

    /// A drawing in `folder` with the shape file `file` beside it.
    fn drawing_beside(folder: &std::path::Path) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.source_path = Some(folder.join("plan.dwg").to_string_lossy().into_owned());
        doc
    }

    /// A shape file beside the drawing is found when the linetype loads: its
    /// shape number is stored, and the walk draws the symbol from that file.
    #[test]
    fn a_custom_shape_file_beside_the_drawing_is_stored_and_drawn_from_it() {
        let folder = crate::test_temp::TempPath::new("lin-shape-beside");
        std::fs::create_dir_all(folder.path()).unwrap();
        let file = folder.path().join("gate.shx");
        std::fs::write(&file, shape_file_bytes("GATE", 200)).unwrap();
        let mut doc = drawing_beside(folder.path());

        let report =
            populate_document_from_source(&mut doc, "*GATE\nA,.5,[GATE,gate.shx,S=1],-.25\n");

        assert!(
            report.skipped.is_empty(),
            "nothing is dropped: {:?}",
            report.skipped
        );
        assert_eq!(stored_shape_number(&doc, "GATE"), Some(200));
        // The walk stores the file name as the .lin gives it...
        let walk = document_lt_segments(&doc, "GATE").expect("the linetype walks");
        assert_eq!(
            shape_of(&walk.segments),
            Some(("gate.shx".to_string(), 200))
        );
        // ...and the display resolves it beside the drawing.
        let shown = resolve_complex_lt(&doc, "GATE").expect("the linetype walks");
        let (shx_file, number) = shape_of(&shown.segments).expect("the walk places the shape");
        assert_eq!(number, 200);
        assert_eq!(std::path::Path::new(&shx_file), file.as_path());
    }

    /// A drawing moved beside its shape file still draws the shape: the stored name
    /// resolves in the drawing's new folder, not the folder it was loaded from.
    #[test]
    fn a_drawing_moved_beside_its_shape_file_still_draws_the_shape() {
        let before = crate::test_temp::TempPath::new("lin-shape-moved-before");
        let after = crate::test_temp::TempPath::new("lin-shape-moved-after");
        std::fs::create_dir_all(before.path()).unwrap();
        std::fs::create_dir_all(after.path()).unwrap();
        std::fs::write(
            before.path().join("gate.shx"),
            shape_file_bytes("GATE", 200),
        )
        .unwrap();
        let mut doc = drawing_beside(before.path());
        let report =
            populate_document_from_source(&mut doc, "*GATE\nA,.5,[GATE,gate.shx,S=1],-.25\n");
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);

        // The drawing and its shape file both move.
        std::fs::rename(
            before.path().join("gate.shx"),
            after.path().join("gate.shx"),
        )
        .unwrap();
        doc.source_path = Some(after.path().join("plan.dwg").to_string_lossy().into_owned());

        let shown = resolve_complex_lt(&doc, "GATE").expect("the linetype walks");
        let (shx_file, number) = shape_of(&shown.segments).expect("the walk places the shape");
        assert_eq!(
            std::path::Path::new(&shx_file),
            after.path().join("gate.shx").as_path()
        );
        assert!(
            crate::scene::text::shx::shape_polylines(&shx_file, number).is_some(),
            "the moved shape file supplies the symbol"
        );
    }

    /// The file name and number of the walk's first shape element.
    fn shape_of(segments: &[LtSegment]) -> Option<(String, u16)> {
        segments.iter().find_map(|s| match s {
            LtSegment::Shape {
                shx_file, number, ..
            } => Some((shx_file.clone(), *number)),
            _ => None,
        })
    }

    /// A file that is found but lacks the shape names that shape in the report.
    #[test]
    fn a_shape_missing_from_its_found_file_is_named_in_the_report() {
        let folder = crate::test_temp::TempPath::new("lin-shape-missing");
        std::fs::create_dir_all(folder.path()).unwrap();
        let file = folder.path().join("gate.shx");
        std::fs::write(&file, shape_file_bytes("OTHER", 200)).unwrap();
        let mut doc = drawing_beside(folder.path());

        let report =
            populate_document_from_source(&mut doc, "*GATE\nA,.5,[GATE,gate.shx,S=1],-.25\n");

        assert!(
            report
                .skipped
                .iter()
                .any(|m| m.starts_with("GATE:") && m.contains("GATE is not in gate.shx")),
            "the missing shape is named: {:?}",
            report.skipped
        );
    }

    /// A complex element before any dash or gap is stored on a zero-length
    /// element, and a text style the drawing lacks falls back to Standard.
    #[test]
    fn a_leading_text_element_and_a_missing_text_style_are_stored() {
        let mut doc = CadDocument::new();
        let report = populate_document_from_source(
            &mut doc,
            "*LEAD\nA,[\"HW\",NOSUCHSTYLE,S=2.54,R=0.0,X=-2.54,Y=-1.27],-5.08\n",
        );
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);
        let lt = doc.line_types.get("LEAD").expect("LEAD is stored");
        assert!(lt.is_complex(), "the leading text element is kept");
        assert_eq!(lt.elements.len(), 2);
    }

    /// V1-010: the stored custom shape draws its own symbol. The walk places each
    /// stroke of the shape file's polylines at the pen position after the dash.
    #[test]
    fn a_stored_custom_shape_draws_its_polylines_from_its_shape_file() {
        let folder = crate::test_temp::TempPath::new("lin-shape-draws");
        std::fs::create_dir_all(folder.path()).unwrap();
        let file = folder.path().join("gate.shx");
        std::fs::write(&file, shape_file_bytes("GATE", 200)).unwrap();
        let mut doc = drawing_beside(folder.path());
        let report =
            populate_document_from_source(&mut doc, "*GATE\nA,.5,[GATE,gate.shx,S=1],-.25\n");
        assert!(report.skipped.is_empty(), "{:?}", report.skipped);

        let lt = resolve_complex_lt(&doc, "GATE").expect("GATE walks");
        let path = [[0.0_f32, 0.0, 0.0], [10.0, 0.0, 0.0]];
        let wires = crate::scene::text::complex_lt::apply_along(
            "GATE", &path, &lt, 1.0, [1.0; 4], false, 0.0, None,
        );
        let polys = crate::scene::text::shx::shape_polylines(&file.to_string_lossy(), 200)
            .expect("the shape file supplies the symbol");
        assert!(!polys.is_empty());
        for poly in polys.iter() {
            // The dash ends at x = 0.5 and the pen is there; the shape runs along +x.
            let want: Vec<[f32; 3]> = poly
                .iter()
                .map(|&[lx, ly]| [0.5 + lx as f32, ly as f32, 0.0])
                .collect();
            assert!(
                wires.iter().any(|w| w.points.len() == want.len()
                    && w.points
                        .iter()
                        .zip(&want)
                        .all(|(a, b)| (0..3).all(|k| (a[k] - b[k]).abs() < 1e-4))),
                "a stroke of the symbol is drawn from its file: {:?}",
                want
            );
        }
    }
}

#[cfg(test)]
mod long_pattern_tests {
    // V1-008: a simple linetype with more than eight elements keeps every element.
    use super::{long_simple_lt, populate_document, LtSegment};
    use codec::CadDocument;

    #[test]
    fn iso_double_dash_triple_dot_keeps_all_ten_elements_in_order() {
        let mut doc = CadDocument::new();
        populate_document(&mut doc);
        let lt = long_simple_lt(&doc, "ISO15W100")
            .expect("ten elements is more than the GPU pattern holds");
        let shape: Vec<String> = lt
            .segments
            .iter()
            .map(|s| match s {
                LtSegment::Dash(l) => format!("D{l}"),
                LtSegment::Space(l) => format!("S{l}"),
                LtSegment::Dot => "dot".to_string(),
                _ => "other".to_string(),
            })
            .collect();
        assert_eq!(
            shape,
            vec!["D12", "S3", "D12", "S3", "dot", "S3", "dot", "S3", "dot", "S3"]
        );
    }

    #[test]
    fn the_walk_repeats_every_thirty_nine_units() {
        let mut doc = CadDocument::new();
        populate_document(&mut doc);
        let lt = long_simple_lt(&doc, "ISO15W100").expect("ISO15W100 is long");
        let path = [[0.0, 0.0, 0.0], [78.0, 0.0, 0.0]];
        let strokes = crate::scene::text::complex_lt::apply_along(
            "ISO15W100",
            &path,
            &lt,
            1.0,
            [1.0; 4],
            false,
            0.0,
            None,
        );
        assert!(
            strokes.iter().any(|w| w.points.len() == 2
                && (w.points[0][0] - 39.0).abs() < 1e-3
                && (w.points[1][0] - 51.0).abs() < 1e-3),
            "the second period's first dash runs from 39 to 51"
        );
    }
}

#[cfg(test)]
mod segment_cache_tests {
    use super::{document_lt_segments, populate_document_from_source, LtSegment, SEGMENT_BUILDS};
    use codec::CadDocument;

    /// A drawing named `name` with one complex linetype, `HW`, holding a text glyph.
    fn drawing(name: &str) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.source_path = Some(format!("{name}.dwg"));
        populate_document_from_source(&mut doc, "*HW\nA,.5,[\"HI\",Standard,S=1],-.25\n");
        doc
    }

    /// A redraw walks the same linetype again and again; the walk is built once.
    #[test]
    fn a_complex_linetype_is_walked_once_not_on_every_redraw() {
        let doc = drawing("segment-cache-once");
        SEGMENT_BUILDS.with(|count| count.set(0));
        for _ in 0..50 {
            assert!(document_lt_segments(&doc, "HW").is_some());
        }
        assert_eq!(SEGMENT_BUILDS.with(|count| count.get()), 1);
    }

    /// Changing the record changes the walk, so it is built again.
    #[test]
    fn a_changed_record_is_walked_again() {
        let mut doc = drawing("segment-cache-changed");
        SEGMENT_BUILDS.with(|count| count.set(0));
        document_lt_segments(&doc, "HW");
        doc.line_types.get_mut("HW").expect("HW is stored").elements[0].length = 0.75;
        document_lt_segments(&doc, "HW");
        assert_eq!(SEGMENT_BUILDS.with(|count| count.get()), 2);
    }

    /// V1-015: 5,000 curves that share one complex linetype with text, each resolved
    /// and walked as the tessellation does, list the font folders once in total, not
    /// once per curve. A linetype edit then walks it again, with the new length.
    #[test]
    fn five_thousand_curves_sharing_a_complex_linetype_list_no_folder_again() {
        use crate::io::font_repo::folder_listings;
        use crate::io::linetypes::resolve_complex_lt;
        use crate::scene::text::complex_lt::apply_along;

        let mut doc = drawing("segment-cache-curves");
        let path = [[0.0_f32, 0.0, 0.0], [10.0, 0.0, 0.0]];
        let listings_before = folder_listings();
        let mut first_wires = None;
        let mut listings_after_first = 0;
        for curve in 0..5000 {
            let lt = resolve_complex_lt(&doc, "HW").expect("HW walks");
            if curve == 0 {
                assert!(
                    lt.segments
                        .iter()
                        .any(|s| matches!(s, LtSegment::Text { .. })),
                    "the walk carries the text element"
                );
            }
            let wires = apply_along("HW", &path, &lt, 1.0, [1.0; 4], false, 0.0, None);
            let shape: Vec<usize> = wires.iter().map(|w| w.points.len()).collect();
            match &first_wires {
                None => {
                    first_wires = Some(shape);
                    listings_after_first = folder_listings() - listings_before;
                }
                Some(first) => assert_eq!(&shape, first, "curve {curve} walks the same"),
            }
        }
        let listed = folder_listings() - listings_before;
        assert_eq!(
            listed, listings_after_first,
            "no curve after the first lists a folder"
        );
        assert!(
            listed <= 4,
            "one missing font is probed in a few folders, not per curve: {listed}"
        );

        // A linetype edit invalidates the walk: the next resolve walks it again.
        SEGMENT_BUILDS.with(|count| count.set(0));
        doc.line_types.get_mut("HW").expect("HW is stored").elements[0].length = 0.75;
        let lt = resolve_complex_lt(&doc, "HW").expect("HW walks");
        assert_eq!(SEGMENT_BUILDS.with(|count| count.get()), 1);
        assert!(lt
            .segments
            .iter()
            .any(|s| matches!(s, LtSegment::Dash(l) if (*l - 0.75).abs() < 1e-6)));
    }
}
