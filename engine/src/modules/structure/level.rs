//! The slab level (STRLEVEL): how far a slab's top sits above or below the floor, written on the
//! plan as a level mark and, for a sunk solid or flat slab, as a hatch.
//!
//! The level is data of the slab record ([`crate::structural::SlabLevel`]). This file holds what
//! is drawn from it and where the mark of a picked place stands:
//!
//! - The mark copies the reference block `Elevation Symbol - Metric`: a circle, a horizontal and
//!   a vertical cross line out to twice its radius, the top-right and the bottom-left quadrants
//!   SOLID, and the level written to the upper right of it (`-0.30`). The level is the engineer's
//!   own data: it is not switched by STRLABELS, it is always in metres, and every length of it
//!   goes through the drawing's units, so a drawing in millimetres or centimetres gets the same
//!   mark in the same size.
//! - A picked mark place is stored against the slab and not in the drawing's coordinates (nothing
//!   moves extended data when a slab is moved, rotated, mirrored or scaled, and a slab alone may
//!   be the selection). [`LevelFrame`] is that frame, found from the slab's own shape.

use codec::entities::hatch::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, PolylineEdge};
use codec::entities::{Circle, Hatch, HatchPattern, HatchPatternType, LwPolyline, LwVertex, Text};
use codec::types::{Matrix3, Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::{DVec2, DVec3};
use kernel::geom2d::polyline::{Polyline, PolylineVertex};
use kernel::geom2d::{closest_point, contains, signed_area, Curve, Tolerance};

use crate::command::{CadCommand, CmdResult, InputKind};
use crate::modules::structure::labels::{LABEL_HEIGHT_CM, LABEL_STYLE};
use crate::modules::structure::slab::{outline_of, Units, TOLERANCE_CM};
use crate::structural::{
    checked_level, level_text, FrameEdge, MarkSpot, PieceKind, RecordSource, SlabLevel, StructError,
    StructKind, StructRecord, LEVEL_NEAR_CM,
};

/// The radius of the mark's circle as a share of the label height (0.15 m for the 0.25 m labels).
const RADIUS_SHARE: f64 = 0.6;
/// The bulge of a quarter circle: tan(90 degrees / 4).
const QUARTER_BULGE: f64 = 0.414_213_562_373_095_05;
/// How far two lengths may differ, as a share of the longest edge, and still be the same length.
const TIE_SHARE: f64 = 1.0e-6;

/// A typed level in centimetres: a signed number of metres (a comma for the decimal point and a
/// trailing `m` are accepted), within [`crate::structural::MAX_LEVEL_CM`] of the floor and
/// snapped to a millimetre. Nothing typed is a level of 0, which is no level.
pub(crate) fn parse_level(typed: &str) -> Result<f64, String> {
    let trimmed = typed.trim();
    let digits = trimmed
        .strip_suffix(['m', 'M'])
        .unwrap_or(trimmed)
        .trim();
    if digits.is_empty() {
        return Ok(0.0);
    }
    let metres = crate::structural::units::parse_number(digits).ok_or_else(|| {
        format!("The slab level must be a number of metres (got \"{trimmed}\").")
    })?;
    checked_level(metres * 100.0).map_err(|error| error.to_string())
}

/// The frame a picked mark place is stored in, so that every edit that carries the slab (move,
/// copy, rotate, scale, mirror, reverse, a grip moving its first vertex) carries the place:
///
/// - the origin is the slab's enclosed centroid;
/// - `e` runs along one edge of the outline, the frame edge, and the unit is that edge's length,
///   so a scaled slab keeps the place in proportion;
/// - `n` is the normal of that edge that points into the slab, found from the sign of the area,
///   so a mirror (which flips the sign and the edge's own normal together) keeps `v` as it is.
///
/// The frame edge is chosen when the place is picked ([`LevelFrame::of`]): the longest edge of the
/// outline (of equal ones, the one whose lowest end is lowest by x and then y), `e` running from
/// the end whose neighbouring edge is longer to the end whose neighbour is shorter, or, when the
/// two neighbours are as long, toward the higher x and then the higher y. That rule is a rule of
/// the shape, and a shape with a symmetry (a rectangle, with two equal longest edges and equal
/// neighbours) leaves it to the world's axes, so after a rotation of 180 degrees it would pick
/// the point-symmetric place. So the choice is stored with the place ([`FrameEdge`]: the edge's
/// index, the way `e` runs along it, and the corner count), and [`LevelFrame::restored`] uses that
/// edge again as long as the outline has the corners it had. Move, rotate, mirror and copy keep
/// the order of the corners, so the stored edge stays the same edge.
///
/// Limits: an outline whose corner count changed (a vertex added or removed) is framed by the rule
/// again, so a rectangle given a vertex may carry the mark to the twin place across the centre; a
/// reversed outline (its direction turned, the corner count as it was) is told from a mirrored one
/// only when the rule is unambiguous for it (a rectangle reversed is the same shape as a rectangle
/// mirrored about its own axis), and not when it is mirrored and reversed together; and a place
/// that has drifted more than [`crate::structural::LEVEL_NEAR_CM`] from the slab is drawn at the
/// default place, with a notice.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct LevelFrame {
    origin: DVec2,
    e: DVec2,
    n: DVec2,
    unit: f64,
    edge: FrameEdge,
    /// The rule had to break a tie (equal longest edges, or equal neighbours): the shape alone
    /// does not tell which way the frame lies.
    tied: bool,
}

