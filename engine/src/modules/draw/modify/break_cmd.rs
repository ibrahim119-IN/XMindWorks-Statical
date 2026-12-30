// BREAK command — remove a portion of a Line, Arc, Circle, or LwPolyline.
//
// Workflow:
//   1. Click to select the entity AND set the first break point.
//   2. Click a second break point.
//   The segment between the two points (going CCW for arcs/circles) is removed.
//
//   BREAK @ (at-sign as second point) → Break at a single point (splits without gap).

use crate::modules::draw::modify::spline_ops::SplineFrame;
use codec::entities::{
    Arc as ArcEnt, Ellipse as EllipseEnt, Line as LineEnt, LwPolyline, Spline as SplineEnt,
};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

// ── Ribbon definition ──────────────────────────────────────────────────────

#[allow(dead_code)]
pub fn tool() -> ToolDef {
    ToolDef {
        id: "BREAK",
        label: "Break",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/modify_break.svg")),
        event: ModuleEvent::Command("BREAK".to_string()),
    }
}

// ── Geometry ───────────────────────────────────────────────────────────────

/// Break `entity` between world-space points `p1` and `p2`.
/// Returns the replacement entities (empty vec means "erase, no replacement").
pub fn break_entity(entity: &EntityType, p1: DVec3, p2: DVec3) -> Option<Vec<EntityType>> {
    match entity {
        EntityType::Line(line) => Some(break_line(line, p1, p2)),
        EntityType::Arc(arc) => Some(break_arc(arc, p1, p2)),
        EntityType::Circle(c) => Some(break_circle(c, p1, p2)),
        EntityType::LwPolyline(p) => Some(break_lwpolyline(p, p1, p2)),
        EntityType::Ellipse(e) => Some(break_ellipse(e, p1, p2)),
        EntityType::Spline(s) => break_spline(s, p1, p2),
        _ => None,
    }
}

fn break_line(line: &LineEnt, p1: DVec3, p2: DVec3) -> Vec<EntityType> {
    let s = DVec3::new(line.start.x, line.start.y, line.start.z);
    let e = DVec3::new(line.end.x, line.end.y, line.end.z);
    let dir = e - s;
    let len2 = dir.length_squared();
    if len2 < 1e-12 {
        return vec![];
    }
    let t1 = (p1 - s).dot(dir) / len2;
    let t2 = (p2 - s).dot(dir) / len2;
    let (ta, tb) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };
    let ta = ta.clamp(0.0, 1.0);
    let tb = tb.clamp(0.0, 1.0);

    // Single-point break (ta ≈ tb): split into two coincident-endpoint lines
    let pa = world_to_dxf(s + dir * ta);
    let pb = world_to_dxf(s + dir * tb);
    let start = world_to_dxf(s);
    let end = world_to_dxf(e);

    let mut result = Vec::new();
    // First segment: start → pa
    if (pa - start).length() > 1e-6 {
        let mut ent = line.clone();
        ent.common.handle = Handle::NULL;
        ent.start = vec3_to_v3(start);
        ent.end = vec3_to_v3(pa);
        result.push(EntityType::Line(ent));
    }
    // Second segment: pb → end
    if (end - pb).length() > 1e-6 {
        let mut ent = line.clone();
        ent.common.handle = Handle::NULL;
        ent.start = vec3_to_v3(pb);
        ent.end = vec3_to_v3(end);
        result.push(EntityType::Line(ent));
    }
    result
}

fn picked_spans(curve: &kernel::space::PlanarCurve, p1: DVec3, p2: DVec3) -> Option<Vec<[f64; 2]>> {
    let first = curve.plane.project(p1.to_array())?;
    let second = curve.plane.project(p2.to_array())?;
    let a = kernel::geom2d::closest_point(&curve.curve, first).t;
    let b = kernel::geom2d::closest_point(&curve.curve, second).t;
    kernel::geom2d::break_spans(&curve.curve, a, b, kernel::geom2d::Tolerance::new(1e-9))
}

