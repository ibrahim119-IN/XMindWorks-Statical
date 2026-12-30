// Offset tool — ribbon definition + interactive command.
//
// Command:  OFFSET (O)
//   OFFSET: Creates a parallel copy of an object (line, arc, circle,
//   or lwpolyline) at a specified distance on the chosen side.
//
//   Steps:
//     1. Text input: "Specify offset distance <last>:" → enter float or Enter for default
//     2. Pick object to offset (Line, Arc, Circle, LwPolyline)
//     3. Pick a point on the side to offset toward, or choose Multiple
//        to keep offsetting the newly created result at the same distance
//
//   With objects already selected, the command opens at step 3 instead, the
//   preview following the cursor. At step 3 a typed distance places the
//   offset at once on the cursor's side; a negative one, on the other side.

use crate::entities::curve::{entity_curve, entity_curve_xy, lwpolyline_world_xy};
use crate::entities::traits::entity_type_name;
use codec::entities::LwVertex;
use codec::entities::{
    Arc as ArcEnt, Circle as CircleEnt, Ellipse as EllipseEnt, Line as LineEnt, LwPolyline,
    Ray as RayEnt, Spline as SplineEnt, XLine as XLineEnt,
};
use codec::types::Vector3;
use codec::{EntityType, Handle};
// Polyline offsetting, the true offset of an ellipse or spline, and the
// angle normalisation that goes with it, come from the kernel; only the
// entity conversion stays here.
use crate::t;
use glam::DVec3;
use kernel::geom2d::{
    offset_as_spline, offset_polyline_with_join, Curve as KernelCurve, JoinStyle,
    OffsetSplineError, Polyline as KernelPolyline, PolylineVertex as KernelVertex, Tolerance,
};

use crate::command::{CadCommand, CmdResult};
use crate::modules::draw::defaults;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

// ── Ribbon definition ──────────────────────────────────────────────────────

pub fn tool() -> ToolDef {
    ToolDef {
        id: "OFFSET",
        label: "Offset",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/offset.svg")),
        event: ModuleEvent::Command("OFFSET".to_string()),
    }
}

// ── Line offset ────────────────────────────────────────────────────────────

fn offset_line(l: &LineEnt, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    let dx = l.end.x - l.start.x;
    let dy = l.end.y - l.start.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-12 {
        return None;
    }

    let nx = -dy / len; // left-perpendicular
    let ny = dx / len;

    let vx = side_pt.x - l.start.x;
    let vy = side_pt.y - l.start.y;
    let cross = dx * vy - dy * vx;
    // A side point on the line itself (or its extension) gives no side: refused, so
    // the pick is asked again rather than the left side being taken silently.
    let vlen = vx.hypot(vy);
    if cross.abs() <= 1e-12 * len * vlen.max(1.0) {
        return None;
    }
    let sign = if cross > 0.0 { 1.0 } else { -1.0 };

    let ox = sign * nx * dist;
    let oy = sign * ny * dist;

    let mut new_l = l.clone();
    new_l.common.handle = Handle::NULL;
    new_l.start.x += ox;
    new_l.start.y += oy;
    new_l.end.x += ox;
    new_l.end.y += oy;
    Some(EntityType::Line(new_l))
}

// ── XLine (infinite construction line) offset ────────────────────────────────
// A parallel infinite line: same direction, base point shifted perpendicular by
// `dist` toward the side the cursor is on. (#296)

fn offset_xline(x: &XLineEnt, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    let base_point = shifted_base(x.base_point, x.direction, dist, side_pt)?;
    let mut new_x = x.clone();
    new_x.common.handle = Handle::NULL;
    new_x.base_point = base_point;
    Some(EntityType::XLine(new_x))
}

/// A RAY offset: the same ray with its base point moved like a construction line's.
fn offset_ray(r: &RayEnt, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    let base_point = shifted_base(r.base_point, r.direction, dist, side_pt)?;
    let mut new_r = r.clone();
    new_r.common.handle = Handle::NULL;
    new_r.base_point = base_point;
    Some(EntityType::Ray(new_r))
}

/// The base point of an infinite line or ray moved `dist` perpendicular to its
/// direction, toward the side `side_pt` is on. `None` for a zero direction.
fn shifted_base(base: Vector3, direction: Vector3, dist: f64, side_pt: DVec3) -> Option<Vector3> {
    let dx = direction.x;
    let dy = direction.y;
    let len = (dx * dx + dy * dy).sqrt();
    if len < 1e-12 {
        return None;
    }

    let nx = -dy / len; // left-perpendicular
    let ny = dx / len;

    let vx = side_pt.x - base.x;
    let vy = side_pt.y - base.y;
    let cross = dx * vy - dy * vx;
    let sign = if cross >= 0.0 { 1.0 } else { -1.0 };

    Some(Vector3::new(
        base.x + sign * nx * dist,
        base.y + sign * ny * dist,
        base.z,
    ))
}

// ── Circle offset ──────────────────────────────────────────────────────────

fn offset_circle(c: &CircleEnt, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    let plane = crate::entities::curve::circle_curve(c).plane;
    let [px, py] = plane.project(side_pt.to_array())?;
    let dc = ((px - c.center.x).powi(2) + (py - c.center.y).powi(2)).sqrt();

    let new_r = if dc < c.radius {
        c.radius - dist
    } else {
        c.radius + dist
    };
    if new_r <= 1e-9 {
        return None;
    }

    let mut new_c = c.clone();
    new_c.common.handle = Handle::NULL;
    new_c.radius = new_r;
    Some(EntityType::Circle(new_c))
}

// ── Arc offset ─────────────────────────────────────────────────────────────

fn offset_arc(a: &ArcEnt, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    let plane = crate::entities::curve::arc_curve(a).plane;
    let [px, py] = plane.project(side_pt.to_array())?;
    let dc = ((px - a.center.x).powi(2) + (py - a.center.y).powi(2)).sqrt();

    let new_r = if dc < a.radius {
        a.radius - dist
    } else {
        a.radius + dist
    };
    if new_r <= 1e-9 {
        return None;
    }

    let mut new_a = a.clone();
    new_a.common.handle = Handle::NULL;
    new_a.radius = new_r;
    Some(EntityType::Arc(new_a))
}

// ── LwPolyline offset ──────────────────────────────────────────────────────
//
// A raw exact line/arc offset can fold over itself at concave corners or when
// the distance is larger than a narrow part of the polyline.  The selected
// algorithm splits that raw curve at every intersection, rejects slices whose
// distance to the source is below the requested offset, and stitches the
// remaining slices.  This can legitimately return several disconnected
// polylines.

/// Convert an acad LWPOLYLINE to the line/arc representation used by the
/// topology pass. Coordinates are translated and divided by `dist`, so the
/// offset passed to the algorithm is always ±1. This avoids fixed-epsilon
/// failures on tiny drawings and on UTM-scale coordinates.
///
/// A polyline the offset cannot read is refused with its reason: one that is
/// not in plan view, or one with a bulge that is not a finite number.
fn offset_lwpolylines(
    p: &LwPolyline,
    dist: f64,
    side_pt: DVec3,
    join: JoinStyle,
) -> Result<Vec<EntityType>, String> {
    let Some(p) = lwpolyline_world_xy(p) else {
        return Err(t!("OFFSET cannot offset this polyline: it is not in plan view.").into_owned());
    };
    if p.vertices.iter().any(|v| !v.bulge.is_finite()) {
        return Err(
            t!("OFFSET cannot offset this polyline: a bulge is not a finite number.").into_owned(),
        );
    }
    let source = KernelPolyline {
        closed: p.is_closed,
        vertices: p
            .vertices
            .iter()
            .map(|v| KernelVertex {
                position: [v.location.x, v.location.y],
                bulge: v.bulge,
            })
            .collect(),
    };

    let offsets = offset_polyline_with_join(
        &source,
        dist,
        [side_pt.x, side_pt.y],
        Tolerance::default(),
        join,
    );
    // The offset keeps each source vertex's widths and identity when its vertices
    // map one to one (output vertex k is the offset of source vertex k, so a segment
    // keeps the widths of the segment it derives from). A polyline with widths whose
    // offset adds or drops vertices is refused rather than written with zero widths.
    let has_widths = p
        .vertices
        .iter()
        .any(|v| v.start_width != 0.0 || v.end_width != 0.0);
    let one_to_one = offsets.iter().all(|r| r.vertices.len() == p.vertices.len());
    if has_widths && !one_to_one {
        return Err(t!(
            "OFFSET cannot keep the widths of this polyline: its offset adds or drops vertices (arc joins are not supported yet)."
        )
        .into_owned());
    }
    Ok(offsets
        .into_iter()
        .map(|result| {
            let mut new_polyline = p.clone();
            new_polyline.common.handle = Handle::NULL;
            new_polyline.is_closed = result.closed;
            new_polyline.vertices = result
                .vertices
                .iter()
                .enumerate()
                .map(|(index, vertex)| {
                    let mut output =
                        LwVertex::from_coords(vertex.position[0], vertex.position[1]);
                    output.bulge = vertex.bulge;
                    if one_to_one {
                        let source = &p.vertices[index];
                        output.start_width = source.start_width;
                        output.end_width = source.end_width;
                        output.vertex_id = source.vertex_id;
                    }
                    output
                })
                .collect();
            EntityType::LwPolyline(new_polyline)
        })
        .collect())
}

