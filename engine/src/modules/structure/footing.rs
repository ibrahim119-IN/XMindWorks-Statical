//! The FOOTING tool and the isolated footing (SD1 step 5a, `plan/phases/SD1.md`).
//!
//! A footing is a closed rectangle on `STR FTG`, the reinforced footing's outline B x L, carrying
//! its `TYREX_STRUCT` record ([`crate::structural::StructKind::Footing`]). Its first edge runs
//! along B. Drawing-only pieces, each linked to the rectangle by its `Piece` record, follow the
//! reference's framing plan (OUTPUT-REFERENCE.md "Footings (28-29)", page 28): the footing's name
//! (red, lower left), a thin circle with its depth in millimetres (red, upper right), the level
//! of its top (`T.O.F = +7.25`, the wording of page 29) in the level mark of the slab, and a faint
//! solid pick fill. The plain concrete (PC) base is not on page 28 (page 29's section shows it):
//! it is a dashed outline on its own layer, `STR FTG PC`, which the engineer can switch off. It
//! is not built here: footings whose PC outlines overlap or touch share one merged PC outline,
//! which [`super::footing_pc`] keeps after every change.
//!
//! Levels (the engineer, 2026-11-17). The founding level is the TOP of the reinforced footing
//! (T.O.F), which is the bottom of the column on it. The record keeps it, or none for the
//! project's founding level of the floors table. The footing's underside (B.O.F) is the founding
//! level minus the depth, and the underside of its PC base is the B.O.F minus the PC thickness
//! ([`levels`]): founding -1.50, depth 50 cm, PC 10 cm give T.O.F -1.50, B.O.F -2.00 and PC
//! bottom -2.10.
//!
//! The same builder makes the preview, the commit and the regeneration after a record change, so
//! they agree. Reinforcement, the footing schedule and the section are step 5b.

use codec::entities::{Circle, LwPolyline, Text};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::DVec2;

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, SelectionEntity, WorkingPlane};
use crate::modules::structure::column::{self, outline_about};
use crate::modules::structure::labels::{LABEL_HEIGHT_CM, LABEL_STYLE};
use crate::modules::structure::level::{mark_pieces, MarkSize};
use crate::modules::structure::slab::Units;
use crate::structural::footing_shape;
use crate::structural::record::{checked_footing_name, checked_founding, checked_pc_length};
use crate::structural::units::{parse_cm, parse_number};
use crate::structural::{
    self, floors, level_text, size_text, PieceKind, StructError, StructKind, StructRecord,
    StructuralCommit,
};

inventory::submit!(crate::command::CommandRegistration {
    names: &["STRFOOTING"]
});

/// The sizes a new footing starts with, in cm. These are placeholders of drafting practice, not
/// values of ECP 203-2025 or ACI 318-25: the engineer sets every one of them in the palette
/// before placing, and they are kept for the next footing. The footing is sized by design (the
/// bearing check and the shear checks of its clauses are not made here).
pub const DEFAULT_WIDTH_CM: f64 = 200.0;
pub const DEFAULT_LENGTH_CM: f64 = 200.0;
pub const DEFAULT_DEPTH_CM: f64 = 50.0;
/// How far the plain concrete base projects beyond the footing on each side, in cm: 100 mm, as
/// the reference's section draws it (page 29, "100 | 2600 | 100"). Drafting practice, not a code
/// value; the engineer edits it. The kit's own default is 50 mm (`PC_OVERHANG_M`).
pub const DEFAULT_PC_PROJECTION_CM: f64 = 10.0;
/// The thickness of the plain concrete base, in cm: 100 mm, as page 29's section draws it.
/// Drafting practice, not a code value; the engineer edits it.
pub const DEFAULT_PC_THICKNESS_CM: f64 = 10.0;

/// The levels of a footing, in metres, as the record and the project give them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FootingLevels {
    /// The top of the reinforced footing (T.O.F), which is the bottom of the column it carries:
    /// the footing's own founding level, else the project's.
    pub top: f64,
    /// The underside of the reinforced footing (B.O.F): the T.O.F minus the depth.
    pub bottom: f64,
    /// The underside of the PC base: the B.O.F minus the PC thickness.
    pub pc_bottom: f64,
}

/// The levels of a footing record, with `project_founding` (metres) for a footing that has no
/// founding level of its own; `None` when neither is stated. Millimetre arithmetic, so the
/// metres are exact to the millimetre. Drafting data: no clause of ACI 318-25 applies.
pub fn levels(kind: &StructKind, project_founding: Option<f64>) -> Option<FootingLevels> {
    let StructKind::Footing {
        depth_cm,
        pc_thickness_cm,
        founding_m,
        ..
    } = kind
    else {
        return None;
    };
    let top_mm = ((*founding_m).or(project_founding)? * 1000.0).round();
    let bottom_mm = top_mm - (depth_cm * 10.0).round();
    let pc_bottom_mm = bottom_mm - (pc_thickness_cm * 10.0).round();
    Some(FootingLevels {
        top: top_mm / 1000.0,
        bottom: bottom_mm / 1000.0,
        pc_bottom: pc_bottom_mm / 1000.0,
    })
}

/// The pose of a footing in the drawing: where its centre is, which way its B edge runs, and the
/// plane (normal and elevation) its outline lies in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Frame {
    pub(crate) centre: DVec2,
    pub(crate) along: DVec2,
    pub(crate) normal: Vector3,
    pub(crate) elevation: f64,
}

impl Frame {
    fn across(self) -> DVec2 {
        DVec2::new(-self.along.y, self.along.x)
    }

    /// The point `x` along B and `y` across it from the centre.
    fn at(self, x: f64, y: f64) -> DVec2 {
        self.centre + self.along * x + self.across() * y
    }

    fn point(self, at: DVec2) -> Vector3 {
        Vector3::new(at.x, at.y, self.elevation)
    }
}

/// The footing's outline and its drawing-only pieces, in the order they are drawn.
pub(crate) struct Built {
    pub(crate) outline: LwPolyline,
    pub(crate) pieces: Vec<(PieceKind, EntityType)>,
}

fn text_at(
    frame: Frame,
    at: DVec2,
    value: String,
    height: f64,
) -> Text {
    let mut text = Text::with_value(value, frame.point(at)).with_height(height);
    text.style = LABEL_STYLE.to_owned();
    text.normal = frame.normal;
    text.rotation = frame.along.y.atan2(frame.along.x);
    text
}

/// `frame` turned by its nearest quarter ([`view_quarter`]) so its B runs nearest +x, with the
/// half sizes along and across the turned frame.
fn upright(frame: Frame, half_b: f64, half_l: f64) -> (Frame, f64, f64) {
    let a = frame.along;
    let quarter = view_quarter(a);
    let along = match quarter {
        0 => a,
        1 => DVec2::new(a.y, -a.x),
        2 => -a,
        _ => DVec2::new(-a.y, a.x),
    };
    let (half_b, half_l) = if quarter % 2 == 0 { (half_b, half_l) } else { (half_l, half_b) };
    (Frame { along, ..frame }, half_b, half_l)
}