fn break_arc(arc: &ArcEnt, p1: DVec3, p2: DVec3) -> Vec<EntityType> {
    let curve = crate::entities::curve::arc_curve(arc);
    let Some(spans) = picked_spans(&curve, p1, p2) else {
        return vec![EntityType::Arc(arc.clone())];
    };
    let kernel::geom2d::Curve::Arc(geometry) = &curve.curve else { unreachable!() };
    spans.into_iter().map(|[from, to]| {
        let mut result = arc.clone();
        result.common.handle = Handle::NULL;
        result.start_angle = (geometry.start_angle + from * geometry.sweep()).rem_euclid(std::f64::consts::TAU);
        result.end_angle = (geometry.start_angle + to * geometry.sweep()).rem_euclid(std::f64::consts::TAU);
        EntityType::Arc(result)
    }).collect()
}

fn break_circle(circle: &codec::entities::Circle, p1: DVec3, p2: DVec3) -> Vec<EntityType> {
    let curve = crate::entities::curve::circle_curve(circle);
    // Both picks at one point: the circle becomes one arc that starts and ends there,
    // a full turn (equal angles span a full turn in the kernel's arc sweep).
    if (p1 - p2).length() <= 1e-9 * (1.0 + circle.radius) {
        if let Some(first) = curve.plane.project(p1.to_array()) {
            let t = kernel::geom2d::closest_point(&curve.curve, first).t;
            let mut arc = ArcEnt::new();
            arc.common = circle.common.clone();
            arc.common.handle = Handle::NULL;
            arc.center = circle.center;
            arc.radius = circle.radius;
            arc.thickness = circle.thickness;
            arc.normal = circle.normal;
            arc.start_angle = (t * std::f64::consts::TAU).rem_euclid(std::f64::consts::TAU);
            arc.end_angle = arc.start_angle;
            return vec![EntityType::Arc(arc)];
        }
    }
    let Some(spans) = picked_spans(&curve, p1, p2) else {
        return vec![EntityType::Circle(circle.clone())];
    };
    spans.into_iter().map(|[from, to]| {
        let mut arc = ArcEnt::new();
        arc.common = circle.common.clone();
        arc.common.handle = Handle::NULL;
        arc.center = circle.center;
        arc.radius = circle.radius;
        arc.thickness = circle.thickness;
        arc.normal = circle.normal;
        arc.start_angle = from * std::f64::consts::TAU;
        arc.end_angle = (to * std::f64::consts::TAU).rem_euclid(std::f64::consts::TAU);
        EntityType::Arc(arc)
    }).collect()
}
fn break_lwpolyline(p: &LwPolyline, p1: DVec3, p2: DVec3) -> Vec<EntityType> {
    let unchanged = || vec![EntityType::LwPolyline(p.clone())];
    let Some(curve) = crate::entities::curve::lwpolyline_curve(p) else { return unchanged(); };
    let Some(spans) = picked_spans(&curve, p1, p2) else { return unchanged(); };
    let kernel::geom2d::Curve::Polyline(geometry) = &curve.curve else { unreachable!() };
    let mut result = Vec::with_capacity(spans.len());
    for [from, to] in spans {
        let Some(range) = geometry.ranged(from, to) else { return unchanged(); };
        let mut fragment = p.clone();
        fragment.common.handle = Handle::NULL;
        fragment.is_closed = false;
        fragment.vertices.clear();
        for (index, vertex) in range.polyline.vertices.iter().enumerate() {
            // The final vertex has no outgoing segment. Keep its source metadata
            // when it is an original endpoint, otherwise the preceding segment's.
            let segment = &range.segments[index.min(range.segments.len() - 1)];
            let last = index == range.segments.len();
            let source = if last && segment.to == 1.0 {
                (segment.source_index + 1) % p.vertices.len()
            } else { segment.source_index };
            let mut output = p.vertices[source].clone();
            output.location.x = vertex.position[0];
            output.location.y = vertex.position[1];
            if !last || segment.to != 1.0 {
                let original = &p.vertices[segment.source_index];
                let widths = segment.interpolate(original.start_width, original.end_width);
                output.start_width = widths[0];
                output.end_width = widths[1];
                output.bulge = if last { range.polyline.vertices[index - 1].bulge } else { vertex.bulge };
            }
            fragment.vertices.push(output);
        }
        result.push(EntityType::LwPolyline(fragment));
    }
    result
}
fn break_ellipse(ell: &EllipseEnt, p1: DVec3, p2: DVec3) -> Vec<EntityType> {
    let Some(curve) = crate::entities::curve::ellipse_curve(ell) else {
        return vec![EntityType::Ellipse(ell.clone())];
    };
    let Some(spans) = picked_spans(&curve, p1, p2) else {
        return vec![EntityType::Ellipse(ell.clone())];
    };
    let kernel::geom2d::Curve::Ellipse(geometry) = &curve.curve else { unreachable!() };
    spans.into_iter().map(|[from, to]| {
        let mut result = ell.clone();
        result.common.handle = Handle::NULL;
        result.start_parameter = geometry.start_parameter + from * geometry.sweep();
        result.end_parameter = geometry.start_parameter + to * geometry.sweep();
        EntityType::Ellipse(result)
    }).collect()
}
fn world_to_dxf(v: DVec3) -> DVec3 {
    // World = DXF (identity).
    DVec3::new(v.x, v.y, v.z)
}

