//! The one raw walker over a foreign plan: what an engineer's drawing holds on the layers of a
//! role, as plain geometry and plain text, for the readers of the grid, the columns, the walls,
//! the beams and their labels.
//!
//! Drafting data, not design: no ACI 318-25 clause applies.
//!
//! What it reads, each item with where it came from ([`Source`]):
//! - edges: a LINE, each straight segment of a LWPOLYLINE or of a 2D POLYLINE (an arc segment is
//!   not an edge), a RAY and an XLINE; each edge says how far it runs ([`Extent`]: a segment, a
//!   ray from its first point, or the whole line) and, for a polyline segment, the drawn path it
//!   belongs to;
//! - drawn paths: every LWPOLYLINE and 2D POLYLINE, its vertices in order (an arc segment adds
//!   the middle of its arc, so the outline follows it), and whether it is closed: flagged closed,
//!   or its last vertex back on its first;
//! - texts: TEXT, MTEXT (format codes removed) and the attribute values of an INSERT, with the
//!   DXF escapes decoded by the text cleaners of the editor, so `%%c` and `\U+0623` read as the
//!   characters they stand for; each with the font of its style, what it reads as when that font
//!   is a keyboard-mapped Arabic font ([`super::plan_text::decode_keyboard_font`]), and the centre
//!   of the box it is drawn in;
//! - circles: a CIRCLE, and a full ELLIPSE of ratio 1, because a block's circles come out of
//!   its explosion as ellipses;
//! - inserts: a block reference with its position and its attribute values;
//! - fills: the boundary loops of a HATCH (never the box a hatch leaves around a text in it) and
//!   the outline of a SOLID, with the fill's pattern;
//! - dimensions: a linear or aligned DIMENSION, the text it shows and the length it measures;
//! - multilines: each MLINE with every drawn piece of every element (a face), at its style
//!   offset times its scale through its justification; one that is tilted, has no style to give
//!   its offsets or sits in a block scaled differently across and up is kept with the reason and
//!   no face;
//! - arcs: an ARC, a part of an ELLIPSE and each bulged polyline segment, by its two ends and its
//!   middle: never an edge, only where a face ends;
//! - references: each model-space block reference that gave the walk anything, with the count
//!   of everything under it, so a reader knows whether it read the whole reference.
//!
//! Every point is given in World on the plan: an entity that keeps its points in its own plane
//! (TEXT, CIRCLE, LWPOLYLINE, 2D POLYLINE, INSERT, ATTRIB, HATCH, SOLID) is taken through that
//! plane, so a polyline drawn with its extrusion turned over reads where AutoCAD shows it. A
//! block's contents are placed as the renderer places them
//! ([`crate::scene::render_graph::explode_placed`]: the block's base point taken off, then the
//! reference's transform), at every depth.
//!
//! An item is known by its model-space entity, the chain of references it was found through and
//! its own entity in the block ([`Found::id`]): only an item whose own entity is in model space
//! can be erased by itself; anything inside a block belongs to its reference.
//!
//! An entity that carries XData of an application whose name starts with `TYREX_` is ours, not
//! the engineer's, and is never read: a layer name proves nothing (a foreign layer may be called
//! `STR Column`). Blocks are read through their references: the attribute values come from each
//! reference before it is exploded (an explosion keeps the definitions and drops the values),
//! and a nested walk explodes every level, since one explosion opens one level only. A
//! DIMENSION is not a block reference: its lines are never read as edges.
//!
//! The walker reads; it does not judge. Which edges are axes, which closed paths are bubbles and
//! which texts name what is the reader's rule (the grid's in [`super::grid`]). The helpers after
//! the walker are the rules every reader of elements shares: the drawing unit proven from what
//! the drawing writes and measures ([`proven_unit`]), labels attached to outlines
//! ([`attach_labels`]) and the legend of the fills ([`legend`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};

use codec::entities::{
    AttachmentPoint, AttributeEntity, BoundaryEdge, BoundaryPath, BoundaryPathFlags, Dimension,
    EntityCommon, Hatch, HorizontalAlignment, Insert, MLine, MText, Text, TextHorizontalAlignment,
    TextVerticalAlignment, VerticalAlignment,
};
use codec::types::{Matrix3, Vector3};
use codec::{CadDocument, EntityType, Handle};
use glam::DVec2;

use super::marks::LabelUnit;
use super::model::tag;
use super::plan_text;
use crate::app::control::text_ops::{decode_dxf_escapes, plain_mtext};

/// The prefix of the XData application names that mark an entity as ours.
pub const OURS_PREFIX: &str = "TYREX_";

/// The shortest edge, in drawing units: a shorter one is a point and has no direction. A drawn
/// path whose closing segment would be shorter returns to its first vertex.
const MIN_EDGE_LENGTH: f64 = 1e-9;

/// The largest bulge of a polyline segment that is still straight: the rounding of a stored
/// zero, not a drafting tolerance.
const STRAIGHT_BULGE: f64 = 1e-12;

/// How far the minor-to-major ratio of an ellipse may be from 1 for it to be a circle: the
/// explosion of a uniformly scaled block gives exactly 1, a stretched one gives no circle.
const ROUND_RATIO_TOLERANCE: f64 = 1e-6;

/// How far from a full turn, in radians, the sweep of an ellipse may be for it to be closed.
const FULL_TURN_TOLERANCE: f64 = 1e-9;

/// The pitch of the lines of an MTEXT, in its text heights: AutoCAD's default line spacing.
const MTEXT_LINE_PITCH: f64 = 5.0 / 3.0;

/// Where an item came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Source {
    /// The model-space entity: the item itself, or the block reference it was found in.
    pub handle: Handle,
    /// Whether it came from inside a block (an attribute of a model-space reference does not:
    /// the reference holds it).
    pub in_block: bool,
    /// The entity itself: `handle` for a model-space item, the block's own entity for an item
    /// read inside a block, an attribute's own handle for an attribute value.
    pub leaf: Handle,
    /// 0 when nothing is above it; k >= 1 for the chain `Found::chains[k - 1]`, the references
    /// it was found through, from model space down.
    pub chain: u32,
    /// 0, or the copy number (1, 2, ...) of a later cell of a MINSERT with the same chain and
    /// leaf, in the order the cells are exploded.
    pub nth: u32,
}

/// The source of a model-space entity.
fn top_source(handle: Handle) -> Source {
    Source {
        handle,
        in_block: false,
        leaf: handle,
        chain: 0,
        nth: 0,
    }
}

/// How far an edge runs along the line through its two points.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Extent {
    /// From `from` to `to`: a LINE or a polyline segment.
    Segment,
    /// From `from` on, through `to` and beyond: a RAY.
    Ray,
    /// The whole line through `from` and `to`: an XLINE.
    Line,
}

impl Extent {
    /// The range of `t` in `from + t * (to - from)` the edge covers.
    pub fn range(self) -> (f64, f64) {
        match self {
            Extent::Segment => (0.0, 1.0),
            Extent::Ray => (0.0, f64::INFINITY),
            Extent::Line => (f64::NEG_INFINITY, f64::INFINITY),
        }
    }
}

/// A straight edge.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub source: Source,
    /// The layer it is drawn on (a block's layer-0 entity is on the layer of its reference).
    pub layer: String,
    pub from: DVec2,
    /// For a ray or an xline, the point one unit along it from `from`.
    pub to: DVec2,
    pub extent: Extent,
    /// For a segment of a polyline, the drawn path it belongs to (an index in [`Found::paths`]);
    /// `None` for a LINE, a RAY and an XLINE, each a path of its own.
    pub path: Option<usize>,
}

/// A drawn polyline (LWPOLYLINE or 2D POLYLINE), as a whole.
#[derive(Debug, Clone, PartialEq)]
pub struct DrawnPath {
    pub source: Source,
    pub layer: String,
    /// Its vertices in order, World; an arc segment adds the middle of its arc between its ends.
    pub points: Vec<DVec2>,
    /// Flagged closed, or its last vertex back on its first, with at least three points: an
    /// outline (a frame, a bubble), never a run of lines.
    pub closed: bool,
}

/// What kind of entity a text is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextKind {
    Text,
    MText,
    /// An attribute value of a block reference.
    Attribute,
}

/// A text, plain: format codes removed and escapes decoded, trimmed; an empty text is not read.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundText {
    pub source: Source,
    pub layer: String,
    pub kind: TextKind,
    pub value: String,
    /// The point the text is placed by: the alignment point of an aligned TEXT or attribute
    /// (the middle of its baseline when it is fitted between two points), the insertion point of
    /// a left-aligned one and of an MTEXT (its attachment point).
    pub at: DVec2,
    pub height: f64,
    /// Radians.
    pub rotation: f64,
    /// The middle of the box the text is drawn in: where it stands, whatever its alignment. A
    /// text whose box cannot be measured takes the middle its alignment, height and character
    /// count give.
    pub centre: DVec2,
    /// The stem of its style's font file, in lower case (`xarb`, `txt`); empty when its style
    /// names none.
    pub font: String,
    /// Its style's name as written.
    pub style: String,
    /// What it reads as through its keyboard-mapped Arabic font; `None` when the font is not
    /// one.
    pub decoded: Option<String>,
    /// The characters of a keyboard-font text outside the font's map, each once, in order.
    pub unmapped: Vec<char>,
}

impl FoundText {
    /// What it says: the decoded text of a keyboard font, else the text as written.
    pub fn reading(&self) -> &str {
        self.decoded.as_deref().unwrap_or(&self.value)
    }
}

/// A circle.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundCircle {
    pub source: Source,
    pub layer: String,
    pub centre: DVec2,
    pub radius: f64,
}

/// One attribute value of a block reference.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundAttribute {
    pub tag: String,
    pub value: String,
    pub at: DVec2,
    pub height: f64,
    /// As [`FoundText::centre`].
    pub centre: DVec2,
    /// As [`FoundText::font`].
    pub font: String,
    /// As [`FoundText::style`].
    pub style: String,
    /// As [`FoundText::decoded`].
    pub decoded: Option<String>,
    /// As [`FoundText::unmapped`].
    pub unmapped: Vec<char>,
}

impl FoundAttribute {
    /// What it says: the decoded text of a keyboard font, else the text as written.
    pub fn reading(&self) -> &str {
        self.decoded.as_deref().unwrap_or(&self.value)
    }
}

/// A block reference.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundInsert {
    pub source: Source,
    pub layer: String,
    pub block_name: String,
    pub at: DVec2,
    /// Radians.
    pub rotation: f64,
    /// Its visible attributes, in order, with a non-empty value each.
    pub attributes: Vec<FoundAttribute>,
}

impl FoundInsert {
    /// Its first visible attribute (every one kept has a value that is not empty).
    pub fn first_value(&self) -> Option<&FoundAttribute> {
        self.attributes.first()
    }
}

/// A filled area: a HATCH or a SOLID.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundFill {
    pub source: Source,
    pub layer: String,
    /// The hatch pattern's name in capitals; `SOLID` for a solid hatch and for a SOLID entity.
    pub pattern: String,
    /// World points, one loop per boundary path, with no closing duplicate.
    pub loops: Vec<Vec<DVec2>>,
}

/// A linear or aligned dimension.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundDimension {
    pub source: Source,
    pub layer: String,
    /// The text it shows (format codes removed); `None` when it shows none.
    pub shown: Option<String>,
    /// The length it measures where it is placed, drawing units.
    pub measured: f64,
    /// The middle of its text, World.
    pub at: DVec2,
    /// The height of its text: its style's text height, times the style's overall scale (when
    /// above 0), times the scale of the references it was found in.
    pub height: f64,
    /// Radians.
    pub rotation: f64,
    /// The direction its dimension line runs, radians (the way it measures: the text may be turned some other way).
    pub line: f64,
}

/// A model-space block reference that gave the walk at least one item.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundReference {
    pub handle: Handle,
    pub layer: String,
    pub block_name: String,
    /// Everything under it that is not a reference and not an attribute definition, at any
    /// depth, on any layer, inside or outside the window, each cell of a MINSERT counted, plus
    /// its visible attributes and those of the references in it; our own entities are not
    /// counted. A walk that does not open blocks counts only the attributes.
    pub leaves: u32,
}

/// One drawn piece of one element of one MLINE segment, world drawing units. `offset` is the
/// signed distance from the segment's vertex line to the face, positive to the left of the
/// segment's direction.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MLineFace {
    pub segment: u32,
    pub element: u16,
    pub offset: f64,
    pub from: DVec2,
    pub to: DVec2,
}

/// A multiline read from the window. Its faces never mix with another MLINE's.
#[derive(Debug, Clone, PartialEq)]
pub struct FoundMLine {
    pub source: Source,
    pub layer: String,
    /// Its vertices, World.
    pub vertices: Vec<DVec2>,
    pub closed: bool,
    /// Every drawn piece of every element, in segment, element and range order.
    pub faces: Vec<MLineFace>,
    /// Why its faces cannot be read; `faces` is then empty and the reader lists it.
    pub unread: Option<MLineUnread>,
}

/// Why the faces of a multiline cannot be read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum MLineUnread {
    /// It is in a block scaled `sx` across and `sy` up: its widths are not its offsets.
    Skewed { sx: f64, sy: f64 },
    /// It carries no offsets and its style is missing.
    NoStyle,
    /// It is not drawn flat in the plan.
    Tilted,
}

/// An ARC, a part of an ELLIPSE or a bulged polyline segment on a walked layer: never an edge,
/// only where a face ends.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FoundArc {
    pub source: Source,
    pub from: DVec2,
    pub to: DVec2,
    /// The point halfway along it.
    pub middle: DVec2,
}

/// Everything a walk found, each list in drawing order.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Found {
    pub edges: Vec<Edge>,
    pub paths: Vec<DrawnPath>,
    pub texts: Vec<FoundText>,
    pub circles: Vec<FoundCircle>,
    pub inserts: Vec<FoundInsert>,
    pub fills: Vec<FoundFill>,
    pub dimensions: Vec<FoundDimension>,
    pub references: Vec<FoundReference>,
    /// The chains of references items were found through, each from model space down; a
    /// source's `chain` k is the entry k - 1.
    pub chains: Vec<Vec<Handle>>,
    /// The multilines, each with its faces or the reason they cannot be read.
    pub mlines: Vec<FoundMLine>,
    /// The arcs, each with its layer.
    pub arcs: Vec<(String, FoundArc)>,
}

impl Found {
    /// Whether the edge is a side of a closed drawn path.
    pub fn closed(&self, edge: &Edge) -> bool {
        edge.path
            .and_then(|path| self.paths.get(path))
            .is_some_and(|path| path.closed)
    }

    /// The references an item was found through, from model space down; empty for a
    /// model-space item.
    pub fn path(&self, source: &Source) -> &[Handle] {
        match source.chain {
            0 => &[],
            chain => self
                .chains
                .get(chain as usize - 1)
                .map_or(&[], Vec::as_slice),
        }
    }

    /// The item's identity: its chain of references, then its own entity, each handle written
    /// as the model writes one, joined by `>`, with `#n` for a later cell of a MINSERT
    /// (`10D732`, `10D732>FF9E0`, `10D732>A1>FF9E0#3`).
    pub fn id(&self, source: &Source) -> String {
        let mut id = String::new();
        for handle in self.path(source) {
            id.push_str(&tag(*handle));
            id.push('>');
        }
        id.push_str(&tag(source.leaf));
        if source.nth > 0 {
            id.push_str(&format!("#{}", source.nth));
        }
        id
    }
}