impl LevelFrame {
    /// The frame by the rule of the shape, or `None` for an outline with no area or no length.
    /// Its [`Self::edge`] is what is stored with a picked place.
    pub(crate) fn of(outline: &[DVec2]) -> Option<Self> {
        let count = outline.len();
        let measured = Measured::of(outline)?;
        let length = |index: usize| measured.length(index);
        let longest = (0..count).map(length).fold(0.0, f64::max);
        let tolerance = longest * TIE_SHARE;
        // The lowest end of an edge, by x and then y: the form of the tie rule that does not
        // depend on which way the outline runs or where it starts.
        let lowest = |index: usize| {
            let (a, b) = (outline[index], outline[(index + 1) % count]);
            if lower(b, a, tolerance) {
                b
            } else {
                a
            }
        };
        let mut chosen: Option<usize> = None;
        let mut tied = false;
        for index in 0..count {
            if length(index) < longest - tolerance {
                continue;
            }
            chosen = match chosen {
                Some(best) => {
                    tied = true;
                    if lower(lowest(index), lowest(best), tolerance) {
                        Some(index)
                    } else {
                        Some(best)
                    }
                }
                None => Some(index),
            };
        }
        let index = chosen?;
        let (start, end) = (outline[index], outline[(index + 1) % count]);
        let along = (end - start) / length(index);
        let (before, after) = (length(index + count - 1), length(index + 1));
        let reversed = if before > after + tolerance {
            false
        } else if after > before + tolerance {
            true
        } else {
            // Both ends have a neighbour as long: the direction is the one toward the higher x
            // and then the higher y, which does not depend on the order of the vertices.
            tied = true;
            !lower(DVec2::ZERO, along, TIE_SHARE)
        };
        measured.at(index, reversed, tied)
    }

    /// The frame on the stored `edge`, or `None` when the outline has no such edge (another
    /// corner count).
    fn at_edge(outline: &[DVec2], edge: FrameEdge) -> Option<Self> {
        if usize::from(edge.corners) != outline.len() || edge.index >= edge.corners {
            return None;
        }
        Measured::of(outline)?.at(usize::from(edge.index), edge.reversed, false)
    }

    /// The frame a mark stored on `edge` stands in now: the stored edge while the outline has the
    /// corners it had, else the rule of the shape.
    pub(crate) fn restored(outline: &[DVec2], edge: FrameEdge) -> Option<Self> {
        let by_rule = Self::of(outline)?;
        let Some(stored) = Self::at_edge(outline, edge) else {
            return Some(by_rule);
        };
        // The corners run the other way round (REVERSE): the stored edge is the same segment
        // under another index, and the outline's direction has turned. A shape the rule does not
        // tie tells it from a mirror, which keeps the order of the corners (the rule's edge is
        // then the stored one). A stretch that makes another edge the longest does not turn the
        // direction, so it never takes this way.
        if !by_rule.tied && by_rule.edge == edge.flipped() {
            return Some(by_rule);
        }
        Some(stored)
    }

    /// The edge this frame stands on, to be stored with a picked place.
    pub(crate) fn edge(&self) -> FrameEdge {
        self.edge
    }

    /// The stored place of the drawing point `point`: along the frame edge and across it, into
    /// the slab, each as a share of that edge's length.
    pub(crate) fn spot_of(&self, point: DVec2) -> (f64, f64) {
        let offset = point - self.origin;
        (offset.dot(self.e) / self.unit, offset.dot(self.n) / self.unit)
    }

    /// The drawing point of the stored place (`u`, `v`).
    pub(crate) fn point_of(&self, u: f64, v: f64) -> DVec2 {
        self.origin + (self.e * u + self.n * v) * self.unit
    }

    /// The centroid the frame stands on (read by the tests).
    #[cfg(test)]
    pub(crate) fn origin(&self) -> DVec2 {
        self.origin
    }
}