fn vec3_to_v3(v: DVec3) -> Vector3 {
    Vector3::new(v.x, v.y, v.z)
}

/// Break a spline in its own plane, so every kept piece is the original curve,
/// Z and non-XY planes included. `None` when the spline does not lie in one
/// plane, which BREAK refuses.
fn break_spline(spl: &SplineEnt, p1: DVec3, p2: DVec3) -> Option<Vec<EntityType>> {
    let frame = SplineFrame::of(spl)?;
    let unchanged = || Some(vec![EntityType::Spline(spl.clone())]);
    let Some(t1) = frame.nearest_t([p1.x, p1.y, p1.z]) else {
        return unchanged();
    };
    let Some(t2) = frame.nearest_t([p2.x, p2.y, p2.z]) else {
        return unchanged();
    };
    let (t0, t_end) = frame.domain();

    let (ta, tb) = if t1 <= t2 { (t1, t2) } else { (t2, t1) };

    // Single-point break (ta ≈ tb): split into two segments at that point.
    if (tb - ta).abs() < 1e-9 {
        return Some(match frame.cut(spl, ta) {
            Some((left, right)) => {
                vec![EntityType::Spline(left), EntityType::Spline(right)]
            }
            None => vec![EntityType::Spline(spl.clone())],
        });
    }

    // Two-point break: keep [t0..ta] and [tb..t_end], discard middle. A piece of a
    // closed spline is an open curve, so the closed and periodic flags are cleared.
    let open = |mut piece: codec::entities::Spline| {
        piece.flags.closed = false;
        piece.flags.periodic = false;
        piece
    };
    // Left piece [t0, ta]
    let left = if ta - t0 > 1e-9 { frame.cut(spl, ta).map(|(left, _)| open(left)) } else { None };
    // Right piece [tb, t_end]
    let right = if t_end - tb > 1e-9 { frame.cut(spl, tb).map(|(_, right)| open(right)) } else { None };
    // A closed or periodic spline's two pieces meet at its seam, so they are one open
    // spline from the second point round the seam to the first, as AutoCAD returns it.
    if spl.flags.closed || spl.flags.periodic {
        if let (Some(left), Some(right)) = (&left, &right) {
            let joined = crate::modules::draw::modify::join::join_to_source(
                &EntityType::Spline(right.clone()),
                &[(Handle::NULL, &EntityType::Spline(left.clone()))],
            )?;
            return Some(vec![joined.0]);
        }
    }
    let mut result = vec![];
    if let Some(left) = left {
        result.push(EntityType::Spline(left));
    }
    if let Some(right) = right {
        result.push(EntityType::Spline(right));
    }
    Some(result)
}