impl Found {
    /// The outline of a drawn path with its arc segments as arcs: each arc is put in as the true circle through its ends and
    /// its middle, cut into chords whose sagitta is at most `sag` (drawing units), not the one chord through the middle.
    /// A path with no arc is its points as they are.
    pub fn outline(&self, path: &DrawnPath, sag: f64) -> Vec<DVec2> {
        let arcs: Vec<&FoundArc> = self
            .arcs
            .iter()
            .filter(|(_, arc)| arc.source == path.source)
            .map(|(_, arc)| arc)
            .collect();
        if arcs.is_empty() {
            return path.points.clone();
        }
        let mut out = Vec::with_capacity(path.points.len() * 2);
        for point in &path.points {
            match arcs.iter().find(|arc| arc.middle.distance(*point) < 1e-9) {
                Some(arc) => out.extend(arc_interior(arc.from, arc.middle, arc.to, sag)),
                None => out.push(*point),
            }
        }
        out
    }
}

/// The points strictly between the ends `a` and `b` of the arc through `m`, cut so no chord is more than `sag` off the arc.
pub(crate) fn arc_interior(a: DVec2, m: DVec2, b: DVec2, sag: f64) -> Vec<DVec2> {
    use std::f64::consts::{PI, TAU};
    let d = 2.0 * (a.x * (m.y - b.y) + m.x * (b.y - a.y) + b.x * (a.y - m.y));
    if d.abs() < 1e-12 {
        return Vec::new();
    }
    let (a2, m2, b2) = (a.length_squared(), m.length_squared(), b.length_squared());
    let centre = DVec2::new(
        (a2 * (m.y - b.y) + m2 * (b.y - a.y) + b2 * (a.y - m.y)) / d,
        (a2 * (b.x - m.x) + m2 * (a.x - b.x) + b2 * (m.x - a.x)) / d,
    );
    let radius = a.distance(centre);
    let angle = |p: DVec2| (p - centre).y.atan2((p - centre).x);
    let (ta, tm, tb) = (angle(a), angle(m), angle(b));
    let norm = |x: f64| x.rem_euclid(TAU);
    let sweep = if norm(tm - ta) < norm(tb - ta) { norm(tb - ta) } else { -norm(ta - tb) };
    let step = if sag > 0.0 && sag < radius { 2.0 * ((radius - sag) / radius).acos() } else { PI / 36.0 };
    let steps = ((sweep.abs() / step).ceil() as usize).max(1);
    (1..steps)
        .map(|k| {
            let t = ta + sweep * k as f64 / steps as f64;
            centre + DVec2::new(t.cos(), t.sin()) * radius
        })
        .collect()
}

/// An axis-aligned rectangle of the plan, in drawing units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Window {
    pub min: DVec2,
    pub max: DVec2,
}

impl Window {
    /// The rectangle with corners `a` and `b`, in any order.
    pub fn new(a: DVec2, b: DVec2) -> Self {
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    /// Whether `point` is inside the rectangle or on its edge.
    pub fn contains(&self, point: DVec2) -> bool {
        point.x >= self.min.x && point.x <= self.max.x && point.y >= self.min.y && point.y <= self.max.y
    }

    /// The part of the line `point + t * along` with `t` in `range` that is inside the rectangle,
    /// as its range of `t`; `None` when it does not meet it. An infinite range takes the whole
    /// line.
    pub fn clip(&self, point: DVec2, along: DVec2, range: (f64, f64)) -> Option<(f64, f64)> {
        let (mut low, mut high) = range;
        for (start, step, min, max) in [
            (point.x, along.x, self.min.x, self.max.x),
            (point.y, along.y, self.min.y, self.max.y),
        ] {
            if step == 0.0 {
                if start < min || start > max {
                    return None;
                }
                continue;
            }
            let (a, b) = ((min - start) / step, (max - start) / step);
            low = low.max(a.min(b));
            high = high.min(a.max(b));
            if low > high {
                return None;
            }
        }
        Some((low, high))
    }

    /// Whether the edge meets the rectangle, over its whole extent.
    pub fn meets(&self, edge: &Edge) -> bool {
        self.clip(edge.from, edge.to - edge.from, edge.extent.range()).is_some()
    }

    /// Whether the polyline through `points` (closed back to its first point with `closed`)
    /// meets the rectangle.
    pub fn meets_path(&self, points: &[DVec2], closed: bool) -> bool {
        let closing = closed.then(|| (points.last(), points.first()));
        points.iter().any(|point| self.contains(*point))
            || points
                .windows(2)
                .map(|pair| (Some(&pair[0]), Some(&pair[1])))
                .chain(closing)
                .any(|pair| match pair {
                    (Some(a), Some(b)) => self.clip(*a, *b - *a, (0.0, 1.0)).is_some(),
                    _ => false,
                })
    }

    /// Whether a circle meets the rectangle: its nearest point to the centre is within the radius.
    fn meets_circle(&self, centre: DVec2, radius: f64) -> bool {
        centre.distance(centre.clamp(self.min, self.max)) <= radius
    }
}

/// Whether the entity is ours: it carries XData of an application named `TYREX_...`.
pub fn is_ours(common: &EntityCommon) -> bool {
    common.extended_data.records().iter().any(|record| {
        record
            .application_name
            .get(..OURS_PREFIX.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(OURS_PREFIX))
    })
}

/// What the drawing holds on `layers` (not case sensitive) in model space, and with `nested` in
/// the blocks its references show, at every level. With a `window`, only what meets it: an edge
/// that crosses it, a path or a fill that crosses it, a circle that reaches into it, a text, a
/// dimension's text or a reference placed in it. A block reference is read for its attributes
/// either way; its block's contents only when `nested`, each where it is placed, whether or not
/// the reference's own point is in the window.
pub fn walk(doc: &CadDocument, layers: &[String], window: Option<&Window>, nested: bool) -> Found {
    Walker::new(doc, layers, false, window, nested).run()
}

/// The same walk on every layer (schedules, legends).
pub fn walk_all(doc: &CadDocument, window: Option<&Window>, nested: bool) -> Found {
    Walker::new(doc, &[], true, window, nested).run()
}

/// One model-space TEXT or MTEXT read as the walk reads it (its font, what it reads as, its
/// centre); `None` for anything else, for one of ours and for a text with nothing in it.
pub fn found_text(doc: &CadDocument, handle: Handle) -> Option<FoundText> {
    let entity = doc.get_entity(handle)?;
    if !matches!(entity, EntityType::Text(_) | EntityType::MText(_)) {
        return None;
    }
    let model = doc.block_records.get("*Model_Space")?;
    if !model.entity_handles.contains(&handle) {
        return None;
    }
    let mut walker = Walker::new(doc, &[], true, None, false);
    walker.entity(entity, top_source(handle));
    walker.found.texts.pop()
}

/// Whether the texts of a style with the font file `font_file` are shown as written because the
/// font is not known: an SHX font (a font file with no extension is one) that is neither a
/// keyboard-mapped Arabic font nor in the bundled library, nor one of the built-in stroke fonts.
/// A style that names no font file is not one.
pub fn unknown_font(font_file: &str) -> bool {
    let bare = font_file.rsplit(['/', '\\']).next().unwrap_or(font_file).trim().to_lowercase();
    if bare.is_empty() {
        return false;
    }
    let stem = match bare.rsplit_once('.') {
        Some((stem, "shx")) => stem,
        Some(_) => return false,
        None => bare.as_str(),
    };
    if plan_text::KEYBOARD_FONTS.contains(&stem) {
        return false;
    }
    crate::io::font_repo::bundled_font_key(&format!("{stem}.shx")).is_none()
        && !crate::scene::text::lff::is_builtin(stem)
}

struct Walker<'a> {
    doc: &'a CadDocument,
    layers: &'a [String],
    /// Every layer is wanted, whatever `layers` holds.
    every_layer: bool,
    window: Option<&'a Window>,
    nested: bool,
    found: Found,
    /// The blocks being opened, outermost first: a block that holds a reference to itself is
    /// not opened again.
    open: Vec<String>,
    /// The number of each chain in `found.chains`.
    chain_numbers: HashMap<Vec<Handle>, u32>,
    /// How many times each leaf of a chain was met: the cells of a MINSERT meet it again.
    copies: HashMap<(u32, Handle), u32>,
    /// The scale of the reference whose block is being read (an exploded inner reference
    /// already carries the scale of the ones above it); 1 in model space.
    scale: f64,
    /// The x and y scales of the first reference of the chain being read that is scaled
    /// differently across and up; `None` while every one is uniform.
    skew: Option<(f64, f64)>,
    /// The leaves met under the model-space reference being read.
    leaves: u32,
    /// Whether that reference gave an item.
    gave: bool,
}

/// One vertex of a polyline in its own plane: x, y and the bulge of the segment that starts at it.
type PlaneVertex = (f64, f64, f64);

/// A text as an entity places it, before it is cleaned and kept.
struct Written {
    kind: TextKind,
    value: String,
    at: DVec2,
    height: f64,
    rotation: f64,
    centre: DVec2,
    style: String,
}

/// The font of a text and what it reads as through it.
struct Lettering {
    font: String,
    style: String,
    decoded: Option<String>,
    unmapped: Vec<char>,
}

impl<'a> Walker<'a> {
    fn new(
        doc: &'a CadDocument,
        layers: &'a [String],
        every_layer: bool,
        window: Option<&'a Window>,
        nested: bool,
    ) -> Self {
        Self {
            doc,
            layers,
            every_layer,
            window,
            nested,
            found: Found::default(),
            open: Vec::new(),
            chain_numbers: HashMap::new(),
            copies: HashMap::new(),
            scale: 1.0,
            skew: None,
            leaves: 0,
            gave: false,
        }
    }

    /// Every model-space entity in drawing order, and the references that gave an item.
    fn run(mut self) -> Found {
        let doc = self.doc;
        for entity in doc.model_space_entities() {
            let handle = entity.common().handle;
            self.leaves = 0;
            self.gave = false;
            self.scale = 1.0;
            self.skew = None;
            self.entity(entity, top_source(handle));
            if let EntityType::Insert(insert) = entity {
                if self.gave && !is_ours(&insert.common) {
                    self.found.references.push(FoundReference {
                        handle,
                        layer: insert.common.layer.clone(),
                        block_name: insert.block_name.clone(),
                        leaves: self.leaves,
                    });
                }
            }
        }
        self.found
    }
}