/// What a frame is built from: the outline's corners, centroid and the sign of its area.
struct Measured<'a> {
    outline: &'a [DVec2],
    origin: DVec2,
    sign: f64,
}

impl<'a> Measured<'a> {
    fn of(outline: &'a [DVec2]) -> Option<Self> {
        let count = outline.len();
        if !(3..=FrameEdge::MAX_CORNERS).contains(&count)
            || outline.iter().any(|point| !point.is_finite())
        {
            return None;
        }
        let ring: Vec<[f64; 2]> = outline.iter().map(|point| point.to_array()).collect();
        let area = signed_area(&ring);
        if !area.is_finite() || area == 0.0 {
            return None;
        }
        let corners = outline
            .iter()
            .map(|point| PolylineVertex::straight([point.x, point.y]))
            .collect();
        let centre = Curve::Polyline(Polyline {
            vertices: corners,
            closed: true,
        })
        .enclosed_centroid()?;
        let origin = DVec2::new(centre[0], centre[1]);
        origin.is_finite().then_some(Self {
            outline,
            origin,
            sign: area.signum(),
        })
    }

    fn length(&self, index: usize) -> f64 {
        let count = self.outline.len();
        (self.outline[(index + 1) % count] - self.outline[index % count]).length()
    }

    /// The frame on edge `index`, with `e` running against the corners when `reversed`.
    fn at(&self, index: usize, reversed: bool, tied: bool) -> Option<LevelFrame> {
        let count = self.outline.len();
        let unit = self.length(index);
        if !(unit.is_finite() && unit > 0.0) {
            return None;
        }
        let along = (self.outline[(index + 1) % count] - self.outline[index]) / unit;
        Some(LevelFrame {
            origin: self.origin,
            e: if reversed { -along } else { along },
            n: DVec2::new(-along.y, along.x) * self.sign,
            unit,
            edge: FrameEdge {
                corners: u16::try_from(count).ok()?,
                index: u16::try_from(index).ok()?,
                reversed,
                clockwise: self.sign < 0.0,
            },
            tied,
        })
    }
}

/// Whether `a` is lower than `b` by x and then y, two x within `tolerance` being the same x.
fn lower(a: DVec2, b: DVec2, tolerance: f64) -> bool {
    if (a.x - b.x).abs() > tolerance {
        a.x < b.x
    } else {
        a.y < b.y - tolerance
    }
}

/// How far `point` is from the slab `outline`: 0 inside it, else the distance to the nearest
/// edge, in drawing units.
pub(crate) fn distance_from_slab(
    outline: &[DVec2],
    point: DVec2,
    tolerance: f64,
) -> Option<f64> {
    let tolerance = Tolerance::try_new(tolerance)?;
    let ring: Vec<PolylineVertex> = outline
        .iter()
        .map(|corner| PolylineVertex::straight([corner.x, corner.y]))
        .collect();
    let curve = Curve::Polyline(Polyline {
        vertices: ring,
        closed: true,
    });
    if contains(std::slice::from_ref(&curve), point.to_array(), tolerance) {
        return Some(0.0);
    }
    Some(closest_point(&curve, point.to_array()).distance)
}

/// The size of one mark in drawing units: the circle's radius and the text height.
pub(crate) struct MarkSize {
    pub(crate) radius: f64,
    pub(crate) height: f64,
}

impl MarkSize {
    pub(crate) fn of(units: Units) -> Result<Self, StructError> {
        Ok(Self {
            radius: units.cm(RADIUS_SHARE * LABEL_HEIGHT_CM)?,
            height: units.cm(LABEL_HEIGHT_CM)?,
        })
    }

    /// The width a level text of `text` takes, as the places for it are tried: a digit is about
    /// 0.65 of the text height wide. Only the search for a free place reads this.
    pub(crate) fn text_width(&self, text: &str) -> f64 {
        self.height * 0.65 * text.chars().count() as f64
    }
}

/// The drawing points the mark centred at `centre` covers, for the search for a free place: its
/// centre, the ends of its cross and the corners of its text.
pub(crate) fn mark_samples(size: &MarkSize, text: &str, centre: DVec2) -> Vec<DVec2> {
    let reach = 2.0 * size.radius;
    let width = size.text_width(text);
    let start = centre + DVec2::new(reach, size.radius);
    vec![
        centre,
        centre + DVec2::new(reach, 0.0),
        centre - DVec2::new(reach, 0.0),
        centre + DVec2::new(0.0, reach),
        centre - DVec2::new(0.0, reach),
        start,
        start + DVec2::new(width, 0.0),
        start + DVec2::new(0.0, size.height),
        start + DVec2::new(width, size.height),
    ]
}