#[cfg(test)]
fn offset_lwpolyline(p: &LwPolyline, dist: f64, side_pt: DVec3) -> Option<EntityType> {
    offset_lwpolylines(p, dist, side_pt, JoinStyle::default())
        .ok()?
        .into_iter()
        .next()
}

// ── Ellipse and spline offset ──────────────────────────────────────────────
//
// The true offset of an ellipse is a Lamé curve, and of a spline an arbitrary
// one: neither is a curve kind the document stores. Both are offset as a
// spline fitted to the true offset within the drawing precision of the
// kernel's exact evaluation. An offset that would loop
// back on itself is refused with a message, not written out.

/// Why the kernel could not give an offset as a spline, in the words OFFSET
/// shows at the command line.
fn offset_refusal(error: OffsetSplineError, dist: f64) -> String {
    match error {
        OffsetSplineError::Unsupported => {
            t!("OFFSET cannot offset this kind of curve.").into_owned()
        }
        OffsetSplineError::Invalid => {
            t!("OFFSET cannot offset this curve: it has no finite size.").into_owned()
        }
        OffsetSplineError::OnCurve => {
            t!("Pick a point off the curve to choose the side to offset toward.").into_owned()
        }
        OffsetSplineError::AmbiguousSide => {
            t!("Pick a point off the curve's tangent line to choose the side.").into_owned()
        }
        OffsetSplineError::Cusp => {
            t!("OFFSET cannot offset through a cusp of the curve.").into_owned()
        }
        OffsetSplineError::SelfIntersecting => {
            let d = format!("{:.4}", dist);
            t!(
                "OFFSET distance %{d} is too large for this curve: the offset would loop back on itself.",
                d = d
            )
            .into_owned()
        }
        OffsetSplineError::NotConverged => {
            t!("OFFSET could not fit a spline to the offset within tolerance.").into_owned()
        }
    }
}

/// The offset of a plan-view curve as a spline. `template` supplies the
/// entity's common data and whatever else it carries over; `elevation` is the
/// Z the offset is written at.
fn offset_fitted(
    mut template: SplineEnt,
    curve: &KernelCurve,
    dist: f64,
    side_pt: DVec3,
    elevation: f64,
) -> Result<Vec<EntityType>, String> {
    let fit = offset_as_spline(curve, dist, [side_pt.x, side_pt.y], Tolerance::default())
        .map_err(|error| offset_refusal(error, dist))?;
    let closed = curve.is_closed();

    template.common.handle = Handle::NULL;
    template.degree = fit.degree() as i32;
    template.knots = fit.knots().to_vec();
    template.control_points = fit
        .control_points()
        .iter()
        .map(|p| Vector3::new(p[0], p[1], elevation))
        .collect();
    template.weights.clear();
    template.fit_points.clear();
    template.begin_tangent = Vector3::new(0.0, 0.0, 0.0);
    template.end_tangent = Vector3::new(0.0, 0.0, 0.0);
    template.flags.rational = false;
    template.flags.closed = closed;
    template.flags.periodic = closed;
    Ok(vec![EntityType::Spline(template)])
}

fn offset_ellipse(e: &EllipseEnt, dist: f64, side_pt: DVec3) -> Result<Vec<EntityType>, String> {
    let Some(curve) = entity_curve_xy(&EntityType::Ellipse(e.clone())) else {
        return Err(
            t!("OFFSET cannot offset this ellipse: its plane is edge-on to the view.").into_owned(),
        );
    };
    let mut template = SplineEnt::default();
    template.common = e.common.clone();
    template.normal = e.normal;
    offset_fitted(template, &curve, dist, side_pt, e.center.z)
}

fn offset_spline(spl: &SplineEnt, dist: f64, side_pt: DVec3) -> Result<Vec<EntityType>, String> {
    let Some(curve) = entity_curve_xy(&EntityType::Spline(spl.clone())) else {
        return Err(
            t!("OFFSET cannot offset this spline: its points do not lie on one plane.")
                .into_owned(),
        );
    };
    let elevation = spl
        .control_points
        .first()
        .or_else(|| spl.fit_points.first())
        .map_or(0.0, |v| v.z);
    offset_fitted(spl.clone(), &curve, dist, side_pt, elevation)
}

// ── Dispatch ───────────────────────────────────────────────────────────────

fn compute_offsets(
    entity: &EntityType,
    dist: f64,
    side_pt: DVec3,
    join: JoinStyle,
) -> Result<Vec<EntityType>, String> {
    Ok(match entity {
        EntityType::Line(l) => offset_line(l, dist, side_pt).into_iter().collect(),
        EntityType::Circle(c) => offset_circle(c, dist, side_pt).into_iter().collect(),
        EntityType::Arc(a) => offset_arc(a, dist, side_pt).into_iter().collect(),
        EntityType::LwPolyline(p) => offset_lwpolylines(p, dist, side_pt, join)?,
        EntityType::Ellipse(e) => return offset_ellipse(e, dist, side_pt),
        EntityType::Spline(s) => return offset_spline(s, dist, side_pt),
        EntityType::XLine(x) => offset_xline(x, dist, side_pt).into_iter().collect(),
        EntityType::Ray(r) => offset_ray(r, dist, side_pt).into_iter().collect(),
        _ => Vec::new(),
    })
}

// ── Through-mode distance ─────────────────────────────────────────────────
//
// Nearest distance from the cursor to the entity's own curve, used by
// "through" mode so the offset copy passes through the cursor. It is measured
// on the exact f64 curve in plan view, never on a tessellation: a chord lies
// inside the arc it approximates, so it reads the cursor nearer than it is.

/// Nearest point of the entity's curve to `pt`, in plan view, and its
/// distance. `None` for an entity with no plan-view curve.
fn nearest_on_curve(entity: &EntityType, pt: DVec3) -> Option<([f64; 2], f64)> {
    let curve = entity_curve_xy(entity)?;
    let closest = kernel::geom2d::closest_point(&curve, [pt.x, pt.y]);
    closest
        .distance
        .is_finite()
        .then_some((closest.point, closest.distance))
}

fn perp_distance(entity: &EntityType, pt: DVec3) -> f64 {
    nearest_on_curve(entity, pt).map_or(0.0, |(_, d)| d)
}

// ── Opposite side ─────────────────────────────────────────────────────────
//
// A negative typed distance offsets away from the cursor. Rather than teach
// every offset function a sign, the cursor is mirrored through its nearest
// point on the outline, which puts it on the other side for every type: the
// other half-plane of a line, inside instead of outside a circle or closed
// loop. The mirror stops at half the offset distance so that, in a narrow
// part of a shape, it cannot cross the far wall and come back to the
// cursor's own side.