impl Walker<'_> {
    fn wanted(&self, layer: &str) -> bool {
        self.every_layer || self.layers.iter().any(|name| name.eq_ignore_ascii_case(layer))
    }

    fn inside(&self, point: DVec2) -> bool {
        self.window.map_or(true, |window| window.contains(point))
    }

    /// Marks the model-space reference being read as having given an item.
    fn gave(&mut self, source: Source) {
        if source.chain != 0 {
            self.gave = true;
        }
    }

    /// The number of a chain of references, added to `found.chains` when new.
    fn chain_number(&mut self, chain: Vec<Handle>) -> u32 {
        if let Some(&number) = self.chain_numbers.get(&chain) {
            return number;
        }
        self.found.chains.push(chain.clone());
        let number = self.found.chains.len() as u32;
        self.chain_numbers.insert(chain, number);
        number
    }

    /// The source of the entity `leaf` met under `parent`'s chain, counting the copies.
    fn source_of(&mut self, parent: Source, leaf: Handle) -> Source {
        let met = self.copies.entry((parent.chain, leaf)).or_insert(0);
        let nth = *met;
        *met += 1;
        Source {
            handle: parent.handle,
            in_block: parent.in_block,
            leaf,
            chain: parent.chain,
            nth,
        }
    }

    /// The font of `style` and what `value` reads as through it.
    fn lettering(&self, value: &str, style: &str) -> Lettering {
        let font = font_of(self.doc, style);
        let (decoded, unmapped) = match plan_text::decode_keyboard_font(&font, value) {
            Some(decoded) => (Some(decoded.text), decoded.unmapped),
            None => (None, Vec::new()),
        };
        Lettering {
            font,
            style: style.to_owned(),
            decoded,
            unmapped,
        }
    }

    fn entity(&mut self, entity: &EntityType, parent: Source) {
        let common = entity.common();
        if is_ours(common) {
            return;
        }
        let source = self.source_of(parent, common.handle);
        if parent.in_block && !matches!(entity, EntityType::Insert(_) | EntityType::AttributeDefinition(_)) {
            // Counted on any layer, before the layer is asked: the reference is whole only when
            // every one of them is read.
            self.leaves += 1;
        }
        if let EntityType::Insert(insert) = entity {
            self.insert(insert, source);
            return;
        }
        if !self.wanted(&common.layer) {
            return;
        }
        match entity {
            EntityType::Line(line) => self.edge(
                source,
                &common.layer,
                DVec2::new(line.start.x, line.start.y),
                DVec2::new(line.end.x, line.end.y),
                Extent::Segment,
                None,
            ),
            EntityType::LwPolyline(poly) => {
                let vertices: Vec<PlaneVertex> = poly
                    .vertices
                    .iter()
                    .map(|vertex| (vertex.location.x, vertex.location.y, vertex.bulge))
                    .collect();
                self.polyline(source, &common.layer, poly.normal, poly.elevation, &vertices, poly.is_closed);
            }
            EntityType::Polyline2D(poly) => {
                // A curve- or spline-fit polyline draws its fitted vertices, not its frame.
                let drawn = crate::entities::polyline::drawn_vertices2d(poly);
                let vertices: Vec<PlaneVertex> = drawn
                    .as_deref()
                    .unwrap_or(&poly.vertices)
                    .iter()
                    .map(|vertex| (vertex.location.x, vertex.location.y, vertex.bulge))
                    .collect();
                self.polyline(source, &common.layer, poly.normal, poly.elevation, &vertices, poly.is_closed());
            }
            EntityType::Ray(ray) => {
                let point = DVec2::new(ray.base_point.x, ray.base_point.y);
                self.edge(
                    source,
                    &common.layer,
                    point,
                    point + DVec2::new(ray.direction.x, ray.direction.y),
                    Extent::Ray,
                    None,
                );
            }
            EntityType::XLine(xline) => {
                let point = DVec2::new(xline.base_point.x, xline.base_point.y);
                self.edge(
                    source,
                    &common.layer,
                    point,
                    point + DVec2::new(xline.direction.x, xline.direction.y),
                    Extent::Line,
                    None,
                );
            }
            EntityType::Text(text) => {
                let written = self.placed_text(text);
                self.text(source, &common.layer, written);
            }
            EntityType::MText(mtext) => {
                let written = self.placed_mtext(mtext);
                self.text(source, &common.layer, written);
            }
            EntityType::Circle(circle) => {
                self.circle(source, &common.layer, world(circle.normal, circle.center), circle.radius)
            }
            EntityType::Ellipse(ellipse) => {
                let mut sweep = ellipse.end_parameter - ellipse.start_parameter;
                if sweep <= 0.0 {
                    sweep += std::f64::consts::TAU;
                }
                let round = (ellipse.minor_axis_ratio - 1.0).abs() <= ROUND_RATIO_TOLERANCE;
                let full = (sweep - std::f64::consts::TAU).abs() <= FULL_TURN_TOLERANCE;
                if round && full {
                    let radius = ellipse.major_axis.length();
                    self.circle(
                        source,
                        &common.layer,
                        DVec2::new(ellipse.center.x, ellipse.center.y),
                        radius,
                    );
                } else if !full {
                    // An ARC in a block scaled differently across and up comes out of the
                    // explosion as a part of an ellipse: its ends still stop a face.
                    let minor = ellipse.normal.cross(&ellipse.major_axis) * ellipse.minor_axis_ratio;
                    let at = |parameter: f64| {
                        let point = ellipse.center + ellipse.major_axis * parameter.cos() + minor * parameter.sin();
                        DVec2::new(point.x, point.y)
                    };
                    let start = ellipse.start_parameter;
                    self.arc(
                        source,
                        &common.layer,
                        at(start),
                        at(start + sweep),
                        at(start + sweep * 0.5),
                    );
                }
            }
            EntityType::Arc(arc) => {
                let mut sweep = arc.end_angle - arc.start_angle;
                if sweep <= 0.0 {
                    sweep += std::f64::consts::TAU;
                }
                let centre = arc.center;
                let at = |angle: f64| {
                    world(
                        arc.normal,
                        Vector3::new(
                            centre.x + arc.radius * angle.cos(),
                            centre.y + arc.radius * angle.sin(),
                            centre.z,
                        ),
                    )
                };
                let start = arc.start_angle;
                self.arc(source, &common.layer, at(start), at(start + sweep), at(start + sweep * 0.5));
            }
            EntityType::MLine(mline) => self.mline(mline, source, &common.layer),
            EntityType::Hatch(hatch) => {
                let loops: Vec<Vec<DVec2>> = hatch
                    .paths
                    .iter()
                    .filter(|path| !boxes_text(path))
                    .filter_map(|path| hatch_loop(hatch, path))
                    .collect();
                let pattern = if hatch.is_solid {
                    "SOLID".to_owned()
                } else {
                    hatch.pattern.name.to_uppercase()
                };
                self.fill(source, &common.layer, pattern, loops);
            }
            EntityType::Solid(solid) => {
                let corner = |point: Vector3| world(solid.normal, point);
                let (first, second, third, fourth) = (
                    corner(solid.first_corner),
                    corner(solid.second_corner),
                    corner(solid.third_corner),
                    corner(solid.fourth_corner),
                );
                // A SOLID is drawn first, second, fourth, third; a triangle repeats its third.
                let mut outline = vec![first, second, fourth];
                if third.distance(fourth) > MIN_EDGE_LENGTH {
                    outline.push(third);
                }
                if outline.iter().all(|point| point.is_finite()) {
                    self.fill(source, &common.layer, "SOLID".to_owned(), vec![outline]);
                }
            }
            EntityType::Dimension(dimension @ (Dimension::Linear(_) | Dimension::Aligned(_))) => {
                self.dimension(dimension, source, &common.layer);
            }
            _ => {}
        }
    }

    /// A TEXT as placed: by its alignment point, centred on its measured box.
    fn placed_text(&self, text: &Text) -> Written {
        let fitted = matches!(
            text.horizontal_alignment,
            TextHorizontalAlignment::Aligned | TextHorizontalAlignment::Fit
        );
        let default = text.horizontal_alignment == TextHorizontalAlignment::Left
            && text.vertical_alignment == TextVerticalAlignment::Baseline;
        let at = match text.alignment_point {
            Some(second) if fitted => (text.insertion_point + second) * 0.5,
            Some(second) if !default => second,
            _ => text.insertion_point,
        };
        let at = world(text.normal, at);
        let value = decode_dxf_escapes(&text.value);
        let centre = crate::entities::text::text_island_box(text, self.doc, 1.0)
            .map(box_centre)
            .unwrap_or_else(|| {
                let anchor = text_anchor(text.horizontal_alignment, text.vertical_alignment);
                let width = text_width(&value, text.height, text.width_factor);
                fallback_centre(at, text.height, text.rotation, width, anchor)
            });
        Written {
            kind: TextKind::Text,
            value,
            at,
            height: text.height,
            rotation: text.rotation,
            centre,
            style: text.style.clone(),
        }
    }

    /// An MTEXT as placed: by its attachment point, centred on its measured box.
    fn placed_mtext(&self, mtext: &MText) -> Written {
        let at = DVec2::new(mtext.insertion_point.x, mtext.insertion_point.y);
        let value = plain_mtext(&mtext.value);
        let centre = crate::entities::mtext::mtext_island_box(mtext, self.doc)
            .map(box_centre)
            .unwrap_or_else(|| {
                let lines: Vec<&str> = value.lines().collect();
                let longest = lines.iter().map(|line| line.trim().chars().count()).max().unwrap_or(0);
                let rows = lines.len().max(1) as f64;
                let height = mtext.height * (1.0 + (rows - 1.0) * MTEXT_LINE_PITCH);
                let width = longest as f64 * mtext.height;
                fallback_centre(at, height, mtext.rotation, width, mtext_anchor(mtext.attachment_point))
            });
        Written {
            kind: TextKind::MText,
            value,
            at,
            height: mtext.height,
            rotation: mtext.rotation,
            centre,
            style: mtext.style.clone(),
        }
    }

    /// A LWPOLYLINE or a 2D POLYLINE: its vertices (in its own plane, set by `normal`, at
    /// `elevation`) taken to World, recorded as one drawn path, each straight segment an edge of
    /// that path and each arc segment an arc.
    fn polyline(
        &mut self,
        source: Source,
        layer: &str,
        normal: Vector3,
        elevation: f64,
        vertices: &[PlaneVertex],
        flagged: bool,
    ) {
        let on_plan = |point: DVec2| world(normal, Vector3::new(point.x, point.y, elevation));
        let plane: Vec<DVec2> = vertices.iter().map(|&(x, y, _)| DVec2::new(x, y)).collect();
        let points: Vec<DVec2> = plane.iter().copied().map(on_plan).collect();
        if points.is_empty() || !points.iter().all(|point| point.is_finite()) {
            return;
        }
        let count = points.len();
        let returns = count > 2 && points[0].distance(points[count - 1]) <= MIN_EDGE_LENGTH;
        let segments = if flagged { count } else { count - 1 };
        let mut outline = Vec::with_capacity(count * 2);
        let mut arcs = Vec::new();
        for index in 0..count {
            outline.push(points[index]);
            let bulge = vertices[index].2;
            if index < segments && bulge.abs() > STRAIGHT_BULGE {
                // The bulge turns in the polyline's own plane, so the arc is found there.
                let middle = on_plan(arc_middle(plane[index], plane[(index + 1) % count], bulge));
                outline.push(middle);
                arcs.push(FoundArc {
                    source,
                    from: points[index],
                    to: points[(index + 1) % count],
                    middle,
                });
            }
        }
        let closed = (flagged || returns) && outline.len() >= 3;
        if !self.window.map_or(true, |window| window.meets_path(&outline, closed)) {
            return;
        }
        self.gave(source);
        let path = self.found.paths.len();
        self.found.paths.push(DrawnPath {
            source,
            layer: layer.to_owned(),
            points: outline,
            closed,
        });
        // Its arc segments give no edge; each is kept as an arc, so a face that ends on it ends.
        self.found.arcs.extend(arcs.into_iter().map(|arc| (layer.to_owned(), arc)));
        for index in 0..segments {
            if vertices[index].2.abs() <= STRAIGHT_BULGE {
                self.edge(
                    source,
                    layer,
                    points[index],
                    points[(index + 1) % count],
                    Extent::Segment,
                    Some(path),
                );
            }
        }
    }

    fn edge(&mut self, source: Source, layer: &str, from: DVec2, to: DVec2, extent: Extent, path: Option<usize>) {
        let along = to - from;
        if !(along.length() > MIN_EDGE_LENGTH && along.is_finite()) {
            return;
        }
        let edge = Edge {
            source,
            layer: layer.to_owned(),
            from,
            to,
            extent,
            path,
        };
        if self.window.map_or(true, |window| window.meets(&edge)) {
            self.gave(source);
            self.found.edges.push(edge);
        }
    }

    fn text(&mut self, source: Source, layer: &str, written: Written) {
        let value = written.value.trim();
        if value.is_empty() || !written.at.is_finite() || !self.inside(written.at) {
            return;
        }
        let lettering = self.lettering(value, &written.style);
        let centre = if written.centre.is_finite() {
            written.centre
        } else {
            written.at
        };
        self.gave(source);
        self.found.texts.push(FoundText {
            source,
            layer: layer.to_owned(),
            kind: written.kind,
            value: value.to_owned(),
            at: written.at,
            height: written.height,
            rotation: written.rotation,
            centre,
            font: lettering.font,
            style: lettering.style,
            decoded: lettering.decoded,
            unmapped: lettering.unmapped,
        });
    }

    fn circle(&mut self, source: Source, layer: &str, centre: DVec2, radius: f64) {
        if !(radius > 0.0 && radius.is_finite() && centre.is_finite()) {
            return;
        }
        if self.window.map_or(true, |window| window.meets_circle(centre, radius)) {
            self.gave(source);
            self.found.circles.push(FoundCircle {
                source,
                layer: layer.to_owned(),
                centre,
                radius,
            });
        }
    }

    /// An arc that meets the window. It is never imported, so the reference it is in does not
    /// count it as given.
    fn arc(&mut self, source: Source, layer: &str, from: DVec2, to: DVec2, middle: DVec2) {
        if !(from.is_finite() && to.is_finite() && middle.is_finite()) {
            return;
        }
        if self.window.map_or(true, |window| window.meets_path(&[from, middle, to], false)) {
            self.found.arcs.push((layer.to_owned(), FoundArc { source, from, to, middle }));
        }
    }

    /// A multiline: its faces, each a drawn piece of an element at its offset times the scale
    /// of the references it is in; or, with no face, why they cannot be read (the first that
    /// holds of: not flat in the plan, in a block scaled differently across and up, no offsets
    /// and no style to give them). With a window, the faces that meet it, and the multiline only
    /// when one does (an unread one when its vertex line meets it).
    fn mline(&mut self, mline: &MLine, source: Source, layer: &str) {
        let vertices: Vec<DVec2> = mline
            .vertices
            .iter()
            .map(|vertex| DVec2::new(vertex.position.x, vertex.position.y))
            .collect();
        let closed = mline.is_closed();
        // A component of a unit vector: a mirror turns the normal over, it does not tilt it.
        let normal = mline.normal * (1.0 / mline.normal.length());
        let tilted = !(normal.x.is_finite() && normal.y.is_finite() && normal.z.is_finite())
            || normal.x.abs() > 1e-9
            || normal.y.abs() > 1e-9;
        let needs = mline.vertices.iter().any(|vertex| {
            vertex.segments.is_empty() || vertex.segments.iter().any(|segment| segment.parameters.is_empty())
        });
        let (faces, unread) = if tilted {
            (Vec::new(), Some(MLineUnread::Tilted))
        } else if let Some((sx, sy)) = self.skew {
            (Vec::new(), Some(MLineUnread::Skewed { sx, sy }))
        } else if needs {
            match crate::entities::mline::resolved_mline_style(mline, self.doc) {
                Some(style) => {
                    // The sync writes the offsets into its argument: only a copy is given.
                    let mut work = mline.clone();
                    crate::modules::draw::draw::mline::sync_mline_element_parameters(&mut work, style);
                    (crate::entities::mline::mline_faces(&work, self.scale), None)
                }
                None => (Vec::new(), Some(MLineUnread::NoStyle)),
            }
        } else {
            (crate::entities::mline::mline_faces(mline, self.scale), None)
        };
        let (faces, keep) = match (self.window, unread) {
            (None, _) => (faces, true),
            (Some(window), Some(_)) => (faces, window.meets_path(&vertices, closed)),
            (Some(window), None) => {
                let faces: Vec<MLineFace> = faces
                    .into_iter()
                    .filter(|face| window.meets_path(&[face.from, face.to], false))
                    .collect();
                let keep = !faces.is_empty();
                (faces, keep)
            }
        };
        if !keep {
            return;
        }
        self.gave(source);
        self.found.mlines.push(FoundMLine {
            source,
            layer: layer.to_owned(),
            vertices,
            closed,
            faces,
            unread,
        });
    }

    /// A fill whose loops meet the window: one loop meeting it is enough.
    fn fill(&mut self, source: Source, layer: &str, pattern: String, loops: Vec<Vec<DVec2>>) {
        if loops.is_empty() {
            return;
        }
        if !self
            .window
            .map_or(true, |window| loops.iter().any(|points| window.meets_path(points, true)))
        {
            return;
        }
        self.gave(source);
        self.found.fills.push(FoundFill {
            source,
            layer: layer.to_owned(),
            pattern,
            loops,
        });
    }

    /// A linear or aligned dimension whose text is in the window. The text it shows is read
    /// from its own entity in the block: a scaled reference draws the dimension larger, it does
    /// not change the number written on it; the length it measures is read where it is placed.
    fn dimension(&mut self, dimension: &Dimension, source: Source, layer: &str) {
        let base = dimension.base();
        let at = DVec2::new(base.text_middle_point.x, base.text_middle_point.y);
        if !at.is_finite() || !self.inside(at) {
            return;
        }
        let style = self
            .doc
            .dim_styles
            .get(&base.style_name)
            .or_else(|| self.doc.dim_styles.get("Standard"));
        let own = match self.doc.get_entity(source.leaf) {
            Some(EntityType::Dimension(own)) if source.in_block => own,
            _ => dimension,
        };
        let shown = crate::entities::dimension::dimension_text_value(own, style)
            .map(|text| plain_mtext(&text).trim().to_owned())
            .filter(|text| !text.is_empty());
        let (measured, line) = match dimension {
            Dimension::Linear(linear) => (linear.measurement(), linear.rotation),
            Dimension::Aligned(aligned) => (
                aligned.measurement(),
                (aligned.second_point.y - aligned.first_point.y).atan2(aligned.second_point.x - aligned.first_point.x),
            ),
            _ => return,
        };
        let overall = style.map_or(1.0, |style| if style.dimscale > 0.0 { style.dimscale } else { 1.0 });
        let height = style.map_or(0.0, |style| style.dimtxt) * overall * self.scale;
        self.gave(source);
        self.found.dimensions.push(FoundDimension {
            source,
            layer: layer.to_owned(),
            shown,
            measured,
            at,
            height,
            rotation: base.text_rotation,
            line,
        });
    }

    /// A block reference: its attributes (each on its own layer, a layer-0 attribute on the
    /// reference's), the reference itself when its layer is wanted, then with `nested` the
    /// contents of its block, placed as drawn, each item keeping the model-space handle.
    fn insert(&mut self, insert: &Insert, source: Source) {
        let layer = insert.common.layer.clone();
        let mut chain = self.found.path(&source).to_vec();
        chain.push(source.leaf);
        let chain = self.chain_number(chain);
        let mut attributes = Vec::new();
        for attribute in &insert.attributes {
            if attribute.flags.invisible || is_ours(&attribute.common) {
                continue;
            }
            self.leaves += 1;
            let Some((value, at)) = attribute_text(attribute) else {
                continue;
            };
            let own = if attribute.common.layer == "0" {
                layer.as_str()
            } else {
                attribute.common.layer.as_str()
            };
            let parent = Source {
                handle: source.handle,
                in_block: source.in_block,
                leaf: source.leaf,
                chain,
                nth: 0,
            };
            let attribute_source = self.source_of(parent, attribute.common.handle);
            let centre = attribute_centre(attribute, &value, at);
            if self.wanted(own) {
                self.text(
                    attribute_source,
                    own,
                    Written {
                        kind: TextKind::Attribute,
                        value: value.clone(),
                        at,
                        height: attribute.height,
                        rotation: attribute.rotation,
                        centre,
                        style: attribute.text_style.clone(),
                    },
                );
            }
            let lettering = self.lettering(&value, &attribute.text_style);
            attributes.push(FoundAttribute {
                tag: attribute.tag.clone(),
                value,
                at,
                height: attribute.height,
                centre,
                font: lettering.font,
                style: lettering.style,
                decoded: lettering.decoded,
                unmapped: lettering.unmapped,
            });
        }
        let at = world(insert.normal, insert.insert_point);
        if self.wanted(&layer) && at.is_finite() && self.inside(at) {
            self.gave(source);
            self.found.inserts.push(FoundInsert {
                source,
                layer: layer.clone(),
                block_name: insert.block_name.clone(),
                at,
                rotation: insert.rotation,
                attributes,
            });
        }
        if !self.nested || self.open.iter().any(|name| name.eq_ignore_ascii_case(&insert.block_name)) {
            return;
        }
        let inner = Source {
            handle: source.handle,
            in_block: true,
            leaf: source.leaf,
            chain,
            nth: 0,
        };
        let outer_scale = self.scale;
        let outer_skew = self.skew;
        self.scale = insert.x_scale().abs();
        let (sx, sy) = (insert.x_scale(), insert.y_scale());
        // A ratio of the two scales: a uniform reference, mirrored or not, keeps them equal.
        if self.skew.is_none() && (sx.abs() - sy.abs()).abs() > 1e-9 * sx.abs().max(sy.abs()) {
            self.skew = Some((sx, sy));
        }
        self.open.push(insert.block_name.clone());
        for entity in crate::scene::render_graph::explode_placed(self.doc, insert) {
            self.entity(&entity, inner);
        }
        self.open.pop();
        self.scale = outer_scale;
        self.skew = outer_skew;
    }
}