/// The pieces of the level mark centred at `centre` in the slab's frame (`normal`, `elevation`):
/// the circle, the two cross lines, one SOLID hatch with the two quadrants and the level text. All
/// are [`PieceKind::SlabLevelMark`]; the caller gives them their layer, look and record.
pub(crate) fn mark_pieces(
    units: Units,
    centre: DVec2,
    normal: Vector3,
    elevation: f64,
    level_cm: f64,
) -> Result<Vec<(PieceKind, EntityType)>, StructError> {
    let size = MarkSize::of(units)?;
    let r = size.radius;
    let mut pieces = Vec::with_capacity(5);

    let mut circle = Circle::from_center_radius(Vector3::new(centre.x, centre.y, elevation), r);
    circle.normal = normal;
    pieces.push((PieceKind::SlabLevelMark, EntityType::Circle(circle)));

    for (from, to) in [
        (DVec2::new(-2.0 * r, 0.0), DVec2::new(2.0 * r, 0.0)),
        (DVec2::new(0.0, -2.0 * r), DVec2::new(0.0, 2.0 * r)),
    ] {
        let mut line = LwPolyline::new();
        line.vertices = [from, to]
            .iter()
            .map(|offset| {
                let point = centre + *offset;
                LwVertex::new(Vector2::new(point.x, point.y))
            })
            .collect();
        line.is_closed = false;
        line.normal = normal;
        line.elevation = elevation;
        pieces.push((PieceKind::SlabLevelMark, EntityType::LwPolyline(line)));
    }

    // The top-right and the bottom-left quadrants of the circle, filled: each a corner, a
    // quarter-circle arc and the way back.
    let mut hatch = Hatch::new();
    hatch.normal = normal;
    hatch.elevation = elevation;
    hatch.is_associative = false;
    hatch.pattern_type = HatchPatternType::Predefined;
    hatch.pattern_angle = 0.0;
    hatch.is_solid = true;
    hatch.pattern = HatchPattern::solid();
    hatch.pattern_scale = 1.0;
    for sign in [1.0, -1.0] {
        let mut edge = PolylineEdge::new(Vec::new(), true);
        edge.add_vertex(Vector2::new(centre.x, centre.y), 0.0);
        edge.add_vertex(Vector2::new(centre.x + sign * r, centre.y), QUARTER_BULGE);
        edge.add_vertex(Vector2::new(centre.x, centre.y + sign * r), 0.0);
        let mut path = BoundaryPath::with_flags(BoundaryPathFlags::from_bits(
            crate::scene::loop_path_bits(0, false),
        ));
        path.add_edge(BoundaryEdge::Polyline(edge));
        hatch.paths.push(path);
    }
    hatch.seed_points = crate::scene::Scene::hatch_seed_points(&hatch.paths);
    pieces.push((PieceKind::SlabLevelMark, EntityType::Hatch(hatch)));

    let at = Vector3::new(centre.x + 2.0 * r, centre.y + r, elevation);
    let mut text = Text::with_value(level_text(level_cm), at).with_height(size.height);
    text.style = LABEL_STYLE.to_owned();
    text.normal = normal;
    pieces.push((PieceKind::SlabLevelMark, EntityType::Text(text)));
    Ok(pieces)
}

/// The slab `handle` stands for, with the level it has now (`None` for a slab with none): the
/// slab itself, or the slab whose pick area (see [`PieceKind::SlabArea`]) it is, which selects
/// as the slab does. Anything else, and a handle that is not in the drawing, is no slab.
pub(crate) fn slab_of(source: &impl RecordSource, handle: Handle) -> Option<(Handle, Option<SlabLevel>)> {
    let doc = source.structural_document();
    let slab = match StructRecord::read(doc, handle) {
        Ok(Some(StructRecord::Piece {
            part: PieceKind::SlabArea,
            parent,
        })) => parent,
        _ => handle,
    };
    match StructRecord::read(doc, slab) {
        Ok(Some(StructRecord::Object(StructKind::Slab { level, .. }))) => Some((slab, level)),
        _ => None,
    }
}

/// The slabs among `handles`, in order and each once (a slab and its pick area selected together
/// are one slab), each with the level it has now (`None` for a slab with none). Anything else is
/// left out, and so is a handle that is not in the drawing.
pub(crate) fn slabs_of(
    source: &impl RecordSource,
    handles: &[Handle],
) -> Vec<(Handle, Option<SlabLevel>)> {
    let mut slabs: Vec<(Handle, Option<SlabLevel>)> = Vec::new();
    for slab in handles.iter().filter_map(|&handle| slab_of(source, handle)) {
        if !slabs.iter().any(|(known, _)| *known == slab.0) {
            slabs.push(slab);
        }
    }
    slabs
}

