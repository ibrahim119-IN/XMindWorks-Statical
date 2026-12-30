//! Vector content of a PDF page — paths and text runs in page inches (y up,
//! origin at the page's lower-left corner) — read through the PDF
//! interpreter. Drives snapping to an underlay's geometry and PDFIMPORT.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use hayro::hayro_interpret::font::Glyph;
use hayro::hayro_interpret::util::TransformExt;
use hayro::hayro_interpret::{
    interpret_page, BlendMode, CacheKey, ClipPath, Context, Device, GlyphDrawMode, Image,
    InterpreterCache, InterpreterSettings, Paint, PathDrawMode, RasterImage, SoftMask,
};
use hayro::hayro_syntax::content::ops::TypedInstruction;
use hayro::hayro_syntax::object::Name;
use hayro::hayro_syntax::Pdf;
use kurbo::{Affine, BezPath, PathEl, Point, Rect, Shape};

/// One segment of a path, in page inches.
#[derive(Clone, Debug, PartialEq)]
pub enum Segment {
    Line([f64; 2], [f64; 2]),
    Cubic([f64; 2], [f64; 2], [f64; 2], [f64; 2]),
}

impl Segment {
    pub fn start(&self) -> [f64; 2] {
        match self {
            Segment::Line(a, _) | Segment::Cubic(a, ..) => *a,
        }
    }
    pub fn end(&self) -> [f64; 2] {
        match self {
            Segment::Line(_, b) | Segment::Cubic(_, _, _, b) => *b,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct SubPath {
    pub segments: Vec<Segment>,
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub struct PdfPath {
    pub subpaths: Vec<SubPath>,
    /// Stroke colour (RGB) and width in points, for stroked paths.
    pub stroke: Option<([u8; 3], f64)>,
    /// Fill colour (RGB), for filled paths.
    pub fill: Option<[u8; 3]>,
}

/// A run of glyphs on one baseline in one font and size.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfText {
    pub text: String,
    /// Base font name without a subset prefix ("Helvetica").
    pub font: String,
    /// Baseline start, page inches.
    pub origin: [f64; 2],
    /// Height of the capital letters, inches.
    pub cap_height: f64,
    /// Advance width of the run, inches.
    pub width: f64,
    /// Baseline direction, radians.
    pub rotation: f64,
    /// The fill colour; None for a pattern or shading fill, which has no single
    /// colour (PT1-013). It is then drawn in the layer's colour, never black.
    pub color: Option<[u8; 3]>,
}

/// A raster image drawn on a page: its pixels and where they land.
#[derive(Clone, Debug, PartialEq)]
pub struct PdfImage {
    /// Straight RGBA, rows from the top.
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    /// Lower-left corner, page inches.
    pub origin: [f64; 2],
    /// One pixel along the image's rows and up its columns, inches.
    pub u: [f64; 2],
    pub v: [f64; 2],
}

#[derive(Default, Debug)]
pub struct PageVectors {
    pub paths: Vec<PdfPath>,
    pub texts: Vec<PdfText>,
    /// Filled only when images are asked for (`page_content`).
    pub images: Vec<PdfImage>,
    /// Paths, texts and images in the order the page draws them.
    pub order: Vec<Drawn>,
    /// Paths painted with a pattern or shading, which carry no colour and are
    /// left out rather than drawn black (PT1-013).
    pub skipped_paints: usize,
    /// Text runs painted with a pattern or shading: kept, with no colour (PT1-013).
    pub pattern_texts: usize,
    /// Glyphs left out of the text: no Unicode mapping, or a Type 3 glyph (PT1-023).
    pub left_out_glyphs: usize,
}

/// One drawn item: an index into `paths`, `texts` or `images`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drawn {
    Path(usize),
    Text(usize),
    Image(usize),
}

type Key = (String, String);

fn cache() -> &'static Mutex<HashMap<Key, Option<Arc<PageVectors>>>> {
    static CACHE: OnceLock<Mutex<HashMap<Key, Option<Arc<PageVectors>>>>> = OnceLock::new();
    CACHE.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Paths and text of a 1-based page, memoised per source and page.
pub fn page_vectors(path: &str, page: &str) -> Option<Arc<PageVectors>> {
    let key = (path.to_string(), page.to_string());
    if let Some(hit) = cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .get(&key)
        .cloned()
    {
        return hit;
    }
    let built = read_page(path, page).map(Arc::new);
    cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .insert(key, built.clone());
    built
}

/// Drop the memoised page vectors of one source, after its bytes were replaced.
pub(crate) fn forget(path: &str) {
    cache()
        .lock()
        .unwrap_or_else(|error| error.into_inner())
        .retain(|(cached, _), _| cached != path);
}

/// A page's paths, text and raster images (not cached; import only).
pub fn page_content(path: &str, page: &str) -> Option<PageVectors> {
    let decodes = RefCell::new(DecodedImages::default());
    read_page_with(path, page, Some(&decodes))
}

/// A page's content split by PDF layer: `None` for what no layer holds,
/// then each named layer that is not in `hidden`. Each layer's share is
/// what the page shows with that layer alone on, less what it shows with
/// every layer off.
// ponytail: content in several layers at once (membership dictionaries) is
// credited to the first layer that shows it.
pub fn page_content_by_layer(
    path: &str,
    page: &str,
    hidden: &[String],
) -> Option<Vec<(Option<String>, PageVectors)>> {
    // Every pass of this import shares one decode of each image (PT1-006).
    let decodes = RefCell::new(DecodedImages::default());
    let layers = super::pdf_layers::layers(path);
    if layers.is_empty() {
        return Some(vec![(None, page_content(path, page)?)]);
    }
    let names: Vec<String> = layers.iter().map(|l| l.name.clone()).collect();
    let base = read_page_with(
        &super::pdf_layers::source_with_layers(path, &names),
        page,
        Some(&decodes),
    )?;
    let key = |s: &dyn std::fmt::Debug| format!("{s:?}");
    let mut seen: HashMap<String, usize> = HashMap::new();
    for item in base.paths.iter().map(|p| key(p)).chain(base.texts.iter().map(|t| key(t))) {
        *seen.entry(item).or_default() += 1;
    }
    let mut out = Vec::new();
    for layer in &layers {
        if hidden.contains(&layer.name) {
            continue;
        }
        let others: Vec<String> = names.iter().filter(|n| **n != layer.name).cloned().collect();
        let Some(mut only) = read_page_with(
            &super::pdf_layers::source_with_layers(path, &others),
            page,
            Some(&decodes),
        ) else {
            continue;
        };
        let mut left = seen.clone();
        let mut fresh = |item: String| match left.get_mut(&item) {
            Some(n) if *n > 0 => {
                *n -= 1;
                false
            }
            _ => true,
        };
        only.paths.retain(|p| fresh(key(p)));
        only.texts.retain(|t| fresh(key(t)));
        only.images.retain(|i| !base.images.contains(i));
        out.push((Some(layer.name.clone()), only));
    }
    let mut base = base;
    images_to_last_layer(path, page, &mut base, &mut out, &decodes);
    out.insert(0, (None, base));
    Some(out)
}

/// An image that no layer holds goes with the layer drawn last before it
/// (with none before it, it stays unlayered): the page is read with every
/// layer on for the drawing order.
fn images_to_last_layer(
    path: &str,
    page: &str,
    base: &mut PageVectors,
    layered: &mut [(Option<String>, PageVectors)],
    decodes: &RefCell<DecodedImages>,
) {
    if base.images.is_empty() || layered.is_empty() {
        return;
    }
    let Some(full) = read_page_with(
        &super::pdf_layers::source_with_layers(path, &[]),
        page,
        Some(decodes),
    ) else {
        return;
    };
    let key = |s: &dyn std::fmt::Debug| format!("{s:?}");
    // Each layered path and text keyed once; the first layer holding it wins.
    let mut owners: std::collections::HashMap<String, usize> = std::collections::HashMap::new();
    for (n, (_, pv)) in layered.iter().enumerate() {
        for item in pv.paths.iter().map(|p| key(p)).chain(pv.texts.iter().map(|t| key(t))) {
            owners.entry(item).or_insert(n);
        }
    }
    let owner = |item: String| owners.get(&item).copied();
    let mut last: Option<usize> = None;
    let mut moves: Vec<(usize, PdfImage)> = Vec::new();
    for drawn in &full.order {
        match *drawn {
            Drawn::Path(i) => last = owner(key(&full.paths[i])).or(last),
            Drawn::Text(i) => last = owner(key(&full.texts[i])).or(last),
            Drawn::Image(i) => {
                let image = &full.images[i];
                if let Some(n) = layered.iter().position(|(_, pv)| pv.images.contains(image)) {
                    last = Some(n);
                } else if let (Some(n), Some(at)) = (last, base.images.iter().position(|b| b == image)) {
                    moves.push((n, base.images.remove(at)));
                }
            }
        }
    }
    for (n, image) in moves {
        layered[n].1.images.push(image);
    }
}

fn read_page(path: &str, page: &str) -> Option<PageVectors> {
    read_page_with(path, page, None)
}

// Interpreter passes made on this thread, and image decodes, counted in test
// builds (PT1-006).
#[cfg(test)]
thread_local! {
    static PASSES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    static DECODES: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// One interpretation of a page. With `decodes`, its raster images are
/// decoded into that import's cache, or taken from it when an earlier pass
/// of the import decoded them; without, images are left out.
fn read_page_with(
    path: &str,
    page: &str,
    decodes: Option<&RefCell<DecodedImages>>,
) -> Option<PageVectors> {
    #[cfg(test)]
    PASSES.with(|passes| passes.set(passes.get() + 1));
    let bytes = super::pdf_raster::source_bytes(path)?;
    let pdf = Pdf::new(bytes).ok()?;
    let page_no = page.trim().parse::<usize>().ok()?;
    let page = pdf.pages().get(page_no.checked_sub(1)?)?;
    let (w, h) = page.render_dimensions();
    // Page points with y up → inches.
    let initial = Affine::scale(1.0 / 72.0) * page.initial_transform(false).to_kurbo();
    let cache = InterpreterCache::new();
    let mut context = Context::new(
        initial,
        Rect::new(0.0, 0.0, w as f64, h as f64),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut device = Collector {
        decodes,
        ..Collector::default()
    };
    interpret_page(page, &mut context, &mut device);
    device.finish_text();

    // Base font names in the order the content stream selects them; glyph
    // fonts are matched to them in their order of first use.
    let mut names: Vec<String> = Vec::new();
    let mut ops = page.typed_operations();
    while let Some(op) = ops.next() {
        if let TypedInstruction::TextFont(font) = op {
            let name = page
                .resources()
                .get_font(font.0)
                .and_then(|dict| dict.get::<Name>(b"BaseFont"))
                .map(|name| String::from_utf8_lossy(&name).into_owned())
                .unwrap_or_default();
            let name = name.split_once('+').map(|(_, rest)| rest.to_string()).unwrap_or(name);
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    let mut texts = device.texts;
    for text in &mut texts {
        let index = device.font_order.iter().position(|key| *key == text.font_key);
        text.text.font = index
            .and_then(|i| names.get(i).cloned())
            .filter(|name| !name.is_empty())
            .unwrap_or_else(|| "Text".to_string());
    }
    Some(PageVectors {
        paths: device.paths,
        texts: texts.into_iter().map(|t| t.text).collect(),
        images: device.images,
        order: device.order,
        skipped_paints: device.skipped_paints,
        pattern_texts: device.pattern_texts,
        left_out_glyphs: device.left_out_glyphs,
    })
}

struct PendingText {
    text: PdfText,
    font_key: u128,
    /// Baseline end, inches, for joining the next glyph.
    end: [f64; 2],
    em: f64,
    /// Tops of the capital letters seen so far, inches.
    caps: Vec<f64>,
}

/// One raster image decoded to straight RGBA, rows from the top.
struct Decoded {
    rgba: Vec<u8>,
    width: u32,
    height: u32,
}

/// The raster images decoded during one import (PT1-006). An image is keyed by
/// its dictionary, which names its colour space, mask and filters by object
/// reference, and by its encoded bytes, which are the pixels' source: draws
/// with the same key decode to the same pixels. Every pass of the import takes
/// its copy from here, so each image is decoded once per import. The cache
/// is owned by one import and is dropped with it.
#[derive(Default)]
struct DecodedImages {
    by_key: HashMap<(u128, u64), Option<Rc<Decoded>>>,
}

impl DecodedImages {
    /// The image as decoded in this import, decoding it on its first draw.
    /// None when it does not decode (it is then left out, as before).
    fn decoded(&mut self, raster: &RasterImage<'_>) -> Option<Rc<Decoded>> {
        let mut digest = DefaultHasher::new();
        raster.stream().raw_data().hash(&mut digest);
        let key = (raster.cache_key(), digest.finish());
        self.by_key
            .entry(key)
            .or_insert_with(|| decode_rgba(raster).map(Rc::new))
            .clone()
    }
}

/// Decodes a raster image to straight RGBA, rows from the top.
fn decode_rgba(raster: &RasterImage<'_>) -> Option<Decoded> {
    #[cfg(test)]
    DECODES.with(|decodes| decodes.set(decodes.get() + 1));
    let mut decoded = None;
    raster.with_rgba(
        |data, alpha| {
            use hayro::hayro_interpret::ImageData;
            let (w, h) = (data.width(), data.height());
            let n = (w * h) as usize;
            let mut rgba = vec![255u8; n * 4];
            match &data {
                ImageData::Rgb(rgb) => {
                    for i in 0..n {
                        rgba[i * 4..i * 4 + 3].copy_from_slice(&rgb.data[i * 3..i * 3 + 3]);
                    }
                }
                ImageData::Luma(luma) => {
                    for i in 0..n {
                        rgba[i * 4..i * 4 + 3].fill(luma.data[i]);
                    }
                }
            }
            if let Some(a) = alpha.filter(|a| a.width == w && a.height == h) {
                for i in 0..n {
                    rgba[i * 4 + 3] = a.data[i];
                }
            }
            decoded = Some(Decoded {
                rgba,
                width: w,
                height: h,
            });
        },
        None,
    );
    decoded
}

#[derive(Default)]
struct Collector<'c> {
    paths: Vec<PdfPath>,
    texts: Vec<PendingText>,
    current: Option<PendingText>,
    font_order: Vec<u128>,
    /// The import's image cache; None leaves the images out.
    decodes: Option<&'c RefCell<DecodedImages>>,
    images: Vec<PdfImage>,
    order: Vec<Drawn>,
    skipped_paints: usize,
    pattern_texts: usize,
    left_out_glyphs: usize,
}

impl Collector<'_> {
    fn finish_text(&mut self) {
        if let Some(text) = self.current.take() {
            if !text.text.text.trim().is_empty() {
                self.order.push(Drawn::Text(self.texts.len()));
                self.texts.push(text);
            }
        }
    }
}

/// The colour of a plain paint. A pattern or shading has no single colour:
/// `None`, never black (PT1-013).
fn rgb(paint: &Paint<'_>) -> Option<[u8; 3]> {
    match paint {
        Paint::Color(color) => {
            let c = color.to_rgba().to_rgba8();
            Some([c[0], c[1], c[2]])
        }
        Paint::Pattern(_) => None,
    }
}

fn pt(p: Point) -> [f64; 2] {
    [p.x, p.y]
}

fn subpaths(path: &BezPath, transform: Affine) -> Vec<SubPath> {
    let mut out: Vec<SubPath> = Vec::new();
    let mut start = Point::ZERO;
    let mut last = Point::ZERO;
    for el in path.elements() {
        match *el {
            PathEl::MoveTo(p) => {
                let p = transform * p;
                out.push(SubPath { segments: Vec::new(), closed: false });
                start = p;
                last = p;
            }
            PathEl::LineTo(p) => {
                let p = transform * p;
                if let Some(sp) = out.last_mut() {
                    sp.segments.push(Segment::Line(pt(last), pt(p)));
                }
                last = p;
            }
            PathEl::QuadTo(c, p) => {
                let (c, p) = (transform * c, transform * p);
                let c1 = last + (c - last) * (2.0 / 3.0);
                let c2 = p + (c - p) * (2.0 / 3.0);
                if let Some(sp) = out.last_mut() {
                    sp.segments.push(Segment::Cubic(pt(last), pt(c1), pt(c2), pt(p)));
                }
                last = p;
            }
            PathEl::CurveTo(c1, c2, p) => {
                let (c1, c2, p) = (transform * c1, transform * c2, transform * p);
                if let Some(sp) = out.last_mut() {
                    sp.segments.push(Segment::Cubic(pt(last), pt(c1), pt(c2), pt(p)));
                }
                last = p;
            }
            PathEl::ClosePath => {
                if let Some(sp) = out.last_mut() {
                    if (last - start).hypot() > 1e-9 {
                        sp.segments.push(Segment::Line(pt(last), pt(start)));
                    }
                    sp.closed = true;
                }
                last = start;
            }
        }
    }
    out.retain(|sp| !sp.segments.is_empty());
    // A path drawn back to its start without a close operator is closed.
    for sp in &mut out {
        let (first, last) = (sp.segments[0].start(), sp.segments[sp.segments.len() - 1].end());
        if !sp.closed && (first[0] - last[0]).hypot(first[1] - last[1]) < 1e-9 {
            sp.closed = true;
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::scene::model::pdf_raster::register_source;

    /// A one-page PDF of 200 by 200 points with `content` and `resources`;
    /// `extra` objects are numbered from 5 on.
    fn one_page_pdf(key: &str, content: &str, resources: &str, extra: &[String]) -> String {
        let mut bodies = vec![
            "<< /Type /Catalog /Pages 2 0 R >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            format!("<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R /Resources {resources} >>"),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
        ];
        bodies.extend(extra.iter().cloned());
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
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", bodies.len() + 1)
                .as_bytes(),
        );
        register_source(key, std::sync::Arc::new(out));
        key.to_string()
    }

    /// A shading pattern from red to black, as object 5.
    fn shading_pattern() -> String {
        "<< /PatternType 2 /Shading << /ShadingType 2 /ColorSpace /DeviceRGB /Coords [0 0 200 0] \
         /Function << /FunctionType 2 /Domain [0 1] /C0 [0 0 0] /C1 [1 0 0] /N 1 >> >> >>"
            .to_string()
    }

    /// PT1-013: a path painted with a shading pattern has no colour, so it is
    /// left out and counted; a plain path next to it is kept in its own colour.
    #[test]
    fn a_path_painted_with_a_pattern_is_left_out_and_counted() {
        let key = one_page_pdf(
            "memory://pdf-vector-pattern-path.pdf",
            "/Pattern cs /P0 scn 10 10 80 80 re f 0 0 1 rg 110 110 80 80 re f",
            "<< /Pattern << /P0 5 0 R >> >>",
            &[shading_pattern()],
        );
        let page = page_content(&key, "1").expect("the page reads");
        assert_eq!(page.skipped_paints, 1, "the pattern path is counted");
        assert_eq!(page.paths.len(), 1, "only the plain path is kept");
        assert_eq!(page.paths[0].fill, Some([0, 0, 255]), "the plain path keeps its colour");
    }

    /// PT1-013: text painted with a pattern is kept, with no colour, not black.
    #[test]
    fn text_painted_with_a_pattern_keeps_no_colour() {
        let key = one_page_pdf(
            "memory://pdf-vector-pattern-text.pdf",
            "BT /F1 24 Tf /Pattern cs /P0 scn 10 100 Td (Hi) Tj ET",
            "<< /Font << /F1 6 0 R >> /Pattern << /P0 5 0 R >> >>",
            &[
                shading_pattern(),
                "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_string(),
            ],
        );
        let page = page_content(&key, "1").expect("the page reads");
        assert_eq!(page.pattern_texts, 1, "the pattern text run is counted");
        assert!(!page.texts.is_empty(), "the text is kept");
        assert!(page.texts.iter().all(|t| t.color.is_none()), "no run takes black from a pattern");
    }

    /// PT1-023: a Type 3 glyph is a drawn procedure, not a character; the text
    /// it would make is left out and counted, not dropped silently.
    #[test]
    fn a_glyph_without_text_is_left_out_and_counted() {
        let procedure = "1000 0 0 0 1000 1000 d1 0 0 1000 1000 re f";
        let key = one_page_pdf(
            "memory://pdf-vector-type3-glyph.pdf",
            "BT /F1 12 Tf 10 100 Td (a) Tj ET",
            "<< /Font << /F1 5 0 R >> >>",
            &[
                "<< /Type /Font /Subtype /Type3 /FontBBox [0 0 1000 1000] /FontMatrix [0.001 0 0 0.001 0 0] \
                 /CharProcs << /a 6 0 R >> /Encoding << /Type /Encoding /Differences [97 /a] >> \
                 /FirstChar 97 /LastChar 97 /Widths [1000] /Resources << >> >>"
                    .to_string(),
                format!("<< /Length {} >>\nstream\n{procedure}\nendstream", procedure.len()),
            ],
        );
        let page = page_content(&key, "1").expect("the page reads");
        assert!(page.left_out_glyphs >= 1, "the glyph is counted: {}", page.left_out_glyphs);
        assert!(page.texts.is_empty(), "no text is made from it");
    }

    /// PT1-014: a page's snap candidates and geometry pieces are every one of
    /// them, the last segment's included; nothing past a cap is dropped.
    #[test]
    fn every_snap_candidate_and_piece_of_a_long_page_is_kept() {
        // Each stroke is one line: two endpoints and a midpoint, so 3 candidates.
        let strokes: String = (0..10_000).map(|i| format!("{} 0 m {} 5 l S ", i % 100, i % 100)).collect();
        let many = one_page_pdf("memory://pdf-vector-many-snaps.pdf", &strokes, "<< >>", &[]);
        let vectors = page_vectors(&many, "1").expect("the page reads");
        let world = |p: [f64; 2]| glam::DVec3::new(p[0], p[1], 0.0);
        let candidates = snap_candidates(&vectors, &world);
        assert_eq!(candidates.len(), 30_000, "two endpoints and a midpoint per line");
        // The last line runs from (99, 0) to (99, 5) points, in inches.
        let last_end = (99.0 / 72.0, 5.0 / 72.0);
        assert!(
            candidates
                .iter()
                .any(|(p, _)| (p.x - last_end.0).abs() < 1e-9 && (p.y - last_end.1).abs() < 1e-9),
            "the last line's endpoint is a candidate"
        );
        let pieces = snap_pieces(&vectors, &|p| [p[0], p[1], 0.0], true, 1.0);
        assert_eq!(pieces.len(), 10_000, "every line is its own piece");
    }
}

impl<'a> Device<'a> for Collector<'_> {
    fn set_soft_mask(&mut self, _: Option<SoftMask<'a>>) {}
    fn set_blend_mode(&mut self, _: BlendMode) {}
    fn draw_path(&mut self, path: &BezPath, transform: Affine, paint: &Paint<'a>, mode: &PathDrawMode) {
        self.finish_text();
        let subpaths = subpaths(path, transform);
        if subpaths.is_empty() {
            return;
        }
        let Some(colour) = rgb(paint) else {
            self.skipped_paints += 1;
            return;
        };
        let (stroke, fill) = match mode {
            PathDrawMode::Stroke(props) => {
                // Width in points: the user-space width through the transform
                // (which is in inches), back to points.
                let scale = transform.determinant().abs().sqrt() * 72.0;
                (Some((colour, props.line_width as f64 * scale)), None)
            }
            PathDrawMode::Fill(_) => (None, Some(colour)),
        };
        self.order.push(Drawn::Path(self.paths.len()));
        self.paths.push(PdfPath { subpaths, stroke, fill });
    }
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_glyph(
        &mut self,
        glyph: &Glyph<'a>,
        transform: Affine,
        glyph_transform: Affine,
        paint: &Paint<'a>,
        _: &GlyphDrawMode,
    ) {
        let Glyph::Outline(outline) = glyph else {
            // A Type 3 glyph is a drawn procedure, not a character: left out (PT1-023).
            self.left_out_glyphs += 1;
            return;
        };
        let full = transform * glyph_transform;
        let origin = full * Point::ZERO;
        // Outlines are in 1000 units per em.
        let em_vec = full * Point::new(0.0, 1000.0) - origin;
        let em = em_vec.hypot();
        if em <= 0.0 {
            return;
        }
        let advance = outline.advance_width().unwrap_or(0.0) as f64;
        let adv_vec = full * Point::new(advance, 0.0) - origin;
        let run_dir = full * Point::new(1000.0, 0.0) - origin;
        let rotation = run_dir.y.atan2(run_dir.x);
        let text = outline
            .as_unicode()
            .map(|s| match s {
                hayro::hayro_interpret::hayro_cmap::BfString::Char(c) => c.to_string(),
                hayro::hayro_interpret::hayro_cmap::BfString::String(s) => s,
            })
            .unwrap_or_default();
        if text.is_empty() {
            // No Unicode mapping for the glyph: its text cannot be imported (PT1-023).
            self.left_out_glyphs += 1;
        }
        let key = outline.font_cache_key();
        if !self.font_order.contains(&key) {
            self.font_order.push(key);
        }
        let bounds = outline.outline().bounding_box();
        let glyph_top = text
            .chars()
            .any(|c| c.is_uppercase())
            .then(|| bounds.y1 / 1000.0 * em);
        let origin = pt(origin);
        let joins = self.current.as_ref().is_some_and(|run| {
            run.font_key == key
                && (run.em - em).abs() < 1e-6
                && (run.text.rotation - rotation).abs() < 1e-6
                && ((run.end[0] - origin[0]).powi(2) + (run.end[1] - origin[1]).powi(2)).sqrt()
                    < 0.3 * em
        });
        if !joins {
            self.finish_text();
            let color = rgb(paint);
            if color.is_none() {
                self.pattern_texts += 1;
            }
            self.current = Some(PendingText {
                text: PdfText {
                    text: String::new(),
                    font: String::new(),
                    origin,
                    cap_height: 0.0,
                    width: 0.0,
                    rotation,
                    color,
                },
                font_key: key,
                end: origin,
                em,
                caps: Vec::new(),
            });
        }
        if let Some(run) = self.current.as_mut() {
            run.text.text.push_str(&text);
            if let Some(top) = glyph_top {
                run.caps.push(top);
                // Capital height: the median capital top, so round letters'
                // overshoot (O, G) does not lift it.
                let mut caps = run.caps.clone();
                caps.sort_by(f64::total_cmp);
                run.text.cap_height = caps[caps.len() / 2];
            }
            run.end = [origin[0] + adv_vec.x, origin[1] + adv_vec.y];
            run.text.width = ((run.end[0] - run.text.origin[0]).powi(2)
                + (run.end[1] - run.text.origin[1]).powi(2))
            .sqrt();
        }
    }
    fn draw_image(&mut self, image: Image<'a, '_>, transform: Affine) {
        let Image::Raster(raster) = image else {
            return;
        };
        let Some(decodes) = self.decodes else {
            return;
        };
        let Some(decoded) = decodes.borrow_mut().decoded(&raster) else {
            return;
        };
        let (w, h) = (decoded.width, decoded.height);
        // The transform maps pixel space (y down) onto the page.
        let at = |x: f64, y: f64| pt(transform * Point::new(x, y));
        let (wf, hf) = (w as f64, h as f64);
        let (o, x1, y1) = (at(0.0, hf), at(wf, hf), at(0.0, 0.0));
        self.order.push(Drawn::Image(self.images.len()));
        self.images.push(PdfImage {
            rgba: decoded.rgba.clone(),
            width: w,
            height: h,
            origin: o,
            u: [(x1[0] - o[0]) / wf, (x1[1] - o[1]) / wf],
            v: [(y1[0] - o[0]) / hf, (y1[1] - o[1]) / hf],
        });
    }
    fn pop_clip_path(&mut self) {}
    fn pop_transparency_group(&mut self) {}
}

/// A point of a segment at parameter `t` (0..1).
pub fn bezier(seg: &Segment, t: f64) -> [f64; 2] {
    match seg {
        Segment::Line(a, b) => [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t],
        Segment::Cubic(p0, p1, p2, p3) => {
            let u = 1.0 - t;
            let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
            [
                a * p0[0] + b * p1[0] + c * p2[0] + d * p3[0],
                a * p0[1] + b * p1[1] + c * p2[1] + d * p3[1],
            ]
        }
    }
}

/// Centre and radius when a closed loop of cubics traces a circle.
pub fn circle_of(sp: &SubPath) -> Option<([f64; 2], f64)> {
    if !sp.closed || sp.segments.len() < 4 {
        return None;
    }
    let cubics: Vec<&Segment> = sp
        .segments
        .iter()
        .filter(|s| matches!(s, Segment::Cubic(..)))
        .collect();
    if cubics.len() != sp.segments.len() && sp.segments.len() - cubics.len() > 1 {
        return None;
    }
    let starts: Vec<[f64; 2]> = cubics.iter().map(|s| s.start()).collect();
    let n = starts.len() as f64;
    let c = [
        starts.iter().map(|p| p[0]).sum::<f64>() / n,
        starts.iter().map(|p| p[1]).sum::<f64>() / n,
    ];
    let dist = |p: [f64; 2]| ((p[0] - c[0]).powi(2) + (p[1] - c[1]).powi(2)).sqrt();
    let r = starts.iter().map(|p| dist(*p)).sum::<f64>() / n;
    if r <= 0.0 {
        return None;
    }
    let tol = r * 2e-3;
    let on_circle = cubics.iter().all(|s| {
        [0.0, 0.25, 0.5, 0.75].iter().all(|t| (dist(bezier(s, *t)) - r).abs() <= tol)
    });
    on_circle.then_some((c, r))
}

// ── Snapping ────────────────────────────────────────────────────────────────

/// PDFOSNAP, DWFOSNAP and DGNOSNAP: whether object snaps find the geometry
/// inside underlays of each kind.
static UNDERLAY_OSNAP: [AtomicBool; 3] = [AtomicBool::new(true), AtomicBool::new(true), AtomicBool::new(true)];

fn osnap_slot(kind: codec::entities::UnderlayType) -> &'static AtomicBool {
    match kind {
        codec::entities::UnderlayType::Pdf => &UNDERLAY_OSNAP[0],
        codec::entities::UnderlayType::Dwf => &UNDERLAY_OSNAP[1],
        codec::entities::UnderlayType::Dgn => &UNDERLAY_OSNAP[2],
    }
}

pub fn underlay_osnap(kind: codec::entities::UnderlayType) -> bool {
    osnap_slot(kind).load(Ordering::Relaxed)
}

pub fn set_underlay_osnap(kind: codec::entities::UnderlayType, on: bool) {
    osnap_slot(kind).store(on, Ordering::Relaxed);
}

/// UOSNAP: 1 when snaps find every kind of underlay geometry, 0 when none,
/// 2 when the kinds differ.
pub fn uosnap() -> i16 {
    match UNDERLAY_OSNAP.iter().filter(|s| s.load(Ordering::Relaxed)).count() {
        0 => 0,
        n if n == UNDERLAY_OSNAP.len() => 1,
        _ => 2,
    }
}

pub fn set_uosnap(on: bool) {
    for slot in &UNDERLAY_OSNAP {
        slot.store(on, Ordering::Relaxed);
    }
}

/// Endpoint and midpoint snaps of the underlay's PDF geometry, in world
/// space, when PDFOSNAP is on and the page is shown. Every point of the page
/// is offered (PT1-014): the snap index holds them, and a query visits only
/// the ones near the cursor.
pub fn underlay_snap_points(
    u: &codec::entities::Underlay,
    document: &codec::CadDocument,
) -> Vec<(glam::DVec3, crate::scene::model::wire_model::SnapHint)> {
    if !underlay_osnap(u.underlay_type) || !u.flags.contains(codec::entities::UnderlayDisplayFlags::ON) {
        return Vec::new();
    }
    let Some(def) = crate::entities::underlay::definition(u, document) else {
        return Vec::new();
    };
    let Some(vectors) = underlay_vectors(u, def) else {
        return Vec::new();
    };
    let world = |p: [f64; 2]| {
        let w = crate::entities::underlay::local_to_world(u, p);
        glam::DVec3::new(w[0], w[1], w[2])
    };
    snap_candidates(&vectors, &world)
}

/// The snap candidates of a page's paths: the endpoints and midpoints of
/// every segment, and a circle's centre and quadrants (a PDF circle offers
/// them, as a circle does).
fn snap_candidates(
    vectors: &PageVectors,
    world: &dyn Fn([f64; 2]) -> glam::DVec3,
) -> Vec<(glam::DVec3, crate::scene::model::wire_model::SnapHint)> {
    use crate::scene::model::wire_model::SnapHint;
    let mut out = Vec::new();
    for path in &vectors.paths {
        for sp in &path.subpaths {
            if let Some((c, r)) = circle_of(sp) {
                out.push((world(c), SnapHint::Center));
                for (dx, dy) in [(r, 0.0), (0.0, r), (-r, 0.0), (0.0, -r)] {
                    out.push((world([c[0] + dx, c[1] + dy]), SnapHint::Quadrant));
                }
            }
            for seg in &sp.segments {
                out.push((world(seg.start()), SnapHint::Endpoint));
                out.push((world(seg.end()), SnapHint::Endpoint));
                if let Segment::Line(a, b) = seg {
                    out.push((world([(a[0] + b[0]) / 2.0, (a[1] + b[1]) / 2.0]), SnapHint::Midpoint));
                }
            }
        }
    }
    out
}

/// The page's vectors in page units: PDF through its layer overrides, DWF
/// and DGN from their sheet.
fn underlay_vectors(
    u: &codec::entities::Underlay,
    def: &codec::entities::UnderlayDefinition,
) -> Option<Arc<PageVectors>> {
    let page = crate::entities::underlay::page_of(def);
    match def.underlay_type {
        codec::entities::UnderlayType::Pdf => {
            page_vectors(&super::pdf_layers::underlay_source(u, &def.file_path), page)
        }
        kind => super::underlay_vector::page_vectors(kind, &def.file_path, page, &super::pdf_layers::hidden_layers(u)),
    }
}

/// One piece of an underlay's PDF geometry for snapping: a world polyline
/// (curves flattened), and for a circle its centre and radius.
pub struct SnapPiece {
    pub points: Vec<[f64; 3]>,
    pub circle: Option<([f64; 3], f64)>,
}

/// The underlay's PDF geometry for nearest, intersection, perpendicular and
/// centre snaps: each straight segment, each curve and each circle its own
/// piece, so pieces cross each other as separate objects do. Empty when
/// PDFOSNAP is off or the page is not shown.
pub fn underlay_snap_geometry(
    u: &codec::entities::Underlay,
    document: &codec::CadDocument,
) -> Vec<SnapPiece> {
    if !underlay_osnap(u.underlay_type) || !u.flags.contains(codec::entities::UnderlayDisplayFlags::ON) {
        return Vec::new();
    }
    let Some(def) = crate::entities::underlay::definition(u, document) else {
        return Vec::new();
    };
    if def.unloaded {
        return Vec::new();
    }
    let Some(vectors) = underlay_vectors(u, def) else {
        return Vec::new();
    };
    let world = |p: [f64; 2]| crate::entities::underlay::local_to_world(u, p);
    // A circle stays one only while the placement scales both axes alike.
    let uniform = (u.x_scale.abs() - u.y_scale.abs()).abs() <= 1e-9 * u.x_scale.abs().max(1e-12);
    snap_pieces(&vectors, &world, uniform, u.x_scale.abs())
}

/// The pieces of a page's geometry for snapping (PT1-014): every segment and
/// every circle, none left out. Each piece gets its own box in the snap index,
/// so a query visits only the pieces near the cursor.
fn snap_pieces(
    vectors: &PageVectors,
    world: &dyn Fn([f64; 2]) -> [f64; 3],
    uniform: bool,
    scale: f64,
) -> Vec<SnapPiece> {
    let flatten = |seg: &Segment, points: &mut Vec<[f64; 3]>| {
        let steps = if matches!(seg, Segment::Cubic(..)) { 12 } else { 1 };
        for k in 1..=steps {
            points.push(world(bezier(seg, k as f64 / steps as f64)));
        }
    };
    let mut out: Vec<SnapPiece> = Vec::new();
    for path in &vectors.paths {
        for sp in &path.subpaths {
            if let (Some((c, r)), true) = (circle_of(sp), uniform) {
                let mut points = vec![world(sp.segments[0].start())];
                for seg in &sp.segments {
                    flatten(seg, &mut points);
                }
                out.push(SnapPiece { points, circle: Some((world(c), r * scale)) });
                continue;
            }
            for seg in &sp.segments {
                let mut points = vec![world(seg.start())];
                flatten(seg, &mut points);
                out.push(SnapPiece { points, circle: None });
            }
        }
    }
    out
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod layer_pass_tests {
    use super::*;

    /// One page with three optional-content layers, each a rectangle, and an
    /// inline image drawn outside every layer.
    fn three_layer_pdf() -> Vec<u8> {
        let content = "/OC /A BDC 0 0 0 rg 10 10 40 40 re f EMC \
            /OC /B BDC 1 0 0 rg 60 10 40 40 re f EMC \
            /OC /C BDC 0 0 1 rg 110 10 40 40 re f EMC \
            q 60 0 0 60 10 120 cm BI /W 2 /H 2 /BPC 8 /CS /RGB /F /AHx ID ff000000ff000000ffffffff> EI Q";
        let bodies = [
            "<< /Type /Catalog /Pages 2 0 R /OCProperties << /OCGs [5 0 R 6 0 R 7 0 R] /D << >> >> >>".to_string(),
            "<< /Type /Pages /Kids [3 0 R] /Count 1 >>".to_string(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 200 200] /Contents 4 0 R \
             /Resources << /Properties << /A 5 0 R /B 6 0 R /C 7 0 R >> >> >>"
                .to_string(),
            format!("<< /Length {} >>\nstream\n{content}\nendstream", content.len()),
            "<< /Type /OCG /Name (A) >>".to_string(),
            "<< /Type /OCG /Name (B) >>".to_string(),
            "<< /Type /OCG /Name (C) >>".to_string(),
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
            format!("trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_at}\n%%EOF\n", bodies.len() + 1)
                .as_bytes(),
        );
        out
    }

    /// PT1-006: a page with three layers and an image is interpreted once per
    /// visibility state (the base, each layer alone, all on), never once per
    /// layer per pass: at most layers plus two passes.
    #[test]
    fn a_layered_page_is_interpreted_at_most_layers_plus_two_times() {
        let name = format!("ocs_pdf_passes_{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, three_layer_pdf()).expect("the test PDF is written");
        let source = path.to_string_lossy().into_owned();

        PASSES.with(|passes| passes.set(0));
        let layers = page_content_by_layer(&source, "1", &[]).expect("the page reads");
        let passes = PASSES.with(|passes| passes.get());
        let _ = std::fs::remove_file(&path);

        assert_eq!(layers.len(), 4, "the page's base and its three layers");
        assert!(passes >= 2, "the passes are counted: {passes}");
        assert!(passes <= 3 + 2, "{passes} interpreter passes for three layers");
    }

    /// PT1-006: the page's inline image is decoded once for the whole import,
    /// not once per pass, and it lands where the passes always placed it: in
    /// layer C, the layer drawn last before it, at its own size and position.
    /// The image is 2 x 2 pixels drawn at 60 pt square from (10, 120) pt, so
    /// its origin is (10, 120) / 72 in, one pixel along a row is 60 / 144 in
    /// across and one pixel up a column is 60 / 144 in.
    #[test]
    fn an_image_is_decoded_once_per_import_and_placed_as_before() {
        let name = format!("ocs_pdf_decodes_{}.pdf", std::process::id());
        let path = std::env::temp_dir().join(name);
        std::fs::write(&path, three_layer_pdf()).expect("the test PDF is written");
        let source = path.to_string_lossy().into_owned();

        DECODES.with(|decodes| decodes.set(0));
        let layers = page_content_by_layer(&source, "1", &[]).expect("the page reads");
        let decodes = DECODES.with(|decodes| decodes.get());
        let _ = std::fs::remove_file(&path);

        let names: Vec<Option<&str>> = layers.iter().map(|(name, _)| name.as_deref()).collect();
        assert_eq!(names, [None, Some("A"), Some("B"), Some("C")]);
        let paths: Vec<usize> = layers.iter().map(|(_, pv)| pv.paths.len()).collect();
        assert_eq!(paths, [0, 1, 1, 1], "each layer's rectangle");
        let images: Vec<usize> = layers.iter().map(|(_, pv)| pv.images.len()).collect();
        assert_eq!(images, [0, 0, 0, 1], "the image is in layer C");
        let image = &layers[3].1.images[0];
        assert_eq!((image.width, image.height), (2, 2));
        let close =
            |a: [f64; 2], b: [f64; 2]| (a[0] - b[0]).abs() < 1e-9 && (a[1] - b[1]).abs() < 1e-9;
        assert!(
            close(image.origin, [10.0 / 72.0, 120.0 / 72.0]),
            "origin {:?}",
            image.origin
        );
        assert!(close(image.u, [60.0 / 144.0, 0.0]), "u {:?}", image.u);
        assert!(close(image.v, [0.0, 60.0 / 144.0]), "v {:?}", image.v);
        assert_eq!(decodes, 1, "the image is decoded once, not once per pass");
    }
}