/// The lower-case stem of the font file of the style `style` (an empty name is the Standard
/// style); empty when the drawing has no such style or it names no file.
fn font_of(doc: &CadDocument, style: &str) -> String {
    let name = if style.trim().is_empty() { "Standard" } else { style };
    let Some(style) = doc.text_styles.get(name) else {
        return String::new();
    };
    let file = style.font_file.as_str();
    let bare = file.rsplit(['/', '\\']).next().unwrap_or(file).trim();
    let stem = match bare.rsplit_once('.') {
        Some((stem, _)) if !stem.is_empty() => stem,
        _ => bare,
    };
    stem.to_lowercase()
}

/// The middle of a measured text box.
fn box_centre(corners: [[f64; 2]; 4]) -> DVec2 {
    corners
        .iter()
        .fold(DVec2::ZERO, |sum, [x, y]| sum + DVec2::new(*x, *y))
        * 0.25
}

/// How wide a single line of `value` is taken to be when its box cannot be measured: one text
/// height per character, times the width factor.
fn text_width(value: &str, height: f64, width_factor: f64) -> f64 {
    let factor = if width_factor.is_finite() && width_factor != 0.0 {
        width_factor.abs()
    } else {
        1.0
    };
    value.trim().chars().count() as f64 * height * factor
}

/// The middle of a text that could not be measured, from the point it is placed by: `anchor`
/// says where that point is on the text, along it (0 its start, 1 its end) and across it (0 its
/// baseline, 1 its top).
fn fallback_centre(at: DVec2, height: f64, rotation: f64, width: f64, anchor: (f64, f64)) -> DVec2 {
    let along = DVec2::from_angle(rotation);
    let (column, row) = anchor;
    at + along * (width * (0.5 - column)) + along.perp() * (height * (0.5 - row))
}

/// Where a TEXT's placing point is on it (see [`fallback_centre`]).
fn text_anchor(horizontal: TextHorizontalAlignment, vertical: TextVerticalAlignment) -> (f64, f64) {
    let column = match horizontal {
        TextHorizontalAlignment::Left => 0.0,
        TextHorizontalAlignment::Right => 1.0,
        _ => 0.5,
    };
    let row = match horizontal {
        TextHorizontalAlignment::Middle => 0.5,
        TextHorizontalAlignment::Aligned | TextHorizontalAlignment::Fit => 0.0,
        _ => match vertical {
            TextVerticalAlignment::Middle => 0.5,
            TextVerticalAlignment::Top => 1.0,
            _ => 0.0,
        },
    };
    (column, row)
}

/// Where an attribute's placing point is on it (see [`fallback_centre`]).
fn attribute_anchor(horizontal: HorizontalAlignment, vertical: VerticalAlignment) -> (f64, f64) {
    let column = match horizontal {
        HorizontalAlignment::Left => 0.0,
        HorizontalAlignment::Right => 1.0,
        _ => 0.5,
    };
    let row = match horizontal {
        HorizontalAlignment::Middle => 0.5,
        HorizontalAlignment::Aligned | HorizontalAlignment::Fit => 0.0,
        _ => match vertical {
            VerticalAlignment::Middle => 0.5,
            VerticalAlignment::Top => 1.0,
            _ => 0.0,
        },
    };
    (column, row)
}

/// Where an MTEXT's attachment point is on it (see [`fallback_centre`]).
fn mtext_anchor(attachment: AttachmentPoint) -> (f64, f64) {
    let index = (attachment as i32 - 1).clamp(0, 8);
    let column = f64::from(index % 3) * 0.5;
    let row = 1.0 - f64::from(index / 3) * 0.5;
    (column, row)
}

/// The middle of an attribute: from its placing point `at`, its alignment, height and
/// characters.
fn attribute_centre(attribute: &AttributeEntity, value: &str, at: DVec2) -> DVec2 {
    let anchor = attribute_anchor(attribute.horizontal_alignment, attribute.vertical_alignment);
    let width = text_width(value, attribute.height, attribute.width_factor);
    fallback_centre(at, attribute.height, attribute.rotation, width, anchor)
}

/// Whether a hatch boundary path is the box the hatch leaves around a text inside it.
fn boxes_text(path: &BoundaryPath) -> bool {
    path.flags.is_textbox() || path.flags.bits() & BoundaryPathFlags::TEXT_ISLAND.bits() != 0
}

/// The points of one hatch boundary path, in World, with no repeated point and no closing
/// duplicate: a polyline edge gives its vertices and the middle of each arc segment, a line edge
/// its start, an arc its start, middle and end in the direction it runs, a spline its control
/// points. `None` for a path of fewer than two points.
fn hatch_loop(hatch: &Hatch, path: &BoundaryPath) -> Option<Vec<DVec2>> {
    let mut plane: Vec<DVec2> = Vec::new();
    for edge in &path.edges {
        match edge {
            BoundaryEdge::Polyline(poly) => {
                let count = poly.vertices.len();
                for (index, vertex) in poly.vertices.iter().enumerate() {
                    let here = DVec2::new(vertex.x, vertex.y);
                    plane.push(here);
                    let closes = index + 1 < count || poly.is_closed;
                    if count > 1 && closes && vertex.z.abs() > STRAIGHT_BULGE {
                        let next = &poly.vertices[(index + 1) % count];
                        plane.push(arc_middle(here, DVec2::new(next.x, next.y), vertex.z));
                    }
                }
            }
            BoundaryEdge::Line(line) => plane.push(DVec2::new(line.start.x, line.start.y)),
            BoundaryEdge::CircularArc(arc) => {
                let centre = DVec2::new(arc.center.x, arc.center.y);
                let (start, end) = arc_run(arc.start_angle, arc.end_angle, arc.counter_clockwise);
                let at = |angle: f64| centre + DVec2::from_angle(angle) * arc.radius;
                plane.extend([at(start), at((start + end) * 0.5), at(end)]);
            }
            BoundaryEdge::EllipticArc(arc) => {
                let centre = DVec2::new(arc.center.x, arc.center.y);
                let major = DVec2::new(arc.major_axis_endpoint.x, arc.major_axis_endpoint.y);
                let minor = major.perp() * arc.minor_axis_ratio;
                let (start, end) = arc_run(arc.start_angle, arc.end_angle, arc.counter_clockwise);
                let at = |parameter: f64| centre + major * parameter.cos() + minor * parameter.sin();
                plane.extend([at(start), at((start + end) * 0.5), at(end)]);
            }
            BoundaryEdge::Spline(spline) => {
                plane.extend(spline.control_points.iter().map(|point| DVec2::new(point.x, point.y)));
            }
        }
    }
    let mut points: Vec<DVec2> = Vec::with_capacity(plane.len());
    for point in plane {
        let point = world(hatch.normal, Vector3::new(point.x, point.y, hatch.elevation));
        if points.last().map_or(true, |last: &DVec2| last.distance(point) > MIN_EDGE_LENGTH) {
            points.push(point);
        }
    }
    while points.len() > 1 && points[0].distance(points[points.len() - 1]) <= MIN_EDGE_LENGTH {
        points.pop();
    }
    (points.len() >= 2 && points.iter().all(|point| point.is_finite())).then_some(points)
}

/// The angles a hatch arc edge runs between, in the direction it runs. A clockwise edge keeps
/// its angles mirrored, as the hatch boundary stores it: it runs from minus its start angle to
/// minus its end angle.
fn arc_run(start: f64, end: f64, counter_clockwise: bool) -> (f64, f64) {
    use std::f64::consts::TAU;
    if counter_clockwise {
        let end = if end <= start { end + TAU } else { end };
        (start, end)
    } else {
        let (start, end) = (-start, -end);
        let end = if end >= start { end - TAU } else { end };
        (start, end)
    }
}

/// The middle of the arc of bulge `bulge` from `a` to `b` (the bulge is the tangent of a quarter
/// of the arc's angle, positive counter-clockwise): its sagitta off the chord's middle, to the right
/// of `a`-to-`b` for a positive bulge.
fn arc_middle(a: DVec2, b: DVec2, bulge: f64) -> DVec2 {
    let chord = b - a;
    (a + b) * 0.5 - chord.perp() * (bulge * 0.5)
}

/// The plain value of an attribute and the point it is placed by (see [`FoundText::at`]);
/// `None` when it is empty.
fn attribute_text(attribute: &AttributeEntity) -> Option<(String, DVec2)> {
    let value = match &attribute.embedded_mtext {
        Some(mtext) if attribute.is_multiline => plain_mtext(&mtext.value),
        _ => decode_dxf_escapes(&attribute.value),
    };
    let value = value.trim();
    if value.is_empty() {
        return None;
    }
    let fitted = matches!(
        attribute.horizontal_alignment,
        HorizontalAlignment::Aligned | HorizontalAlignment::Fit
    );
    let default = attribute.horizontal_alignment == HorizontalAlignment::Left
        && attribute.vertical_alignment == VerticalAlignment::Baseline;
    let at = if fitted {
        (attribute.insertion_point + attribute.alignment_point) * 0.5
    } else if default {
        attribute.insertion_point
    } else {
        attribute.alignment_point
    };
    let at = world(attribute.normal, at);
    at.is_finite().then(|| (value.to_owned(), at))
}

/// A point of an entity's own plane (its OCS, set by its `normal`) on the plan.
fn world(normal: Vector3, point: Vector3) -> DVec2 {
    let point = Matrix3::arbitrary_axis(normal) * point;
    DVec2::new(point.x, point.y)
}

// ---------------------------------------------------------------------------------------------
// The drawing unit, proven from the drawing.
// ---------------------------------------------------------------------------------------------

/// The range of a plausible smaller column side, in centimetres.
pub const COLUMN_SIDE_CM: std::ops::Range<f64> = 10.0..200.0;

/// The `$INSUNITS` codes of millimetres, centimetres and metres.
pub const METRIC_UNITS: [i16; 3] = [4, 5, 6];

/// What a piece of unit evidence is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvidenceKind {
    /// A dimension: the text it shows over the length it measures.
    Dimension,
    /// A label: one side of the section it writes over the same side of the outline it names.
    Label,
}

/// One length the drawing both writes and measures.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitEvidence {
    pub kind: EvidenceKind,
    /// The number written: a dimension's shown text, one side of a label's section.
    pub written: f64,
    /// The unit word written with it, if any.
    pub word: Option<LabelUnit>,
    /// The same length measured in the drawing, drawing units.
    pub measured: f64,
    /// The identity of the dimension or the text ([`Found::id`]), for the review.
    pub item: String,
}

/// The drawing unit as the evidence proves it.
#[derive(Debug, Clone, PartialEq)]
pub struct UnitProof {
    /// `$INSUNITS` as found: shown, never used.
    pub header: i16,
    /// The units every speaking kind of evidence and the column sides allow, ascending, a
    /// subset of [`METRIC_UNITS`].
    pub candidates: Vec<i16>,
    /// The one candidate, when there is exactly one.
    pub proven: Option<i16>,
    /// The power of ten, written over measured, each kind that speaks agreed on; a silent kind
    /// is absent.
    pub scales: Vec<(EvidenceKind, i32)>,
    /// What proved it, for the review.
    pub lines: Vec<String>,
    /// The evidence that did not agree, each with its item.
    pub doubts: Vec<String>,
}