/// What STRLEVEL needs to turn a picked point into the stored place of a mark on one slab,
/// read once when the command starts so that a point can be judged as it is picked.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct SlabPick {
    outline: Vec<DVec2>,
    normal: Vector3,
    units: Units,
}

impl SlabPick {
    /// The slab `handle`'s outline and frame, or why it has none.
    pub(crate) fn of(source: &impl RecordSource, handle: Handle) -> Result<Self, StructError> {
        let doc = source.structural_document();
        let Some(EntityType::LwPolyline(poly)) = doc.get_entity(handle) else {
            return Err(StructError::NoEntity);
        };
        Ok(Self {
            outline: outline_of(poly)?,
            normal: poly.normal,
            units: Units::of(doc)?,
        })
    }

    /// The place to store for the picked world point: at most [`LEVEL_NEAR_CM`] from the slab,
    /// inside it counting as at it. A point farther away is refused with the reason.
    pub(crate) fn spot(&self, picked: DVec3) -> Result<MarkSpot, String> {
        let frame = LevelFrame::of(&self.outline)
            .ok_or_else(|| "The slab has no area to place a mark on.".to_owned())?;
        // The slab's outline is in its own plane (OCS); the picked point is in the world.
        let local = Matrix3::arbitrary_axis(self.normal).transpose()
            * Vector3::new(picked.x, picked.y, picked.z);
        let point = DVec2::new(local.x, local.y);
        let refused = |error: StructError| error.to_string();
        let tolerance = self.units.cm(TOLERANCE_CM).map_err(refused)?;
        let near = self.units.cm(LEVEL_NEAR_CM).map_err(refused)?;
        let distance = distance_from_slab(&self.outline, point, tolerance)
            .ok_or_else(|| "The slab's outline cannot be measured.".to_owned())?;
        if distance > near + tolerance {
            let away = self.units.to_cm(distance).map_err(refused)? / 100.0;
            return Err(format!(
                "The mark must be within {:.2} m of the slab (this point is {away:.2} m away).",
                LEVEL_NEAR_CM / 100.0
            ));
        }
        let (u, v) = frame.spot_of(point);
        Ok(MarkSpot::At {
            u,
            v,
            edge: frame.edge(),
        })
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LevelStep {
    /// "Select slabs:" (no slab was selected when the command started).
    Slabs,
    /// The level, in metres.
    Level,
    /// Where the mark stands (one slab with a level).
    Spot,
}

/// What Enter takes at the level prompt when no selected slab has a level: -0.30 m.
const DEFAULT_LEVEL_CM: f64 = -30.0;

/// STRLEVEL: the level of the selected slabs relative to the floor, in metres, and for one slab
/// where its mark stands. Zero takes the level off. The app does the work as one undo step
/// (`STRLEVEL_APPLY`); the command only asks.
pub(crate) struct StrLevelCommand {
    step: LevelStep,
    slabs: Vec<Handle>,
    /// What Enter takes at the level prompt.
    default_cm: f64,
    level_cm: f64,
    /// The slab the mark may be placed on, when there is exactly one.
    pick: Option<SlabPick>,
}

impl StrLevelCommand {
    /// The command for no selected slab: it asks to select them.
    pub(crate) fn selecting() -> Self {
        Self {
            step: LevelStep::Slabs,
            slabs: Vec::new(),
            default_cm: DEFAULT_LEVEL_CM,
            level_cm: 0.0,
            pick: None,
        }
    }

    /// The command for the selected `slabs`. `default_cm` is what Enter takes at the level
    /// prompt; `pick` is the one slab a mark may be placed on, and `None` for several slabs
    /// (each of them gets the default place).
    pub(crate) fn asking(slabs: Vec<Handle>, default_cm: f64, pick: Option<SlabPick>) -> Self {
        Self {
            step: LevelStep::Level,
            slabs,
            default_cm,
            level_cm: 0.0,
            pick,
        }
    }

    /// What Enter takes at the level prompt: the first slab's level when it has one, else -0.30 m.
    pub(crate) fn default_level_cm(slabs: &[(Handle, Option<SlabLevel>)]) -> f64 {
        slabs
            .first()
            .and_then(|(_, level)| level.map(|level| level.cm))
            .filter(|cm| *cm != 0.0)
            .unwrap_or(DEFAULT_LEVEL_CM)
    }

    fn apply(&self, spot: Option<MarkSpot>) -> CmdResult {
        let place = match spot {
            Some(MarkSpot::At { u, v, edge }) => format!(
                " {u} {v} {} {} {} {}",
                edge.corners,
                edge.index,
                if edge.reversed { -1 } else { 1 },
                if edge.clockwise { -1 } else { 1 }
            ),
            _ => String::new(),
        };
        CmdResult::Relaunch(
            format!("STRLEVEL_APPLY {}{place}", self.level_cm),
            self.slabs.clone(),
        )
    }

    /// The level is known: a level of 0 takes it off, several slabs take the default place, and
    /// one slab asks where its mark goes.
    fn leveled(&mut self, cm: f64) -> CmdResult {
        self.level_cm = cm;
        if cm == 0.0 || self.pick.is_none() {
            return self.apply(None);
        }
        self.step = LevelStep::Spot;
        CmdResult::NeedPoint
    }
}

impl CadCommand for StrLevelCommand {
    fn name(&self) -> &'static str {
        "STRLEVEL"
    }

    fn prompt(&self) -> String {
        match self.step {
            LevelStep::Slabs => "Select slabs:".to_owned(),
            LevelStep::Level => format!(
                "Level relative to floor (m, 0 for none) <{}>:",
                level_text(self.default_cm)
            ),
            LevelStep::Spot => "Mark position <Centre>:".to_owned(),
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == LevelStep::Slabs
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.slabs = handles;
        CmdResult::NeedPoint
    }

    fn wants_text_input(&self) -> bool {
        self.step == LevelStep::Level
    }

    fn input_kind(&self) -> InputKind {
        if self.step == LevelStep::Level {
            InputKind::FreeText
        } else {
            InputKind::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.step != LevelStep::Level {
            return None;
        }
        if text.trim().is_empty() {
            return Some(self.on_enter());
        }
        // A consumed input that still prompts answers `NeedPoint`, not `None`: the driver would
        // offer the same text to the command a second time.
        Some(match parse_level(text) {
            Ok(cm) => self.leveled(cm),
            Err(message) => CmdResult::RefuseEntry(message),
        })
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if self.step != LevelStep::Spot {
            return CmdResult::NeedPoint;
        }
        let Some(pick) = &self.pick else {
            return self.apply(None);
        };
        match pick.spot(point) {
            Ok(spot) => self.apply(Some(spot)),
            // The prompt stays: a point too far from the slab is asked for again.
            Err(message) => CmdResult::ReportError(message),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            LevelStep::Slabs if self.slabs.is_empty() => {
                CmdResult::CancelWithMessage("STRLEVEL: no slab selected.".to_owned())
            }
            LevelStep::Slabs => {
                CmdResult::Relaunch("STRLEVEL_PICKED".to_owned(), self.slabs.clone())
            }
            LevelStep::Level => self.leveled(self.default_cm),
            LevelStep::Spot => self.apply(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An outline no symmetry maps onto itself: a pentagon with five different edges.
    fn pentagon() -> Vec<DVec2> {
        vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(9.0, 0.5),
            DVec2::new(8.0, 5.0),
            DVec2::new(3.5, 7.0),
            DVec2::new(-1.0, 4.0),
        ]
    }

    fn moved(outline: &[DVec2], transform: impl Fn(DVec2) -> DVec2) -> Vec<DVec2> {
        outline.iter().map(|point| transform(*point)).collect()
    }

    fn same(a: DVec2, b: DVec2) -> bool {
        (a - b).length() < 1.0e-9 * (1.0 + a.length())
    }

    /// The place of `point` in `outline`'s frame, read back in `other`, which is `outline` after
    /// `transform`: where the frame says the mark stands after the edit.
    fn carried(
        outline: &[DVec2],
        other: &[DVec2],
    ) -> (DVec2, DVec2) {
        let point = DVec2::new(2.0, 3.0);
        let (u, v) = LevelFrame::of(outline).unwrap().spot_of(point);
        (
            LevelFrame::of(other).unwrap().point_of(u, v),
            point,
        )
    }

    #[test]
    fn a_picked_place_follows_a_move_a_rotation_a_mirror_and_a_reversal() {
        let outline = pentagon();
        let rotate = |angle: f64| {
            move |p: DVec2| {
                let (s, c) = angle.sin_cos();
                DVec2::new(p.x * c - p.y * s, p.x * s + p.y * c)
            }
        };
        let rotation = rotate(0.9);
        let cases: Vec<(&str, Vec<DVec2>, Box<dyn Fn(DVec2) -> DVec2>)> = vec![
            (
                "moved",
                moved(&outline, |p| p + DVec2::new(40.0, -17.0)),
                Box::new(|p| p + DVec2::new(40.0, -17.0)),
            ),
            (
                "rotated",
                moved(&outline, &rotation),
                Box::new(move |p| rotate(0.9)(p)),
            ),
            (
                "mirrored",
                moved(&outline, |p| DVec2::new(-p.x, p.y)),
                Box::new(|p| DVec2::new(-p.x, p.y)),
            ),
            (
                "mirrored and reversed",
                {
                    let mut flipped = moved(&outline, |p| DVec2::new(-p.x, p.y));
                    flipped.reverse();
                    flipped
                },
                Box::new(|p| DVec2::new(-p.x, p.y)),
            ),
            (
                "reversed",
                {
                    let mut reversed = outline.clone();
                    reversed.reverse();
                    reversed
                },
                Box::new(|p| p),
            ),
            (
                "started at another corner",
                {
                    let mut turned = outline.clone();
                    turned.rotate_left(2);
                    turned
                },
                Box::new(|p| p),
            ),
        ];
        for (name, after, map) in cases {
            let (found, point) = carried(&outline, &after);
            assert!(same(found, map(point)), "{name}: {found:?} vs {:?}", map(point));
        }
    }

    #[test]
    fn a_picked_place_keeps_its_proportion_when_the_slab_is_scaled() {
        let outline = pentagon();
        let scaled = moved(&outline, |p| p * 2.5 + DVec2::new(3.0, 4.0));
        let (found, point) = carried(&outline, &scaled);
        assert!(same(found, point * 2.5 + DVec2::new(3.0, 4.0)), "{found:?}");
    }

    #[test]
    fn the_frame_stands_on_the_centroid_and_the_longest_edge() {
        let outline = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(6.0, 0.0),
            DVec2::new(6.0, 4.0),
            DVec2::new(0.0, 4.0),
        ];
        let frame = LevelFrame::of(&outline).unwrap();
        assert!(same(frame.origin(), DVec2::new(3.0, 2.0)));
        // The longest edges are the two of 6; the one whose lowest end is lowest is the bottom.
        // Its neighbours are as long, so the frame runs along the order of the vertices; the
        // inside is above it.
        assert!(same(frame.point_of(0.5, 0.5), DVec2::new(6.0, 5.0)));
        assert_eq!(frame.spot_of(DVec2::new(3.0, 2.0)), (0.0, 0.0));
        // The same outline from any corner, and the other way round, gives the same frame.
        let mut other = outline.clone();
        other.rotate_left(1);
        other.reverse();
        let again = LevelFrame::of(&other).unwrap();
        assert!(same(again.point_of(0.25, 0.1), frame.point_of(0.25, 0.1)));
    }

    #[test]
    fn an_outline_with_no_area_has_no_frame() {
        let line = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(1.0, 0.0),
            DVec2::new(2.0, 0.0),
        ];
        assert!(LevelFrame::of(&line).is_none());
        assert!(LevelFrame::of(&line[..2]).is_none());
    }

    fn rectangle() -> Vec<DVec2> {
        vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(6.0, 0.0),
            DVec2::new(6.0, 4.0),
            DVec2::new(0.0, 4.0),
        ]
    }

    /// Where a place picked at `point` of `outline` stands in `after`, the outline once an edit
    /// has carried its corners (in the same order), found from the edge stored with the place.
    fn carried_by_edge(outline: &[DVec2], after: &[DVec2], point: DVec2) -> DVec2 {
        let frame = LevelFrame::of(outline).unwrap();
        let (u, v) = frame.spot_of(point);
        LevelFrame::restored(after, frame.edge())
            .unwrap()
            .point_of(u, v)
    }

    fn rotated(angle: f64) -> impl Fn(DVec2) -> DVec2 {
        let (s, c) = angle.sin_cos();
        move |p| DVec2::new(p.x * c - p.y * s, p.x * s + p.y * c)
    }

    #[test]
    fn a_rectangles_place_keeps_its_corner_after_every_rotation_mirror_and_move() {
        // A 6 x 4 slab has two equal longest edges and equal neighbours: the shape rule alone
        // would send the mark to the point-symmetric place after a turn of 180 degrees.
        let transforms: Vec<(&str, Box<dyn Fn(DVec2) -> DVec2>)> = vec![
            ("rotate 90", Box::new(rotated(std::f64::consts::FRAC_PI_2))),
            ("rotate 180", Box::new(rotated(std::f64::consts::PI))),
            ("rotate 270", Box::new(rotated(1.5 * std::f64::consts::PI))),
            ("rotate 37", Box::new(rotated(0.6458))),
            ("mirror about x", Box::new(|p| DVec2::new(p.x, -p.y))),
            ("mirror about y", Box::new(|p| DVec2::new(-p.x, p.y))),
            ("mirror about a slant", Box::new(|p| DVec2::new(p.y, p.x))),
            ("move", Box::new(|p| p + DVec2::new(13.0, -7.5))),
        ];
        let starts: [[usize; 4]; 3] = [[0, 1, 2, 3], [1, 2, 3, 0], [3, 2, 1, 0]];
        let picks = [
            DVec2::new(0.7, 0.6),
            DVec2::new(5.3, 0.4),
            DVec2::new(5.4, 3.5),
            DVec2::new(0.6, 3.3),
            DVec2::new(-0.5, -0.5),
        ];
        for start in starts {
            let outline: Vec<DVec2> = start.iter().map(|&i| rectangle()[i]).collect();
            for (name, map) in &transforms {
                let after = moved(&outline, |p| map(p));
                for pick in picks {
                    let found = carried_by_edge(&outline, &after, pick);
                    assert!(
                        same(found, map(pick)),
                        "{name}, corners {start:?}, pick {pick:?}: {found:?} vs {:?}",
                        map(pick)
                    );
                }
            }
        }
    }

    #[test]
    fn a_squares_place_keeps_its_corner_after_a_quarter_turn() {
        let square = vec![
            DVec2::new(0.0, 0.0),
            DVec2::new(5.0, 0.0),
            DVec2::new(5.0, 5.0),
            DVec2::new(0.0, 5.0),
        ];
        let pick = DVec2::new(0.4, 0.8);
        for quarter in 1..4 {
            let map = rotated(quarter as f64 * std::f64::consts::FRAC_PI_2);
            let after = moved(&square, &map);
            assert!(same(carried_by_edge(&square, &after, pick), map(pick)), "{quarter}");
        }
    }

    #[test]
    fn a_stored_edge_serves_only_while_the_outline_has_its_corners() {
        let rectangle = rectangle();
        let frame = LevelFrame::of(&rectangle).unwrap();
        let edge = frame.edge();
        assert_eq!(edge.corners, 4);
        // A corner added in the middle of the top edge: the rule frames the outline again.
        let mut more = rectangle.clone();
        more.insert(3, DVec2::new(3.0, 4.0));
        let rule = LevelFrame::of(&more).unwrap();
        let restored = LevelFrame::restored(&more, edge).unwrap();
        assert!(same(restored.point_of(0.2, 0.1), rule.point_of(0.2, 0.1)));
        // A stored edge past the outline's corners is no edge of it either.
        let few = FrameEdge {
            corners: 9,
            index: 7,
            reversed: false,
            clockwise: false,
        };
        let restored = LevelFrame::restored(&rectangle, few).unwrap();
        assert!(same(restored.point_of(0.2, 0.1), frame.point_of(0.2, 0.1)));
    }

    #[test]
    fn a_reversed_outline_keeps_the_place_when_the_shape_rule_is_unambiguous() {
        let outline = pentagon();
        let point = DVec2::new(2.0, 3.0);
        let mut reversed = outline.clone();
        reversed.reverse();
        assert!(same(carried_by_edge(&outline, &reversed, point), point));
        // A mirror keeps the order of the corners and turns the direction round: not a reversal.
        let mirrored = moved(&outline, |p| DVec2::new(-p.x, p.y));
        assert!(same(
            carried_by_edge(&outline, &mirrored, point),
            DVec2::new(-point.x, point.y)
        ));
    }

    #[test]
    fn a_stored_edge_stays_the_frame_edge_when_a_stretch_makes_another_edge_longest() {
        let outline = pentagon();
        let frame = LevelFrame::of(&outline).unwrap();
        // A corner is pulled out until another edge is the longest.
        let mut stretched = outline.clone();
        stretched[3] = DVec2::new(30.0, 40.0);
        assert_ne!(LevelFrame::of(&stretched).unwrap().edge(), frame.edge());
        let kept = LevelFrame::restored(&stretched, frame.edge()).unwrap();
        assert_eq!(kept.edge(), frame.edge(), "the edge the place was picked from");
    }

    #[test]
    fn a_typed_level_is_metres_with_a_sign() {
        assert_eq!(parse_level("-0.30"), Ok(-30.0));
        assert_eq!(parse_level("-0,3 m"), Ok(-30.0));
        assert_eq!(parse_level("+0.15M"), Ok(15.0));
        assert_eq!(parse_level("0.1255"), Ok(12.6));
        assert_eq!(parse_level("10"), Ok(1000.0));
        assert_eq!(parse_level(""), Ok(0.0));
        assert_eq!(parse_level("  "), Ok(0.0));
        assert_eq!(parse_level("0"), Ok(0.0));
        for bad in ["abc", "10.01", "-11", "1e9", "nan"] {
            assert!(parse_level(bad).is_err(), "{bad}");
        }
        assert_eq!(
            parse_level("11").unwrap_err(),
            "The slab level must be a number of metres from -10 to 10 (got 11)."
        );
    }
}