fn far_side(entity: &EntityType, pt: DVec3, dist: f64) -> Option<DVec3> {
    let ([qx, qy], d) = nearest_on_curve(entity, pt)?;
    if d < 1e-9 {
        // On the outline itself: there is no side to be opposite to.
        return None;
    }
    let step = d.min(dist * 0.5) / d;
    Some(DVec3::new(
        qx + (qx - pt.x) * step,
        qy + (qy - pt.y) * step,
        pt.z,
    ))
}

// ── Wire preview points ─────────────────────────────────────────────────────

/// Preview density, matching the figure the drawn wires use.
const PREVIEW_SEGMENTS_PER_RADIAN: f64 = kernel::geom2d::DEFAULT_SEGMENTS_PER_RADIAN;

/// Preview points for an entity, from its own curve.
///
/// One tessellation rather than a case per type. What that case-per-type
/// version had accumulated: an arc and a circle read their `center.x/.y` as
/// world coordinates when the entity stores them in its OCS, so an extruded
/// one previewed on the wrong side of the drawing; every curved kind was cut
/// at a fixed twenty segments per radian whatever its size; and an ellipse
/// rebuilt its own axis frame from the major axis' X and Y alone, dropping
/// the Z the entity actually stores.
///
/// The f64 points are split into high/low pairs by the preview wire.
fn entity_wire_pts(e: &EntityType) -> Vec<[f64; 3]> {
    // The two kinds with no finite point list of their own, so how far to run
    // them is a decision rather than a measurement. Long enough to read as
    // infinite at any working zoom; the committed entity renders true. A ray
    // runs one way only.
    const HL: f64 = 1.0e6;
    let unbounded = match e {
        EntityType::XLine(x) => Some((x.base_point, x.direction, -HL)),
        EntityType::Ray(r) => Some((r.base_point, r.direction, 0.0)),
        _ => None,
    };
    if let Some((base, direction, back)) = unbounded {
        let at = |k: f64| {
            [
                base.x + direction.x * k,
                base.y + direction.y * k,
                base.z + direction.z * k,
            ]
        };
        return vec![at(back), at(HL)];
    }
    let Some(curve) = entity_curve(e) else {
        return vec![];
    };
    curve.tessellate(PREVIEW_SEGMENTS_PER_RADIAN)
}


// ── Command implementation ─────────────────────────────────────────────────

enum Step {
    /// Type the offset distance, accept the previous value with Enter,
    /// choose Through, or pick the first point of a reference distance.
    Distance,

    /// First reference point has been picked; the second point defines
    /// the offset distance.
    ReferenceSecond { first: DVec3 },

    SelectObject { locked: Option<f64> },

    PickSide {
        targets: Vec<EntityType>,
        locked: Option<f64>,
        multiple: bool,
    },
}

pub struct OffsetCommand {
    step: Step,
    /// Live entity supplied by the scene before an object-pick is handled. The
    /// command holds no copy of the drawing, so this also covers objects created
    /// by earlier offsets while the command remains active.
    picked: Option<EntityType>,
    /// The object under the cursor, supplied by the scene for the hover preview.
    hovered: Option<(Handle, EntityType)>,
    /// Last cursor position the preview saw. A distance typed at the side
    /// step places the offset relative to it.
    cursor: Option<DVec3>,
    /// A Yes/No or Current/Source answer is being collected for this option.
    awaiting: Option<Await>,
    /// Erase option: replace the source object with its offset.
    erase_source: bool,
    /// Layer option: put offsets on the current layer instead of the source's.
    layer_current: bool,
    /// The side step's targets are document objects (not chained offsets), so
    /// Erase can replace them.
    targets_are_sources: bool,
    /// Offsets committed by this command that Undo can still take back.
    made: usize,
    /// How a polyline's convex corner closes (OFFSETGAPTYPE).
    join: JoinStyle,
}

#[cfg(test)]
thread_local! {
    pub(crate) static TARGET_ENTITY_CLONES: std::cell::Cell<usize> =
        const { std::cell::Cell::new(0) };
}

/// The join OFFSETGAPTYPE asks for: 0 extends the offset pieces to a sharp
/// corner, 1 closes it with an arc, 2 with a chamfer.
pub fn join_style_for_gap_type(gap_type: i16) -> JoinStyle {
    match gap_type {
        1 => JoinStyle::Arc,
        2 => JoinStyle::Chamfer,
        _ => JoinStyle::Extend,
    }
}

/// Which option prompt is waiting for an answer.
#[derive(Clone, Copy, PartialEq)]
enum Await {
    Erase,
    Layer,
}

/// The entity types `compute_offsets` can offset.
pub fn is_offsettable(e: &EntityType) -> bool {
    matches!(
        e,
        EntityType::Line(_)
            | EntityType::Circle(_)
            | EntityType::Arc(_)
            | EntityType::LwPolyline(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_)
            | EntityType::XLine(_)
            | EntityType::Ray(_)
    )
}

impl OffsetCommand {
    pub fn new() -> Self {
        Self {
            step: Step::Distance,
            picked: None,
            hovered: None,
            cursor: None,
            awaiting: None,
            erase_source: false,
            layer_current: false,
            targets_are_sources: false,
            made: 0,
            join: JoinStyle::default(),
        }
    }

    /// The join a polyline's convex corner takes (OFFSETGAPTYPE).
    pub fn with_join(mut self, join: JoinStyle) -> Self {
        self.join = join;
        self
    }

    /// Leave the distance step with the given mode (Some = locked distance,
    /// None = through) for the object-pick loop.
    fn advance_from_distance(&mut self, locked: Option<f64>) -> CmdResult {
        self.step = Step::SelectObject { locked };
        CmdResult::NeedPoint
    }

    /// Undo option: take back the last offset and return to the object pick.
    fn undo_last(&mut self) -> Option<CmdResult> {
        if self.made == 0 {
            return None;
        }
        self.made -= 1;
        let locked = match &self.step {
            Step::SelectObject { locked } | Step::PickSide { locked, .. } => *locked,
            _ => return None,
        };
        self.step = Step::SelectObject { locked };
        Some(CmdResult::UndoDocument)
    }
    fn accept_distance(&mut self, distance: f64) -> CmdResult {
        // A typed zero (or no number) would make an invisible coincident copy.
        if !distance.is_finite() || distance.abs() < 1e-9 {
            return CmdResult::ReportError(
                t!("OFFSET: the distance must be a length greater than zero.").into_owned(),
            );
        }
        let distance = distance.abs();

        defaults::set_offset_dist(distance);
        self.advance_from_distance(Some(distance));

        let d = format!("{:.4}", distance);

        CmdResult::ReportMeasurement(
            t!("OFFSET distance = %{d}", d = d).into_owned()
        )
    }

    /// Offset the side step's targets with `pt` choosing the side: toward it,
    /// or away from it when `flip` is set. Each target offsets by its own
    /// through-distance, or by the locked magnitude.
    fn place(&mut self, pt: DVec3, flip: bool) -> CmdResult {
        let (locked, targets, multiple) = match &self.step {
            Step::PickSide {
                locked,
                targets,
                multiple,
            } => {
                #[cfg(test)]
                TARGET_ENTITY_CLONES.with(|count| count.set(count.get() + targets.len()));
                (*locked, targets.clone(), *multiple)
            }

            _ => return CmdResult::NeedPoint,
        };
        let mut per_target: Vec<(Handle, Vec<EntityType>)> = Vec::new();
        // Targets whose offset vanished, named so the command line can say
        // which object was left out of the result.
        let mut vanished: Vec<&str> = Vec::new();
        for entity in &targets {
            let mag = locked.unwrap_or_else(|| perp_distance(entity, pt));
            if mag < 1e-9 {
                continue;
            }
            let side = if flip {
                match far_side(entity, pt, mag) {
                    Some(side) => side,
                    None => continue,
                }
            } else {
                pt
            };
            match compute_offsets(entity, mag, side, self.join) {
                Ok(offsets) if !offsets.is_empty() => {
                    per_target.push((entity.common().handle, offsets));
                }
                Ok(_) => vanished.push(entity_type_name(entity)),
                Err(message) => return CmdResult::ReportError(message),
            }
        }
        let mut news: Vec<EntityType> = per_target
            .iter()
            .flat_map(|(_, offsets)| offsets.iter().cloned())
            .collect();
        if news.is_empty() {
            return CmdResult::ReportError(
                if targets.iter().all(|e| perp_distance(e, pt) < 1e-9) && locked.is_none() {
                    t!("Pick a point off the object to choose the side to offset toward.")
                        .into_owned()
                } else {
                    t!("The offset would vanish: the distance is too large for this object.")
                        .into_owned()
                },
            );
        }
        self.made += 1;
        // Erase option: the offset replaces its source object. Only the
        // objects picked from the drawing qualify — a Multiple chain's
        // targets are the offsets just made, which are not replaced again.
        let erase = self.erase_source && self.targets_are_sources;
        self.targets_are_sources = false;
        if multiple {
            // Multiple mode chains from the result just created, matching
            // OFFSET's repeated fixed-distance behavior (parallel/concentric
            // series instead of duplicate copies at the first offset).
            self.step = Step::PickSide {
                targets: news.clone(),
                locked,
                multiple: true,
            };
        } else {
            // Classic loop (#418): commit this offset and go back to the object
            // pick at the same distance, until Enter / Esc finishes.
            self.step = Step::SelectObject { locked };
        }
        let result = if erase {
            CmdResult::ReplaceManyContinue(per_target)
        } else if news.len() == 1 {
            CmdResult::CommitEntity(news.pop().unwrap())
        } else {
            CmdResult::CommitEntities(news)
        };
        match vanished_note(&vanished) {
            Some(note) => CmdResult::Noted {
                result: Box::new(result),
                note,
            },
            None => result,
        }
    }
}