/// The drawing unit, proven from what the drawing writes and measures and from the sizes of
/// its column outlines (`column_sides`: the smaller side of each, drawing units). Each kind of
/// evidence that speaks (two dimensions or labels or more, counted by their item whatever
/// number of sides a label writes, that agree, by two thirds, on one power of ten between what
/// is written and what is measured, rounding as written allowed) narrows the metric units to
/// those that power allows; the column sides narrow them to those under which two thirds of
/// the sides are real column sizes. The unit is proven when exactly one is left. The header
/// takes no part: it is only named.
pub fn proven_unit(header: i16, evidence: &[UnitEvidence], column_sides: &[f64]) -> UnitProof {
    let mut lines = Vec::new();
    let mut doubts = Vec::new();
    let mut scales = Vec::new();
    let mut allowed: Vec<i16> = METRIC_UNITS.to_vec();
    for kind in [EvidenceKind::Dimension, EvidenceKind::Label] {
        let noun = match kind {
            EvidenceKind::Dimension => "dimensions",
            EvidenceKind::Label => "labels",
        };
        let mut snapped: Vec<(&UnitEvidence, i32)> = Vec::new();
        for item in evidence.iter().filter(|item| item.kind == kind) {
            match snap(item.written, item.measured) {
                Some(power) => snapped.push((item, power)),
                None => doubts.push(format!(
                    "{}: {} written over {} measured agrees with it under no power of ten, even rounded as written.",
                    item.item,
                    number(item.written),
                    number(item.measured)
                )),
            }
        }
        // A label gives one item per side it writes: the votes and the counts are of the
        // dimensions and labels themselves, so one label alone never speaks for its kind.
        let items = |power: Option<i32>| -> BTreeSet<&str> {
            snapped
                .iter()
                .filter(|(_, other)| power.map_or(true, |power| *other == power))
                .map(|(item, _)| item.item.as_str())
                .collect()
        };
        let speaking = items(None).len();
        if speaking < 2 {
            continue;
        }
        let counts: BTreeMap<i32, usize> = snapped
            .iter()
            .map(|(_, power)| (*power, items(Some(*power)).len()))
            .collect();
        let (power, agreeing) = counts
            .iter()
            .map(|(power, count)| (*power, *count))
            .max_by(|a, b| a.1.cmp(&b.1).then(b.0.abs().cmp(&a.0.abs())).then(b.0.cmp(&a.0)))
            .unwrap_or((0, 0));
        if agreeing * 3 < speaking * 2 {
            let spread: Vec<String> = counts
                .iter()
                .map(|(power, count)| format!("{count} at x{}", number(10_f64.powi(*power))))
                .collect();
            doubts.push(format!("The {noun} agree on no one scale: {}.", spread.join(", ")));
            continue;
        }
        for (item, other) in snapped.iter().filter(|(_, other)| *other != power) {
            doubts.push(format!(
                "{}: {} written over {} measured is x{}, where the other {noun} are x{}.",
                item.item,
                number(item.written),
                number(item.measured),
                number(10_f64.powi(*other)),
                number(10_f64.powi(power))
            ));
        }
        scales.push((kind, power));
        let agreed = items(Some(power));
        let word = LabelUnit::ALL.into_iter().find(|word| {
            let with_word: BTreeSet<&str> = snapped
                .iter()
                .filter(|(item, other)| *other == power && item.word == Some(*word))
                .map(|(item, _)| item.item.as_str())
                .collect();
            with_word.len() * 3 >= agreed.len() * 2
        });
        let words: Vec<LabelUnit> = match word {
            Some(word) => vec![word],
            None => LabelUnit::ALL.to_vec(),
        };
        let allows: Vec<i16> = METRIC_UNITS
            .iter()
            .copied()
            .filter(|&unit| words.iter().any(|word| unit_power(unit) == power + word_power(*word)))
            .collect();
        let factor = number(10_f64.powi(power));
        match (allows.as_slice(), word) {
            ([], Some(word)) => doubts.push(format!(
                "The {noun} are written in {} and measure {}: no metric unit fits.",
                word.word(),
                times(power)
            )),
            ([only], _) => {
                let written = LabelUnit::ALL
                    .into_iter()
                    .find(|word| unit_power(*only) == power + word_power(*word))
                    .map_or("", LabelUnit::word);
                lines.push(format!(
                    "{} {noun} are written in {written} on a drawing in {} (x{factor}).",
                    agreed.len(),
                    unit_name(*only)
                ));
            }
            _ => lines.push(format!("{} {noun} show their measured length (x{factor}).", agreed.len())),
        }
        allowed.retain(|unit| allows.contains(unit));
    }
    let sides: Vec<f64> = column_sides
        .iter()
        .copied()
        .filter(|side| side.is_finite() && *side > 0.0)
        .collect();
    let plausible: Vec<i16> = if sides.is_empty() {
        METRIC_UNITS.to_vec()
    } else {
        let low = sides.iter().copied().fold(f64::INFINITY, f64::min);
        let high = sides.iter().copied().fold(f64::NEG_INFINITY, f64::max);
        let plausible: Vec<i16> = METRIC_UNITS
            .iter()
            .copied()
            .filter(|&unit| {
                let cm = 10_f64.powi(unit_power(unit)) / 10.0;
                let real = sides.iter().filter(|side| COLUMN_SIDE_CM.contains(&(**side * cm))).count();
                real * 3 >= sides.len() * 2
            })
            .collect();
        let range = format!("Column sides {} to {}", number(low), number(high));
        match plausible.as_slice() {
            [] => doubts.push(format!("{range}: no metric unit gives real sizes.")),
            [only] => lines.push(format!("{range}: only {} give real sizes.", unit_name(*only))),
            several => lines.push(format!("{range}: {} give real sizes.", either(several))),
        }
        plausible
    };
    let candidates: Vec<i16> = METRIC_UNITS
        .iter()
        .copied()
        .filter(|unit| allowed.contains(unit) && plausible.contains(unit))
        .collect();
    let proven = match candidates.as_slice() {
        [only] => Some(*only),
        _ => None,
    };
    match candidates.as_slice() {
        [] => doubts.push("The evidence disagrees: no metric unit fits all of it.".to_owned()),
        [_] => {}
        several => lines.push(format!("Nothing in the drawing tells {} apart.", both(several))),
    }
    let says = header_says(header);
    lines.push(match proven {
        Some(unit) if unit == header => format!("{says}, as proven."),
        Some(unit) => format!("{says}: Apply sets it to {}.", unit_name(unit)),
        None => format!("{says}."),
    });
    UnitProof {
        header,
        candidates,
        proven,
        scales,
        lines,
        doubts,
    }
}

/// "The drawing header says {unit}", or "The drawing header gives no unit": the start of the
/// last line of every unit proof.
pub(crate) fn header_says(header: i16) -> String {
    if header == 0 {
        "The drawing header gives no unit".to_owned()
    } else {
        format!("The drawing header says {}", unit_name(header))
    }
}

/// The `"unit"` object of a reply: the header, the units the evidence allows, the proven one,
/// the one used (`used`: the engineer's, else the proven one; null when none is), the power of
/// ten each speaking kind agreed on, what proved it and what did not agree. Public: the AutoCAD
/// bridge writes the Read Grid reply with it, as Read Columns writes its own.
pub fn unit_reply(proof: &UnitProof, used: Option<i16>) -> serde_json::Value {
    let scales: Vec<serde_json::Value> = proof
        .scales
        .iter()
        .map(|(kind, k)| {
            let kind = match kind {
                EvidenceKind::Dimension => "dimension",
                EvidenceKind::Label => "label",
            };
            serde_json::json!({"kind": kind, "k": k})
        })
        .collect();
    serde_json::json!({
        "header": proof.header,
        "candidates": proof.candidates,
        "proven": proof.proven,
        "used": used,
        "scales": scales,
        "lines": proof.lines,
        "doubts": proof.doubts,
    })
}

/// The unit evidence any reader can gather without labels, inside `windows`: the dimensions of
/// every layer whose shown text is one number (each with the length it measures), and the
/// smaller sides of the columns: the closed loops on the Columns layers that Read Columns reads,
/// and our own columns, drawn under the header and so of their real size under it.
pub fn drawing_evidence(doc: &CadDocument, windows: &[Window]) -> (Vec<UnitEvidence>, Vec<f64>) {
    drawing_evidence_of(doc, &walk_all(doc, None, true), windows)
}

/// [`drawing_evidence`] from a walk of the whole drawing that the caller already holds (`walk_all(doc, None, true)`): the
/// dimensions are those whose text lies in one of the windows. One walk serves every window (a walk visits every entity of
/// the drawing whatever the window is, so one walk per floor made a plan of five floors five times slower, and the
/// stale-grid check of every beam and column detail pays that on each run).
pub fn drawing_evidence_of(doc: &CadDocument, all: &Found, windows: &[Window]) -> (Vec<UnitEvidence>, Vec<f64>) {
    let evidence: Vec<UnitEvidence> = all
        .dimensions
        .iter()
        .filter(|dimension| windows.iter().any(|window| window.contains(dimension.at)))
        .filter_map(|dimension| {
            let written = super::units::parse_number(dimension.shown.as_deref()?.trim())?;
            (dimension.measured > 0.0).then(|| UnitEvidence {
                kind: EvidenceKind::Dimension,
                written,
                word: None,
                measured: dimension.measured,
                item: all.id(&dimension.source),
            })
        })
        .collect();
    let mut sides = Vec::new();
    if let Ok(columns) = crate::modules::structure::column::column_instances(doc) {
        for column in columns {
            let [c0, c1, c2, _] = column.corners;
            if windows.iter().any(|window| window.meets_path(&column.corners, true)) {
                sides.push(c0.distance(c1).min(c1.distance(c2)));
            }
        }
    }
    (evidence, sides)
}

/// The power of ten, at most a thousand either way, under which `measured` is the number
/// `written`: within 1 %, or that length rounded to the decimals the number is written with.
/// A dimension shows its length rounded by its style (`0.1` over 0.104217, `0.09` over
/// 0.0875), and a label names the size an outline was drawn to; neither is a doubt about the
/// unit. Two powers of ten can never both fit one number, so the first that fits is the one.
pub(crate) fn snap(written: f64, measured: f64) -> Option<i32> {
    if !(written.is_finite() && measured.is_finite() && written > 0.0 && measured > 0.0) {
        return None;
    }
    let half_step = 0.5 * 10_f64.powi(-written_decimals(written));
    (-3..=3).find(|&power| {
        let scaled = measured * 10_f64.powi(power);
        (written / scaled - 1.0).abs() <= 0.01 || (scaled - written).abs() <= half_step * (1.0 + 1e-9)
    })
}

/// How many decimals a written number shows, by its shortest form: `0.15` two, `350` none.
/// The number keeps no trailing zero, so `0.10` counts as written to one decimal.
fn written_decimals(value: f64) -> i32 {
    let text = value.abs().to_string();
    text.split_once('.').map_or(0, |(_, decimals)| decimals.len().min(15) as i32)
}

/// The power of ten of a millimetre in a metric `$INSUNITS` unit.
fn unit_power(unit: i16) -> i32 {
    super::units::mm_per_unit(unit).map_or(0, |mm| mm.log10().round() as i32)
}

/// The power of ten of a millimetre in a written unit.
fn word_power(word: LabelUnit) -> i32 {
    word.millimetres().log10().round() as i32
}

/// The label scales a drawing in the metric unit `unit` allows: for each unit word a label may be
/// written in (mm, cm, m), the power of ten written over measured, by the same relation
/// [`proven_unit`] tests (`unit_power(unit) == power + word_power(word)`). In the order of
/// [`LabelUnit::ALL`]; a label with no unit word is one of these.
pub(crate) fn label_scales(unit: i16) -> Vec<i32> {
    LabelUnit::ALL.into_iter().map(|word| unit_power(unit) - word_power(word)).collect()
}

/// How the measured length compares with the written one, for a power of ten written over
/// measured.
fn times(power: i32) -> String {
    match power {
        0 => "the same".to_owned(),
        _ if power > 0 => format!("{} times smaller", number(10_f64.powi(power))),
        _ => format!("{} times larger", number(10_f64.powi(-power))),
    }
}

/// The name of an `$INSUNITS` code.
pub(crate) fn unit_name(code: i16) -> String {
    let name = match code {
        0 => "no unit",
        1 => "inches",
        2 => "feet",
        3 => "miles",
        4 => "millimetres",
        5 => "centimetres",
        6 => "metres",
        7 => "kilometres",
        8 => "microinches",
        9 => "mils",
        10 => "yards",
        11 => "angstroms",
        12 => "nanometres",
        13 => "microns",
        14 => "decimetres",
        15 => "decametres",
        16 => "hectometres",
        17 => "gigametres",
        18 => "astronomical units",
        19 => "light years",
        20 => "parsecs",
        21 => "US survey feet",
        _ => return format!("unit code {code}"),
    };
    name.to_owned()
}

/// Units joined with "or": `centimetres or metres`.
fn either(units: &[i16]) -> String {
    joined(units, "or")
}

/// Units joined with "and": `centimetres and metres`.
fn both(units: &[i16]) -> String {
    joined(units, "and")
}

fn joined(units: &[i16], last: &str) -> String {
    let names: Vec<String> = units.iter().map(|unit| unit_name(*unit)).collect();
    match names.split_last() {
        Some((only, [])) => only.clone(),
        Some((final_name, rest)) => format!("{} {last} {final_name}", rest.join(", ")),
        None => String::new(),
    }
}

/// A number as the review writes it: at most six decimals, no trailing zeros.
pub(crate) fn number(value: f64) -> String {
    let text = format!("{value:.6}");
    let text = text.trim_end_matches('0').trim_end_matches('.');
    if text == "-0" {
        "0".to_owned()
    } else {
        text.to_owned()
    }
}

// ---------------------------------------------------------------------------------------------
// Labels attached to outlines.
// ---------------------------------------------------------------------------------------------

/// One label to attach.
#[derive(Debug, Clone, PartialEq)]
pub struct Tag {
    /// The identity of its text ([`Found::id`]).
    pub id: String,
    /// Its mark's key (a wildcard mark keeps its `*`); empty for a section written alone.
    pub key: String,
    /// The section it writes, drawing units, smaller side first; `None` when it writes none.
    pub size: Option<[f64; 2]>,
    /// The centre of its text ([`FoundText::centre`]).
    pub centre: DVec2,
    pub height: f64,
}

/// One outline labels attach to.
#[derive(Debug, Clone, PartialEq)]
pub struct Shape {
    pub id: String,
    /// Closed, World, with no closing duplicate.
    pub outline: Vec<DVec2>,
    /// Its sides, smaller first, drawing units (of its oriented box when it is no rectangle).
    pub size: [f64; 2],
}

/// Where the size of a mark came from, in the order they are tried.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SizeFrom {
    /// Its own labels write it, all alike.
    Label,
    /// The column schedule picked in the review gives it.
    Known,
    /// Two thirds of the outlines its labels are nearest to (each the nearest of the other)
    /// have it.
    Vote,
    /// Nothing settles it: the review asks.
    Asked,
}

/// The size of one mark.
#[derive(Debug, Clone, PartialEq)]
pub struct MarkSize {
    pub key: String,
    /// Drawing units, smaller first; `None` when asked.
    pub size: Option<[f64; 2]>,
    pub from: SizeFrom,
    /// How many of the labels (from labels) or of the nearest pairs (from a vote) agree on the
    /// size, of how many; 0 of 0 when the schedule gave it or nothing spoke.
    pub agree: u32,
    pub of: u32,
}

/// A strip label: its key, the sides it writes (as written), and where and how it stands.
#[derive(Debug, Clone, PartialEq)]
pub struct StripTag {
    pub id: String,
    pub key: String,
    /// The two sides it writes, in the order written, in drawing units; `None` when it writes
    /// none.
    pub sides: Option<[f64; 2]>,
    pub centre: DVec2,
    pub height: f64,
    /// Radians.
    pub rotation: f64,
    /// The elements it may name, by the layer it is written on.
    pub names: super::plan_layers::Names,
}

/// Whether a strip shape is a beam or a wall.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StripFamily {
    Beam,
    Wall,
}

/// A strip a label may belong to: its axis, its drawn width and whether it is a wall or a beam.
#[derive(Debug, Clone, PartialEq)]
pub struct SpanShape {
    pub id: String,
    pub from: DVec2,
    pub to: DVec2,
    pub width: f64,
    pub family: StripFamily,
    /// The marks that may name it: a wall's, a dropped beam's, a hidden beam's.
    pub takes: super::plan_layers::Names,
}

/// One strip label attached to one strip.
#[derive(Debug, Clone, PartialEq)]
pub struct StripAttachment {
    pub tag: usize,
    pub span: usize,
    pub inside: bool,
    pub distance: f64,
    /// Which written side is the width; `None` when the sides do not match it.
    pub width_side: Option<u8>,
}

/// The strip labels attached to strips.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct StripAttached {
    pub attachments: Vec<StripAttachment>,
    /// A label with no match: every candidate strip with its drawn width.
    pub unattached: Vec<(usize, Vec<(usize, f64)>)>,
    pub ambiguous: Vec<(usize, Vec<usize>)>,
    pub unlabelled: Vec<usize>,
}

/// One label attached: to one outline, or to two that touch (twins).
#[derive(Debug, Clone, PartialEq)]
pub struct Attachment {
    pub tag: usize,
    pub shapes: Vec<usize>,
    /// From the label's centre to the nearer outline.
    pub distance: f64,
}

/// The labels attached to outlines.
#[derive(Debug, Clone, PartialEq)]
pub struct Attached {
    /// One per key, sorted by key.
    pub sizes: Vec<MarkSize>,
    /// In the order of the labels.
    pub attachments: Vec<Attachment>,
    /// The reach used: four label heights, or three typical label distances when that is
    /// more.
    pub reach: f64,
    /// A label left unattached and its distance to the nearest outline of its size (infinite
    /// when there is none).
    pub unattached: Vec<(usize, f64)>,
    /// An outline left unlabelled and its distance to the nearest label (infinite when there is
    /// none).
    pub unlabelled: Vec<(usize, f64)>,
}