/// The footing `kind` at `frame`: the reinforced outline and the pieces of the plan. The T.O.F
/// mark is drawn only when a founding level is known (the footing's own or `project_founding`).
/// The PC base is not a piece of the footing alone: see [`super::footing_pc`].
pub(crate) fn build(
    units: Units,
    frame: Frame,
    kind: &StructKind,
    project_founding: Option<f64>,
) -> Result<Built, StructError> {
    let StructKind::Footing {
        width_cm,
        length_cm,
        depth_cm,
        name,
        polygon,
        ..
    } = kind
    else {
        return Err(StructError::Malformed);
    };
    let (b, l) = (units.cm(*width_cm)?, units.cm(*length_cm)?);
    // The outline: the four corners of B x L, or the record's polygon (corners in cm from the lower-left of its box) about
    // the frame's centre.
    let corners: Vec<DVec2> = match polygon {
        Some(points) => points
            .iter()
            .map(|point| Ok(frame.at(units.cm(point[0])? - b / 2.0, units.cm(point[1])? - l / 2.0)))
            .collect::<Result<Vec<_>, StructError>>()?,
        None => outline_about(frame.centre, frame.along, b, l).to_vec(),
    };
    let mut outline = closed_polyline_points(&corners, frame.elevation);
    outline.normal = frame.normal;
    let mut pieces: Vec<(PieceKind, EntityType)> = Vec::new();

    let h = units.cm(LABEL_HEIGHT_CM)?;
    // The texts stand as the drawing is read: from here on `frame` is the footing's frame turned by
    // its nearest quarter (the same rectangle, B and L swapped on an odd quarter), so a strip whose
    // B runs across its row, or a footing whose B points down or left, still reads left to right
    // (trial G1, 2026-11-17: the strip's name and depth were drawn turned a quarter).
    let (frame, half_b, half_l) = upright(frame, b / 2.0, l / 2.0);
    // Where the texts stand: the footing's box for a rectangle; for a polygon the box of its largest rectangle, so they stay
    // on the concrete (never in a notch).
    let (u0, u1, v0, v1) = match polygon {
        None => (-half_b, half_b, -half_l, half_l),
        Some(_) => {
            let centred: Vec<DVec2> = corners.iter().map(|corner| DVec2::new((*corner - frame.centre).dot(frame.along), (*corner - frame.centre).dot(frame.across()))).collect();
            let rect = footing_shape::rects(&centred)
                .into_iter()
                .max_by(|a, b| ((a[2] - a[0]) * (a[3] - a[1])).total_cmp(&((b[2] - b[0]) * (b[3] - b[1]))))
                .ok_or(StructError::NotARectangle)?;
            (rect[0], rect[2], rect[1], rect[3])
        }
    };

    // The name, inside the footing at its lower left.
    pieces.push((
        PieceKind::FootingName,
        EntityType::Text(text_at(
            frame,
            frame.at(u0 + 0.4 * h, v0 + 0.4 * h),
            name.clone(),
            h,
        )),
    ));

    // The depth in millimetres, in a thin circle at the upper right.
    let depth_text = format!("{}", (depth_cm * 10.0).round() as i64);
    let r = 1.3 * h;
    let centre = frame.at(u1 - r - 0.3 * h, v1 - r - 0.3 * h);
    let mut circle = Circle::from_center_radius(frame.point(centre), r);
    circle.normal = frame.normal;
    pieces.push((PieceKind::FootingDepth, EntityType::Circle(circle)));
    let width = 0.65 * h * depth_text.chars().count() as f64;
    let start = centre - frame.along * (width / 2.0) - frame.across() * (h / 2.0);
    pieces.push((
        PieceKind::FootingDepth,
        EntityType::Text(text_at(frame, start, depth_text, h)),
    ));

    // The level of the top of the footing, in the slab's level mark, inside its upper left, in the
    // reference's wording `T.O.F = +7.25` (page 29).
    if let Some(levels) = levels(kind, project_founding) {
        let size = MarkSize::of(units)?;
        let mark = frame.at(u0 + 2.0 * size.radius, v1 - 3.0 * size.radius);
        for (_, mut piece) in mark_pieces(units, mark, frame.normal, frame.elevation, levels.top * 100.0)? {
            if let EntityType::Text(text) = &mut piece {
                text.value = format!("T.O.F = {}", level_text(levels.top * 100.0));
            }
            pieces.push((PieceKind::FootingLevel, piece));
        }
    }

    // The pick fill: a click anywhere inside the footing finds it.
    let ring: Vec<Vector2> = corners.iter().map(|c| Vector2::new(c.x, c.y)).collect();
    pieces.push((
        PieceKind::FootingArea,
        EntityType::Hatch(structural::hatch::area_hatch(&ring, frame.normal, frame.elevation)),
    ));
    Ok(Built { outline, pieces })
}

/// The footing `kind` as a commit: its outline with the record on it, and its pieces.
pub(crate) fn footing_commit(
    units: Units,
    frame: Frame,
    kind: StructKind,
    project_founding: Option<f64>,
) -> Result<StructuralCommit, StructError> {
    let built = build(units, frame, &kind, project_founding)?;
    let mut outline = built.outline;
    outline.common.layer = structural::layer_for(&kind);
    StructRecord::Object(kind).write_xdata(&mut outline.common.extended_data)?;
    Ok(StructuralCommit {
        object: EntityType::LwPolyline(outline),
        replaces: None,
        pieces: built.pieces,
    })
}

/// The footings an Apply of the foundations plan creates (plan_footings.rs): each one the builder STRFOOTING uses,
/// The pose of the footing outline `poly`: its centre, and the direction of its first edge (B).
/// `None` for an outline that is not a closed rectangle.
pub(crate) fn frame_of(poly: &LwPolyline) -> Option<Frame> {
    if column::read_rectangle(poly).is_err() {
        return outline_of(poly).map(|(frame, _)| frame);
    }
    let mut points = column::positions(poly);
    if points.len() == 5 && (points[4] - points[0]).length() <= 1.0e-9 * (1.0 + points[0].length()) {
        points.pop();
    }
    let [a, b, c, d] = points[..] else {
        return None;
    };
    let along = (b - a).normalize_or_zero();
    (along != DVec2::ZERO).then_some(Frame {
        centre: (a + b + c + d) / 4.0,
        along,
        normal: poly.normal,
        elevation: poly.elevation,
    })
}

/// The pose and the outline of a footing outline that is not a rectangle: a closed polyline of straight edges that are
/// alternately horizontal and vertical in its own frame (an L, a T, any rectilinear polygon, at any angle), six corners at
/// least. The frame's B runs along the first edge of the polygon taken from its canonical corner
/// ([`footing_shape::canonical_start`]), so a footing is the same footing wherever it is drawn and however its outline
/// begins; its centre is the centre of the polygon's box in that frame. The outline comes back counter-clockwise from that
/// corner, in the drawing's coordinates. `None` for anything that is not such a polygon.
pub(crate) fn outline_of(poly: &LwPolyline) -> Option<(Frame, Vec<DVec2>)> {
    if poly.vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return None;
    }
    let mut points = column::positions(poly);
    if points.iter().any(|point| !point.is_finite()) {
        return None;
    }
    if points.len() > 1 && (points[points.len() - 1] - points[0]).length() <= 1.0e-9 * (1.0 + points[0].length()) {
        points.pop();
    } else if !poly.is_closed {
        return None;
    }
    if points.len() < 6 {
        return None;
    }
    let (low, high) = footing_shape::bounds(&points);
    let exact = footing_shape::regularize_turned(&points, 1.0e-6 * (high - low).max_element().max(1.0e-9)).ok()?;
    let start = footing_shape::canonical_start(&exact);
    let (pose, _) = footing_shape::local_from(&exact, start);
    let ordered: Vec<DVec2> = (0..exact.len()).map(|index| exact[(start + index) % exact.len()]).collect();
    Some((Frame { centre: pose.centre, along: pose.along, normal: poly.normal, elevation: poly.elevation }, ordered))
}

/// The corners of a footing outline polygon as its record holds them: centimetres from the lower-left corner of its box in
/// the frame, counter-clockwise from the frame's first corner. `world` is the outline [`outline_of`] gives.
pub(crate) fn polygon_record(units: Units, frame: Frame, world: &[DVec2]) -> Result<Vec<[f64; 2]>, StructError> {
    let local: Vec<DVec2> = world
        .iter()
        .map(|point| {
            let offset = *point - frame.centre;
            Ok(DVec2::new(units.to_cm(offset.dot(frame.along))?, units.to_cm(offset.dot(frame.across()))?))
        })
        .collect::<Result<_, StructError>>()?;
    let (low, _) = footing_shape::bounds(&local);
    let tenths = footing_shape::snapped(&local.iter().map(|point| *point - low).collect::<Vec<_>>(), footing_shape::SNAP_CM);
    Ok(tenths.iter().map(|point| [point.x, point.y]).collect())
}

/// A closed, straight-sided LWPOLYLINE through `corners` at `elevation`.
fn closed_polyline_points(corners: &[DVec2], elevation: f64) -> LwPolyline {
    LwPolyline {
        vertices: corners
            .iter()
            .map(|corner| codec::entities::LwVertex::new(Vector2::new(corner.x, corner.y)))
            .collect(),
        elevation,
        is_closed: true,
        ..Default::default()
    }
}

/// The project's founding level of the floors table, in metres, when it is stated.
pub(crate) fn project_founding(doc: &CadDocument) -> Option<f64> {
    floors::read(doc).ok().flatten().and_then(|table| table.founding)
}

/// What regenerating a footing writes: the entities it replaces in place, the pieces it adds and
/// the pieces it erases.
#[derive(Default)]
pub(crate) struct FootingPlan {
    pub(crate) replacements: Vec<(Handle, EntityType)>,
    pub(crate) additions: Vec<EntityType>,
    pub(crate) removals: Vec<Handle>,
}

fn is_footing_part(part: PieceKind) -> bool {
    // The PC base is not one of them: the merged PC outline belongs to a group of footings.
    matches!(
        part,
        PieceKind::FootingName
            | PieceKind::FootingDepth
            | PieceKind::FootingLevel
            | PieceKind::FootingArea
    )
}

