// PDFIMPORT — turn the vector content of a PDF underlay into drawing objects.
//
//   Select PDF underlay or [File] <File>:
//   Specify first corner of area to import or [Polygonal/All/Settings] <All>:
//   Specify opposite corner:
//   Keep, Detach or Unload PDF underlay? [Keep/Detach/Unload] <Unload>:
//   Binding PDF file <path>, page <n> ...
//
// Content of a PDF layer goes to PDF_<layer>; the rest to PDF_Geometry,
// PDF_Solid Fills, PDF_Text and PDF_Images (or those alone, or the current
// layer, per the settings). Straight strokes that meet become polylines, a
// Bézier that is a circular arc an arc segment of them (with "Join" on) or
// an ARC (off), a closed four-arc Bézier loop that is a circle a CIRCLE,
// other curves splines, filled triangles and quadrilaterals SOLIDs at 50% transparency
// (other fills solid hatches), text runs MTEXT in a "PDF <font>" style and
// raster images PNG files referenced by IMAGE objects.

use codec::entities::{
    Arc, AttachmentPoint, BoundaryEdge, BoundaryPath, Circle, Hatch, LwPolyline, MText,
    Solid, Spline, Underlay, UnderlayType,
};
use codec::types::{Color, Handle, LineWeight, Vector2, Vector3};
use codec::EntityType;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind};
use crate::scene::model::pdf_vector::{
    bezier, circle_of as as_circle, PageVectors, PdfPath, Segment, SubPath,
};
use crate::scene::model::wire_model::WireModel;

/// Which layers imported objects go to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ImportLayers {
    /// The PDF's own layers ("PDF_<name>"); content outside them to
    /// PDF_Geometry / PDF_Text.
    Pdf,
    /// One layer per kind of object.
    Object,
    /// The current layer.
    Current,
}

/// The PDF Import Settings, kept for the session. The options below the
/// data section are PDFIMPORTMODE's bits.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PdfImportSettings {
    pub vector: bool,
    pub fills: bool,
    pub text: bool,
    pub raster: bool,
    pub layers: ImportLayers,
    pub as_block: bool,
    pub join: bool,
    pub hatches: bool,
    pub lineweights: bool,
    pub linetypes: bool,
}

impl Default for PdfImportSettings {
    fn default() -> Self {
        Self {
            vector: true,
            fills: true,
            text: true,
            raster: false,
            layers: ImportLayers::Pdf,
            as_block: false,
            join: true,
            hatches: false,
            lineweights: true,
            linetypes: false,
        }
    }
}

impl PdfImportSettings {
    /// PDFIMPORTMODE: 1 import as block, 2 apply lineweights, 4 join
    /// segments, 8 fills as hatches, 16 infer linetypes (default 6).
    pub fn mode(&self) -> i16 {
        i16::from(self.as_block)
            | i16::from(self.lineweights) << 1
            | i16::from(self.join) << 2
            | i16::from(self.hatches) << 3
            | i16::from(self.linetypes) << 4
    }

    /// PDFIMPORTFILTER: the kinds left out — 1 vector geometry, 2 text,
    /// 4 solid fills, 8 raster images (default 8).
    pub fn filter(&self) -> i16 {
        i16::from(!self.vector)
            | i16::from(!self.text) << 1
            | i16::from(!self.fills) << 2
            | i16::from(!self.raster) << 3
    }

    pub fn set_filter(&mut self, filter: i16) {
        self.vector = filter & 1 == 0;
        self.text = filter & 2 == 0;
        self.fills = filter & 4 == 0;
        self.raster = filter & 8 == 0;
    }

    /// PDFIMPORTLAYERS: 0 PDF layers, 1 object layers, 2 current layer.
    pub fn layers_value(&self) -> i16 {
        match self.layers {
            ImportLayers::Pdf => 0,
            ImportLayers::Object => 1,
            ImportLayers::Current => 2,
        }
    }

    pub fn set_mode(&mut self, mode: i16) {
        self.as_block = mode & 1 != 0;
        self.lineweights = mode & 2 != 0;
        self.join = mode & 4 != 0;
        self.hatches = mode & 8 != 0;
        self.linetypes = mode & 16 != 0;
    }
}

static SETTINGS: std::sync::Mutex<Option<PdfImportSettings>> = std::sync::Mutex::new(None);

pub fn import_settings() -> PdfImportSettings {
    SETTINGS
        .lock()
        .map(|s| s.unwrap_or_default())
        .unwrap_or_default()
}

pub fn set_import_settings(settings: PdfImportSettings) {
    if let Ok(mut s) = SETTINGS.lock() {
        *s = Some(settings);
    }
}

static IMAGE_PATH: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

/// PDFIMPORTIMAGEPATH: the folder raster images are extracted to — relative
/// to the folder of the PDF, absolute as given, empty for that folder itself.
pub fn image_path() -> String {
    IMAGE_PATH
        .lock()
        .ok()
        .and_then(|p| p.clone())
        .unwrap_or_else(|| "PDF Images".to_string())
}

pub fn set_image_path(path: String) {
    if let Ok(mut p) = IMAGE_PATH.lock() {
        *p = Some(path);
    }
}