/// The strip labels of a plan attached to its strips (walls and beams), one rule for both.
///
/// A label sees only the strips its layer names the marks of: a text on the hidden beams' marks
/// layer is no word on a dropped beam or a wall beside it.
/// A label may stand inside a strip's band, at any angle, or beside it: along it (turned from
/// it by no more than its own height over the strip's length), within the strip's length, and
/// its near edge no farther from the band than two label heights (for a wall, its width when
/// that is more).
/// Of those, the ones whose drawn width one written side gives (within 2 %; the first side when
/// both do) are ranked: inside first, then nearer the band, then nearer the axis. The first one
/// takes the label, unless the next one stands at the same place (within 5 % of the narrower
/// width) the same way: then the label is ambiguous and both are listed. A label whose sides
/// match no strip takes its only strip, with no width side; with more than one it is listed
/// with each strip's drawn width; with none, it is listed alone. A label that writes no sides
/// matches every strip it stands at.
pub fn attach_strip_labels(tags: &[StripTag], spans: &[SpanShape]) -> StripAttached {
    struct Candidate {
        span: usize,
        inside: bool,
        distance: f64,
        offset: f64,
        width_side: Option<u8>,
    }
    let mut attached = StripAttached::default();
    for (tag_index, tag) in tags.iter().enumerate() {
        let mut candidates = Vec::new();
        for (span_index, span) in spans.iter().enumerate() {
            if !tag.names.meets(span.takes) {
                continue;
            }
            let along = span.to - span.from;
            let length = along.length();
            let width = span.width;
            if !(length.is_finite() && length > 0.0 && width.is_finite() && width > 0.0) {
                continue;
            }
            let u = along / length;
            let normal = u.perp();
            let s = (tag.centre - span.from).dot(u);
            let offset = (tag.centre - span.from).dot(normal).abs();
            if !(0.0..=length).contains(&s) {
                continue;
            }
            let inside = offset <= width / 2.0;
            let beside = {
                let turn = (tag.rotation - u.y.atan2(u.x)).rem_euclid(std::f64::consts::PI);
                let turn = turn.min(std::f64::consts::PI - turn);
                let reach = match span.family {
                    StripFamily::Beam => 2.0 * tag.height,
                    StripFamily::Wall => (2.0 * tag.height).max(width),
                };
                // The gap the eye sees: from the band to the near edge of the label's box.
                turn <= (tag.height / length).atan() && offset - width / 2.0 - tag.height / 2.0 <= reach
            };
            if !inside && !beside {
                continue;
            }
            let half = normal * (width / 2.0);
            let band = [span.from + half, span.to + half, span.to - half, span.from - half];
            let width_side = tag.sides.map(|sides| {
                sides.iter().position(|side| (side - width).abs() <= 0.02 * width).map(|side| side as u8)
            });
            candidates.push((
                Candidate {
                    span: span_index,
                    inside,
                    distance: outline_distance(tag.centre, &band),
                    offset,
                    width_side: width_side.flatten(),
                },
                !matches!(width_side, Some(None)),
            ));
        }
        let mut matching: Vec<&Candidate> = candidates
            .iter()
            .filter(|(_, matches)| *matches)
            .map(|(candidate, _)| candidate)
            .collect();
        if matching.is_empty() {
            if let [(only, _)] = candidates.as_slice() {
                attached.attachments.push(StripAttachment {
                    tag: tag_index,
                    span: only.span,
                    inside: only.inside,
                    distance: only.distance,
                    width_side: None,
                });
            } else {
                let widths = candidates.iter().map(|(candidate, _)| (candidate.span, spans[candidate.span].width));
                attached.unattached.push((tag_index, widths.collect()));
            }
            continue;
        }
        matching.sort_by(|a, b| {
            b.inside
                .cmp(&a.inside)
                .then(a.distance.total_cmp(&b.distance))
                .then(a.offset.total_cmp(&b.offset))
                .then(a.span.cmp(&b.span))
        });
        let first = matching[0];
        let mut tied: Vec<usize> = matching
            .iter()
            .filter(|other| {
                let near = 0.05 * spans[first.span].width.min(spans[other.span].width);
                other.inside == first.inside
                    && (other.distance - first.distance).abs() <= near
                    && (other.offset - first.offset).abs() <= near
            })
            .map(|other| other.span)
            .collect();
        if tied.len() > 1 {
            tied.sort_unstable();
            attached.ambiguous.push((tag_index, tied));
            continue;
        }
        attached.attachments.push(StripAttachment {
            tag: tag_index,
            span: first.span,
            inside: first.inside,
            distance: first.distance,
            width_side: first.width_side,
        });
    }
    let named: BTreeSet<usize> = attached.attachments.iter().map(|attachment| attachment.span).collect();
    attached.unlabelled = (0..spans.len()).filter(|span| !named.contains(span)).collect();
    attached
}

/// The labels of a plan attached to its outlines, one rule for every element.
///
/// First the size of each mark: what its own labels write (they must all agree within `eps`,
/// else it is asked), else what `known` gives (the column schedule picked in the review, drawing
/// units, smaller side first), else the size two thirds of the outlines nearest its labels have
/// (a label and an outline nearest each other, no size asked), else it is asked.
///
/// Then each label sees only the outlines of its size, either way round within `eps` (a label
/// with no size sees them all), measured from its centre ([`outline_distance`]). A label and an
/// outline each the nearest of the other attach when they are within reach. The reach is four
/// label heights (the median), and more where the plan's own habit carries it: three times the
/// median distance of the pairs already within reach, taken again until it settles. So the
/// reach grows from the labels that stand at their outlines, and a pair far from its outline
/// never sets the reach that would admit it. A label whose two nearest outlines of its size
/// touch (within `eps`), are within reach and no other label holds, names both: twins, for
/// the review to settle.
pub fn attach_labels(tags: &[Tag], shapes: &[Shape], known: &BTreeMap<String, [f64; 2]>, eps: f64) -> Attached {
    attach_labels_reaching(tags, shapes, known, eps, 0.0)
}

/// [`attach_labels`] with a reach of at least `least_reach`: the reach another attachment of the same plan
/// settled on, for a second pass over the labels and outlines the first left (the column read, where a label
/// that writes another size than its column's is the column's by place).
pub fn attach_labels_reaching(
    tags: &[Tag],
    shapes: &[Shape],
    known: &BTreeMap<String, [f64; 2]>,
    eps: f64,
    least_reach: f64,
) -> Attached {
    let same = |a: [f64; 2], b: [f64; 2]| {
        ((a[0] - b[0]).abs() <= eps && (a[1] - b[1]).abs() <= eps)
            || ((a[0] - b[1]).abs() <= eps && (a[1] - b[0]).abs() <= eps)
    };
    let distance: Vec<Vec<f64>> = tags
        .iter()
        .map(|tag| shapes.iter().map(|shape| outline_distance(tag.centre, &shape.outline)).collect())
        .collect();

    // The size of each mark.
    let open_pairs = nearest_pairs(&distance, shapes.len(), |_, _| true);
    let keys: BTreeSet<&str> = tags
        .iter()
        .map(|tag| tag.key.as_str())
        .filter(|key| !key.is_empty())
        .collect();
    let mut sizes = Vec::new();
    for key in keys {
        let own: Vec<[f64; 2]> = tags
            .iter()
            .filter(|tag| tag.key == key)
            .filter_map(|tag| tag.size)
            .collect();
        let size = if let Some((size, agree)) = commonest(&own, &same) {
            let of = own.len() as u32;
            if agree as u32 == of {
                MarkSize {
                    key: key.to_owned(),
                    size: Some(size),
                    from: SizeFrom::Label,
                    agree: of,
                    of,
                }
            } else {
                MarkSize {
                    key: key.to_owned(),
                    size: None,
                    from: SizeFrom::Asked,
                    agree: agree as u32,
                    of,
                }
            }
        } else if let Some(size) = known.get(key) {
            MarkSize {
                key: key.to_owned(),
                size: Some(*size),
                from: SizeFrom::Known,
                agree: 0,
                of: 0,
            }
        } else {
            let voted: Vec<[f64; 2]> = open_pairs
                .iter()
                .filter(|(tag, _)| tags[*tag].key == key)
                .map(|(_, shape)| shapes[*shape].size)
                .collect();
            let of = voted.len() as u32;
            match commonest(&voted, &same) {
                Some((size, agree)) if agree * 3 >= voted.len() * 2 => MarkSize {
                    key: key.to_owned(),
                    size: Some(size),
                    from: SizeFrom::Vote,
                    agree: agree as u32,
                    of,
                },
                best => MarkSize {
                    key: key.to_owned(),
                    size: None,
                    from: SizeFrom::Asked,
                    agree: best.map_or(0, |(_, agree)| agree as u32),
                    of,
                },
            }
        };
        sizes.push(size);
    }

    // Each label with the outlines of its size.
    let mark_size = |tag: &Tag| -> Option<[f64; 2]> {
        tag.size.or_else(|| {
            sizes
                .iter()
                .find(|mark: &&MarkSize| !tag.key.is_empty() && mark.key == tag.key)
                .and_then(|mark| mark.size)
        })
    };
    let sees: Vec<Vec<bool>> = tags
        .iter()
        .map(|tag| {
            let size = mark_size(tag);
            shapes
                .iter()
                .map(|shape| size.map_or(true, |size| same(size, shape.size)))
                .collect()
        })
        .collect();
    let pairs = nearest_pairs(&distance, shapes.len(), |tag, shape| sees[tag][shape]);
    let height = median(tags.iter().map(|tag| tag.height).filter(|height| height.is_finite()).collect()).unwrap_or(0.0);
    let strict = (4.0 * height).max(least_reach);
    let mut reach = strict;
    loop {
        let within = pairs
            .iter()
            .map(|&(tag, shape)| distance[tag][shape])
            .filter(|away| *away <= reach)
            .collect();
        // Every pair a wider reach adds is farther than those it held, so the median never
        // falls and the reach only grows, until no pair is added.
        let habit = strict.max(3.0 * median(within).unwrap_or(0.0));
        if habit <= reach {
            break;
        }
        reach = habit;
    }
    let mut held: Vec<Option<Vec<usize>>> = vec![None; tags.len()];
    let mut holder: Vec<Option<usize>> = vec![None; shapes.len()];
    for &(tag, shape) in &pairs {
        if distance[tag][shape] <= reach {
            held[tag] = Some(vec![shape]);
            holder[shape] = Some(tag);
        }
    }
    for tag in 0..tags.len() {
        let mut seen: Vec<usize> = (0..shapes.len())
            .filter(|&shape| sees[tag][shape] && distance[tag][shape].is_finite())
            .collect();
        seen.sort_by(|a, b| distance[tag][*a].total_cmp(&distance[tag][*b]));
        let (first, second) = match seen.as_slice() {
            [first, second, ..] => (*first, *second),
            _ => continue,
        };
        let free = |shape: usize| holder[shape].map_or(true, |other| other == tag);
        let own = held[tag].as_deref().map_or(true, |own| own == [first] || own == [second]);
        if own
            && free(first)
            && free(second)
            && distance[tag][second] <= reach
            && outline_gap(&shapes[first].outline, &shapes[second].outline) <= eps
        {
            held[tag] = Some(vec![first, second]);
            holder[first] = Some(tag);
            holder[second] = Some(tag);
        }
    }
    let mut attachments = Vec::new();
    let mut unattached = Vec::new();
    for (tag, shapes_held) in held.into_iter().enumerate() {
        match shapes_held {
            Some(shapes_held) => attachments.push(Attachment {
                tag,
                distance: distance[tag][shapes_held[0]],
                shapes: shapes_held,
            }),
            None => {
                let nearest = (0..shapes.len())
                    .filter(|&shape| sees[tag][shape])
                    .map(|shape| distance[tag][shape])
                    .fold(f64::INFINITY, f64::min);
                unattached.push((tag, nearest));
            }
        }
    }
    let unlabelled = (0..shapes.len())
        .filter(|&shape| holder[shape].is_none())
        .map(|shape| {
            let nearest = (0..tags.len()).map(|tag| distance[tag][shape]).fold(f64::INFINITY, f64::min);
            (shape, nearest)
        })
        .collect();
    Attached {
        sizes,
        attachments,
        reach,
        unattached,
        unlabelled,
    }
}

/// The labels and outlines that are each the nearest of the other, among the pairs `allowed`
/// lets see each other, in the order of the labels.
fn nearest_pairs(distance: &[Vec<f64>], shapes: usize, allowed: impl Fn(usize, usize) -> bool) -> Vec<(usize, usize)> {
    let tags = distance.len();
    let nearest_shape: Vec<Option<usize>> = (0..tags)
        .map(|tag| {
            (0..shapes)
                .filter(|&shape| allowed(tag, shape) && distance[tag][shape].is_finite())
                .min_by(|a, b| distance[tag][*a].total_cmp(&distance[tag][*b]))
        })
        .collect();
    let nearest_tag: Vec<Option<usize>> = (0..shapes)
        .map(|shape| {
            (0..tags)
                .filter(|&tag| allowed(tag, shape) && distance[tag][shape].is_finite())
                .min_by(|a, b| distance[*a][shape].total_cmp(&distance[*b][shape]))
        })
        .collect();
    (0..tags)
        .filter_map(|tag| {
            let shape = nearest_shape[tag]?;
            (nearest_tag[shape] == Some(tag)).then_some((tag, shape))
        })
        .collect()
}

/// The size most of `sizes` share (within `same`) and how many share it; `None` when there are
/// none.
fn commonest(sizes: &[[f64; 2]], same: &impl Fn([f64; 2], [f64; 2]) -> bool) -> Option<([f64; 2], usize)> {
    let mut best: Option<([f64; 2], usize)> = None;
    for size in sizes {
        let count = sizes.iter().filter(|other| same(*size, **other)).count();
        if best.map_or(true, |(_, most)| count > most) {
            best = Some((*size, count));
        }
    }
    best
}

/// The median of `values`; `None` for none.
pub(crate) fn median(mut values: Vec<f64>) -> Option<f64> {
    values.sort_by(f64::total_cmp);
    let count = values.len();
    match count {
        0 => None,
        _ if count % 2 == 1 => Some(values[count / 2]),
        _ => Some((values[count / 2 - 1] + values[count / 2]) * 0.5),
    }
}

/// How far apart two closed outlines are at their nearest corners: 0 when one has a corner on or
/// inside the other.
fn outline_gap(a: &[DVec2], b: &[DVec2]) -> f64 {
    a.iter()
        .map(|point| outline_distance(*point, b))
        .chain(b.iter().map(|point| outline_distance(*point, a)))
        .fold(f64::INFINITY, f64::min)
}

/// The distance from `point` to the closed `outline`; 0 inside it or on it, infinite for an
/// empty outline.
pub fn outline_distance(point: DVec2, outline: &[DVec2]) -> f64 {
    match outline {
        [] => return f64::INFINITY,
        [only] => return point.distance(*only),
        _ => {}
    }
    if outline.len() >= 3 && super::grid::inside(outline, point) {
        return 0.0;
    }
    let mut nearest = f64::INFINITY;
    for (index, &from) in outline.iter().enumerate() {
        let to = outline[(index + 1) % outline.len()];
        let along = to - from;
        let length = along.length_squared();
        let t = if length > 0.0 {
            ((point - from).dot(along) / length).clamp(0.0, 1.0)
        } else {
            0.0
        };
        nearest = nearest.min(point.distance(from + along * t));
    }
    nearest
}

// ---------------------------------------------------------------------------------------------
// The legend of the fills.
// ---------------------------------------------------------------------------------------------

/// The words that say a column is planted on the floor below it, compared after decoding and
/// normalizing.
pub const PLANTED_WORDS: [&str; 2] = ["مزروع", "PLANTED"];

/// One sample of a legend: a fill and the text beside it.
#[derive(Debug, Clone, PartialEq)]
pub struct LegendEntry {
    pub pattern: String,
    /// What the text says ([`FoundText::reading`]).
    pub text: String,
    /// The middle of the sample's box.
    pub at: DVec2,
}