/// Rebuild the footing `handle` from its record about the centre and direction of its outline as
/// it stands in the drawing (the record wins over the outline's size, as a column's does). The
/// pieces are matched by part and by order of handle; a part that is no longer drawn (the level
/// mark when no founding level is known) is erased, one that is new is added.
pub(crate) fn plan_regenerate(
    source: &impl structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<FootingPlan, StructError> {
    let StructRecord::Object(kind @ StructKind::Footing { .. }) = record else {
        return Ok(FootingPlan::default());
    };
    let doc = source.structural_document();
    let Some(EntityType::LwPolyline(poly)) = doc.get_entity(handle) else {
        return Err(StructError::NotARectangle);
    };
    let frame = frame_of(poly).ok_or(StructError::NotARectangle)?;
    let units = Units::of(doc)?;
    let built = build(units, frame, kind, project_founding(doc))?;

    let mut plan = FootingPlan::default();
    let mut object = poly.clone();
    object.vertices = built.outline.vertices;
    object.is_closed = true;
    record.write_xdata(&mut object.common.extended_data)?;
    plan.replacements
        .push((handle, EntityType::LwPolyline(object)));

    let mut existing: Vec<(Handle, PieceKind)> = column::piece_records(source, handle)
        .into_iter()
        .filter(|(piece, part, _)| is_footing_part(*part) && !column::piece_is_held(source, *piece))
        .map(|(piece, part, _)| (piece, part))
        .collect();
    existing.sort_by_key(|(piece, _)| piece.value());
    let mut used: Vec<Handle> = Vec::new();
    for (part, mut piece) in built.pieces {
        let old = existing.iter().find(|(old, old_part)| {
            *old_part == part
                && !used.contains(old)
                && doc.get_entity(*old).is_some_and(|entity| {
                    std::mem::discriminant(entity) == std::mem::discriminant(&piece)
                })
        });
        match old {
            Some(&(old, _)) => {
                used.push(old);
                plan.replacements.push((old, piece));
            }
            None => {
                piece.common_mut().layer = structural::piece_layer(part).to_owned();
                StructRecord::Piece {
                    part,
                    parent: handle,
                }
                .write_xdata(&mut piece.common_mut().extended_data)?;
                plan.additions.push(piece);
            }
        }
    }
    plan.removals = existing
        .into_iter()
        .map(|(piece, _)| piece)
        .filter(|piece| !used.contains(piece))
        .collect();
    Ok(plan)
}

/// The footings of the drawing: handle, record and outline corners (drawing units; four for a rectangle, in the order of
/// the outline; the polygon's corners counter-clockwise from its frame's first corner for an L or any other outline,
/// [`outline_of`]). A footing whose outline is neither is left out.
pub(crate) fn footings(doc: &CadDocument) -> Vec<(Handle, StructKind, Vec<DVec2>)> {
    let mut found = Vec::new();
    for entity in doc.model_space_entities() {
        let EntityType::LwPolyline(poly) = entity else {
            continue;
        };
        let Ok(Some(StructRecord::Object(kind @ StructKind::Footing { .. }))) =
            StructRecord::from_xdata(&poly.common.extended_data)
        else {
            continue;
        };
        if column::read_rectangle(poly).is_err() {
            if let Some((_, points)) = outline_of(poly) {
                found.push((poly.common.handle, kind, points));
            }
            continue;
        }
        if frame_of(poly).is_none() {
            continue;
        }
        let mut points = column::positions(poly);
        if points.len() == 5 {
            points.pop();
        }
        if points.len() == 4 {
            found.push((poly.common.handle, kind, points));
        }
    }
    found
}

/// Whether `point` is inside (or on) the outline `corners` of a footing: [`rectangle_contains`] for four corners, else the
/// polygon's own containment.
pub(crate) fn outline_contains(corners: &[DVec2], point: DVec2, slack: f64) -> bool {
    match <&[DVec2; 4]>::try_from(corners) {
        Ok(rectangle) => rectangle_contains(rectangle, point, slack),
        Err(_) => footing_shape::contains(corners, point, slack),
    }
}

/// Whether `point` is inside (or on) the rectangle `corners`.
pub(crate) fn rectangle_contains(corners: &[DVec2; 4], point: DVec2, slack: f64) -> bool {
    let along = corners[1] - corners[0];
    let across = corners[3] - corners[0];
    let (la, lc) = (along.length(), across.length());
    if la <= 0.0 || lc <= 0.0 {
        return false;
    }
    let offset = point - corners[0];
    let (u, v) = (offset.dot(along) / la, offset.dot(across) / lc);
    u >= -slack && u <= la + slack && v >= -slack && v <= lc + slack
}

/// The sides of a footing whose projection is set on its own, in the footing's axes: B runs along
/// the direction of its first edge (left to right), L across it (bottom to top).
pub const PROJECTION_SIDES: [&str; 4] = ["Left", "Right", "Bottom", "Top"];

/// A projection at or under this many centimetres is none: that side of the footing is flush with
/// the column face, the footing is a neighbour (property-line) footing on that side.
pub const FLUSH_CM: f64 = 0.5;

/// The projections of a footing past the columns it carries, from the faces of those columns (the
/// rectangle that encloses them in the footing's axes) to its edges, in the units of the points:
/// left (-B), right (+B), bottom (-L) and top (+L), in [`PROJECTION_SIDES`] order. The footing is
/// `b` along the unit vector `along` and `l` across it about `centre`. `None` when it carries no
/// column. Drafting geometry: no ACI 318-25 or ECP 203-2025 clause applies.
pub fn projections(centre: DVec2, along: DVec2, b: f64, l: f64, columns: &[Vec<DVec2>]) -> Option<[f64; 4]> {
    let across = DVec2::new(-along.y, along.x);
    let (mut u_low, mut u_high, mut v_low, mut v_high) =
        (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
    for point in columns.iter().flatten() {
        let offset = *point - centre;
        let (u, v) = (offset.dot(along), offset.dot(across));
        u_low = u_low.min(u);
        u_high = u_high.max(u);
        v_low = v_low.min(v);
        v_high = v_high.max(v);
    }
    u_low.is_finite().then(|| {
        [u_low + b / 2.0, b / 2.0 - u_high, v_low + l / 2.0, l / 2.0 - v_high]
    })
}

/// The footing whose projection `side` (in [`PROJECTION_SIDES`] order) is `value` and whose other
/// three are kept: only that edge moves, so the opposite edge stays where it is. Returns the new
/// centre, B and L.
pub fn with_projection(
    centre: DVec2,
    along: DVec2,
    b: f64,
    l: f64,
    now: [f64; 4],
    side: usize,
    value: f64,
) -> (DVec2, f64, f64) {
    let across = DVec2::new(-along.y, along.x);
    let (mut u_low, mut u_high, mut v_low, mut v_high) = (-b / 2.0, b / 2.0, -l / 2.0, l / 2.0);
    match side {
        0 => u_low += now[0] - value,
        1 => u_high += value - now[1],
        2 => v_low += now[2] - value,
        3 => v_high += value - now[3],
        _ => {}
    }
    let centre = centre + along * ((u_low + u_high) / 2.0) + across * ((v_low + v_high) / 2.0);
    (centre, u_high - u_low, v_high - v_low)
}

/// The side named `text` (`Left`, `Right`, `Bottom` or `Top`, any case) and its projection in cm
/// from `Side=cm` (or `Side cm`), as the palette's footing picture sends it.
pub fn parse_projection(text: &str) -> Result<(usize, f64), String> {
    let refusal = || format!("Projection: expected Left, Right, Bottom or Top and a size in cm (Left=50), not \"{}\".", text.trim());
    let (name, value) = text
        .trim()
        .split_once(|c: char| c == '=' || c.is_whitespace())
        .ok_or_else(refusal)?;
    let side = PROJECTION_SIDES
        .iter()
        .position(|known| known.eq_ignore_ascii_case(name.trim()))
        .ok_or_else(refusal)?;
    let cm: f64 = value.trim().parse().map_err(|_| refusal())?;
    if !cm.is_finite() || cm < 0.0 {
        return Err("Projection: a projection is 0 cm (flush with the column face, a neighbour footing) or more.".to_owned());
    }
    Ok((side, cm))
}

/// The words for the flush sides of a footing (`projections` in cm): `None` when every side
/// projects, else `Neighbour footing (left side)` or `Corner neighbour footing (left and top sides)`.
pub fn neighbour_text(projections: &[f64; 4]) -> Option<String> {
    let flush: Vec<&str> = (0..4)
        .filter(|&side| projections[side] <= FLUSH_CM)
        .map(|side| PROJECTION_SIDES[side])
        .collect();
    let corner = flush.len() == 2 && (flush.contains(&"Left") || flush.contains(&"Right"))
        && (flush.contains(&"Bottom") || flush.contains(&"Top"));
    let sides = flush.iter().map(|side| side.to_ascii_lowercase()).collect::<Vec<_>>();
    match sides.len() {
        0 => None,
        1 => Some(format!("Neighbour footing ({} side)", sides[0])),
        _ => Some(format!(
            "{} footing ({} sides)",
            if corner { "Corner neighbour" } else { "Neighbour" },
            sides.join(" and ")
        )),
    }
}

/// The quarter turn (0 to 3) nearest the footing's B direction `along`: the palette draws the
/// footing turned by it, so the picture stands as the footing does in the drawing and its Left,
/// Right, Bottom and Top are the sides the engineer sees there.
pub fn view_quarter(along: DVec2) -> usize {
    ((along.y.atan2(along.x) / std::f64::consts::FRAC_PI_2).round() as i64).rem_euclid(4) as usize
}

/// The footing side ([`PROJECTION_SIDES`], in the footing's own axes) of each side of the picture,
/// for each quarter turn: with B along +y (a quarter) the picture's left is the footing's top
/// (+v = -x), its right the bottom, its bottom the left (-u = -y) and its top the right.
pub const VIEW_TO_FOOTING: [[usize; 4]; 4] = [[0, 1, 2, 3], [3, 2, 0, 1], [1, 0, 3, 2], [2, 3, 1, 0]];

/// A point `u` along B and `v` across it, in the picture turned by `quarter`.
pub fn view_point(quarter: usize, u: f64, v: f64) -> [f64; 2] {
    match quarter % 4 {
        0 => [u, v],
        1 => [-v, u],
        2 => [-u, -v],
        _ => [v, -u],
    }
}

/// Refuse a new footing whose centre is inside/// Refuse a new footing whose centre is inside a footing the drawing already has: a column stands
/// on one footing. Anything else passes.
pub(crate) fn check_free(doc: &CadDocument, commit: &StructuralCommit) -> Result<(), String> {
    if commit.replaces.is_some() {
        return Ok(());
    }
    let EntityType::LwPolyline(poly) = &commit.object else {
        return Ok(());
    };
    if !matches!(
        StructRecord::from_xdata(&poly.common.extended_data),
        Ok(Some(StructRecord::Object(StructKind::Footing { .. })))
    ) {
        return Ok(());
    }
    let Some(frame) = frame_of(poly) else {
        return Ok(());
    };
    for (_, kind, corners) in footings(doc) {
        if outline_contains(&corners, frame.centre, 0.0) {
            let StructKind::Footing { name, .. } = kind else {
                continue;
            };
            return Err(format!(
                "Footing {name} already stands under this column; edit it in the palette instead."
            ));
        }
    }
    Ok(())
}

/// The sizes the next footing is drawn with. Kept for the session.
#[derive(Debug, Clone, PartialEq)]
pub struct FootingSettings {
    pub width_cm: f64,
    pub length_cm: f64,
    pub depth_cm: f64,
    pub pc_projection_cm: f64,
    pub pc_thickness_cm: f64,
    /// The footing's name; `None` names it automatically (a footing of the same sizes takes the
    /// name of the one already drawn, else the next free F1, F2...).
    pub name: Option<String>,
    /// The founding level in metres; `None` is the project's.
    pub founding_m: Option<f64>,
}

impl Default for FootingSettings {
    fn default() -> Self {
        Self {
            width_cm: DEFAULT_WIDTH_CM,
            length_cm: DEFAULT_LENGTH_CM,
            depth_cm: DEFAULT_DEPTH_CM,
            pc_projection_cm: DEFAULT_PC_PROJECTION_CM,
            pc_thickness_cm: DEFAULT_PC_THICKNESS_CM,
            name: None,
            founding_m: None,
        }
    }
}

impl FootingSettings {
    /// The record for a footing named `name`.
    pub(crate) fn kind(&self, name: String) -> StructKind {
        StructKind::Footing {
            width_cm: self.width_cm,
            length_cm: self.length_cm,
            depth_cm: self.depth_cm,
            pc_projection_cm: self.pc_projection_cm,
            pc_thickness_cm: self.pc_thickness_cm,
            name,
            founding_m: self.founding_m,
            bars: None,
            polygon: None,
        }
    }
}

/// A footing the drawing has (or the tool just drew): what a new footing's automatic name is
/// chosen against.
#[derive(Debug, Clone, PartialEq)]
pub struct KnownFooting {
    pub name: String,
    pub width_cm: f64,
    pub length_cm: f64,
    pub depth_cm: f64,
    pub pc_projection_cm: f64,
    pub pc_thickness_cm: f64,
    /// Its reinforcement: a footing's type is its sizes and its bars, as a column's is its
    /// section and its bars (the engineer 2026-11-16).
    pub bars: Option<crate::structural::record::FootingBars>,
}

impl KnownFooting {
    /// Whether `other` is a footing of the same type: the same sizes, PC base and reinforcement.
    pub fn same_type(&self, other: &Self) -> bool {
        self.width_cm == other.width_cm
            && self.length_cm == other.length_cm
            && self.depth_cm == other.depth_cm
            && self.pc_projection_cm == other.pc_projection_cm
            && self.pc_thickness_cm == other.pc_thickness_cm
            && self.bars == other.bars
    }

    pub(crate) fn of(kind: &StructKind) -> Option<Self> {
        let StructKind::Footing {
            width_cm,
            length_cm,
            depth_cm,
            pc_projection_cm,
            pc_thickness_cm,
            name,
            bars,
            ..
        } = kind
        else {
            return None;
        };
        Some(Self {
            name: name.clone(),
            width_cm: *width_cm,
            length_cm: *length_cm,
            depth_cm: *depth_cm,
            pc_projection_cm: *pc_projection_cm,
            pc_thickness_cm: *pc_thickness_cm,
            bars: *bars,
        })
    }
}

/// The prefix of a combined footing's name (`CF1`, `CF2`): ExtremeBIM's mark category CF, kept
/// apart from the isolated F and the strip SF (`FootingTypes.cs:18-19`; the categories never mix,
/// `FootingMarks.cs:72-75`).
pub const COMBINED_PREFIX: &str = "CF";

/// The name of a strip footing: `SF` and a number (ExtremeBIM's strip marks, `FootingTypes.cs:19`).
pub const STRIP_PREFIX: &str = "SF";

fn in_series(name: &str, prefix: &str) -> bool {
    name.strip_prefix(prefix)
        .is_some_and(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit()))
}

/// Whether `name` is a combined footing's automatic name: `CF` and a number.
pub fn is_combined_name(name: &str) -> bool {
    in_series(name, COMBINED_PREFIX)
}

/// Whether `name` is a strip footing's automatic name: `SF` and a number.
pub fn is_strip_name(name: &str) -> bool {
    in_series(name, STRIP_PREFIX)
}

/// `prefix` and the least number no known footing's name of that series uses.
fn series_name(prefix: &str, known: &[KnownFooting]) -> String {
    let used: Vec<u32> = known
        .iter()
        .filter_map(|footing| footing.name.strip_prefix(prefix)?.parse().ok())
        .collect();
    let number = (1..).find(|number| !used.contains(number)).unwrap_or(1);
    format!("{prefix}{number}")
}

/// The automatic name of a footing of `settings`: the name of a known isolated footing of the same
/// sizes, else `F` and the least number no known footing's name uses. A combined footing's name
/// (`CF1`) is never taken for an isolated type.
pub fn automatic_name(settings: &FootingSettings, known: &[KnownFooting]) -> String {
    if let Some(same) = known.iter().find(|footing| {
        !is_combined_name(&footing.name)
            && !is_strip_name(&footing.name)
            && footing.width_cm == settings.width_cm
            && footing.length_cm == settings.length_cm
            && footing.depth_cm == settings.depth_cm
            && footing.pc_projection_cm == settings.pc_projection_cm
            && footing.pc_thickness_cm == settings.pc_thickness_cm
            // A new footing has no reinforcement yet: it is of a type with none.
            && footing.bars.is_none()
    }) {
        return same.name.clone();
    }
    let used: Vec<u32> = known
        .iter()
        .filter_map(|footing| footing.name.strip_prefix('F')?.parse().ok())
        .collect();
    let number = (1..).find(|number| !used.contains(number)).unwrap_or(1);
    format!("F{number}")
}

/// The name an edited footing `me` takes when its type changed (its sizes, PC base or reinforcement):
/// the name of a footing of its new type among `known` (every other footing, as edited); else, when a
/// footing of its old type keeps its name among `left` (the footings not edited), `F` and the least
/// number no footing of `known` uses; else `None`, its own name stays. A combined or strip footing is
/// one of its place and keeps its name.
pub fn retyped_name(me: &KnownFooting, left: &[KnownFooting], known: &[KnownFooting]) -> Option<String> {
    if is_combined_name(&me.name) || is_strip_name(&me.name) {
        return None;
    }
    let isolated = |footing: &&KnownFooting| !is_combined_name(&footing.name) && !is_strip_name(&footing.name);
    if let Some(same) = known.iter().filter(isolated).find(|footing| footing.same_type(me)) {
        return (same.name != me.name).then(|| same.name.clone());
    }
    if left.iter().any(|footing| footing.name == me.name) {
        let mut used = known.to_vec();
        used.push(me.clone());
        return Some(series_name("F", &used));
    }
    None
}

/// The name of a new combined footing: `CF` and the least number no known footing's name uses.
/// A combined footing is one of its place, so it never reuses a name by its sizes.
pub fn combined_name(known: &[KnownFooting]) -> String {
    series_name(COMBINED_PREFIX, known)
}

/// The name of a new strip footing: `SF` and the least number no known footing's name uses.
pub fn strip_name(known: &[KnownFooting]) -> String {
    series_name(STRIP_PREFIX, known)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Field {
    Width,
    Length,
    Depth,
    Projection,
    PcThickness,
    Name,
    Founding,
}

impl Field {
    fn of(word: &str) -> Option<Self> {
        Some(match word.trim().to_ascii_uppercase().as_str() {
            "B" | "WIDTH" => Self::Width,
            "L" | "LENGTH" => Self::Length,
            "D" | "DEPTH" => Self::Depth,
            "P" | "PROJECTION" => Self::Projection,
            "T" | "PCTHICKNESS" => Self::PcThickness,
            "N" | "NAME" => Self::Name,
            "F" | "FOUNDING" => Self::Founding,
            _ => return None,
        })
    }

    fn label(self) -> &'static str {
        match self {
            Self::Width => "B (cm)",
            Self::Length => "L (cm)",
            Self::Depth => "Depth (cm)",
            Self::Projection => "PC projection (cm, 0 for none)",
            Self::PcThickness => "PC thickness (cm, 0 for none)",
            Self::Name => "Footing name (empty for automatic)",
            Self::Founding => "Founding level in metres, the top of the footing (empty for the project's)",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    /// Pick the columns to found.
    Select,
    /// The columns were selected before the tool began: Enter places the footings.
    Confirm,
    /// A value for one field is being typed.
    Value(Field),
}

/// The FOOTING tool: an isolated footing under each picked column, centred on it, with the sizes
/// of the palette.
pub struct FootingCommand {
    step: Step,
    /// The step a typed value returns to.
    base: Step,
    settings: FootingSettings,
    insunits: i16,
    project_founding: Option<f64>,
    known: Vec<KnownFooting>,
    plane: WorkingPlane,
    selection: Vec<SelectionEntity>,
    chosen: Vec<Handle>,
}

impl FootingCommand {
    /// The tool asking for the columns. `known` are the footings the drawing has.
    pub fn selecting(
        settings: FootingSettings,
        insunits: i16,
        project_founding: Option<f64>,
        known: Vec<KnownFooting>,
    ) -> Self {
        Self {
            step: Step::Select,
            base: Step::Select,
            settings,
            insunits,
            project_founding,
            known,
            plane: WorkingPlane::default(),
            selection: Vec::new(),
            chosen: Vec::new(),
        }
    }

    /// The tool with `columns` already selected: Enter places a footing under each.
    pub fn confirming(
        settings: FootingSettings,
        insunits: i16,
        project_founding: Option<f64>,
        known: Vec<KnownFooting>,
        columns: Vec<SelectionEntity>,
    ) -> Self {
        let mut command = Self::selecting(settings, insunits, project_founding, known);
        command.step = Step::Confirm;
        command.base = Step::Confirm;
        command.chosen = columns.iter().map(|column| column.handle).collect();
        command.selection = columns;
        command
    }

    fn sizes_text(&self) -> String {
        let name = self.settings.name.as_deref().unwrap_or("automatic");
        format!(
            "{} x {} x {}, PC {} + {}, name {name}",
            size_text(self.settings.width_cm),
            size_text(self.settings.length_cm),
            size_text(self.settings.depth_cm),
            size_text(self.settings.pc_projection_cm),
            size_text(self.settings.pc_thickness_cm),
        )
    }

    fn set_value(&mut self, field: Field, text: &str) -> Result<(), String> {
        let units = Units::for_insunits(self.insunits).map_err(|e| e.to_string())?;
        let text = text.trim();
        match field {
            Field::Width | Field::Length | Field::Depth => {
                let name = match field {
                    Field::Width => "B",
                    Field::Length => "L",
                    _ => "Depth",
                };
                let value = parse_cm(name, text)?;
                units.cm(value).map_err(|e| e.to_string())?;
                match field {
                    Field::Width => self.settings.width_cm = value,
                    Field::Length => self.settings.length_cm = value,
                    _ => self.settings.depth_cm = value,
                }
            }
            Field::Projection | Field::PcThickness => {
                let name = if field == Field::Projection {
                    "PC projection"
                } else {
                    "PC thickness"
                };
                let typed = parse_number(text)
                    .ok_or_else(|| format!("{name} must be a number in centimetres (got \"{text}\")."))?;
                let value = checked_pc_length(
                    if field == Field::Projection { "PC projection" } else { "PC thickness" },
                    typed,
                )
                .map_err(|e| e.to_string())?;
                units.cm(value).map_err(|e| e.to_string())?;
                if field == Field::Projection {
                    self.settings.pc_projection_cm = value;
                } else {
                    self.settings.pc_thickness_cm = value;
                }
            }
            Field::Name => {
                self.settings.name = if text.is_empty() {
                    None
                } else {
                    Some(checked_footing_name(text).map_err(|e| e.to_string())?)
                };
            }
            Field::Founding => {
                self.settings.founding_m = if text.is_empty() {
                    None
                } else {
                    let digits = text.strip_suffix(['m', 'M']).unwrap_or(text).trim();
                    let metres = parse_number(digits).ok_or_else(|| {
                        format!("The founding level must be a number of metres (got \"{text}\").")
                    })?;
                    Some(checked_founding(metres).map_err(|e| e.to_string())?)
                };
            }
        }
        Ok(())
    }

    /// A footing under each of the chosen columns, with the settings as they are now.
    fn place(&mut self) -> CmdResult {
        let chosen = std::mem::take(&mut self.chosen);
        let selection = std::mem::take(&mut self.selection);
        self.step = self.base;
        if chosen.is_empty() {
            return CmdResult::NeedPoint;
        }
        let units = match Units::for_insunits(self.insunits) {
            Ok(units) => units,
            Err(error) => return CmdResult::ReportError(error.to_string()),
        };
        let mut commits = Vec::new();
        let mut skipped = 0usize;
        for handle in chosen {
            let Some(frame) = selection
                .iter()
                .find(|entity| entity.handle == handle)
                .and_then(|entity| column_frame(&entity.entity))
            else {
                skipped += 1;
                continue;
            };
            let name = match &self.settings.name {
                Some(name) => name.clone(),
                None => automatic_name(&self.settings, &self.known),
            };
            let kind = self.settings.kind(name);
            match footing_commit(units, frame, kind.clone(), self.project_founding) {
                Ok(commit) => {
                    if let Some(known) = KnownFooting::of(&kind) {
                        self.known.push(known);
                    }
                    commits.push(commit);
                }
                Err(error) => return CmdResult::ReportError(error.to_string()),
            }
        }
        if commits.is_empty() {
            return CmdResult::ReportError(
                "No column was selected: a footing is placed under a column.".to_owned(),
            );
        }
        let result = CmdResult::CommitStructural(commits);
        if skipped == 0 {
            return result;
        }
        let object = if skipped == 1 { "object is not a column" } else { "objects are not columns" };
        CmdResult::Noted {
            result: Box::new(result),
            note: format!("Skipped {skipped} selected {object}."),
        }
    }
}

/// The pose a footing under the column `entity` takes: the column's centre and the direction of
/// its width. `None` for anything that is not a column INSERT.
pub(crate) fn column_frame(entity: &EntityType) -> Option<Frame> {
    let EntityType::Insert(insert) = entity else {
        return None;
    };
    if !matches!(
        StructRecord::from_xdata(&insert.common.extended_data),
        Ok(Some(StructRecord::Object(StructKind::Column { .. })))
    ) {
        return None;
    }
    column::check_insert_transform(insert).ok()?;
    let transform = insert.get_transform();
    let origin = transform.apply(Vector3::ZERO);
    let x = transform.apply(Vector3::new(1.0, 0.0, 0.0)) - origin;
    let along = DVec2::new(x.x, x.y).normalize_or_zero();
    if along == DVec2::ZERO || ![origin.x, origin.y, origin.z].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(Frame {
        centre: DVec2::new(origin.x, origin.y),
        along,
        normal: Vector3::new(0.0, 0.0, 1.0),
        elevation: origin.z,
    })
}

impl CadCommand for FootingCommand {
    fn name(&self) -> &'static str {
        "STRFOOTING"
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn set_insunits(&mut self, insunits: i16) {
        self.insunits = insunits;
    }

    /// The sizes are kept for the next footing; a typed name is not (the next footing is named
    /// automatically again, so two footings do not take one name by accident).
    fn footing_settings_setting(&self) -> Option<FootingSettings> {
        Some(FootingSettings {
            name: None,
            ..self.settings.clone()
        })
    }

    fn structure_panel(&self) -> Option<super::ribbon::StructurePanel> {
        let mut panel = super::ribbon::StructurePanel::of(&self.settings.kind(
            self.settings.name.clone().unwrap_or_default(),
        ))?;
        panel.creating = true;
        panel.name = Some(self.settings.name.clone().unwrap_or_default());
        panel.founding = Some(
            self.settings
                .founding_m
                .map_or_else(String::new, |metres| size_text(metres)),
        );
        Some(panel)
    }

    fn structure_control_keys(
        &mut self,
        control: &super::ribbon::StructureControl,
    ) -> Option<Vec<String>> {
        let keys = control.keys(super::ribbon::StructureKind::Footing)?;
        // A palette value is typed at the tool's own prompt, whatever it was waiting for.
        self.step = self.base;
        Some(keys)
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Select => format!(
                "Footing {}. Select the columns to found, then press Enter, or [B/L/Depth/Projection/PCthickness/Name/Founding]:",
                self.sizes_text()
            ),
            Step::Confirm => format!(
                "Footing {}. Press Enter to place a footing under the {} selected column(s), or [B/L/Depth/Projection/PCthickness/Name/Founding]:",
                self.sizes_text(),
                self.chosen.len()
            ),
            Step::Value(field) => format!("Footing  Specify {}:", field.label()),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Value(_) => Vec::new(),
            _ => vec![
                CmdOption::new("B", "B"),
                CmdOption::new("L", "L"),
                CmdOption::new("Depth", "DEPTH"),
                CmdOption::new("Projection", "PROJECTION"),
                CmdOption::new("PCthickness", "PCTHICKNESS"),
                CmdOption::new("Name", "NAME"),
                CmdOption::new("Founding", "FOUNDING"),
            ],
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Select | Step::Confirm => InputKind::SingleToken,
            Step::Value(Field::Name | Field::Founding) => InputKind::FreeText,
            Step::Value(_) => InputKind::SingleToken,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            Step::Value(field) => {
                let result = match self.set_value(field, text) {
                    Ok(()) => {
                        self.step = self.base;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                };
                Some(result)
            }
            Step::Select | Step::Confirm => {
                let field = Field::of(text)?;
                self.step = Step::Value(field);
                Some(CmdResult::NeedPoint)
            }
        }
    }

    fn on_point(&mut self, _pt: glam::DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Confirm => self.place(),
            Step::Select => CmdResult::Cancel,
            // An empty answer: the empty name and the empty founding level are the automatic and
            // the project's, any other field keeps its value.
            Step::Value(field) => {
                let result = match field {
                    Field::Name | Field::Founding => self.set_value(field, ""),
                    _ => Ok(()),
                };
                match result {
                    Ok(()) => {
                        self.step = self.base;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                }
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Value(_) => {
                self.step = self.base;
                CmdResult::NeedPoint
            }
            _ => CmdResult::Cancel,
        }
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Select
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        self.selection = entities;
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.chosen = handles;
        self.place()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_projection_moves_only_its_own_edge_and_a_flush_side_makes_a_neighbour_footing() {
        // A 40 x 60 column at the centre of a 200 x 300 footing: 80 and 120 cm every side.
        let column = vec![
            DVec2::new(-20.0, -30.0),
            DVec2::new(20.0, -30.0),
            DVec2::new(20.0, 30.0),
            DVec2::new(-20.0, 30.0),
        ];
        let along = DVec2::X;
        let now = projections(DVec2::ZERO, along, 200.0, 300.0, &[column.clone()]).unwrap();
        assert_eq!(now, [80.0, 80.0, 120.0, 120.0]);
        // Left to 0: the left edge comes to the column face, the right one stays at +100.
        let (centre, b, l) = with_projection(DVec2::ZERO, along, 200.0, 300.0, now, 0, 0.0);
        assert_eq!((b, l), (120.0, 300.0));
        assert_eq!(centre, DVec2::new(40.0, 0.0));
        let after = projections(centre, along, b, l, &[column.clone()]).unwrap();
        assert_eq!(after, [0.0, 80.0, 120.0, 120.0]);
        assert_eq!(neighbour_text(&after).as_deref(), Some("Neighbour footing (left side)"));
        // Then top to 0 as well: a corner neighbour footing.
        let (centre, b, l) = with_projection(centre, along, b, l, after, 3, 0.0);
        let corner = projections(centre, along, b, l, &[column]).unwrap();
        assert_eq!(corner, [0.0, 80.0, 120.0, 0.0]);
        assert_eq!(
            neighbour_text(&corner).as_deref(),
            Some("Corner neighbour footing (left and top sides)")
        );
        assert_eq!(neighbour_text(&now), None);
        assert_eq!(parse_projection("top=0"), Ok((3, 0.0)));
        assert_eq!(parse_projection("Right 45"), Ok((1, 45.0)));
        assert!(parse_projection("Left=-5").is_err());
        assert!(parse_projection("Middle=5").is_err());
    }

    #[test]
    fn the_picture_turns_with_the_footing_and_its_sides_map_back_to_the_footing_sides() {
        let column = vec![
            DVec2::new(10.0, 5.0),
            DVec2::new(30.0, 5.0),
            DVec2::new(30.0, 25.0),
            DVec2::new(10.0, 25.0),
        ];
        let (b, l) = (200.0, 120.0);
        let own = projections(DVec2::ZERO, DVec2::X, b, l, &[column.clone()]).unwrap();
        for quarter in 0..4 {
            let turned: Vec<DVec2> = column
                .iter()
                .map(|c| {
                    let [x, y] = view_point(quarter, c.x, c.y);
                    DVec2::new(x, y)
                })
                .collect();
            let (seen_b, seen_l) = if quarter % 2 == 0 { (b, l) } else { (l, b) };
            let seen = projections(DVec2::ZERO, DVec2::X, seen_b, seen_l, &[turned]).unwrap();
            for view in 0..4 {
                assert!(
                    (seen[view] - own[VIEW_TO_FOOTING[quarter][view]]).abs() < 1.0e-9,
                    "quarter {quarter}, side {view}: {seen:?} against {own:?}"
                );
            }
        }
        assert_eq!(view_quarter(DVec2::new(1.0, 0.1)), 0);
        assert_eq!(view_quarter(DVec2::new(0.0, 1.0)), 1);
        assert_eq!(view_quarter(DVec2::new(-1.0, 0.0)), 2);
        assert_eq!(view_quarter(DVec2::new(0.0, -1.0)), 3);
    }

    #[test]
    fn projections_follow_a_turned_footing_and_take_none_without_a_column() {
        let along = DVec2::new(0.0, 1.0);
        // B runs up the drawing, so its left side (-B) is down and its bottom side (-L) is to the right.
        let column = vec![
            DVec2::new(-10.0, -10.0),
            DVec2::new(10.0, -10.0),
            DVec2::new(10.0, 10.0),
            DVec2::new(-10.0, 10.0),
        ];
        let now = projections(DVec2::new(0.0, 30.0), along, 100.0, 60.0, &[column]).unwrap();
        assert_eq!(now, [10.0, 70.0, 20.0, 20.0]);
        assert_eq!(projections(DVec2::ZERO, along, 100.0, 60.0, &[]), None);
    }

    fn kind(name: &str, founding: Option<f64>) -> StructKind {
        StructKind::Footing {
            width_cm: 330.0,
            length_cm: 250.0,
            depth_cm: 50.0,
            pc_projection_cm: 10.0,
            pc_thickness_cm: 10.0,
            name: name.to_owned(),
            founding_m: founding,
            bars: None,
            polygon: None,
        }
    }

    fn frame() -> Frame {
        Frame {
            centre: DVec2::new(1000.0, 500.0),
            along: DVec2::X,
            normal: Vector3::new(0.0, 0.0, 1.0),
            elevation: 0.0,
        }
    }

    fn units() -> Units {
        Units::for_insunits(5).unwrap() // centimetres
    }

    #[test]
    fn a_footing_record_round_trips_and_is_format_eight() {
        let record = StructRecord::Object(kind("F1", Some(-1.5)));
        let values = record.encode().unwrap();
        assert_eq!(values[1], codec::xdata::XDataValue::Integer16(8));
        assert_eq!(StructRecord::decode(&values), Ok(record));
        let project = StructRecord::Object(kind("F2", None));
        assert_eq!(StructRecord::decode(&project.encode().unwrap()), Ok(project));
    }

    #[test]
    fn a_footing_with_a_bad_size_name_or_level_is_refused() {
        let mut bad = kind("F1", None);
        if let StructKind::Footing { width_cm, .. } = &mut bad {
            *width_cm = 0.0;
        }
        assert!(StructRecord::Object(bad).encode().is_err());
        assert_eq!(
            StructRecord::Object(kind("  ", None)).encode(),
            Err(StructError::InvalidFootingName)
        );
        assert!(matches!(
            StructRecord::Object(kind("F1", Some(5000.0))).encode(),
            Err(StructError::InvalidFounding { .. })
        ));
        // No PC base is a footing too.
        let mut no_pc = kind("F1", None);
        if let StructKind::Footing { pc_projection_cm, pc_thickness_cm, .. } = &mut no_pc {
            *pc_projection_cm = 0.0;
            *pc_thickness_cm = 0.0;
        }
        assert!(StructRecord::Object(no_pc).encode().is_ok());
    }

    #[test]
    fn the_levels_go_down_from_the_founding_level_which_is_the_top_of_the_footing() {
        // Engineer, 2026-11-17: the founding level is the top of the RC footing. T.O.F +7.25,
        // depth 50 cm, PC 10 cm: B.O.F +6.75 and the PC underside +6.65 (page 29's section).
        let levels = levels(&kind("F1", Some(7.25)), None).unwrap();
        assert_eq!((levels.top, levels.bottom, levels.pc_bottom), (7.25, 6.75, 6.65));
        // Hand check: founding -1.50, depth 50, PC 10 gives T.O.F -1.50, B.O.F -2.00, PC -2.10;
        // a footing with no level of its own takes the project's.
        let levels = super::levels(&kind("F1", None), Some(-1.5)).unwrap();
        assert_eq!((levels.top, levels.bottom, levels.pc_bottom), (-1.5, -2.0, -2.1));
        assert_eq!(super::levels(&kind("F1", None), None), None);
    }

    #[test]
    fn a_footing_is_drawn_with_its_outline_name_depth_level_and_pick_area_and_no_pc() {
        let built = build(units(), frame(), &kind("F1", Some(7.25)), None).unwrap();
        let corners = column::positions(&built.outline);
        assert_eq!(corners[0], DVec2::new(1000.0 - 165.0, 500.0 - 125.0));
        assert_eq!(corners[2], DVec2::new(1000.0 + 165.0, 500.0 + 125.0));
        let parts: Vec<PieceKind> = built.pieces.iter().map(|(part, _)| *part).collect();
        assert_eq!(parts[0], PieceKind::FootingName);
        assert!(
            !parts.contains(&PieceKind::FootingPc),
            "the PC base is the merged PC outline of footing_pc, not a piece of the footing"
        );
        assert_eq!(
            parts.iter().filter(|part| **part == PieceKind::FootingDepth).count(),
            2,
            "the depth is a circle and its number"
        );
        assert_eq!(
            parts.iter().filter(|part| **part == PieceKind::FootingLevel).count(),
            5,
            "the level mark is the slab's: circle, two lines, quadrants, text"
        );
        assert_eq!(parts.last(), Some(&PieceKind::FootingArea));
        // The depth reads in millimetres and the level reads in the reference's wording.
        let texts: Vec<String> = built
            .pieces
            .iter()
            .filter_map(|(_, piece)| match piece {
                EntityType::Text(text) => Some(text.value.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(texts, vec!["F1", "500", "T.O.F = +7.25"]);
    }

    #[test]
    fn the_texts_read_left_to_right_whichever_way_b_points() {
        for along in [DVec2::X, DVec2::Y, -DVec2::X, -DVec2::Y] {
            let built = build(units(), Frame { along, ..frame() }, &kind("F1", Some(7.25)), None).unwrap();
            let corners = column::positions(&built.outline);
            let (low, high) = corners.iter().fold((corners[0], corners[0]), |(lo, hi), c| (lo.min(*c), hi.max(*c)));
            for (part, piece) in &built.pieces {
                let EntityType::Text(text) = piece else { continue };
                assert!(text.rotation.abs() < 1.0e-9, "{along:?} {part:?}: turned {}", text.rotation);
                let at = DVec2::new(text.insertion_point.x, text.insertion_point.y);
                assert!(at.cmpge(low).all() && at.cmple(high).all(), "{along:?} {part:?}: {at:?} outside");
            }
            // The name stays at the lower left as the drawing is read.
            let Some((_, EntityType::Text(name))) = built.pieces.first() else {
                panic!("the name is the first piece");
            };
            assert!(name.insertion_point.x < 1000.0 && name.insertion_point.y < 500.0, "{along:?}");
        }
    }

    #[test]
    fn a_footing_with_no_level_known_draws_no_level_mark() {
        let built = build(units(), frame(), &kind("F1", None), None).unwrap();
        assert!(built.pieces.iter().all(|(part, _)| *part != PieceKind::FootingLevel));
    }

    #[test]
    fn a_footing_commit_carries_its_record_on_its_layer() {
        let commit = footing_commit(units(), frame(), kind("F1", None), None).unwrap();
        let EntityType::LwPolyline(poly) = &commit.object else {
            panic!("the footing is a polyline");
        };
        assert_eq!(poly.common.layer, "STR FTG");
        assert!(matches!(
            StructRecord::from_xdata(&poly.common.extended_data),
            Ok(Some(StructRecord::Object(StructKind::Footing { .. })))
        ));
        let layers: Vec<&str> = commit
            .pieces
            .iter()
            .map(|(part, _)| structural::piece_layer(*part))
            .collect();
        assert!(layers.contains(&"STR FTG AREA") && !layers.contains(&"STR FTG PC"));
    }

    #[test]
    fn the_frame_is_read_back_from_a_rotated_outline_in_the_b_direction() {
        let rotated = Frame {
            centre: DVec2::new(40.0, 70.0),
            along: DVec2::new(0.6, 0.8),
            normal: Vector3::new(0.0, 0.0, 1.0),
            elevation: 0.0,
        };
        let built = build(units(), rotated, &kind("F1", None), None).unwrap();
        let read = frame_of(&built.outline).unwrap();
        assert!((read.centre - rotated.centre).length() < 1e-9);
        assert!((read.along - rotated.along).length() < 1e-9);
    }

    #[test]
    fn the_automatic_name_reuses_a_type_and_takes_the_next_free_number() {
        let settings = FootingSettings::default();
        let known = |name: &str, width: f64| KnownFooting {
            name: name.to_owned(),
            width_cm: width,
            length_cm: settings.length_cm,
            depth_cm: settings.depth_cm,
            pc_projection_cm: settings.pc_projection_cm,
            pc_thickness_cm: settings.pc_thickness_cm,
            bars: None,
        };
        assert_eq!(automatic_name(&settings, &[]), "F1");
        assert_eq!(
            automatic_name(&settings, &[known("F1", 300.0), known("F3", 300.0)]),
            "F2"
        );
        assert_eq!(
            automatic_name(&settings, &[known("F1", 300.0), known("F2", settings.width_cm)]),
            "F2",
            "the same sizes are the same type"
        );
    }

    #[test]
    fn a_combined_footing_has_its_own_name_series_apart_from_the_isolated() {
        let settings = FootingSettings::default();
        let known = |name: &str| KnownFooting {
            name: name.to_owned(),
            width_cm: settings.width_cm,
            length_cm: settings.length_cm,
            depth_cm: settings.depth_cm,
            pc_projection_cm: settings.pc_projection_cm,
            pc_thickness_cm: settings.pc_thickness_cm,
            bars: None,
        };
        assert_eq!(combined_name(&[]), "CF1");
        assert_eq!(combined_name(&[known("F1"), known("CF1"), known("CF3")]), "CF2");
        // The isolated series neither takes the number of a combined name nor reuses its type.
        assert_eq!(automatic_name(&settings, &[known("CF1")]), "F1");
        assert_eq!(automatic_name(&settings, &[known("CF1"), known("F1")]), "F1");
        assert!(is_combined_name("CF12") && !is_combined_name("F12") && !is_combined_name("CF"));
    }

    #[test]
    fn a_retyped_footing_takes_the_name_of_its_type_or_a_new_one_while_others_keep_the_old() {
        let settings = FootingSettings::default();
        let known = |name: &str, width: f64| KnownFooting {
            name: name.to_owned(),
            width_cm: width,
            length_cm: settings.length_cm,
            depth_cm: settings.depth_cm,
            pc_projection_cm: settings.pc_projection_cm,
            pc_thickness_cm: settings.pc_thickness_cm,
            bars: None,
        };
        let me = known("F1", 300.0);
        // Another F1 keeps the old type: the edited one takes the next free number.
        let left = [known("F1", 200.0), known("F2", 250.0)];
        assert_eq!(retyped_name(&me, &left, &left), Some("F3".to_owned()));
        // A footing of its new type exists: it takes that name.
        let left = [known("F1", 200.0), known("F2", 300.0)];
        assert_eq!(retyped_name(&me, &left, &left), Some("F2".to_owned()));
        // It was the only F1: the name follows it.
        let left = [known("F2", 250.0)];
        assert_eq!(retyped_name(&me, &left, &left), None);
        // The bars are part of the type.
        let mut barred = known("F1", 300.0);
        barred.bars = Some(crate::structural::record::FootingBars {
            bottom: [crate::structural::record::FootingMesh { diameter_mm: 16.0, spacing_mm: 150.0 }; 2],
            top: None,
            cover_mm: 75.0,
            shape: crate::structural::record::FootingBarShape::Auto,
            tie_mm: None,
            tie_split: false,
        });
        assert!(!barred.same_type(&me));
        // The bar shape the engineer chose is part of the reinforcement, so of the type.
        let mut shaped = barred.clone();
        if let Some(bars) = &mut shaped.bars {
            bars.shape = crate::structural::record::FootingBarShape::U;
        }
        assert!(!shaped.same_type(&barred));
        let left = [known("F1", 300.0)];
        assert_eq!(retyped_name(&barred, &left, &left), Some("F2".to_owned()));
        // A combined or strip footing keeps its own name.
        let left = [known("CF1", 200.0)];
        assert_eq!(retyped_name(&known("CF1", 300.0), &left, &left), None);
        let left = [known("SF1", 200.0)];
        assert_eq!(retyped_name(&known("SF1", 300.0), &left, &left), None);
    }

    #[test]
    fn the_regeneration_follows_the_record_about_the_outline_and_keeps_the_piece_handles() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 5;
        let commit = footing_commit(units(), frame(), kind("F1", Some(7.25)), None).unwrap();
        let object = doc.add_entity(commit.object.clone()).unwrap();
        let mut pieces = Vec::new();
        for (part, mut piece) in commit.pieces {
            piece.common_mut().layer = structural::piece_layer(part).to_owned();
            StructRecord::Piece { part, parent: object }
                .write_xdata(&mut piece.common_mut().extended_data)
                .unwrap();
            pieces.push(doc.add_entity(piece).unwrap());
        }
        // The engineer makes it 400 x 300: the outline grows about its centre and every piece stays
        // the same entity. The PC base is not a piece of the footing (footing_pc keeps it).
        let StructKind::Footing { .. } = kind("F1", None) else { unreachable!() };
        let changed = StructRecord::Object(StructKind::Footing {
            width_cm: 400.0,
            length_cm: 300.0,
            depth_cm: 50.0,
            pc_projection_cm: 0.0,
            pc_thickness_cm: 10.0,
            name: "F1".to_owned(),
            founding_m: Some(7.25),
            bars: None,
            polygon: None,
        });
        let plan = plan_regenerate(&doc, object, &changed).unwrap();
        let (handle, EntityType::LwPolyline(poly)) = &plan.replacements[0] else {
            panic!("the outline is regenerated first");
        };
        assert_eq!(*handle, object);
        let corners = column::positions(poly);
        assert_eq!(corners[0], DVec2::new(1000.0 - 200.0, 500.0 - 150.0));
        assert!(plan.removals.is_empty() && plan.additions.is_empty());
        let replaced: Vec<Handle> = plan.replacements.iter().map(|(h, _)| *h).collect();
        for piece in &pieces {
            assert!(replaced.contains(piece));
        }
    }

    #[test]
    fn a_second_footing_under_the_same_column_is_refused() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 5;
        let first = footing_commit(units(), frame(), kind("F1", None), None).unwrap();
        doc.add_entity(first.object).unwrap();
        let again = footing_commit(units(), frame(), kind("F2", None), None).unwrap();
        assert!(check_free(&doc, &again).unwrap_err().contains("F1"));
        let elsewhere = Frame { centre: DVec2::new(5000.0, 5000.0), ..frame() };
        let apart = footing_commit(units(), elsewhere, kind("F2", None), None).unwrap();
        assert!(check_free(&doc, &apart).is_ok());
    }

    #[test]
    fn the_tool_places_a_footing_under_each_selected_column() {
        use codec::entities::Insert;
        let mut insert = Insert::new("STR COL 40x40 CONTINUOUS", Vector3::new(1000.0, 500.0, 0.0));
        insert.rotation = 0.0;
        StructRecord::Object(StructKind::Column {
            width_cm: 40.0,
            depth_cm: 40.0,
            state: structural::ColumnState::Continuous,
            rebar: None,
        })
        .write_xdata(&mut insert.common.extended_data)
        .unwrap();
        let mut command =
            FootingCommand::selecting(FootingSettings::default(), 5, Some(-1.5), Vec::new());
        assert!(command.is_selection_gathering());
        command.inject_selection_entities(vec![SelectionEntity {
            handle: Handle::new(10),
            entity: EntityType::Insert(insert),
            surface_area: None,
        }]);
        let CmdResult::CommitStructural(commits) = command.on_selection_complete(vec![Handle::new(10)])
        else {
            panic!("a footing is committed");
        };
        assert_eq!(commits.len(), 1);
        let EntityType::LwPolyline(poly) = &commits[0].object else {
            panic!("the footing is a polyline");
        };
        let Ok(Some(StructRecord::Object(StructKind::Footing { name, .. }))) =
            StructRecord::from_xdata(&poly.common.extended_data)
        else {
            panic!("the footing has its record");
        };
        assert_eq!(name, "F1");
        let frame = frame_of(poly).unwrap();
        assert_eq!(frame.centre, DVec2::new(1000.0, 500.0));
    }

    #[test]
    fn a_value_typed_for_a_field_changes_the_settings_and_a_bad_one_is_refused() {
        let mut command =
            FootingCommand::selecting(FootingSettings::default(), 5, None, Vec::new());
        assert!(command.on_text_input("B").is_some());
        assert!(matches!(command.on_text_input("330"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.settings.width_cm, 330.0);
        command.on_text_input("Projection");
        assert!(matches!(command.on_text_input("0"), Some(CmdResult::NeedPoint)));
        assert_eq!(command.settings.pc_projection_cm, 0.0);
        command.on_text_input("Founding");
        command.on_text_input("-1,5m");
        assert_eq!(command.settings.founding_m, Some(-1.5));
        command.on_text_input("L");
        assert!(matches!(command.on_text_input("abc"), Some(CmdResult::ReportError(_))));
        assert_eq!(command.settings.length_cm, DEFAULT_LENGTH_CM);
        command.on_escape();
        command.on_text_input("Name");
        command.on_text_input("PF 1");
        assert_eq!(command.settings.name.as_deref(), Some("PF 1"));
    }

    #[test]
    fn the_size_helper_functions_are_the_record_ones() {
        assert!(crate::structural::record::checked_size("B", 330.0).is_ok());
        assert!(checked_pc_length("PC", 0.0).is_ok());
        assert!(checked_pc_length("PC", 0.5).is_err());
        assert_eq!(size_text(330.0), "330");
    }
}