/// The extraction folder for the PDF at `pdf`.
pub fn image_dir(pdf: &str) -> Option<std::path::PathBuf> {
    let setting = image_path();
    let folder = std::path::Path::new(&setting);
    if folder.is_absolute() {
        return Some(folder.to_path_buf());
    }
    let parent = std::path::Path::new(pdf).parent()?;
    Some(if setting.is_empty() { parent.to_path_buf() } else { parent.join(folder) })
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImportArea {
    All,
    Polygon(Vec<DVec3>),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UnderlayMode {
    Keep,
    Detach,
    Unload,
}

#[derive(Clone, Debug)]
pub struct PdfImportRequest {
    pub underlay: Handle,
    pub area: ImportArea,
    pub mode: UnderlayMode,
}

/// A page of a file imported without an underlay (the File option): placed
/// at `insertion` with a scale and rotation.
#[derive(Clone, Debug)]
pub struct PdfFileImport {
    pub path: String,
    pub page: String,
    pub scale: f64,
    pub rotation: f64,
    pub insertion: DVec3,
}

impl PdfFileImport {
    /// The underlay the page would be as an attachment, for placing it.
    pub fn placement(&self) -> Underlay {
        let mut u = Underlay::pdf();
        u.insertion_point = Vector3::new(self.insertion.x, self.insertion.y, self.insertion.z);
        u.set_scale(self.scale);
        u.rotation = self.rotation;
        u
    }
}

/// Import PDF with the insertion point asked on screen.
pub struct PdfImportPointCommand {
    import: PdfFileImport,
}

impl PdfImportPointCommand {
    pub fn new(import: PdfFileImport) -> Self {
        Self { import }
    }
}

impl CadCommand for PdfImportPointCommand {
    fn name(&self) -> &'static str {
        "PDFIMPORT"
    }
    fn prompt(&self) -> String {
        "Specify insertion point:".to_string()
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        self.import.insertion = pt;
        CmdResult::PdfImportFile(self.import.clone())
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Select,
    Area,
    Opposite,
    Polygon,
    Mode,
}

pub struct PdfImportCommand {
    step: Step,
    handle: Handle,
    picked: Option<EntityType>,
    points: Vec<DVec3>,
    area: ImportArea,
}

impl PdfImportCommand {
    /// Import from an underlay already chosen (the underlay tab's button):
    /// starts at the area prompt.
    pub fn for_underlay(handle: Handle) -> Self {
        Self {
            step: Step::Area,
            handle,
            ..Self::new()
        }
    }

    pub fn new() -> Self {
        Self {
            step: Step::Select,
            handle: Handle::NULL,
            picked: None,
            points: Vec::new(),
            area: ImportArea::All,
        }
    }

    fn area_choice(&mut self, text: &str) -> CmdResult {
        match text.trim().to_ascii_uppercase().as_str() {
            "" | "A" | "ALL" => {
                self.area = ImportArea::All;
                self.step = Step::Mode;
                CmdResult::NeedPoint
            }
            "P" | "POLYGONAL" => {
                self.points.clear();
                self.step = Step::Polygon;
                CmdResult::NeedPoint
            }
            "S" | "SETTINGS" => CmdResult::OpenPdfImportSettings,
            _ => CmdResult::ReportError("Invalid option keyword.".to_string()),
        }
    }

    fn mode_choice(&mut self, text: &str) -> CmdResult {
        let mode = match text.trim().to_ascii_uppercase().as_str() {
            "" | "U" | "UNLOAD" => UnderlayMode::Unload,
            "K" | "KEEP" => UnderlayMode::Keep,
            "D" | "DETACH" => UnderlayMode::Detach,
            _ => return CmdResult::ReportError("Invalid option keyword.".to_string()),
        };
        CmdResult::PdfImport(PdfImportRequest {
            underlay: self.handle,
            area: self.area.clone(),
            mode,
        })
    }
}

impl CadCommand for PdfImportCommand {
    fn name(&self) -> &'static str {
        "PDFIMPORT"
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Select => "Select PDF underlay or [File] <File>:".to_string(),
            Step::Area => {
                "Specify first corner of area to import or [Polygonal/All/Settings] <All>:".to_string()
            }
            Step::Opposite => "Specify opposite corner:".to_string(),
            Step::Polygon if self.points.is_empty() => "Specify first point:".to_string(),
            Step::Polygon => "Specify next point or [Undo]:".to_string(),
            Step::Mode => {
                "Keep, Detach or Unload PDF underlay? [Keep/Detach/Unload] <Unload>:".to_string()
            }
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Select => vec![CmdOption::new("File", "F")],
            Step::Area => vec![
                CmdOption::new("Polygonal", "P"),
                CmdOption::new("All", "A"),
                CmdOption::new("Settings", "S"),
            ],
            Step::Polygon if !self.points.is_empty() => vec![CmdOption::new("Undo", "U")],
            Step::Mode => vec![
                CmdOption::new("Keep", "K"),
                CmdOption::new("Detach", "D"),
                CmdOption::new("Unload", "U"),
            ],
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Mode => InputKind::SingleToken,
            _ => InputKind::Point,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::Select | Step::Area | Step::Polygon)
    }

    fn needs_entity_pick(&self) -> bool {
        self.step == Step::Select
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        match self.picked.take() {
            Some(EntityType::Underlay(u)) if u.underlay_type == UnderlayType::Pdf => {
                self.handle = handle;
                self.step = Step::Area;
                CmdResult::NeedPoint
            }
            _ => CmdResult::ReportError("Object selected was not a PDF underlay.".to_string()),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Step::Area => {
                self.points = vec![pt];
                self.step = Step::Opposite;
                CmdResult::NeedPoint
            }
            Step::Opposite => {
                let a = self.points[0];
                self.area = ImportArea::Polygon(vec![
                    a,
                    DVec3::new(pt.x, a.y, a.z),
                    pt,
                    DVec3::new(a.x, pt.y, a.z),
                ]);
                self.step = Step::Mode;
                CmdResult::NeedPoint
            }
            Step::Polygon => {
                self.points.push(pt);
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let token = text.trim().to_ascii_uppercase();
        Some(match self.step {
            Step::Select if token == "F" || token == "FILE" => {
                CmdResult::Dispatch("_PDFIMPORTFILE".to_string())
            }
            Step::Area => self.area_choice(&token),
            Step::Polygon if token == "U" || token == "UNDO" => {
                self.points.pop();
                CmdResult::NeedPoint
            }
            Step::Mode => self.mode_choice(&token),
            _ => return None,
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Select => CmdResult::Dispatch("_PDFIMPORTFILE".to_string()),
            Step::Area => self.area_choice(""),
            Step::Polygon if self.points.len() >= 3 => {
                self.area = ImportArea::Polygon(self.points.clone());
                self.step = Step::Mode;
                CmdResult::NeedPoint
            }
            Step::Polygon => CmdResult::NeedPoint,
            Step::Mode => self.mode_choice(""),
            Step::Opposite => CmdResult::NeedPoint,
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let ring: Vec<DVec3> = match self.step {
            Step::Opposite => {
                let a = self.points[0];
                vec![a, DVec3::new(pt.x, a.y, a.z), pt, DVec3::new(a.x, pt.y, a.z)]
            }
            Step::Polygon if !self.points.is_empty() => {
                let mut ring = self.points.clone();
                ring.push(pt);
                ring
            }
            _ => return None,
        };
        let mut points: Vec<[f64; 3]> = ring.iter().map(|p| p.to_array()).collect();
        points.push(points[0]);
        Some(WireModel::solid_f64("pdf_import_area".into(), points, WireModel::PREVIEW, false))
    }
}

// ── Conversion ───────────────────────────────────────────────────────────────

/// What an import adds: objects, and the layers and text styles they use
/// (name, colour / font file), created when missing.
#[derive(Default)]
pub struct ImportResult {
    pub entities: Vec<EntityType>,
    pub layers: Vec<(String, Color)>,
    pub text_styles: Vec<(String, String)>,
    pub images: Vec<ImageImport>,
    /// The dash and gap lengths (page units) of the dashed lines, one entry per
    /// distinct pattern; each is the linetype [`dash_linetype`] makes (PT1-011).
    pub dashes: Vec<(f64, f64)>,
    /// Paths of the page painted with a pattern or shading, left out (PT1-013).
    pub pattern_paths: usize,
    /// Text runs painted with a pattern or shading, imported in the layer colour (PT1-013).
    pub pattern_texts: usize,
    /// Glyphs of the page that could not be imported as text (PT1-023).
    pub left_out_glyphs: usize,
}

/// A PDF colour as an index colour when it is one of the basic seven,
/// otherwise as a true colour.
fn color_of(rgb: [u8; 3]) -> Color {
    match rgb {
        [255, 0, 0] => Color::Index(1),
        [255, 255, 0] => Color::Index(2),
        [0, 255, 0] => Color::Index(3),
        [0, 255, 255] => Color::Index(4),
        [0, 0, 255] => Color::Index(5),
        [255, 0, 255] => Color::Index(6),
        [0, 0, 0] | [255, 255, 255] => Color::Index(7),
        [r, g, b] => Color::Rgb { r, g, b },
    }
}

/// Stroke width in points → the nearest standard lineweight.
fn lineweight_of(width_pt: f64) -> LineWeight {
    const STANDARD: [i16; 24] = [
        0, 5, 9, 13, 15, 18, 20, 25, 30, 35, 40, 50, 53, 60, 70, 80, 90, 100, 106, 120, 140, 158,
        200, 211,
    ];
    if width_pt <= 0.0 {
        return LineWeight::ByLayer;
    }
    let hundredths = width_pt * 25.4 / 72.0 * 100.0;
    let best = STANDARD
        .iter()
        .copied()
        .min_by(|a, b| {
            (*a as f64 - hundredths)
                .abs()
                .total_cmp(&(*b as f64 - hundredths).abs())
        })
        .unwrap_or(0);
    LineWeight::Value(best)
}

fn font_file_for(font: &str) -> String {
    let f = font.to_ascii_lowercase();
    if f.contains("times") {
        "times.ttf"
    } else if f.contains("courier") {
        "cour.ttf"
    } else {
        "arial.ttf"
    }
    .to_string()
}

fn inside(poly: &[[f64; 2]], p: [f64; 2]) -> bool {
    let mut odd = false;
    let mut j = poly.len() - 1;
    for i in 0..poly.len() {
        let (a, b) = (poly[i], poly[j]);
        if (a[1] > p[1]) != (b[1] > p[1])
            && p[0] < (b[0] - a[0]) * (p[1] - a[1]) / (b[1] - a[1]) + a[0]
        {
            odd = !odd;
        }
        j = i;
    }
    odd
}

/// PDF text as MTEXT contents: backslashes and braces are escaped, so the
/// text reads back as the PDF wrote it, not as format codes (PT1-015).
fn mtext_contents(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | '{' | '}') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// Chord samples per segment in the area test: a straight segment is exact,
/// a curve is followed by this many chords.
const AREA_CHORDS: usize = 8;

/// Whether a path reaches into the area: some segment has a sampled point
/// inside it, or one of its chords crosses an edge of the area. A path that
/// crosses the window is kept whole, the same rule as one inside it.
fn path_in_area(path: &PdfPath, area: Option<&[[f64; 2]]>) -> bool {
    let Some(area) = area else { return true };
    path.subpaths.iter().any(|sp| {
        sp.segments.iter().any(|s| {
            let points: Vec<[f64; 2]> = (0..=AREA_CHORDS)
                .map(|k| bezier(s, k as f64 / AREA_CHORDS as f64))
                .collect();
            points.iter().any(|p| inside(area, *p))
                || points.windows(2).any(|w| {
                    (0..area.len()).any(|e| {
                        segments_cross(w[0], w[1], area[e], area[(e + 1) % area.len()])
                    })
                })
        })
    })
}

/// Whether segments `ab` and `cd` meet (including touching at an end).
fn segments_cross(a: [f64; 2], b: [f64; 2], c: [f64; 2], d: [f64; 2]) -> bool {
    let overlap = |p: f64, q: f64, r: f64, s: f64| p.min(q) <= r.max(s) && r.min(s) <= p.max(q);
    if !overlap(a[0], b[0], c[0], d[0]) || !overlap(a[1], b[1], c[1], d[1]) {
        return false;
    }
    let orient = |p: [f64; 2], q: [f64; 2], r: [f64; 2]| {
        (q[0] - p[0]) * (r[1] - p[1]) - (q[1] - p[1]) * (r[0] - p[0])
    };
    let (d1, d2) = (orient(c, d, a), orient(c, d, b));
    let (d3, d4) = (orient(a, b, c), orient(a, b, d));
    d1 * d2 <= 0.0 && d3 * d4 <= 0.0
}

/// Where imported objects of each kind go.
pub struct LayerNaming {
    pub settings: PdfImportSettings,
    /// "PDF_", or "PDF2_", "PDF3_" … for the next files imported.
    pub prefix: String,
    /// The current layer, for [`ImportLayers::Current`].
    pub current: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Geometry,
    Fill,
    Text,
    Image,
}

impl LayerNaming {
    fn layer(&self, pdf_layer: Option<&str>, kind: Kind) -> String {
        let object = |kind| match kind {
            Kind::Geometry => "Geometry",
            Kind::Fill => "Solid Fills",
            Kind::Text => "Text",
            Kind::Image => "Images",
        };
        match (self.settings.layers, pdf_layer) {
            (ImportLayers::Current, _) => self.current.clone(),
            (ImportLayers::Pdf, Some(name)) => format!("{}{name}", self.prefix),
            _ => format!("{}{}", self.prefix, object(kind)),
        }
    }
}

/// An image the import places: its pixels go to a PNG file named by the
/// caller, then a raster image at `insertion` spanning `u` × `v` per pixel.
pub struct ImageImport {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
    pub insertion: Vector3,
    pub u: Vector3,
    pub v: Vector3,
    pub layer: String,
}

/// The linetype collinear dashes become ("Infer linetypes"): dash 0.8,
/// space 0.2, scaled per object to the dash length.
pub const DASH_LINETYPE: &str = "PDF_IMPORT";

/// The name of the linetype a measured dash and gap import as: one per
/// distinct pattern, named from its lengths (PT1-011).
pub fn dash_linetype_name(dash: f64, gap: f64) -> String {
    let short = |v: f64| {
        let text = format!("{v:.4}");
        text.trim_end_matches('0').trim_end_matches('.').to_string()
    };
    format!("{DASH_LINETYPE}_{}_{}", short(dash), short(gap))
}

/// The linetype of a measured dash and gap: a dash of `dash` then a space of
/// `gap`, in the page's own units, so an entity scaled by the import scale
/// draws the PDF's pattern (PT1-011).
pub fn dash_linetype(dash: f64, gap: f64) -> codec::tables::LineType {
    let mut lt = codec::tables::LineType::new(dash_linetype_name(dash, gap).as_str());
    lt.add_element(codec::tables::LineTypeElement::dash(dash));
    lt.add_element(codec::tables::LineTypeElement::space(gap));
    lt.pattern_length = dash + gap;
    lt
}

/// A stroke before it becomes an object: chains can still be joined or read
/// as dashes. `bulges[i]` bends the segment from point i to the next (the
/// closing one on a closed stroke; 0 after an open stroke's last point).
struct Stroke {
    layer: String,
    color: Color,
    weight: LineWeight,
    points: Vec<[f64; 2]>,
    bulges: Vec<f64>,
    closed: bool,
}

impl Stroke {
    fn straight(&self) -> bool {
        self.bulges.iter().all(|b| *b == 0.0)
    }

    fn reverse(&mut self) {
        self.points.reverse();
        let n = self.bulges.len();
        let mut bulges: Vec<f64> = self.bulges[..n - 1].iter().rev().map(|b| -b).collect();
        bulges.push(0.0);
        self.bulges = bulges;
    }
}

/// Samples along a cubic that must all lie on its candidate circle for the cubic
/// to be an arc. A standard circular cubic is about 2.6e-4 of its radius from
/// the circle, so a bound of 1e-3 of the radius keeps those as arcs and rejects
/// an ellipse-like curve (DU1-006).
const ARC_SAMPLES: usize = 16;
const ARC_RELATIVE_TOLERANCE: f64 = 1e-3;

/// The bulge of a Bézier that is a circular arc: every sample of the curve lies
/// on the circle through its ends and midpoint (kernel `arc_through_points`), to
/// within [`ARC_RELATIVE_TOLERANCE`] of its radius. The bulge is from the
/// midpoint's height over the chord; positive counter-clockwise.
fn arc_bulge(seg: &Segment) -> Option<f64> {
    let Segment::Cubic(p0, _, _, p3) = seg else {
        return None;
    };
    let m = bezier(seg, 0.5);
    let (ax, ay) = (m[0] - p0[0], m[1] - p0[1]);
    let (bx, by) = (p3[0] - p0[0], p3[1] - p0[1]);
    let chord = bx.hypot(by);
    if !(chord > 0.0) {
        return None;
    }
    // The circle through p0, the midpoint and p3, relative to p0.
    let fit = kernel::geom2d::arc_through_points([0.0, 0.0], [ax, ay], [bx, by])?;
    let (c, r) = (fit.centre, fit.radius);
    let tol = r * ARC_RELATIVE_TOLERANCE;
    let on_circle = (0..=ARC_SAMPLES).all(|k| {
        let q = bezier(seg, k as f64 / ARC_SAMPLES as f64);
        ((q[0] - p0[0] - c[0]).hypot(q[1] - p0[1] - c[1]) - r).abs() <= tol
    });
    if !on_circle {
        return None;
    }
    let h = (ax * by - ay * bx) / chord;
    Some(2.0 * h / chord)
}

fn same_point(a: [f64; 2], b: [f64; 2]) -> bool {
    (a[0] - b[0]).abs() < 1e-7 && (a[1] - b[1]).abs() < 1e-7
}

/// Open strokes of one layer, colour and weight that meet end to end become
/// one polyline (closed when the chain returns to its start). Straight ones
/// always do; ones with arcs only with `join` (off, their arcs stay apart).
fn join_strokes(strokes: Vec<Stroke>, join: bool) -> Vec<Stroke> {
    let mut out: Vec<Stroke> = Vec::new();
    let mut open: Vec<Stroke> = Vec::new();
    for s in strokes {
        if s.closed || (!join && !s.straight()) {
            out.push(s);
        } else {
            open.push(s);
        }
    }
    // Drawing order is kept: dashes read as a run only in the order drawn.
    while !open.is_empty() {
        let mut chain = open.remove(0);
        loop {
            let end = *chain.points.last().expect("strokes have points");
            let start = chain.points[0];
            let fits = |o: &Stroke| {
                o.layer == chain.layer && o.color == chain.color && o.weight == chain.weight
            };
            if let Some(i) = open.iter().position(|o| {
                fits(o) && (same_point(o.points[0], end) || same_point(*o.points.last().unwrap(), end))
            }) {
                let mut next = open.remove(i);
                if !same_point(next.points[0], end) {
                    next.reverse();
                }
                chain.points.extend(next.points.into_iter().skip(1));
                chain.bulges.pop();
                chain.bulges.extend(next.bulges);
            } else if let Some(i) = open.iter().position(|o| {
                fits(o)
                    && (same_point(*o.points.last().unwrap(), start) || same_point(o.points[0], start))
            }) {
                let mut prev = open.remove(i);
                if !same_point(*prev.points.last().unwrap(), start) {
                    prev.reverse();
                }
                prev.points.pop();
                prev.points.extend(chain.points);
                chain.points = prev.points;
                prev.bulges.pop();
                prev.bulges.extend(chain.bulges);
                chain.bulges = prev.bulges;
            } else {
                break;
            }
        }
        if chain.points.len() > 3 && same_point(chain.points[0], *chain.points.last().unwrap()) {
            chain.points.pop();
            chain.bulges.pop();
            chain.closed = true;
        }
        out.push(chain);
    }
    out
}

/// An open stroke cut into its straight runs and one stroke per arc.
fn split_at_arcs(stroke: Stroke) -> Vec<Stroke> {
    let mut out = Vec::new();
    let piece = |points: Vec<[f64; 2]>, bulges: Vec<f64>| Stroke {
        layer: stroke.layer.clone(),
        color: stroke.color,
        weight: stroke.weight,
        points,
        bulges,
        closed: false,
    };
    let mut run: Vec<[f64; 2]> = vec![stroke.points[0]];
    for i in 0..stroke.points.len() - 1 {
        let (a, b, bulge) = (stroke.points[i], stroke.points[i + 1], stroke.bulges[i]);
        if bulge == 0.0 {
            run.push(b);
            continue;
        }
        if run.len() > 1 {
            let n = run.len();
            out.push(piece(std::mem::take(&mut run), vec![0.0; n]));
        }
        out.push(piece(vec![a, b], vec![bulge, 0.0]));
        run = vec![b];
    }
    if run.len() > 1 {
        let n = run.len();
        out.push(piece(run, vec![0.0; n]));
    }
    out
}

/// Runs of three or more equal collinear dashes with equal gaps become one
/// line from the first dash's start to the last's end, with the dash length
/// (the linetype scale).
// ponytail: dashes are matched along one direction at a time in drawing
// order; patterns of mixed dash lengths stay separate lines.
fn infer_dashes(strokes: Vec<Stroke>) -> Vec<(Stroke, Option<(f64, f64)>)> {
    let is_dash = |s: &Stroke| !s.closed && s.points.len() == 2 && s.straight();
    let len = |s: &Stroke| {
        let (a, b) = (s.points[0], s.points[1]);
        (b[0] - a[0]).hypot(b[1] - a[1])
    };
    let mut out: Vec<(Stroke, Option<(f64, f64)>)> = Vec::new();
    let mut run: Vec<Stroke> = Vec::new();
    let flush = |run: &mut Vec<Stroke>, out: &mut Vec<(Stroke, Option<(f64, f64)>)>| {
        if run.len() >= 3 {
            // The run's own dash and gap as the PDF draws them (PT1-011): the
            // gap between its first two dashes, which every gap of the run matches.
            let dash = len(&run[0]);
            let gap = {
                let (e, f) = (run[0].points[1], run[1].points[0]);
                (f[0] - e[0]).hypot(f[1] - e[1])
            };
            let mut line = run.remove(0);
            let last = run.pop().expect("three or more");
            line.points[1] = last.points[1];
            run.clear();
            out.push((line, Some((dash, gap))));
        } else {
            out.extend(run.drain(..).map(|s| (s, None)));
        }
    };
    for s in strokes {
        if !is_dash(&s) {
            flush(&mut run, &mut out);
            out.push((s, None));
            continue;
        }
        let continues = run.last().is_some_and(|prev| {
            let first = &run[0];
            let (a, b) = (prev.points[0], prev.points[1]);
            let dir = [(b[0] - a[0]) / len(prev), (b[1] - a[1]) / len(prev)];
            let (c, d) = (s.points[0], s.points[1]);
            let gap = [c[0] - b[0], c[1] - b[1]];
            let along = gap[0] * dir[0] + gap[1] * dir[1];
            let across = (gap[0] * dir[1] - gap[1] * dir[0]).abs();
            let seg = [(d[0] - c[0]) / len(&s), (d[1] - c[1]) / len(&s)];
            let parallel = (seg[0] * dir[1] - seg[1] * dir[0]).abs() < 1e-6
                && seg[0] * dir[0] + seg[1] * dir[1] > 0.0;
            let first_gap = run.get(1).map(|second| {
                let (e, f) = (first.points[1], second.points[0]);
                (f[0] - e[0]).hypot(f[1] - e[1])
            });
            s.layer == prev.layer
                && s.color == prev.color
                && s.weight == prev.weight
                && parallel
                && across < 1e-6
                && along > 1e-9
                && (len(&s) - len(first)).abs() < 1e-6
                && first_gap.is_none_or(|g| (g - along).abs() < 1e-6)
        });
        if !continues {
            flush(&mut run, &mut out);
        }
        run.push(s);
    }
    flush(&mut run, &mut out);
    out
}

/// The objects an import creates from a page's content split by PDF layer
/// (see `page_content_by_layer`), placed as `underlay` places the page.
pub fn convert(
    content: &[(Option<String>, PageVectors)],
    underlay: &Underlay,
    area: &ImportArea,
    naming: &LayerNaming,
) -> ImportResult {
    let settings = &naming.settings;
    let world = |p: [f64; 2]| crate::entities::underlay::local_to_world(underlay, p);
    let world2 = |p: [f64; 2]| {
        let w = world(p);
        Vector2::new(w[0], w[1])
    };
    let world3 = |p: [f64; 2]| {
        let w = world(p);
        Vector3::new(w[0], w[1], w[2])
    };
    let z = underlay.insertion_point.z;
    let scale = underlay.x_scale.abs();
    // The area is tested in page space, where the page content lives.
    let area_local: Option<Vec<[f64; 2]>> = match area {
        ImportArea::All => None,
        ImportArea::Polygon(points) => Some(
            points
                .iter()
                .map(|p| {
                    let (c, s) = (underlay.rotation.cos(), underlay.rotation.sin());
                    let dx = p.x - underlay.insertion_point.x;
                    let dy = p.y - underlay.insertion_point.y;
                    [
                        (dx * c + dy * s) / underlay.x_scale,
                        (-dx * s + dy * c) / underlay.y_scale,
                    ]
                })
                .collect(),
        ),
    };
    let in_area = |p: [f64; 2]| area_local.as_deref().is_none_or(|a| inside(a, p));

    let mut result = ImportResult::default();
    // The first entry is the page read with every layer on, so its counts are
    // the page's own (the layer entries are read again for each layer).
    if let Some((_, base)) = content.first() {
        result.pattern_paths = base.skipped_paints;
        result.pattern_texts = base.pattern_texts;
        result.left_out_glyphs = base.left_out_glyphs;
    }
    let mut layer_colors: Vec<(String, Color)> = Vec::new();
    // A layer takes the colour of its first object; objects of that colour
    // then follow the layer.
    let mut color_on = |layer: &str, color: Color| -> Color {
        let layer_color = match layer_colors.iter().find(|(n, _)| n == layer) {
            Some((_, c)) => *c,
            None => {
                layer_colors.push((layer.to_string(), color));
                color
            }
        };
        if color == layer_color {
            Color::ByLayer
        } else {
            color
        }
    };
    let fill_transparency = codec::types::Transparency::from_alpha_value(0x0200_007F);
    let mut strokes: Vec<Stroke> = Vec::new();
    let mut curves: Vec<EntityType> = Vec::new();

    for (pdf_layer, page) in content {
        let pdf_layer = pdf_layer.as_deref();
        if settings.vector {
            for path in &page.paths {
                if !path_in_area(path, area_local.as_deref()) {
                    continue;
                }
                match (path.stroke, path.fill) {
                    (Some((rgb, width)), _) => {
                        let layer = naming.layer(pdf_layer, Kind::Geometry);
                        let color = color_on(&layer, color_of(rgb));
                        let weight = if settings.lineweights {
                            lineweight_of(width)
                        } else {
                            LineWeight::ByLayer
                        };
                        for sp in &path.subpaths {
                            if let Some((c, r)) = as_circle(sp) {
                                let w = world(c);
                                let mut circle = EntityType::Circle(Circle::from_center_radius(
                                    Vector3::new(w[0], w[1], z),
                                    r * scale,
                                ));
                                let common = circle.common_mut();
                                (common.layer, common.color, common.line_weight) =
                                    (layer.clone(), color, weight);
                                curves.push(circle);
                            } else if let Some(mut bulges) = sp
                                .segments
                                .iter()
                                .map(|s| match s {
                                    Segment::Line(..) => Some(0.0),
                                    cubic => arc_bulge(cubic),
                                })
                                .collect::<Option<Vec<f64>>>()
                            {
                                let mut points = vec![sp.segments[0].start()];
                                points.extend(sp.segments.iter().map(|s| s.end()));
                                if sp.closed && points.len() > 2 {
                                    points.pop();
                                } else {
                                    bulges.push(0.0);
                                }
                                let stroke = Stroke {
                                    layer: layer.clone(),
                                    color,
                                    weight,
                                    points,
                                    bulges,
                                    closed: sp.closed,
                                };
                                if settings.join || stroke.straight() || stroke.closed {
                                    strokes.push(stroke);
                                } else {
                                    // Join off: each arc apart, straight runs between them.
                                    strokes.extend(split_at_arcs(stroke));
                                }
                            } else {
                                let mut spline = EntityType::Spline(spline_of(sp, &world3));
                                let common = spline.common_mut();
                                (common.layer, common.color, common.line_weight) =
                                    (layer.clone(), color, weight);
                                curves.push(spline);
                            }
                        }
                    }
                    (None, Some(rgb)) if settings.fills => {
                        let layer = naming.layer(pdf_layer, Kind::Fill);
                        let color = color_on(&layer, color_of(rgb));
                        let turn = (underlay.x_scale * underlay.y_scale).signum();
                        for mut entity in fill_entities(path, settings.hatches, &world2, &world3, z, scale, turn) {
                            let common = entity.common_mut();
                            (common.layer, common.color, common.transparency) =
                                (layer.clone(), color, fill_transparency);
                            result.entities.push(entity);
                        }
                    }
                    _ => {}
                }
            }
        }

        if settings.text {
            for text in &page.texts {
                let cap = text.cap_height.max(0.0);
                let probe = [text.origin[0] + text.width / 2.0, text.origin[1] + cap / 2.0];
                if !in_area(probe) && !in_area(text.origin) {
                    continue;
                }
                let style = format!("PDF {}", text.font);
                if !result.text_styles.iter().any(|(name, _)| *name == style) {
                    result.text_styles.push((style.clone(), font_file_for(&text.font)));
                }
                let (dx, dy) = (-text.rotation.sin(), text.rotation.cos());
                let mid = [text.origin[0] + dx * cap / 2.0, text.origin[1] + dy * cap / 2.0];
                let mut mtext = MText::new();
                mtext.value = mtext_contents(text.text.trim_end());
                mtext.insertion_point = world3(mid);
                mtext.height = cap * scale;
                mtext.rectangle_width = 0.0;
                mtext.rotation = text.rotation + underlay.rotation;
                mtext.style = style;
                mtext.attachment_point = AttachmentPoint::MiddleLeft;
                let layer = naming.layer(pdf_layer, Kind::Text);
                // A pattern-filled run has no colour of its own: the layer's (PT1-013).
                mtext.common.color = match text.color {
                    Some(rgb) => color_on(&layer, color_of(rgb)),
                    None => Color::ByLayer,
                };
                mtext.common.layer = layer;
                result.entities.push(EntityType::MText(mtext));
            }
        }

        if settings.raster {
            let (c, s) = (underlay.rotation.cos(), underlay.rotation.sin());
            let turn = |d: [f64; 2]| {
                Vector3::new(
                    (d[0] * c - d[1] * s) * underlay.x_scale,
                    (d[0] * s + d[1] * c) * underlay.y_scale,
                    0.0,
                )
            };
            for image in &page.images {
                let mid = [
                    image.origin[0] + (image.u[0] * image.width as f64 + image.v[0] * image.height as f64) / 2.0,
                    image.origin[1] + (image.u[1] * image.width as f64 + image.v[1] * image.height as f64) / 2.0,
                ];
                if !in_area(mid) {
                    continue;
                }
                result.images.push(ImageImport {
                    rgba: image.rgba.clone(),
                    width: image.width,
                    height: image.height,
                    insertion: world3(image.origin),
                    u: turn(image.u),
                    v: turn(image.v),
                    layer: naming.layer(pdf_layer, Kind::Image),
                });
            }
        }
    }

    // The joined strokes, then (when asked) dashes read as one dashed line.
    let strokes = join_strokes(strokes, settings.join);
    let strokes: Vec<(Stroke, Option<(f64, f64)>)> = if settings.linetypes {
        infer_dashes(strokes)
    } else {
        strokes.into_iter().map(|s| (s, None)).collect()
    };
    // A mirrored placement turns arcs the other way.
    let turn = (underlay.x_scale * underlay.y_scale).signum();
    for (stroke, dash) in strokes {
        // A lone arc is an ARC.
        if !stroke.closed && stroke.points.len() == 2 && stroke.bulges[0] != 0.0 {
            let (a, b) = (world2(stroke.points[0]), world2(stroke.points[1]));
            let bulge = stroke.bulges[0] * turn;
            if let Some(ba) = crate::entities::common::BulgeArc::from_bulge([a.x, a.y], [b.x, b.y], bulge) {
                let (start, end) = if bulge > 0.0 {
                    (ba.start_angle, ba.end_angle)
                } else {
                    (ba.end_angle, ba.start_angle)
                };
                let tau = std::f64::consts::TAU;
                let mut arc = Arc::from_center_radius_angles(
                    Vector3::new(ba.center[0], ba.center[1], z),
                    ba.radius,
                    start.rem_euclid(tau),
                    end.rem_euclid(tau),
                );
                (arc.common.layer, arc.common.color, arc.common.line_weight) =
                    (stroke.layer, stroke.color, stroke.weight);
                result.entities.push(EntityType::Arc(arc));
                continue;
            }
        }
        let mut pl = LwPolyline::from_points(stroke.points.iter().map(|p| world2(*p)).collect());
        for (vertex, bulge) in pl.vertices.iter_mut().zip(&stroke.bulges) {
            vertex.bulge = bulge * turn;
        }
        pl.is_closed = stroke.closed;
        pl.elevation = z;
        (pl.common.layer, pl.common.color, pl.common.line_weight) =
            (stroke.layer, stroke.color, stroke.weight);
        if let Some((dash, gap)) = dash {
            // The entity's pattern is the measured one, in page units scaled
            // to the drawing (PT1-011).
            pl.common.linetype = dash_linetype_name(dash, gap);
            pl.common.linetype_scale = scale;
            if !result.dashes.contains(&(dash, gap)) {
                result.dashes.push((dash, gap));
            }
        }
        result.entities.push(EntityType::LwPolyline(pl));
    }
    result.entities.extend(curves);
    result.layers = layer_colors;
    for image in &result.images {
        if !result.layers.iter().any(|(n, _)| *n == image.layer) {
            result.layers.push((image.layer.clone(), Color::Index(7)));
        }
    }
    result
}

/// One cubic B-spline through a subpath's Bézier control points (lines as
/// degree-elevated cubics).
fn spline_of(sp: &SubPath, world3: &dyn Fn([f64; 2]) -> Vector3) -> Spline {
    let mut spline = Spline::new();
    spline.degree = 3;
    let mut controls: Vec<Vector3> = Vec::new();
    for (i, seg) in sp.segments.iter().enumerate() {
        let (p0, p1, p2, p3) = match seg {
            Segment::Cubic(p0, p1, p2, p3) => (*p0, *p1, *p2, *p3),
            Segment::Line(a, b) => (
                *a,
                [a[0] + (b[0] - a[0]) / 3.0, a[1] + (b[1] - a[1]) / 3.0],
                [a[0] + (b[0] - a[0]) * 2.0 / 3.0, a[1] + (b[1] - a[1]) * 2.0 / 3.0],
                *b,
            ),
        };
        let pts = if i == 0 { vec![p0, p1, p2, p3] } else { vec![p1, p2, p3] };
        controls.extend(pts.into_iter().map(world3));
    }
    let spans = sp.segments.len();
    let mut knots = vec![0.0; 4];
    for k in 1..spans {
        knots.extend([k as f64; 3]);
    }
    knots.extend([spans as f64; 4]);
    spline.control_points = controls;
    spline.weights = Vec::new();
    spline.knots = knots;
    spline.flags.closed = sp.closed;
    spline
}

/// The exact edges of a filled subpath's hatch boundary (PT1-012), converted
/// as the stroke path converts the same curves: a circle is one circular
/// arc, a circular cubic an arc, a straight segment a line, and any other
/// cubic an exact spline piece (a Bézier is a degree-3 spline with four
/// control points). `scale` and `turn` are the placement's (length and the
/// sense of its arcs).
fn boundary_edges(
    sp: &SubPath,
    world2: &dyn Fn([f64; 2]) -> Vector2,
    scale: f64,
    turn: f64,
) -> Vec<BoundaryEdge> {
    if let Some((c, r)) = as_circle(sp) {
        return vec![BoundaryEdge::CircularArc(codec::entities::CircularArcEdge {
            center: world2(c),
            radius: r * scale,
            start_angle: 0.0,
            end_angle: std::f64::consts::TAU,
            counter_clockwise: true,
        })];
    }
    let bezier_edge = |p: [[f64; 2]; 4]| {
        let controls = p.iter().map(|q| {
            let w = world2(*q);
            Vector3::new(w.x, w.y, 1.0)
        });
        BoundaryEdge::Spline(codec::entities::SplineEdge {
            degree: 3,
            rational: false,
            periodic: false,
            knots: vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0],
            control_points: controls.collect(),
            fit_points: Vec::new(),
            start_tangent: Vector2::new(0.0, 0.0),
            end_tangent: Vector2::new(0.0, 0.0),
        })
    };
    let mut edges = Vec::with_capacity(sp.segments.len());
    for seg in &sp.segments {
        match seg {
            Segment::Line(a, b) => edges.push(BoundaryEdge::Line(codec::entities::LineEdge {
                start: world2(*a),
                end: world2(*b),
            })),
            Segment::Cubic(p0, p1, p2, p3) => {
                let arc = arc_bulge(seg).and_then(|bulge| {
                    let (a, b) = (world2(*p0), world2(*p3));
                    crate::entities::common::BulgeArc::from_bulge([a.x, a.y], [b.x, b.y], bulge * turn)
                        .map(|arc| (arc, bulge * turn, a, b))
                });
                match arc {
                    Some((arc, bulge, a, b)) => {
                        let center = Vector2::new(arc.center[0], arc.center[1]);
                        let angle = |p: Vector2| (p.y - center.y).atan2(p.x - center.x).rem_euclid(std::f64::consts::TAU);
                        edges.push(BoundaryEdge::CircularArc(codec::entities::CircularArcEdge {
                            center,
                            radius: arc.radius,
                            start_angle: angle(a),
                            end_angle: angle(b),
                            counter_clockwise: bulge > 0.0,
                        }));
                    }
                    None => edges.push(bezier_edge([*p0, *p1, *p2, *p3])),
                }
            }
        }
    }
    edges
}

/// A filled area: a triangle or four-cornered straight loop is a SOLID; any
/// other loop, and every loop but a triangle when fills become hatches, one
/// solid HATCH.
fn fill_entities(
    path: &PdfPath,
    hatches: bool,
    world2: &dyn Fn([f64; 2]) -> Vector2,
    world3: &dyn Fn([f64; 2]) -> Vector3,
    z: f64,
    scale: f64,
    turn: f64,
) -> Vec<EntityType> {
    let straight = |sp: &SubPath| sp.segments.iter().all(|s| matches!(s, Segment::Line(..)));
    let corners = |sp: &SubPath| {
        let mut pts: Vec<[f64; 2]> = sp.segments.iter().map(|s| s.start()).collect();
        pts.dedup_by(|a, b| same_point(*a, *b));
        if pts.len() > 1 && same_point(pts[0], *pts.last().unwrap()) {
            pts.pop();
        }
        pts
    };
    if path.subpaths.len() == 1 && straight(&path.subpaths[0]) {
        let pts = corners(&path.subpaths[0]);
        match pts.len() {
            3 => {
                return vec![EntityType::Solid(Solid::triangle(
                    world3(pts[0]),
                    world3(pts[1]),
                    world3(pts[2]),
                ))]
            }
            4 if !hatches => {
                // SOLID corners run 1-2-4-3 (the second edge crosses).
                return vec![EntityType::Solid(Solid::new(
                    world3(pts[0]),
                    world3(pts[1]),
                    world3(pts[3]),
                    world3(pts[2]),
                ))];
            }
            _ => {}
        }
    }
    let mut hatch = Hatch::solid();
    for sp in &path.subpaths {
        let edges = boundary_edges(sp, world2, scale, turn);
        if edges.is_empty() {
            continue;
        }
        let mut boundary = BoundaryPath::external();
        boundary.edges = edges;
        hatch.add_path(boundary);
    }
    if hatch.paths.is_empty() {
        return Vec::new();
    }
    hatch.elevation = z;
    vec![EntityType::Hatch(hatch)]
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["PDFIMPORT"]
});

#[cfg(test)]
mod du1_006_tests {
    use super::*;

    /// DU1-006: a cubic becomes an arc only when every sample lies on the circle.
    /// This quarter ellipse (1000 by 985) has its quarter points within 2e-3 of the
    /// radius from the circle through its ends and midpoint, so the old two-point
    /// test accepted it, but it leaves that circle by 1.5e-3 of the radius between
    /// them.
    #[test]
    fn du1_006_an_ellipse_quarter_is_not_an_arc_but_a_standard_circle_is() {
        let k = 0.5523;
        let (a, b) = (1000.0, 985.0);
        let ellipse = Segment::Cubic([a, 0.0], [a, k * b], [k * a, b], [0.0, b]);
        assert!(arc_bulge(&ellipse).is_none());

        let r = 1000.0;
        let circle = Segment::Cubic([r, 0.0], [r, k * r], [k * r, r], [0.0, r]);
        let bulge = arc_bulge(&circle).expect("a standard circular quarter is an arc");
        // A quarter turn counter-clockwise: bulge tan(pi/8).
        assert!((bulge - std::f64::consts::FRAC_PI_8.tan()).abs() < 1e-3, "{bulge}");
    }
}

#[cfg(test)]
mod import_area_and_text_tests {
    use super::*;
    use crate::scene::model::pdf_vector::{PdfPath, Segment, SubPath};

    fn line_path(a: [f64; 2], b: [f64; 2]) -> PdfPath {
        PdfPath {
            subpaths: vec![SubPath { segments: vec![Segment::Line(a, b)], closed: false }],
            stroke: Some(([0, 0, 0], 1.0)),
            fill: None,
        }
    }

    /// PT1-010: a line that crosses the import window with both ends outside
    /// it, and none of its sampled points inside, is kept.
    #[test]
    fn a_line_crossing_the_import_window_is_kept() {
        let window = [[-1.0, -1.0], [1.0, -1.0], [1.0, 1.0], [-1.0, 1.0]];
        let crossing = line_path([-6.0, 0.0], [2.0, 0.0]);
        assert!(path_in_area(&crossing, Some(&window)));
        let outside = line_path([-6.0, 3.0], [6.0, 3.0]);
        assert!(!path_in_area(&outside, Some(&window)));
    }

    /// PT1-012: a filled circle keeps one exact circular edge in its hatch
    /// boundary, with the radius the stroke path makes of the same circle; a
    /// filled curve that is not circular stays an exact spline edge, not a
    /// polyline of chords.
    #[test]
    fn a_filled_circle_keeps_an_exact_arc_edge() {
        let (r, k) = (1000.0, 0.5523 * 1000.0);
        let circle = SubPath {
            segments: vec![
                Segment::Cubic([r, 0.0], [r, k], [k, r], [0.0, r]),
                Segment::Cubic([0.0, r], [-k, r], [-r, k], [-r, 0.0]),
                Segment::Cubic([-r, 0.0], [-r, -k], [-k, -r], [0.0, -r]),
                Segment::Cubic([0.0, -r], [k, -r], [r, -k], [r, 0.0]),
            ],
            closed: true,
        };
        let stroke_radius = as_circle(&circle).expect("four cubics close a circle").1;
        let curve = SubPath {
            segments: vec![Segment::Cubic([0.0, 0.0], [1.0, 3.0], [3.0, 3.0], [4.0, 0.0])],
            closed: true,
        };
        let path = PdfPath { subpaths: vec![circle, curve], stroke: None, fill: Some([0, 0, 0]) };
        let world2 = |p: [f64; 2]| Vector2::new(p[0], p[1]);
        let world3 = |p: [f64; 2]| Vector3::new(p[0], p[1], 0.0);
        let entities = fill_entities(&path, true, &world2, &world3, 0.0, 1.0, 1.0);
        let [EntityType::Hatch(hatch)] = entities.as_slice() else {
            panic!("one hatch for the two boundaries");
        };
        assert_eq!(hatch.paths.len(), 2);
        let [BoundaryEdge::CircularArc(arc)] = hatch.paths[0].edges.as_slice() else {
            panic!("the circle is one exact arc edge, not a polyline");
        };
        assert!((arc.radius - stroke_radius).abs() < 1e-9, "{} vs {}", arc.radius, stroke_radius);
        assert!(matches!(hatch.paths[1].edges.as_slice(), [BoundaryEdge::Spline(_)]), "a cubic is a spline edge");
    }

    /// PT1-011: three collinear dashes of 3 with gaps of 3 are one dashed line
    /// whose linetype has a dash and a space of 3 each, in the page's units; the
    /// entity draws it at the import scale rather than a fixed 0.8 / 0.2 pattern.
    #[test]
    fn measured_dashes_import_with_their_own_dash_and_gap() {
        let dash = |x0: f64| Stroke {
            layer: "0".to_string(),
            color: Color::ByLayer,
            weight: LineWeight::ByLayer,
            points: vec![[x0, 0.0], [x0 + 3.0, 0.0]],
            bulges: vec![0.0, 0.0],
            closed: false,
        };
        let out = infer_dashes(vec![dash(0.0), dash(6.0), dash(12.0)]);
        assert_eq!(out.len(), 1, "three dashes are one dashed line");
        let (line, measured) = &out[0];
        assert_eq!(*measured, Some((3.0, 3.0)), "the run's dash and gap");
        assert_eq!(line.points, vec![[0.0, 0.0], [15.0, 0.0]]);

        let (dash_len, gap_len) = measured.expect("a dashed run");
        let lt = dash_linetype(dash_len, gap_len);
        let lengths: Vec<f64> = lt.elements.iter().map(|e| e.length).collect();
        assert_eq!(lengths, vec![3.0, -3.0], "a dash of 3 then a space of 3");
        assert_eq!(lt.name, dash_linetype_name(3.0, 3.0));
        assert_ne!(dash_linetype_name(3.0, 1.0), dash_linetype_name(3.0, 3.0), "one linetype per pattern");
    }

    /// PT1-015: PDF text reads back from the MTEXT contents as it was written,
    /// with its backslashes and braces kept.
    #[test]
    fn pdf_text_reads_back_from_mtext_unchanged() {
        let text = r"C:\temp {A}";
        let value = mtext_contents(text);
        assert_eq!(codec::entities::mtext_format::parse_mtext(&value, false).to_plain_text(), text);
    }
}