/// The legend of the drawing: every fill outside all the `floors` windows, on any layer, at the
/// top level or in a block, with a text beside it: its centre within the height of the sample,
/// its nearer end (its placing point, or that point mirrored about its centre) at most three
/// text heights from the sample's side. The nearest such text names the sample.
pub fn legend(doc: &CadDocument, floors: &[Window]) -> Vec<LegendEntry> {
    let found = walk_all(doc, None, true);
    let mut entries = Vec::new();
    for fill in &found.fills {
        if floors
            .iter()
            .any(|window| fill.loops.iter().any(|points| window.meets_path(points, true)))
        {
            continue;
        }
        let mut points = fill.loops.iter().flatten();
        let Some(first) = points.next() else {
            continue;
        };
        let (low, high) = points.fold((*first, *first), |(low, high), point| (low.min(*point), high.max(*point)));
        let gap = |text: &FoundText| -> Option<f64> {
            let centre = text.centre;
            if !(text.height > 0.0) || centre.y < low.y || centre.y > high.y {
                return None;
            }
            let mirrored = centre * 2.0 - text.at;
            let gap = if centre.x > high.x {
                text.at.x.min(mirrored.x) - high.x
            } else if centre.x < low.x {
                low.x - text.at.x.max(mirrored.x)
            } else {
                return None;
            };
            let gap = gap.max(0.0);
            (gap <= 3.0 * text.height).then_some(gap)
        };
        let beside = found
            .texts
            .iter()
            .filter_map(|text| gap(text).map(|gap| (text, gap)))
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((text, _)) = beside {
            entries.push(LegendEntry {
                pattern: fill.pattern.clone(),
                text: text.reading().to_owned(),
                at: (low + high) * 0.5,
            });
        }
    }
    entries
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{
        AttributeDefinition, DimensionLinear, HatchPattern, Line, LineEdge, LwPolyline, LwVertex,
        Polyline2D, PolylineEdge, Ray, Solid, Vertex2D,
    };
    use codec::entities::{Arc, MLineJustification};
    use codec::objects::{MLineStyle, MLineStyleElement, ObjectType};
    use codec::tables::{BlockRecord, TextStyle};
    use codec::types::Vector2;
    use std::f64::consts::FRAC_PI_2;

    use crate::modules::draw::draw::mline::build_mline;

    fn add(doc: &mut CadDocument, layer: &str, mut entity: EntityType) -> Handle {
        entity.common_mut().layer = layer.to_owned();
        doc.add_entity(entity).unwrap()
    }

    /// A block definition `name` with its base point at `base`, holding `members`.
    fn block(doc: &mut CadDocument, name: &str, base: (f64, f64), members: Vec<EntityType>) {
        let handle = doc.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = handle;
        record.base_point = Vector3::new(base.0, base.1, 0.0);
        doc.block_records.add(record).unwrap();
        for mut member in members {
            member.common_mut().owner_handle = handle;
            doc.add_entity(member).unwrap();
        }
    }

    /// The handles of the members of the block `name`.
    fn members(doc: &CadDocument, name: &str) -> Vec<Handle> {
        doc.block_records.get(name).unwrap().entity_handles.clone()
    }

    fn on(layer: &str, mut entity: EntityType) -> EntityType {
        entity.common_mut().layer = layer.to_owned();
        entity
    }

    fn line(from: (f64, f64), to: (f64, f64)) -> EntityType {
        EntityType::Line(Line::from_coords(from.0, from.1, 0.0, to.0, to.1, 0.0))
    }

    fn lw(points: &[(f64, f64)], closed: bool) -> LwPolyline {
        let mut poly = LwPolyline::new();
        poly.vertices = points.iter().map(|&(x, y)| LwVertex::new(Vector2::new(x, y))).collect();
        poly.is_closed = closed;
        poly
    }

    fn near(a: DVec2, b: (f64, f64)) -> bool {
        a.distance(DVec2::new(b.0, b.1)) < 1e-9
    }

    /// The edges from `from` to `to`.
    fn edges<'f>(found: &'f Found, from: (f64, f64), to: (f64, f64)) -> Vec<&'f Edge> {
        found.edges.iter().filter(|edge| near(edge.from, from) && near(edge.to, to)).collect()
    }

    #[test]
    fn every_kind_of_edge_is_read_in_world() {
        let mut doc = CadDocument::new();
        // A block whose base point is not the origin, holding a line and a nested block: read where
        // AutoCAD shows them, and where EXPLODE puts them.
        block(&mut doc, "TICK", (0.0, 0.0), vec![on("AX", EntityType::Line(Line::from_coords(0.0, 0.0, 0.0, 5.0, 0.0, 0.0)))]);
        block(
            &mut doc,
            "PLAN",
            (100.0, 50.0),
            vec![
                on("AX", EntityType::Line(Line::from_coords(100.0, 50.0, 0.0, 110.0, 50.0, 0.0))),
                on("AX", EntityType::Insert(Insert::new("TICK", Vector3::new(100.0, 60.0, 0.0)))),
            ],
        );
        let placed = Insert::new("PLAN", Vector3::new(0.0, 0.0, 0.0));
        add(&mut doc, "AX", EntityType::Insert(placed.clone()));
        // A polyline drawn with its extrusion turned over: OCS x = -12 is World x = +12.
        let mut flipped = lw(&[(-12.0, 0.0), (-12.0, 10.0)], false);
        flipped.normal = Vector3::new(0.0, 0.0, -1.0);
        add(&mut doc, "AX", EntityType::LwPolyline(flipped));
        // A 2D POLYLINE, a RAY, a closed polyline and one whose last vertex is back on its first.
        let mut old = Polyline2D::new();
        for (x, y) in [(20.0, 0.0), (20.0, 10.0), (25.0, 10.0)] {
            old.add_vertex(Vertex2D::new(Vector3::new(x, y, 0.0)));
        }
        add(&mut doc, "AX", EntityType::Polyline2D(old));
        add(&mut doc, "AX", EntityType::Ray(Ray::new(Vector3::new(30.0, 0.0, 0.0), Vector3::new(0.0, 1.0, 0.0))));
        add(&mut doc, "AX", EntityType::LwPolyline(lw(&[(40.0, 0.0), (41.0, 0.0), (41.0, 1.0), (40.0, 1.0)], true)));
        add(&mut doc, "AX", EntityType::LwPolyline(lw(&[(50.0, 0.0), (51.0, 0.0), (51.0, 1.0), (50.0, 0.0)], false)));

        let found = walk(&doc, &["AX".to_owned()], None, true);
        let block_line = edges(&found, (0.0, 0.0), (10.0, 0.0));
        assert_eq!(block_line.len(), 1, "{:?}", found.edges);
        assert!(block_line[0].source.in_block && block_line[0].extent == Extent::Segment && block_line[0].path.is_none());
        assert_eq!(edges(&found, (0.0, 10.0), (5.0, 10.0)).len(), 1, "the nested block, {:?}", found.edges);
        let exploded = crate::scene::render_graph::explode_placed(&doc, &placed);
        assert!(
            exploded.iter().any(|entity| matches!(entity, EntityType::Line(line)
                if near(DVec2::new(line.start.x, line.start.y), (0.0, 0.0)) && near(DVec2::new(line.end.x, line.end.y), (10.0, 0.0)))),
            "EXPLODE places the contents where the walker reads them: {exploded:?}"
        );
        let flipped = edges(&found, (12.0, 0.0), (12.0, 10.0));
        assert_eq!(flipped.len(), 1, "{:?}", found.edges);
        assert!(!found.closed(flipped[0]));
        let old = [edges(&found, (20.0, 0.0), (20.0, 10.0)), edges(&found, (20.0, 10.0), (25.0, 10.0))];
        assert!(old.iter().all(|edge| edge.len() == 1), "{:?}", found.edges);
        assert!(old[0][0].path.is_some() && old[0][0].path == old[1][0].path && !found.closed(old[0][0]));
        let ray = edges(&found, (30.0, 0.0), (30.0, 1.0));
        assert_eq!(ray.len(), 1, "{:?}", found.edges);
        assert_eq!(ray[0].extent, Extent::Ray);
        assert_eq!(Extent::Ray.range(), (0.0, f64::INFINITY));
        for (from, to) in [((40.0, 0.0), (41.0, 0.0)), ((40.0, 1.0), (40.0, 0.0)), ((50.0, 0.0), (51.0, 0.0))] {
            let side = edges(&found, from, to);
            assert_eq!(side.len(), 1, "{from:?}: {:?}", found.edges);
            assert!(found.closed(side[0]), "{from:?} is a side of a closed path");
        }
        assert_eq!(found.paths.iter().filter(|path| path.closed).count(), 2);
        // A window reads what meets it, a ray only on its side of its first point.
        let window = Window::new(DVec2::new(29.0, -5.0), DVec2::new(31.0, -1.0));
        assert!(walk(&doc, &["AX".to_owned()], Some(&window), true).edges.is_empty());
        let window = Window::new(DVec2::new(29.0, 50.0), DVec2::new(31.0, 60.0));
        assert_eq!(walk(&doc, &["AX".to_owned()], Some(&window), true).edges.len(), 1);

        // The other kinds, in a drawing of their own.
        let mut doc = CadDocument::new();
        let mut arabic = TextStyle::new("ARABIC");
        arabic.font_file = "XARB.SHX".to_owned();
        doc.text_styles.add(arabic).unwrap();

        // A hatch: its polyline path (with a half circle out to (15, 5)) and its path of line
        // edges are its loops; the box it leaves around a text is not. A SOLID's corners are
        // read in the order it is drawn: first, second, fourth, third.
        let mut hatch = Hatch::new();
        hatch.is_solid = false;
        hatch.pattern = HatchPattern::new("ansi31");
        let mut square = BoundaryPath::new();
        square.flags = BoundaryPathFlags::from_bits(BoundaryPathFlags::EXTERNAL.bits() | BoundaryPathFlags::POLYLINE.bits());
        let mut ring = PolylineEdge::new(
            vec![Vector2::new(0.0, 0.0), Vector2::new(10.0, 0.0), Vector2::new(10.0, 10.0), Vector2::new(0.0, 10.0)],
            true,
        );
        ring.vertices[1].z = 1.0;
        square.edges.push(BoundaryEdge::Polyline(ring));
        let mut triangle = BoundaryPath::new();
        for (from, to) in [((20.0, 0.0), (30.0, 0.0)), ((30.0, 0.0), (20.0, 10.0)), ((20.0, 10.0), (20.0, 0.0))] {
            triangle.edges.push(BoundaryEdge::Line(LineEdge {
                start: Vector2::new(from.0, from.1),
                end: Vector2::new(to.0, to.1),
            }));
        }
        let mut boxed = BoundaryPath::new();
        boxed.flags = BoundaryPathFlags::TEXTBOX;
        boxed.edges.push(BoundaryEdge::Polyline(PolylineEdge::new(
            vec![Vector2::new(2.0, 2.0), Vector2::new(4.0, 2.0), Vector2::new(4.0, 3.0), Vector2::new(2.0, 3.0)],
            true,
        )));
        hatch.paths = vec![square, triangle, boxed];
        add(&mut doc, "AX", EntityType::Hatch(hatch));
        add(
            &mut doc,
            "AX",
            EntityType::Solid(Solid::new(
                Vector3::new(40.0, 0.0, 0.0),
                Vector3::new(50.0, 0.0, 0.0),
                Vector3::new(40.0, 10.0, 0.0),
                Vector3::new(50.0, 10.0, 0.0),
            )),
        );

        // A dimension of 5 inside a block placed at twice its size: it shows 5 and measures 10.
        let mut measured = DimensionLinear::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(5.0, 0.0, 0.0));
        measured.base.text_middle_point = Vector3::new(2.5, 1.0, 0.0);
        block(&mut doc, "DIM", (0.0, 0.0), vec![on("AX", EntityType::Dimension(Dimension::Linear(measured)))]);
        add(
            &mut doc,
            "AX",
            EntityType::Insert(Insert::new("DIM", Vector3::new(60.0, 0.0, 0.0)).with_scale(2.0, 2.0, 1.0)),
        );

        // A TEXT written in the keyboard-mapped Arabic font.
        let mut written = Text::with_value("U 1", Vector3::new(80.0, 0.0, 0.0)).with_height(0.5);
        written.style = "arabic".to_owned();
        add(&mut doc, "AX", EntityType::Text(written));

        // A labelled block: a line, a circle on a layer not read, and the definition of its
        // attribute; its reference holds the attribute, written in the Arabic font.
        let mut definition = AttributeDefinition::new("MARK".to_owned(), "Mark".to_owned(), String::new());
        definition.common.layer = "AX".to_owned();
        let mut ring = codec::entities::Circle::new();
        ring.radius = 0.5;
        block(
            &mut doc,
            "LABEL",
            (0.0, 0.0),
            vec![on("AX", line((0.0, 0.0), (1.0, 0.0))), on("ELSEWHERE", EntityType::Circle(ring)), EntityType::AttributeDefinition(definition)],
        );
        let block_line = members(&doc, "LABEL")[0];
        let mut labelled = Insert::new("LABEL", Vector3::new(100.0, 0.0, 0.0));
        let mut mark = AttributeEntity::new("MARK".to_owned(), "U 1".to_owned());
        mark.text_style = "ARABIC".to_owned();
        mark.insertion_point = Vector3::new(100.0, 1.0, 0.0);
        mark.common.handle = doc.allocate_handle();
        let mark_handle = mark.common.handle;
        labelled.attributes.push(mark);
        let label_handle = add(&mut doc, "AX", EntityType::Insert(labelled));

        // A MINSERT of two cells: the second copy of its line is #1.
        block(&mut doc, "CELL", (0.0, 0.0), vec![on("AX", line((0.0, 0.0), (1.0, 0.0)))]);
        let cell_line = members(&doc, "CELL")[0];
        let mut array = Insert::new("CELL", Vector3::new(120.0, 0.0, 0.0));
        array.column_count = 2;
        array.row_count = 1;
        array.column_spacing = 5.0;
        let array_handle = add(&mut doc, "AX", EntityType::Insert(array));

        let found = walk(&doc, &["AX".to_owned()], None, true);
        assert_eq!(found.fills.len(), 2, "{:?}", found.fills);
        let hatched = &found.fills[0];
        assert_eq!(hatched.pattern, "ANSI31");
        assert_eq!(hatched.loops.len(), 2, "the box of a text is not a loop: {:?}", hatched.loops);
        assert_eq!(hatched.loops[0].len(), 5, "{:?}", hatched.loops[0]);
        assert!(near(hatched.loops[0][2], (15.0, 5.0)), "{:?}", hatched.loops[0]);
        assert!(
            hatched.loops[1].iter().zip([(20.0, 0.0), (30.0, 0.0), (20.0, 10.0)]).all(|(point, wanted)| near(*point, wanted)),
            "{:?}",
            hatched.loops[1]
        );
        assert_eq!(found.fills[1].pattern, "SOLID");
        assert_eq!(found.fills[1].loops.len(), 1);
        assert!(
            found.fills[1].loops[0]
                .iter()
                .zip([(40.0, 0.0), (50.0, 0.0), (50.0, 10.0), (40.0, 10.0)])
                .all(|(point, wanted)| near(*point, wanted)),
            "{:?}",
            found.fills[1].loops
        );

        assert_eq!(found.dimensions.len(), 1, "{:?}", found.dimensions);
        let dimension = &found.dimensions[0];
        assert!((dimension.measured - 10.0).abs() < 1e-9, "{dimension:?}");
        assert_eq!(dimension.shown.as_deref().and_then(|shown| shown.parse::<f64>().ok()), Some(5.0), "{dimension:?}");
        assert!(near(dimension.at, (65.0, 2.0)), "{dimension:?}");
        let style = doc.dim_styles.get("Standard").expect("the standard dimension style");
        let overall = if style.dimscale > 0.0 { style.dimscale } else { 1.0 };
        assert!((dimension.height - style.dimtxt * overall * 2.0).abs() < 1e-9, "{dimension:?}");

        let text = found.texts.iter().find(|text| text.kind == TextKind::Text).expect("the Arabic text");
        assert_eq!((text.font.as_str(), text.style.as_str()), ("xarb", "arabic"));
        assert_eq!(text.decoded.as_deref(), Some("ع 1"));
        assert_eq!((text.reading(), text.value.as_str()), ("ع 1", "U 1"));
        let attribute = found.texts.iter().find(|text| text.kind == TextKind::Attribute).expect("the attribute");
        assert_eq!(attribute.reading(), "ع 1");
        assert_eq!((attribute.source.handle, attribute.source.leaf), (label_handle, mark_handle));
        assert_eq!(found.id(&attribute.source), format!("{}>{}", tag(label_handle), tag(mark_handle)));
        let reference = found.inserts.iter().find(|insert| insert.block_name == "LABEL").expect("the reference");
        assert_eq!(reference.attributes[0].reading(), "ع 1");
        assert_eq!(reference.attributes[0].font, "xarb");
        let leaf = edges(&found, (100.0, 0.0), (101.0, 0.0));
        assert_eq!(leaf.len(), 1, "{:?}", found.edges);
        assert_eq!((leaf[0].source.handle, leaf[0].source.leaf), (label_handle, block_line));
        assert_eq!(found.id(&leaf[0].source), format!("{}>{}", tag(label_handle), tag(block_line)));
        assert_eq!(found.path(&leaf[0].source), [label_handle]);
        let labels = found.references.iter().find(|reference| reference.block_name == "LABEL").expect("its reference");
        assert_eq!(labels.leaves, 3, "the line, the circle and the attribute; not the definition");

        let cells = [edges(&found, (120.0, 0.0), (121.0, 0.0)), edges(&found, (125.0, 0.0), (126.0, 0.0))];
        assert!(cells.iter().all(|cell| cell.len() == 1), "{:?}", found.edges);
        assert_eq!(found.id(&cells[0][0].source), format!("{}>{}", tag(array_handle), tag(cell_line)));
        assert_eq!(found.id(&cells[1][0].source), format!("{}>{}#1", tag(array_handle), tag(cell_line)));
        assert_eq!(cells[1][0].source.nth, 1);

        // A reference placed outside the window whose contents are inside it is read; one placed
        // inside whose contents are outside gives nothing.
        block(&mut doc, "FAR", (0.0, 0.0), vec![on("AX", line((300.0, 300.0), (305.0, 300.0)))]);
        let far = add(&mut doc, "AX", EntityType::Insert(Insert::new("FAR", Vector3::new(0.0, 0.0, 0.0))));
        block(&mut doc, "NEAR", (0.0, 0.0), vec![on("AX", line((-300.0, -300.0), (-295.0, -300.0)))]);
        add(&mut doc, "AX", EntityType::Insert(Insert::new("NEAR", Vector3::new(300.0, 300.0, 0.0))));
        let window = Window::new(DVec2::new(299.0, 299.0), DVec2::new(306.0, 301.0));
        let windowed = walk(&doc, &["AX".to_owned()], Some(&window), true);
        assert_eq!(windowed.edges.len(), 1, "{:?}", windowed.edges);
        assert_eq!(windowed.edges[0].source.handle, far);
        assert_eq!(
            windowed.references.iter().map(|reference| reference.block_name.as_str()).collect::<Vec<_>>(),
            ["FAR"]
        );

        // The unit: a dimension's text is its length rounded as written, never a doubt; a
        // label counts once whatever number of sides it writes, so one label alone is silent.
        let item = |kind: EvidenceKind, written: f64, measured: f64, id: &str| UnitEvidence {
            kind,
            written,
            word: None,
            measured,
            item: id.to_owned(),
        };
        let mut evidence = vec![
            item(EvidenceKind::Dimension, 0.1, 0.104217, "D1"),
            item(EvidenceKind::Dimension, 0.15, 0.15337, "D2"),
            item(EvidenceKind::Dimension, 0.09, 0.0875, "D3"),
            item(EvidenceKind::Dimension, 3.5, 3.5, "D4"),
            item(EvidenceKind::Dimension, 0.25, 0.3, "D5"),
            item(EvidenceKind::Label, 20.0, 0.2, "L1"),
            item(EvidenceKind::Label, 60.0, 0.6, "L1"),
        ];
        let proof = proven_unit(1, &evidence, &[0.2, 0.2]);
        assert_eq!(proof.scales, [(EvidenceKind::Dimension, 0)], "{proof:?}");
        assert_eq!(proof.proven, Some(6), "{proof:?}");
        assert!(proof.lines.iter().any(|line| line == "4 dimensions show their measured length (x1)."), "{proof:?}");
        assert_eq!(proof.doubts.len(), 1, "{proof:?}");
        assert!(proof.doubts[0].starts_with("D5: 0.25 written over 0.3 measured"), "{proof:?}");
        evidence.push(item(EvidenceKind::Label, 30.0, 0.3, "L2"));
        evidence.push(item(EvidenceKind::Label, 70.0, 0.7, "L2"));
        let proof = proven_unit(1, &evidence, &[0.2, 0.3]);
        assert_eq!(proof.scales, [(EvidenceKind::Dimension, 0), (EvidenceKind::Label, 2)], "{proof:?}");
        assert!(
            proof.lines.iter().any(|line| line == "2 labels are written in cm on a drawing in metres (x100)."),
            "{proof:?}"
        );

        // Multilines and arcs, in a drawing of their own. The kinds read before them come first,
        // so the same drawing without them has the same handles; the style TWO draws one line half
        // a unit to each side.
        let drawing = |new: bool| {
            let mut doc = CadDocument::new();
            add(&mut doc, "BM", line((0.0, -10.0), (10.0, -10.0)));
            add(&mut doc, "BM", EntityType::LwPolyline(lw(&[(20.0, -10.0), (21.0, -10.0), (21.0, -9.0)], true)));
            add(&mut doc, "BM", EntityType::Text(Text::with_value("B1", Vector3::new(30.0, -10.0, 0.0)).with_height(0.2)));
            let mut circle = codec::entities::Circle::new();
            circle.center = Vector3::new(40.0, -10.0, 0.0);
            circle.radius = 0.5;
            add(&mut doc, "BM", EntityType::Circle(circle));
            let mut bulged = lw(&[(60.0, 0.0), (70.0, 0.0)], false);
            bulged.vertices[0].bulge = 1.0;
            let bulged = add(&mut doc, "BM", EntityType::LwPolyline(bulged));
            if !new {
                return (doc, bulged, None);
            }
            let handle = doc.allocate_handle();
            let mut style = MLineStyle::new("TWO");
            style.handle = handle;
            style.elements = vec![MLineStyleElement::new(0.5), MLineStyleElement::new(-0.5)];
            doc.objects.insert(handle, ObjectType::MLineStyle(style.clone()));
            let mline = |points: &[(f64, f64)], justification: MLineJustification| {
                let points: Vec<glam::DVec3> = points.iter().map(|&(x, y)| glam::DVec3::new(x, y, 0.0)).collect();
                build_mline(&points, 0.2, justification, false, &style, Some(handle))
            };
            let open = |entity: EntityType| match entity {
                EntityType::MLine(mline) => mline,
                _ => unreachable!("build_mline gives a multiline"),
            };
            let corner = [(0.0, 20.0), (10.0, 20.0), (10.0, 30.0)];
            let top_level = add(&mut doc, "BM", mline(&corner, MLineJustification::Zero));
            let top = add(&mut doc, "BM", mline(&corner, MLineJustification::Top));
            let mut cleared = open(mline(&corner, MLineJustification::Zero));
            for segment in cleared.vertices.iter_mut().flat_map(|vertex| vertex.segments.iter_mut()) {
                segment.parameters.clear();
            }
            let mut unstyled = cleared.clone();
            unstyled.style_handle = None;
            unstyled.style_name = "NONE".to_owned();
            let synced = add(&mut doc, "BM", EntityType::MLine(cleared));
            let unstyled = add(&mut doc, "BM", EntityType::MLine(unstyled));
            let mut broken = open(mline(&[(0.0, 0.0), (10.0, 0.0)], MLineJustification::Zero));
            broken.vertices[0].segments[0].parameters = vec![0.1, 0.0, 4.0, 6.0];
            let broken = add(&mut doc, "BM", EntityType::MLine(broken));
            let mut tilted = open(mline(&[(0.0, 40.0), (10.0, 40.0)], MLineJustification::Zero));
            tilted.normal = Vector3::new(1.0, 0.0, 0.0);
            let tilted = add(&mut doc, "BM", EntityType::MLine(tilted));
            let inside = on("BM", mline(&[(0.0, 0.0), (10.0, 0.0)], MLineJustification::Zero));
            block(&mut doc, "MB", (0.0, 0.0), vec![inside]);
            let mirrored = Insert::new("MB", Vector3::new(100.0, 0.0, 0.0)).with_scale(-2.0, 2.0, 1.0);
            let mirrored = add(&mut doc, "BM", EntityType::Insert(mirrored));
            let stretched = Insert::new("MB", Vector3::new(200.0, 0.0, 0.0)).with_scale(1.0, 2.0, 1.0);
            let stretched = add(&mut doc, "BM", EntityType::Insert(stretched));
            let quarter = Arc::from_center_radius_angles(Vector3::new(50.0, 0.0, 0.0), 5.0, 0.0, FRAC_PI_2);
            let arc = add(&mut doc, "BM", EntityType::Arc(quarter));
            (doc, bulged, Some([top_level, top, synced, unstyled, broken, tilted, mirrored, stretched, arc]))
        };
        let (plain, _, _) = drawing(false);
        let (doc, bulged, placed) = drawing(true);
        let [top_level, top, synced, unstyled, broken, tilted, mirrored, stretched, arc] = placed.unwrap();
        let walked = |doc: &CadDocument, window: Option<&Window>| walk(doc, &["BM".to_owned()], window, true);
        let before = walked(&plain, None);
        let found = walked(&doc, None);
        assert_eq!((&found.edges, &found.paths, &found.texts), (&before.edges, &before.paths, &before.texts));
        assert_eq!(
            (&found.circles, &found.fills, &found.dimensions),
            (&before.circles, &before.fills, &before.dimensions)
        );
        let of = |handle: Handle| {
            let read: Vec<&FoundMLine> = found.mlines.iter().filter(|mline| mline.source.handle == handle).collect();
            assert_eq!(read.len(), 1, "{:?}", found.mlines);
            read[0]
        };
        let face = |face: &MLineFace, from: (f64, f64), to: (f64, f64)| near(face.from, from) && near(face.to, to);
        let level = of(top_level);
        assert_eq!(level.unread, None);
        assert_eq!(found.id(&level.source), tag(top_level));
        let first: Vec<&MLineFace> = level.faces.iter().filter(|face| face.segment == 0).collect();
        assert_eq!(first.len(), 2, "{:?}", level.faces);
        assert!(face(first[0], (0.0, 20.1), (9.9, 20.1)) && (first[0].offset - 0.1).abs() < 1e-9, "{first:?}");
        assert!(face(first[1], (0.0, 19.9), (10.1, 19.9)) && (first[1].offset + 0.1).abs() < 1e-9, "{first:?}");
        assert_eq!((first[0].element, first[1].element), (0, 1));
        let top = &of(top).faces;
        assert!(near(top[0].from, (0.0, 20.0)) && near(top[1].from, (0.0, 19.8)), "{top:?}");
        let synced = &of(synced).faces;
        assert_eq!(synced.len(), level.faces.len(), "{synced:?}");
        assert!(
            synced.iter().zip(&level.faces).all(|(own, wanted)| {
                face(own, (wanted.from.x, wanted.from.y), (wanted.to.x, wanted.to.y))
                    && (own.offset - wanted.offset).abs() < 1e-9
                    && (own.segment, own.element) == (wanted.segment, wanted.element)
            }),
            "{synced:?}"
        );
        assert_eq!((of(unstyled).unread, of(unstyled).faces.len()), (Some(MLineUnread::NoStyle), 0));
        let pieces: Vec<&MLineFace> = of(broken).faces.iter().filter(|face| face.element == 0).collect();
        assert_eq!(pieces.len(), 2, "{pieces:?}");
        assert!(face(pieces[0], (0.0, 0.1), (4.0, 0.1)) && face(pieces[1], (6.0, 0.1), (10.0, 0.1)), "{pieces:?}");
        assert_eq!((pieces[1].segment, pieces[1].element), (0, 0), "the second drawn piece of one element line");
        // The member reader names a face by its multiline, segment and element, and a further
        // drawn piece of one element line by its number too.
        let mut roles = crate::structural::plan_layers::PlanLayers::default();
        roles.set(crate::structural::plan_layers::Role::Beams, vec!["BM".to_owned()]);
        let everywhere = Window::new(DVec2::new(-1.0e3, -1.0e3), DVec2::new(1.0e3, 1.0e3));
        let ids: Vec<String> = crate::structural::beam_net::pieces(&found, &roles, &everywhere)
            .into_iter()
            .map(|piece| piece.id)
            .collect();
        let wanted = [(top_level, "0.0"), (top_level, "0.1"), (broken, "0.0"), (broken, "0.0.1")];
        for id in wanted.map(|(handle, face)| format!("{}#{face}", tag(handle))) {
            assert!(ids.contains(&id), "{id}: {ids:?}");
        }
        assert_eq!(of(tilted).unread, Some(MLineUnread::Tilted));
        let flipped = &of(mirrored).faces;
        assert_eq!(flipped.len(), 2, "{flipped:?}");
        for y in [0.2, -0.2] {
            assert!(flipped.iter().any(|own| face(own, (100.0, y), (80.0, y))), "{y}: {flipped:?}");
        }
        assert!(found.references.iter().any(|reference| reference.handle == mirrored), "{:?}", found.references);
        let skewed = of(stretched);
        assert_eq!((skewed.unread, skewed.faces.len()), (Some(MLineUnread::Skewed { sx: 1.0, sy: 2.0 }), 0));
        let quarter: Vec<&(String, FoundArc)> = found.arcs.iter().filter(|(_, own)| own.source.handle == arc).collect();
        assert_eq!(quarter.len(), 1, "{:?}", found.arcs);
        let (layer, quarter) = quarter[0];
        let close = |point: DVec2, wanted: (f64, f64)| point.distance(DVec2::new(wanted.0, wanted.1)) < 1e-6;
        assert_eq!(layer, "BM");
        assert!(close(quarter.from, (55.0, 0.0)) && close(quarter.to, (50.0, 5.0)), "{quarter:?}");
        assert!(close(quarter.middle, (53.535534, 3.535534)), "{quarter:?}");
        assert_eq!(found.id(&quarter.source), tag(arc));
        // A positive bulge turns counter-clockwise from the first vertex to the next.
        let bulges: Vec<&FoundArc> =
            found.arcs.iter().map(|(_, own)| own).filter(|own| own.source.handle == bulged).collect();
        assert_eq!(bulges.len(), 1, "{:?}", found.arcs);
        assert!(near(bulges[0].middle, (65.0, -5.0)), "{:?}", bulges[0]);
        assert!(found.edges.iter().all(|edge| edge.source.handle != bulged), "an arc segment is no edge");
        let window = Window::new(DVec2::new(-5.0, 15.0), DVec2::new(50.0, 35.0));
        let windowed = walked(&doc, Some(&window));
        assert!(windowed.mlines.iter().any(|mline| mline.source.handle == top_level), "{:?}", windowed.mlines);
        assert!(windowed.mlines.iter().all(|mline| mline.source.handle != stretched), "{:?}", windowed.mlines);
    }
}