// ── CadCommand (simplified — break logic via CmdResult::BreakEntity) ───────

/// Thin wrapper for commands.rs to register the break command using the
/// BreakEntity CmdResult variant added below.
pub struct BreakInteractiveCommand {
    target: Option<Handle>,
    p1: Option<DVec3>,
    /// The object the driver injected for the pending entity pick.
    picked: Option<EntityType>,
}

impl BreakInteractiveCommand {
    pub fn new() -> Self {
        Self {
            target: None,
            p1: None,
            picked: None,
        }
    }

    /// Starts on one preselected object, so BREAK asks for the first break
    /// point instead of the object. Refused by name when BREAK cannot break it.
    pub fn with_preselection(mut self, handle: Handle, entity: &EntityType) -> Result<Self, String> {
        if let Some(message) = unsupported_reason(entity) {
            return Err(message);
        }
        self.target = Some(handle);
        Ok(self)
    }
}

/// Why BREAK cannot take `entity`, as a command-line message; `None` when it
/// can. Checked at the pick, so an object that cannot be broken never reaches
/// the break points.
fn unsupported_reason(entity: &EntityType) -> Option<String> {
    match entity {
        EntityType::Line(_)
        | EntityType::Arc(_)
        | EntityType::Circle(_)
        | EntityType::LwPolyline(_)
        | EntityType::Ellipse(_) => None,
        EntityType::Spline(spl) if SplineFrame::of(spl).is_some() => None,
        EntityType::Spline(_) => Some(
            crate::t!(
                "BREAK: this spline does not lie in one plane, so it cannot be broken exactly; nothing changed."
            )
            .into_owned(),
        ),
        other => {
            let kind = crate::entities::names::ui_name(other);
            Some(
                crate::tf!(
                    "BREAK: {kind} objects cannot be broken; select a line, arc, circle, ellipse, spline or polyline.", kind = kind
                )
                .into_owned(),
            )
        }
    }
}