/// The command-line note for targets whose offset vanished while the others
/// were offset, or `None` when every target made an offset.
fn vanished_note(names: &[&str]) -> Option<String> {
    if names.is_empty() {
        return None;
    }
    let names = names.join(", ");
    Some(
        t!(
            "OFFSET left out %{names}: its offset would vanish at this distance.",
            names = names
        )
        .into_owned(),
    )
}

impl CadCommand for OffsetCommand {
    // An offset copies its source: colour, linetype, lineweight and
    // transparency stay as the source's. Only the layer follows the Layer option.
    fn preserve_commit_style(&self) -> bool {
        true
    }
    fn preserve_commit_layer(&self) -> bool {
        !self.layer_current
    }
    fn name(&self) -> &'static str {
        "OFFSET"
    }

    fn prompt(&self) -> String {
        match self.awaiting {
            Some(Await::Erase) => {
                return t!("OFFSET  Erase source object after offsetting? [Yes/No] <No>:").into_owned()
            }
            Some(Await::Layer) => {
                return t!("OFFSET  Enter layer option for offset objects [Current/Source] <Source>:")
                    .into_owned()
            }
            None => {}
        }
        match &self.step {
            Step::Distance => {
                let distance = defaults::get_offset_dist();
                let d = if distance < 0.0 { "Through".into() } else { format!("{distance:.4}") };
                t!(
                    "OFFSET  Specify offset distance or first reference point [Through] <%{d}>:",
                    d = d
                )
                .into_owned()
            }

            Step::ReferenceSecond { .. } => {
                t!("OFFSET  Specify second reference point:").into_owned()
            }
            Step::SelectObject { .. } => {
                t!("OFFSET  Select object to offset (Enter to finish):").into_owned()
            }
            Step::PickSide {
                targets,
                locked,
                multiple,
                ..
            } => {
                let n: std::borrow::Cow<'_, str> = if targets.len() > 1 {
                    t!(" (%{count} objects)", count = targets.len())
                } else {
                    std::borrow::Cow::Borrowed("")
                };
                match (locked, multiple) {
                    (Some(d), false) => {
                        let d = format!("{:.4}", d);
                        t!(
                            "OFFSET%{n}  Click side or [Multiple]  [distance %{d}]:",
                            n = n,
                            d = d
                        )
                        .into_owned()
                    }
                    (Some(d), true) => {
                        let d = format!("{:.4}", d);
                        t!(
                            "OFFSET%{n} Multiple  Click next side [distance %{d}]:",
                            n = n,
                            d = d
                        )
                        .into_owned()
                    }
                    (None, false) => {
                        t!("OFFSET%{n}  Click through point or [Multiple]:", n = n).into_owned()
                    }
                    (None, true) => {
                        t!("OFFSET%{n} Multiple  Click next through point:", n = n).into_owned()
                    }
                }
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.awaiting {
            Some(Await::Erase) => {
                return vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")]
            }
            Some(Await::Layer) => {
                return vec![CmdOption::new("Current", "C"), CmdOption::new("Source", "S")]
            }
            None => {}
        }
        match &self.step {
            Step::Distance => vec![
                CmdOption::new("Through", "T"),
                CmdOption::new("Erase", "E"),
                CmdOption::new("Layer", "L"),
                CmdOption::enter(&if defaults::get_offset_dist() < 0.0 {
                    "Through".into()
                } else {
                    format!("{:.4}", defaults::get_offset_dist())
                }),
            ],
            Step::SelectObject { .. } => {
                let mut opts = Vec::new();
                if self.made > 0 {
                    opts.push(CmdOption::new("Undo", "U"));
                }
                opts.push(CmdOption::enter("Exit"));
                opts
            }
            Step::PickSide { multiple, .. } => {
                let mut opts = Vec::new();
                if !multiple {
                    opts.push(CmdOption::new("Multiple", "M"));
                }
                if self.made > 0 {
                    opts.push(CmdOption::new("Undo", "U"));
                }
                opts.push(CmdOption::enter("Exit"));
                opts
            }
            Step::ReferenceSecond { .. } => Vec::new(),
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        self.undo_last()
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.step, Step::SelectObject { .. })
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        let locked = match &self.step {
            Step::SelectObject { locked } => *locked,
            _ => return CmdResult::NeedPoint,
        };
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }

        // The host supplies the picked object before this call; without it the
        // object is unknown and the refusal below names what OFFSET needs.
        let entity = self.picked.take();

        // Accept every type compute_offsets can offset — including XLine (#296),
        // and Ellipse/Spline whose offset functions existed but weren't reachable.
        match entity {
            Some(e) if crate::modules::draw::modify::trim::lies_on_tilted_plane(&e) => {
                CmdResult::ReportError(
                    t!("OFFSET: a polyline on a tilted plane cannot be offset in plan view.")
                        .into_owned(),
                )
            }
            Some(e) if is_offsettable(&e) => {
                self.step = Step::PickSide {
                    targets: vec![e],
                    locked,
                    multiple: false,
                };
                self.targets_are_sources = true;
                CmdResult::NeedPoint
            }
            _ => CmdResult::ReportError(
                t!("OFFSET needs a line, arc, circle, ellipse, polyline, spline, construction line or ray.")
                    .into_owned(),
            ),
        }
    }

    // The distance step takes a typed magnitude; the side step accepts one
    // too, re-locking the distance mid-command. The object pick takes Undo.
    fn wants_text_input(&self) -> bool {
        matches!(self.step, Step::Distance | Step::PickSide { .. })
    }

    // Both steps take a typed point as well: at the distance step it is the
    // first reference point, at the side step the through point.
    fn takes_typed_points(&self) -> bool {
        matches!(self.step, Step::Distance | Step::PickSide { .. })
    }

    fn dyn_field(&self) -> crate::command::DynField {
        match self.step {
            // The offset distance is a length, so its box shows drafting units
            // and precision like any other distance.
            Step::Distance | Step::PickSide { .. } => crate::command::DynField::Distance,

            Step::ReferenceSecond { .. }
            | Step::SelectObject { .. } => crate::command::DynField::Point,
        }
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        match &self.step {
            Step::Distance => (defaults::get_offset_dist() >= 0.0)
                .then(defaults::get_offset_dist),
            Step::PickSide { targets, locked, .. } => Some(locked.unwrap_or_else(|| {
                targets
                    .first()
                    .map(|e| perp_distance(e, cursor))
                    .unwrap_or(0.0)
            })),
            _ => None,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let t = text.trim().replace(',', ".");
        let upper = t.to_uppercase();
        match self.awaiting {
            Some(Await::Erase) => {
                match upper.as_str() {
                    "Y" | "YES" => self.erase_source = true,
                    "N" | "NO" | "" => self.erase_source = false,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("OFFSET: enter Y (erase the source) or N (keep it).").into_owned(),
                        ))
                    }
                }
                self.awaiting = None;
                return Some(CmdResult::NeedPoint);
            }
            Some(Await::Layer) => {
                match upper.as_str() {
                    "C" | "CURRENT" => self.layer_current = true,
                    "S" | "SOURCE" | "" => self.layer_current = false,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::t!("OFFSET: enter C (Current) or S (Source).").into_owned(),
                        ))
                    }
                }
                self.awaiting = None;
                return Some(CmdResult::NeedPoint);
            }
            None => {}
        }
        if matches!(upper.as_str(), "U" | "UNDO")
            && matches!(self.step, Step::SelectObject { .. } | Step::PickSide { .. })
        {
            return self.undo_last();
        }
        // Erase / Layer belong to the distance step.
        if matches!(self.step, Step::Distance) {
            if upper == "E" || upper == "ERASE" {
                self.awaiting = Some(Await::Erase);
                return Some(CmdResult::NeedPoint);
            }
            if upper == "L" || upper == "LAYER" {
                self.awaiting = Some(Await::Layer);
                return Some(CmdResult::NeedPoint);
            }
        }
        match &mut self.step {
            Step::Distance => {
                if t.eq_ignore_ascii_case("t") || t.eq_ignore_ascii_case("through") {
                    defaults::set_offset_dist(-1.0);
                    return Some(self.advance_from_distance(None));
                }
                if let Some(d) = crate::entities::common::parse_typed_length(&t) {
                    return Some(self.accept_distance(d));
                }
                Some(CmdResult::ReportError(
                    t!("OFFSET: enter a distance or a point, or T (Through), E (Erase) or L (Layer).")
                        .into_owned(),
                ))
            }
            Step::PickSide {
                locked,
                multiple,
                ..
            } => {
                if t.eq_ignore_ascii_case("m") || t.eq_ignore_ascii_case("multiple") {
                    *multiple = true;
                    return Some(CmdResult::NeedPoint);
                }
                let Some(d) = crate::entities::common::parse_typed_length(&t) else {
                    return Some(CmdResult::ReportError(
                        t!("OFFSET: enter a distance or a point.").into_owned(),
                    ));
                };
                if !d.is_finite() || d.abs() < 1e-9 {
                    return Some(CmdResult::ReportError(
                        t!("OFFSET: the distance must be a length greater than zero.").into_owned(),
                    ));
                }
                let mag = d.abs();
                defaults::set_offset_dist(mag);
                *locked = Some(mag);
                // The cursor has already chosen the side, so the value places
                // the offset now: on the cursor's side, or the other side when
                // negative. Before the cursor has been seen, the click still
                // chooses.
                match self.cursor {
                    Some(cursor) => Some(self.place(cursor, d < 0.0)),
                    None => Some(CmdResult::NeedPoint),
                }
            }
            _ => None,
        }
    }

    fn wants_hover_entity(&self, handle: Handle) -> bool {
        !handle.is_null() && matches!(self.step, Step::SelectObject { .. })
    }

    fn inject_hover_entity(&mut self, handle: Handle, entity: EntityType) {
        self.hovered = Some((handle, entity));
    }

    fn on_hover_entity(&mut self, handle: Handle, _pt: DVec3) -> Vec<WireModel> {
        if handle.is_null() || !matches!(self.step, Step::SelectObject { .. }) {
            return vec![];
        }
        if let Some((hovered, entity)) = &self.hovered {
            let pts = if *hovered == handle { entity_wire_pts(entity) } else { Vec::new() };
            if !pts.is_empty() {
                return vec![WireModel::solid_f64(
                    "offset_hover".into(),
                    pts,
                    WireModel::PREVIEW,
                    false,
                )];
            }
        }
        vec![]
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            Step::Distance => {
                self.step = Step::ReferenceSecond { first: pt };
                return CmdResult::NeedPoint;
            }

            Step::ReferenceSecond { first } => {
                let distance = first.distance(pt);

                if distance <= 1e-9 {
                    return CmdResult::NeedPoint;
                }

                return self.accept_distance(distance);
            }

            _ => {}
        }

        self.place(pt, false)
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        self.cursor = Some(pt);
        if let Step::ReferenceSecond { first } = &self.step {
            return vec![WireModel::solid_f64(
                "offset_reference_distance".into(),
                vec![first.to_array(), pt.to_array()],
                WireModel::PREVIEW,
                false,
            )];
        }

        let (locked, targets) = match &self.step {
            Step::PickSide { locked, targets, .. } => (*locked, targets),
            _ => return vec![],
        };
        let mut wires = Vec::new();
        for (target_index, entity) in targets.iter().enumerate() {
            let mag = locked.unwrap_or_else(|| perp_distance(entity, pt));
            if mag < 1e-9 {
                continue;
            }
            // A refusal shows its message when the side is picked; the preview
            // simply has nothing to draw for it.
            let Ok(results) = compute_offsets(entity, mag, pt, self.join) else {
                continue;
            };
            for (result_index, result) in results.into_iter().enumerate() {
                let pts = entity_wire_pts(&result);
                if !pts.is_empty() {
                    wires.push(WireModel::solid_f64(
                        format!("offset_preview_{target_index}_{result_index}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
            }
        }
        wires
    }

    fn on_enter(&mut self) -> CmdResult {
        match &self.step {
            // Enter / Space on the distance step accepts the last distance —
            // the "repeat the same value with just Space" flow (#418).
            Step::Distance => {
                let d = defaults::get_offset_dist();
                if d < 0.0 { self.advance_from_distance(None) } else { self.accept_distance(d) }
            }
            _ => CmdResult::Cancel,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["OFFSET"] });  // OffsetCommand

#[cfg(test)]
mod offset_tests {
    use super::*;
    use codec::types::Vector2;

    fn rect(corners: &[[f64; 2]]) -> LwPolyline {
        LwPolyline {
            vertices: corners
                .iter()
                .map(|&[x, y]| LwVertex::new(Vector2::new(x, y)))
                .collect(),
            is_closed: true,
            ..Default::default()
        }
    }

    /// Offset `corners` by 10 toward `side` and return the result's XY bounds.
    fn offset_bbox(corners: &[[f64; 2]], side: DVec3) -> [f64; 4] {
        let out = offset_lwpolyline(&rect(corners), 10.0, side);
        let Some(EntityType::LwPolyline(r)) = out else {
            panic!("offset did not return an lwpolyline");
        };
        let (mut minx, mut miny, mut maxx, mut maxy) =
            (f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY);
        for v in &r.vertices {
            minx = minx.min(v.location.x);
            miny = miny.min(v.location.y);
            maxx = maxx.max(v.location.x);
            maxy = maxy.max(v.location.y);
        }
        [minx, miny, maxx, maxy]
    }

    fn approx(a: [f64; 4], b: [f64; 4]) -> bool {
        a.iter().zip(b).all(|(x, y)| (x - y).abs() < 1e-6)
    }

    // A pick *outside* the loop must offset outward and a pick *inside* must
    // offset inward, regardless of the rectangle's winding. Regression for the
    // first-segment sign heuristic, which sent a CCW rectangle inward when the
    // outward pick sat beside it (issue 166).
    /// A side point on a line's extension gives no side, and a typed zero distance
    /// is refused: neither makes an offset silently.
    #[test]
    fn side_on_the_line_and_a_zero_distance_are_refused_not_taken() {
        let mut line = LineEnt::new();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(10.0, 0.0, 0.0);
        let on_extension = DVec3::new(20.0, 0.0, 0.0);
        let offsets = compute_offsets(&EntityType::Line(line), 1.0, on_extension, JoinStyle::default())
            .expect("no error, only no side");
        assert!(offsets.is_empty(), "a side on the line gives no offset");
        let mut cmd = OffsetCommand::new();
        assert!(
            matches!(cmd.accept_distance(0.0), CmdResult::ReportError(_)),
            "a typed zero is refused"
        );
    }

    /// A ray offsets like a construction line: its base point moves to the side the
    /// pick is on and its direction is kept.
    #[test]
    fn ray_offset_moves_its_base_to_the_side_and_keeps_the_direction() {
        let ray = RayEnt::new(Vector3::new(0.0, 0.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        assert!(is_offsettable(&EntityType::Ray(ray.clone())));
        let out = compute_offsets(
            &EntityType::Ray(ray),
            3.0,
            DVec3::new(5.0, 3.0, 0.0),
            JoinStyle::default(),
        )
            .expect("the ray offsets");
        let [EntityType::Ray(offset)] = out.as_slice() else {
            panic!("one ray comes back: {out:?}");
        };
        assert!(offset.base_point.x.abs() <= 1e-9, "base x {}", offset.base_point.x);
        assert!((offset.base_point.y - 3.0).abs() <= 1e-9, "base y {}", offset.base_point.y);
        assert_eq!(offset.direction, Vector3::new(1.0, 0.0, 0.0), "the direction is kept");
    }

    /// A polyline with per-vertex widths keeps them through OFFSET: AutoCAD keeps
    /// (1,3), (3,3), (3,3) on the offset of (0,0)-(10,0)-(10,10) at distance 2, and
    /// the offset is (0,-2)-(12,-2)-(12,10).
    #[test]
    fn offset_keeps_the_per_vertex_widths_of_the_source() {
        let mut p = LwPolyline::new();
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.start_width = 1.0;
        v0.end_width = 3.0;
        let mut v1 = LwVertex::from_coords(10.0, 0.0);
        v1.start_width = 3.0;
        v1.end_width = 3.0;
        let mut v2 = LwVertex::from_coords(10.0, 10.0);
        v2.start_width = 3.0;
        v2.end_width = 3.0;
        p.vertices = vec![v0, v1, v2];
        let Some(EntityType::LwPolyline(out)) =
            offset_lwpolyline(&p, 2.0, DVec3::new(5.0, -5.0, 0.0))
        else {
            panic!("the polyline offsets");
        };
        let widths: Vec<(f64, f64)> =
            out.vertices.iter().map(|v| (v.start_width, v.end_width)).collect();
        assert_eq!(widths, vec![(1.0, 3.0), (3.0, 3.0), (3.0, 3.0)], "the widths are kept");
        let points: Vec<(f64, f64)> =
            out.vertices.iter().map(|v| (v.location.x, v.location.y)).collect();
        let expected = [(0.0, -2.0), (12.0, -2.0), (12.0, 10.0)];
        assert_eq!(points.len(), expected.len(), "{points:?}");
        for (got, want) in points.iter().zip(expected) {
            assert!(
                (got.0 - want.0).abs() <= 1e-9 && (got.1 - want.1).abs() <= 1e-9,
                "offset vertex {got:?} expected {want:?}"
            );
        }
    }

    #[test]
    fn rect_offset_direction_is_winding_independent() {
        let ccw = [[0.0, 0.0], [100.0, 0.0], [100.0, 60.0], [0.0, 60.0]];
        let cw = [[0.0, 0.0], [0.0, 60.0], [100.0, 60.0], [100.0, 0.0]];
        let out = [-10.0, -10.0, 110.0, 70.0];
        let inn = [10.0, 10.0, 90.0, 50.0];
        // Pick beside the rectangle (outside, mid-height) → outward, both windings.
        assert!(approx(offset_bbox(&ccw, DVec3::new(-10.0, 30.0, 0.0)), out));
        assert!(approx(offset_bbox(&cw, DVec3::new(-10.0, 30.0, 0.0)), out));
        // Pick inside → inward, both windings.
        assert!(approx(offset_bbox(&ccw, DVec3::new(50.0, 30.0, 0.0)), inn));
        assert!(approx(offset_bbox(&cw, DVec3::new(50.0, 30.0, 0.0)), inn));
        // Pick clearly outside below → outward (the case that worked before).
        assert!(approx(offset_bbox(&ccw, DVec3::new(50.0, -10.0, 0.0)), out));
    }
}

#[cfg(test)]
mod option_tests {
    use super::*;

    fn line(x1: f64, y1: f64, x2: f64, y2: f64, handle: u64) -> EntityType {
        let mut line = codec::entities::Line::from_coords(x1, y1, 0.0, x2, y2, 0.0);
        line.common.handle = Handle::new(handle);
        EntityType::Line(line)
    }

    /// The command holds no copy of the drawing: the object under the cursor and
    /// the object picked are the ones the scene supplies, so an offset made
    /// earlier in the command is hovered and picked like any other object.
    #[test]
    fn hover_and_pick_use_the_objects_the_scene_supplies() {
        let mut cmd = OffsetCommand::new();
        cmd.step = Step::SelectObject { locked: None };
        let committed = line(0.0, 2.0, 10.0, 2.0, 119);
        assert!(cmd.wants_hover_entity(Handle::new(119)));
        assert!(!cmd.wants_hover_entity(Handle::NULL));
        assert!(cmd.on_hover_entity(Handle::new(119), DVec3::ZERO).is_empty());
        cmd.inject_hover_entity(Handle::new(119), committed.clone());
        assert_eq!(cmd.on_hover_entity(Handle::new(119), DVec3::ZERO).len(), 1);
        assert!(
            cmd.on_hover_entity(Handle::new(118), DVec3::ZERO).is_empty(),
            "a hover for another object is not drawn from the old entity"
        );
        cmd.inject_picked_entity(committed);
        assert!(matches!(cmd.on_entity_pick(Handle::new(119), DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(cmd.step, Step::PickSide { .. }));
    }

    fn keywords(cmd: &OffsetCommand) -> Vec<String> {
        cmd.options().into_iter().map(|o| o.keyword).collect()
    }

    #[test]
    fn erase_replaces_the_source_object() {
        let mut cmd = OffsetCommand::new();
        assert_eq!(keywords(&cmd), ["T", "E", "L", ""]);
        assert!(matches!(cmd.on_text_input("E"), Some(CmdResult::NeedPoint)));
        assert_eq!(keywords(&cmd), ["Y", "N"]);
        assert!(matches!(cmd.on_text_input("Y"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("2"), Some(CmdResult::ReportMeasurement(_))));
        cmd.inject_picked_entity(line(0.0, 0.0, 10.0, 0.0, 1));
        assert!(matches!(cmd.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0)), CmdResult::NeedPoint));
        match cmd.on_point(DVec3::new(5.0, 5.0, 0.0)) {
            CmdResult::ReplaceManyContinue(replacements) => {
                assert_eq!(replacements.len(), 1);
                assert_eq!(replacements[0].0, Handle::new(1));
                assert_eq!(replacements[0].1.len(), 1);
            }
            _ => panic!("erase should replace the source with its offset"),
        }
        // Back at the object pick, with Undo now available.
        assert_eq!(keywords(&cmd), ["U", ""]);
        assert!(matches!(cmd.on_text_input("U"), Some(CmdResult::UndoDocument)));
        assert_eq!(keywords(&cmd), [""]);
    }

    #[test]
    fn layer_current_drops_source_layer_preservation() {
        let mut cmd = OffsetCommand::new();
        assert!(cmd.preserve_commit_layer());
        cmd.on_text_input("L");
        assert_eq!(keywords(&cmd), ["C", "S"]);
        cmd.on_text_input("C");
        assert!(!cmd.preserve_commit_layer());
        assert!(matches!(cmd.step, Step::Distance));
        cmd.on_text_input("2");
        cmd.inject_picked_entity(line(0.0, 0.0, 10.0, 0.0, 1));
        cmd.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(cmd.on_point(DVec3::new(5.0, 5.0, 0.0)), CmdResult::CommitEntity(_)));
    }
}

#[cfg(test)]
mod drag_tests {
    use super::*;
    use codec::types::Vector2;

    fn line_y0() -> EntityType {
        let mut line = codec::entities::Line::from_coords(0.0, 0.0, 0.0, 10.0, 0.0, 0.0);
        line.common.handle = Handle::new(1);
        EntityType::Line(line)
    }

    /// Through mode with `target` picked and the cursor hovering at `cursor`.
    fn dragging(mut target: EntityType, cursor: [f64; 2]) -> OffsetCommand {
        let mut cmd = OffsetCommand::new();
        cmd.on_text_input("T");
        if target.common().handle.is_null() { target.common_mut().handle = Handle::new(1); }
        let handle = target.common().handle;
        cmd.inject_picked_entity(target);
        cmd.on_entity_pick(handle, DVec3::ZERO);
        cmd.on_preview_wires(DVec3::new(cursor[0], cursor[1], 0.0));
        cmd
    }

    fn committed_line_y(result: Option<CmdResult>) -> f64 {
        match result {
            Some(CmdResult::CommitEntity(EntityType::Line(l))) => l.start.y,
            _ => panic!("expected one committed line"),
        }
    }

    fn closed_triangle() -> LwPolyline {
        let mut p = LwPolyline::new();
        for corner in [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]] {
            p.add_vertex(LwVertex::new(Vector2::new(corner[0], corner[1])));
        }
        p.is_closed = true;
        p
    }

    #[test]
    fn a_polyline_off_the_plan_view_is_refused_with_its_reason() {
        let mut p = closed_triangle();
        p.normal = Vector3::new(0.0, 1.0, 0.0);
        let message = compute_offsets(
            &EntityType::LwPolyline(p),
            1.0,
            DVec3::new(5.0, 3.0, 0.0),
            JoinStyle::default(),
        )
            .expect_err("a polyline off the plan view is refused");
        assert!(message.contains("plan view"), "{message}");
    }

    #[test]
    fn a_polyline_with_a_non_finite_bulge_is_refused_not_straightened() {
        let mut p = closed_triangle();
        p.vertices[1].bulge = f64::NAN;
        let message = compute_offsets(
            &EntityType::LwPolyline(p),
            1.0,
            DVec3::new(5.0, 3.0, 0.0),
            JoinStyle::default(),
        )
            .expect_err("a NaN bulge is refused");
        assert!(message.contains("bulge"), "{message}");
    }

    #[test]
    fn typed_distance_places_on_the_cursor_side() {
        let mut cmd = dragging(line_y0(), [5.0, 3.0]);
        assert!((committed_line_y(cmd.on_text_input("2")) - 2.0).abs() < 1e-9);
        // The loop continues at the typed distance.
        assert!(matches!(cmd.step, Step::SelectObject { locked: Some(d) } if d == 2.0));
    }

    #[test]
    fn negative_distance_places_on_the_other_side() {
        let mut cmd = dragging(line_y0(), [5.0, 3.0]);
        assert!((committed_line_y(cmd.on_text_input("-2")) + 2.0).abs() < 1e-9);
        assert_eq!(defaults::get_offset_dist(), 2.0);
    }

    #[test]
    fn negative_distance_inside_a_circle_grows_it() {
        let circle = EntityType::Circle(CircleEnt {
            center: codec::types::Vector3::new(0.0, 0.0, 0.0),
            radius: 10.0,
            ..Default::default()
        });
        let mut cmd = dragging(circle.clone(), [3.0, 0.0]);
        match cmd.on_text_input("-1") {
            Some(CmdResult::CommitEntity(EntityType::Circle(c))) => assert!((c.radius - 11.0).abs() < 1e-9),
            _ => panic!("expected one committed circle"),
        }
        let mut cmd = dragging(circle, [3.0, 0.0]);
        match cmd.on_text_input("1") {
            Some(CmdResult::CommitEntity(EntityType::Circle(c))) => assert!((c.radius - 9.0).abs() < 1e-9),
            _ => panic!("expected one committed circle"),
        }
    }

    // A U whose arms sit 1 apart. From inside the left arm the nearest wall
    // faces the gap; mirroring the cursor its full 1.9 across would land in
    // the right arm, back inside the loop. -0.25 must still go outward.
    #[test]
    fn negative_distance_does_not_mirror_across_a_gap() {
        let u = EntityType::LwPolyline(LwPolyline {
            vertices: [
                [0.0, 0.0], [9.0, 0.0], [9.0, 10.0], [5.0, 10.0],
                [5.0, 2.0], [4.0, 2.0], [4.0, 10.0], [0.0, 10.0],
            ]
            .iter()
            .map(|&[x, y]| LwVertex::new(Vector2::new(x, y)))
            .collect(),
            is_closed: true,
            ..Default::default()
        });
        let mut cmd = dragging(u, [2.1, 6.0]);
        match cmd.on_text_input("-0.25") {
            Some(CmdResult::CommitEntity(EntityType::LwPolyline(p))) => {
                let min_x = p.vertices.iter().map(|v| v.location.x).fold(f64::INFINITY, f64::min);
                assert!((min_x + 0.25).abs() < 1e-6, "offset went inward: min x {min_x}");
            }
            _ => panic!("expected one committed polyline"),
        }
    }

    #[test]
    fn without_preselection_the_distance_comes_first() {
        let cmd = OffsetCommand::new();
        assert!(matches!(cmd.step, Step::Distance));
    }

    #[test]
    fn distance_steps_show_a_drafting_distance_field() {
        let mut cmd = OffsetCommand::new();
        assert_eq!(cmd.dyn_field(), crate::command::DynField::Distance);
        cmd.step = Step::PickSide {
            targets: vec![line_y0()],
            locked: None,
            multiple: false,
        };
        assert_eq!(cmd.dyn_field(), crate::command::DynField::Distance);
    }
}

#[cfg(test)]
mod fit_tests {
    use super::*;
    use crate::entities::curve::entity_curve_xy;
    use crate::modules::draw::modify::spline_ops::spline_to_nurbs;
    use codec::entities::Circle as CircleEnt;
    use codec::types::Vector3;
    use std::f64::consts::{FRAC_1_SQRT_2, FRAC_PI_2, TAU};

    fn v3(x: f64, y: f64, z: f64) -> Vector3 {
        Vector3::new(x, y, z)
    }

    /// Axis-aligned ellipse centred on the origin.
    fn ellipse(a: f64, b: f64) -> EllipseEnt {
        let mut e = EllipseEnt::default();
        e.center = v3(0.0, 0.0, 0.0);
        e.major_axis = v3(a, 0.0, 0.0);
        e.minor_axis_ratio = b / a;
        e.start_parameter = 0.0;
        e.end_parameter = TAU;
        e.normal = v3(0.0, 0.0, 1.0);
        e.common.handle = Handle::new(1);
        e
    }

    /// The quarter circle of radius `r` in the first quadrant, as the
    /// rational quadratic NURBS a drawing stores for it.
    fn quarter_circle(r: f64) -> EntityType {
        let mut s = SplineEnt::default();
        s.degree = 2;
        s.control_points = vec![v3(r, 0.0, 0.0), v3(r, r, 0.0), v3(0.0, r, 0.0)];
        s.weights = vec![1.0, FRAC_1_SQRT_2, 1.0];
        s.knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0];
        s.normal = v3(0.0, 0.0, 1.0);
        s.flags.rational = true;
        s.common.handle = Handle::new(2);
        EntityType::Spline(s)
    }

    /// The full circle of radius `r` as a closed rational quadratic NURBS.
    fn full_circle(r: f64) -> EntityType {
        let w = FRAC_1_SQRT_2;
        let corners = [
            (1.0, 0.0),
            (1.0, 1.0),
            (0.0, 1.0),
            (-1.0, 1.0),
            (-1.0, 0.0),
            (-1.0, -1.0),
            (0.0, -1.0),
            (1.0, -1.0),
            (1.0, 0.0),
        ];
        let mut s = SplineEnt::default();
        s.degree = 2;
        s.control_points = corners
            .iter()
            .map(|&(x, y)| v3(r * x, r * y, 0.0))
            .collect();
        s.weights = vec![1.0, w, 1.0, w, 1.0, w, 1.0, w, 1.0];
        s.knots = vec![0.0, 0.0, 0.0, 1.0, 1.0, 2.0, 2.0, 3.0, 3.0, 4.0, 4.0, 4.0];
        s.normal = v3(0.0, 0.0, 1.0);
        s.flags.rational = true;
        s.flags.closed = true;
        s.common.handle = Handle::new(3);
        EntityType::Spline(s)
    }

    /// Exact distance from `p` to the planar source curve, from the kernel.
    fn distance_to(source: &EntityType, p: [f64; 2]) -> f64 {
        let curve = entity_curve_xy(source).expect("the source is a planar curve");
        kernel::geom2d::closest_point(&curve, p).distance
    }

    /// OFFSET of `source` by the typed `distance`, the cursor choosing the side
    /// after Through and an object pick, at the side step.
    fn offset_with_cursor(source: &EntityType, distance: &str, cursor: [f64; 2]) -> CmdResult {
        let mut cmd = OffsetCommand::new();
        cmd.on_text_input("T");
        cmd.inject_picked_entity(source.clone());
        cmd.on_entity_pick(source.common().handle, DVec3::ZERO);
        cmd.on_preview_wires(DVec3::new(cursor[0], cursor[1], 0.0));
        cmd.on_text_input(distance)
            .expect("a typed distance is handled")
    }

    fn committed_spline(result: CmdResult) -> SplineEnt {
        match result {
            CmdResult::CommitEntity(EntityType::Spline(spline)) => spline,
            CmdResult::ReportError(message) => panic!("offset refused: {message}"),
            _ => panic!("expected one committed spline"),
        }
    }

    /// `count` points of the spline at evenly spaced parameters, both ends included.
    fn samples(spline: &SplineEnt, count: usize) -> Vec<[f64; 2]> {
        let curve = spline_to_nurbs(spline).expect("the result is a valid spline");
        (0..count)
            .map(|i| curve.point_at(i as f64 / (count - 1) as f64))
            .collect()
    }

    #[test]
    fn outward_ellipse_offset_is_five_from_the_ellipse_everywhere() {
        let source = EntityType::Ellipse(ellipse(40.0, 15.0));
        let spline = committed_spline(offset_with_cursor(&source, "5", [0.0, 100.0]));
        let tolerance = 1e-6 * 40.0;
        for p in samples(&spline, 2000) {
            let d = distance_to(&source, p);
            assert!((d - 5.0).abs() <= tolerance, "distance {d} at {p:?}");
        }
    }

    #[test]
    fn inward_ellipse_offset_is_five_from_the_ellipse_everywhere() {
        let source = EntityType::Ellipse(ellipse(40.0, 15.0));
        let spline = committed_spline(offset_with_cursor(&source, "5", [5.0, 0.0]));
        let tolerance = 1e-6 * 40.0;
        for p in samples(&spline, 2000) {
            let d = distance_to(&source, p);
            assert!((d - 5.0).abs() <= tolerance, "distance {d} at {p:?}");
        }
    }

    #[test]
    fn inward_ellipse_offset_past_the_radius_of_curvature_is_refused() {
        // The tightest bend is b²/a = 5.625 at the major vertices. Twenty
        // inward folds the offset over itself there.
        let source = EntityType::Ellipse(ellipse(40.0, 15.0));
        match offset_with_cursor(&source, "20", [5.0, 0.0]) {
            CmdResult::ReportError(message) => assert!(!message.is_empty()),
            _ => panic!("an offset that loops back on itself must be refused with a message"),
        }
    }

    #[test]
    fn inward_ellipse_offset_just_inside_the_bend_is_exact() {
        // 5.5 is under the tightest radius of curvature, b²/a = 5.625.
        let source = EntityType::Ellipse(ellipse(40.0, 15.0));
        let spline = committed_spline(offset_with_cursor(&source, "5.5", [5.0, 0.0]));
        let tolerance = 1e-6 * 40.0;
        for p in samples(&spline, 2000) {
            let d = distance_to(&source, p);
            assert!((d - 5.5).abs() <= tolerance, "distance {d} at {p:?}");
        }
    }

    #[test]
    fn inward_ellipse_offset_just_past_the_bend_is_refused() {
        // 6 is past b²/a = 5.625. The fold there is narrow, and it is still a loop.
        let source = EntityType::Ellipse(ellipse(40.0, 15.0));
        assert!(matches!(
            offset_with_cursor(&source, "6", [5.0, 0.0]),
            CmdResult::ReportError(_)
        ));
    }

    #[test]
    fn elliptical_arc_offset_is_open_over_the_same_span() {
        let mut arc = ellipse(40.0, 15.0);
        arc.end_parameter = FRAC_PI_2;
        let source = EntityType::Ellipse(arc);
        let spline = committed_spline(offset_with_cursor(&source, "5", [44.0, 16.5]));
        assert!(!spline.flags.closed);
        let curve = spline_to_nurbs(&spline).expect("valid spline");
        // The ends move by 5 along their outward normals: (40, 0) → (45, 0)
        // and (0, 15) → (0, 20).
        let tolerance = 1e-6 * 40.0;
        let start = curve.point_at(0.0);
        let end = curve.point_at(1.0);
        assert!(
            (start[0] - 45.0).hypot(start[1]) <= tolerance,
            "start {start:?}"
        );
        assert!(end[0].hypot(end[1] - 20.0) <= tolerance, "end {end:?}");
    }

    #[test]
    fn rational_spline_offset_lies_on_the_true_offset_circle() {
        let source = quarter_circle(10.0);
        let spline = committed_spline(offset_with_cursor(&source, "2", [20.0, 20.0]));
        let tolerance = 1e-6 * 10.0;
        for p in samples(&spline, 2000) {
            let r = p[0].hypot(p[1]);
            assert!((r - 12.0).abs() <= tolerance, "radius {r} at {p:?}");
        }
    }

    #[test]
    fn closed_rational_spline_offset_stays_closed() {
        let source = full_circle(10.0);
        let spline = committed_spline(offset_with_cursor(&source, "2", [20.0, 20.0]));
        assert!(spline.flags.closed, "a closed spline must come back closed");
        let tolerance = 1e-6 * 10.0;
        let points = samples(&spline, 2000);
        for p in &points {
            let r = p[0].hypot(p[1]);
            assert!((r - 12.0).abs() <= tolerance, "radius {r} at {p:?}");
        }
        let (first, last) = (points[0], points[points.len() - 1]);
        assert!((first[0] - last[0]).hypot(first[1] - last[1]) <= tolerance);
    }

    #[test]
    fn through_distance_to_a_circle_is_exact() {
        // The pick is exactly 3 from the circle. A tessellated outline would
        // measure a chord, which is nearer the pick than the true curve.
        let mut c = CircleEnt::default();
        c.center = v3(0.0, 0.0, 0.0);
        c.radius = 10.0;
        c.normal = v3(0.0, 0.0, 1.0);
        c.common.handle = Handle::new(4);
        let source = EntityType::Circle(c);
        let (sin, cos) = 0.3f64.sin_cos();
        let mut cmd = OffsetCommand::new();
        cmd.on_text_input("T");
        let handle = source.common().handle;
        cmd.inject_picked_entity(source);
        cmd.on_entity_pick(handle, DVec3::ZERO);
        match cmd.on_point(DVec3::new(13.0 * cos, 13.0 * sin, 0.0)) {
            CmdResult::CommitEntity(EntityType::Circle(out)) => {
                assert!((out.radius - 13.0).abs() < 1e-9, "radius {}", out.radius);
            }
            _ => panic!("expected one committed circle"),
        }
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the erase prompt an unknown answer is refused with Yes and No named,
    /// and the prompt stays up.
    #[test]
    fn unknown_answer_at_the_erase_prompt_names_the_options() {
        let mut cmd = OffsetCommand::new();
        cmd.awaiting = Some(Await::Erase);
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown erase answer is refused with a message");
        };
        assert!(message.contains("erase") && message.contains("keep"), "{message}");
        assert!(matches!(cmd.awaiting, Some(Await::Erase)));
    }

    /// At the layer prompt an unknown answer is refused with Current and Source
    /// named, and the prompt stays up.
    #[test]
    fn unknown_answer_at_the_layer_prompt_names_the_options() {
        let mut cmd = OffsetCommand::new();
        cmd.awaiting = Some(Await::Layer);
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown layer answer is refused with a message");
        };
        assert!(message.contains("Current") && message.contains("Source"), "{message}");
        assert!(matches!(cmd.awaiting, Some(Await::Layer)));
    }
}