impl CadCommand for BreakInteractiveCommand {
    fn name(&self) -> &'static str {
        "BREAK"
    }

    fn prompt(&self) -> String {
        if self.target.is_none() {
            crate::t!("BREAK  Select object:").into_owned()
        } else if self.p1.is_none() {
            crate::t!("BREAK  Specify first break point:").into_owned()
        } else {
            crate::t!("BREAK  Specify second break point or [First point]:").into_owned()
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.target.is_none()
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        if self.target.is_some() && self.p1.is_some() {
            vec![crate::command::CmdOption::new("First point", "F")]
        } else {
            Vec::new()
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let handle = self.target?;
        match text.trim().to_ascii_uppercase().as_str() {
            "F" | "FIRST" => {
                self.p1 = None;
                Some(CmdResult::NeedPoint)
            }
            "@" => self.p1.map(|point| CmdResult::BreakEntity {
                handle, p1: point, p2: point,
            }),
            _ => None,
        }
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let Some(entity) = self.picked.take() else {
            return CmdResult::NeedPoint;
        };
        if let Some(message) = unsupported_reason(&entity) {
            return CmdResult::ReportError(message);
        }
        self.target = Some(handle);
        self.p1 = Some(pt);
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let handle = match self.target {
            Some(h) => h,
            None => return CmdResult::Cancel,
        };
        let p1 = match self.p1 {
            Some(p) => p,
            None => {
                self.p1 = Some(pt);
                return CmdResult::NeedPoint;
            }
        };
        CmdResult::BreakEntity { handle, p1, p2: pt }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, _pt: DVec3) -> Option<WireModel> {
        None
    }
}

// ── BREAKATPOINT (BAP) — split at a single point, no gap ──────────────────

pub struct BreakAtPointCommand {
    target: Option<Handle>,
}

impl BreakAtPointCommand {
    pub fn new() -> Self {
        Self { target: None }
    }
}

impl CadCommand for BreakAtPointCommand {
    fn name(&self) -> &'static str {
        "BREAKATPOINT"
    }

    fn prompt(&self) -> String {
        if self.target.is_none() {
            t!("BREAKATPOINT  Select object:").into_owned()
        } else {
            t!("BREAKATPOINT  Specify break point:").into_owned()
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.target.is_none()
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        self.target = Some(handle);
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.target {
            Some(handle) => CmdResult::BreakEntity {
                handle,
                p1: pt,
                p2: pt,
            },
            None => CmdResult::Cancel,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["BREAKATPOINT"] });  // BreakAtPointCommand
inventory::submit!(crate::command::CommandRegistration { names: &["BREAK"] });  // BreakInteractiveCommand

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::LwVertex;
    use codec::types::Vector2;

    /// BREAK at a single point turns a circle into one arc that starts and ends at
    /// the point: a full turn, not the unchanged circle.
    #[test]
    fn breaking_a_circle_at_one_point_makes_a_full_turn_arc() {
        let mut circle = codec::entities::Circle::new();
        circle.radius = 5.0;
        let pick = DVec3::new(5.0, 0.0, 0.0);
        let pieces = break_entity(&EntityType::Circle(circle), pick, pick).expect("a circle breaks");
        assert_eq!(pieces.len(), 1, "one arc: {pieces:?}");
        let EntityType::Arc(arc) = &pieces[0] else {
            panic!("the circle becomes an arc, got {:?}", pieces[0]);
        };
        assert!(arc.start_angle.abs() <= 1e-9 && arc.end_angle.abs() <= 1e-9, "starts at the pick");
        let sweep = kernel::geom2d::arc_span(arc.start_angle, arc.end_angle);
        assert!((sweep - std::f64::consts::TAU).abs() <= 1e-9, "a full turn: {sweep}");
    }

    #[test]
    fn first_option_replaces_the_selection_point_and_at_reuses_it() {
        let handle = Handle::new(7);
        let mut command = BreakInteractiveCommand::new();
        command.inject_picked_entity(EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        )));
        assert!(matches!(
            command.on_entity_pick(handle, DVec3::new(1.0, 2.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(command.options().len(), 1);
        assert!(matches!(command.on_text_input("F"), Some(CmdResult::NeedPoint)));

        let replacement = DVec3::new(3.0, 4.0, 0.0);
        assert!(matches!(command.on_point(replacement), CmdResult::NeedPoint));
        assert!(matches!(
            command.on_text_input("@"),
            Some(CmdResult::BreakEntity { handle: result, p1, p2 })
                if result == handle && p1 == replacement && p2 == replacement
        ));
    }

    /// The driver injects the picked object before the pick; an object BREAK
    /// cannot break is named at the pick and the command asks again.
    #[test]
    fn break_names_an_unsupported_object_at_the_pick_and_asks_again() {
        let handle = Handle::new(8);
        let mut command = BreakInteractiveCommand::new();
        command.inject_picked_entity(EntityType::Point(Default::default()));
        let CmdResult::ReportError(message) = command.on_entity_pick(handle, DVec3::ZERO) else {
            panic!("a point is refused at the pick");
        };
        assert!(message.contains("Point"), "{message}");
        assert!(command.needs_entity_pick(), "the command asks for an object again");
    }

    #[test]
    fn a_preselected_object_starts_at_the_first_break_point() {
        let line = EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        ));
        let command = BreakInteractiveCommand::new()
            .with_preselection(Handle::new(9), &line)
            .expect("a line can be broken");
        assert!(!command.needs_entity_pick(), "the object is not asked for again");
        assert_eq!(command.prompt(), "BREAK  Specify first break point:");
    }

    #[test]
    fn a_preselected_unsupported_object_is_refused_by_name() {
        let point = EntityType::Point(Default::default());
        let Err(message) = BreakInteractiveCommand::new().with_preselection(Handle::new(9), &point)
        else {
            panic!("a point cannot be broken");
        };
        assert!(message.contains("Point"), "{message}");
    }

    #[test]
    fn curved_polyline_break_preserves_partial_bulges_widths_and_plane() {
        let mut polyline = LwPolyline::new();
        polyline.normal = Vector3::new(0.0, 1.0, 0.0);
        polyline.elevation = 5.0;
        let mut first_vertex = LwVertex::new(Vector2::new(0.0, 0.0));
        first_vertex.bulge = 1.0;
        first_vertex.start_width = 2.0;
        first_vertex.end_width = 4.0;
        polyline.vertices = vec![first_vertex, LwVertex::from_coords(10.0, 0.0)];
        let curve = crate::entities::curve::lwpolyline_curve(&polyline).unwrap();
        let first = DVec3::from_array(curve.point_at(0.25));
        let second = DVec3::from_array(curve.point_at(0.75));

        let fragments = break_lwpolyline(&polyline, first, second);
        assert_eq!(fragments.len(), 2);
        let EntityType::LwPolyline(before) = &fragments[0] else { panic!("expected polyline") };
        let EntityType::LwPolyline(after) = &fragments[1] else { panic!("expected polyline") };
        assert_eq!(before.normal, polyline.normal);
        assert_eq!(before.elevation, polyline.elevation);
        assert!((before.vertices[0].start_width - 2.0).abs() < 1e-12);
        assert!((before.vertices[0].end_width - 2.5).abs() < 1e-12);
        assert!((after.vertices[0].start_width - 3.5).abs() < 1e-12);
        assert!((after.vertices[0].end_width - 4.0).abs() < 1e-12);
        let expected_bulge = (std::f64::consts::PI / 16.0).tan();
        assert!((before.vertices[0].bulge - expected_bulge).abs() < 1e-12);
        assert!((after.vertices[0].bulge - expected_bulge).abs() < 1e-12);
    }
}

#[cfg(test)]
mod spline_plane_tests {
    use super::*;
    use kernel::space::NurbsCurve3;

    /// A clamped cubic through `controls`, stored with `normal`.
    fn cubic(controls: &[[f64; 3]], normal: Vector3) -> SplineEnt {
        let mut spl = SplineEnt::new();
        spl.degree = 3;
        spl.control_points = controls
            .iter()
            .map(|p| Vector3::new(p[0], p[1], p[2]))
            .collect();
        spl.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        spl.normal = normal;
        spl
    }

    /// The spline's own 3D curve, evaluated independently of the command.
    fn reference(spl: &SplineEnt) -> NurbsCurve3 {
        let controls = spl.control_points.iter().map(|p| [p.x, p.y, p.z]).collect();
        let weights = vec![1.0; spl.control_points.len()];
        NurbsCurve3::new_strict(spl.degree as usize, controls, spl.knots.clone(), weights)
            .expect("the test spline is a valid cubic")
    }

    /// Breaks `spl` at the points on it with knot values `u1` and `u2`, then
    /// checks both kept pieces against the original curve at the same knot
    /// values, to 1e-9.
    fn assert_break_keeps_the_shape(spl: &SplineEnt, u1: f64, u2: f64) {
        let original = reference(spl);
        let p1 = DVec3::from_array(original.point_at_knot(u1));
        let p2 = DVec3::from_array(original.point_at_knot(u2));
        let pieces = break_entity(&EntityType::Spline(spl.clone()), p1, p2)
            .expect("a spline in one plane breaks");
        assert_eq!(pieces.len(), 2, "the break keeps the two outer pieces");
        for (piece, (lo, hi)) in pieces.iter().zip([(0.0, u1), (u2, 1.0)]) {
            let EntityType::Spline(piece) = piece else {
                panic!("a break of a spline gives splines");
            };
            let curve = reference(piece);
            let degree = piece.degree as usize;
            let (a, b) = (piece.knots[degree], piece.knots[piece.control_points.len()]);
            assert!(
                (a - lo).abs() <= 1e-12 && (b - hi).abs() <= 1e-12,
                "piece domain [{a}, {b}] is [{lo}, {hi}]"
            );
            for step in 0..=200 {
                let u = a + (b - a) * step as f64 / 200.0;
                let got = DVec3::from_array(curve.point_at_knot(u));
                let want = DVec3::from_array(original.point_at_knot(u));
                assert!(
                    (got - want).length() <= 1e-9,
                    "piece point at knot {u} is {got:?}, the original curve has {want:?}"
                );
            }
        }
    }

    const VERTICAL: [[f64; 3]; 5] = [
        [0.0, 0.0, 0.0],
        [2.0, 0.0, 4.0],
        [5.0, 0.0, -3.0],
        [8.0, 0.0, 5.0],
        [10.0, 0.0, 0.0],
    ];

    /// A spline in the vertical XZ plane keeps its shape through a break.
    #[test]
    fn break_keeps_the_shape_of_a_spline_in_a_vertical_plane() {
        assert_break_keeps_the_shape(&cubic(&VERTICAL, Vector3::new(0.0, -1.0, 0.0)), 0.3, 0.7);
    }

    /// The same vertical spline stored with the default normal (+Z), as other
    /// programs often write it. Its plane is read from its points.
    #[test]
    fn break_keeps_the_shape_of_a_vertical_spline_with_the_default_normal() {
        assert_break_keeps_the_shape(&cubic(&VERTICAL, Vector3::new(0.0, 0.0, 1.0)), 0.3, 0.7);
    }

    /// A spline at elevation 5 keeps Z through a break.
    /// Breaking a closed spline at two points gives one open spline from the second
    /// point round the seam to the first, as AutoCAD does, not two pieces.
    #[test]
    fn break_of_a_closed_spline_returns_one_open_spline_across_the_seam() {
        let mut spl = cubic(
            &[
                [0.0, 0.0, 0.0],
                [10.0, 0.0, 0.0],
                [10.0, 10.0, 0.0],
                [0.0, 10.0, 0.0],
                [-5.0, 5.0, 0.0],
                [0.0, 0.0, 0.0],
            ],
            Vector3::new(0.0, 0.0, 1.0),
        );
        spl.flags.closed = true;
        let original = reference(&spl);
        let p1 = DVec3::from_array(original.point_at_knot(0.3));
        let p2 = DVec3::from_array(original.point_at_knot(0.6));
        let pieces = break_entity(&EntityType::Spline(spl.clone()), p1, p2)
            .expect("a closed spline breaks");
        assert_eq!(pieces.len(), 1, "one open spline across the seam: {pieces:?}");
        let EntityType::Spline(joined) = &pieces[0] else {
            panic!("a break of a spline gives a spline");
        };
        assert!(!joined.flags.closed, "the result is open");
        let curve = reference(joined);
        let (lo, hi) = curve.domain();
        let start = DVec3::from_array(curve.point_at_knot(lo));
        let end = DVec3::from_array(curve.point_at_knot(hi));
        assert!((start - p2).length() <= 1e-6, "starts at the second point: {start:?}");
        assert!((end - p1).length() <= 1e-6, "ends at the first point: {end:?}");
    }

    #[test]
    fn break_keeps_the_shape_of_a_spline_at_elevation_five() {
        let controls = [
            [0.0, 0.0, 5.0],
            [2.0, 3.0, 5.0],
            [5.0, -2.0, 5.0],
            [8.0, 3.0, 5.0],
            [10.0, 0.0, 5.0],
        ];
        assert_break_keeps_the_shape(&cubic(&controls, Vector3::new(0.0, 0.0, 1.0)), 0.3, 0.7);
    }

    /// A spline whose points do not share one plane has no exact 2D frame to be
    /// broken in, so BREAK refuses it and changes nothing.
    #[test]
    fn break_refuses_a_spline_that_is_not_planar() {
        let controls = [
            [0.0, 0.0, 0.0],
            [2.0, 1.0, 4.0],
            [5.0, 0.0, -3.0],
            [8.0, 2.0, 5.0],
            [10.0, 0.0, 0.0],
        ];
        let spl = cubic(&controls, Vector3::new(0.0, 0.0, 1.0));
        let original = reference(&spl);
        let p1 = DVec3::from_array(original.point_at_knot(0.3));
        let p2 = DVec3::from_array(original.point_at_knot(0.7));
        assert!(break_entity(&EntityType::Spline(spl), p1, p2).is_none());
    }

    /// The same non-planar spline is refused when it is picked, before any
    /// break point is asked for.
    #[test]
    fn break_refuses_a_non_planar_spline_at_the_pick() {
        let controls = [
            [0.0, 0.0, 0.0],
            [2.0, 1.0, 4.0],
            [5.0, 0.0, -3.0],
            [8.0, 2.0, 5.0],
            [10.0, 0.0, 0.0],
        ];
        let spl = cubic(&controls, Vector3::new(0.0, 0.0, 1.0));
        let mut command = BreakInteractiveCommand::new();
        command.inject_picked_entity(EntityType::Spline(spl));
        let CmdResult::ReportError(message) = command.on_entity_pick(Handle::new(4), DVec3::ZERO)
        else {
            panic!("a non-planar spline is refused at the pick");
        };
        assert!(message.contains("one plane"), "{message}");
        assert!(command.needs_entity_pick(), "the object is not taken");
    }

    /// The pick refusal is the same set as the kinds `break_entity` breaks:
    /// every sample is accepted at the pick exactly when its break succeeds.
    #[test]
    fn the_pick_refusal_matches_what_break_entity_breaks() {
        let p1 = DVec3::new(2.0, 0.0, 0.0);
        let p2 = DVec3::new(7.0, 0.0, 0.0);
        let controls = [[0.0, 0.0, 0.0], [2.0, 3.0, 0.0], [5.0, -2.0, 0.0], [8.0, 3.0, 0.0], [10.0, 0.0, 0.0]];
        let non_planar = [[0.0, 0.0, 0.0], [2.0, 1.0, 4.0], [5.0, 0.0, -3.0], [8.0, 2.0, 5.0], [10.0, 0.0, 0.0]];
        let samples = [
            EntityType::Line(codec::entities::Line::from_points(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0))),
            EntityType::Arc(ArcEnt::new()),
            EntityType::Circle(codec::entities::Circle::default()),
            EntityType::LwPolyline(codec::entities::LwPolyline::new()),
            EntityType::Ellipse(codec::entities::Ellipse::default()),
            EntityType::Spline(cubic(&controls, Vector3::new(0.0, 0.0, 1.0))),
            EntityType::Spline(cubic(&non_planar, Vector3::new(0.0, 0.0, 1.0))),
            EntityType::Point(Default::default()),
            EntityType::Text(Default::default()),
            EntityType::Polyline2D(Default::default()),
            EntityType::Ray(Default::default()),
            EntityType::XLine(Default::default()),
            EntityType::Hatch(Default::default()),
        ];
        for entity in &samples {
            let breaks = break_entity(entity, p1, p2).is_some();
            let accepted = unsupported_reason(entity).is_none();
            assert_eq!(
                accepted,
                breaks,
                "{}: the pick accepts it: {accepted}, break_entity breaks it: {breaks}",
                crate::entities::names::ui_name(entity)
            );
        }
    }
}
