use codec::entities::{Polyline, Polyline2D, Polyline3D};
use kernel::geom2d::polyline_edit::{ends_coincide, split_segment_at_point};
use crate::t;

use crate::command::EntityTransform;
use crate::entities::common::{
    edit_prop as edit, format_area, format_length, parse_f64, ro_prop as ro, square_grip,
    stepper_prop as stepper, VARIES_LABEL,
};
use crate::entities::traits::{Grippable, PropertyEditable, Transformable, RenderConvertible};
use crate::scene::convert::acad_to_render::{extrusion_wall_tris, RenderEntity, RenderObject};
use crate::scene::model::object::{GripApply, GripDef, PropSection, PropValue, Property};
use crate::scene::model::wire_model::TangentGeom;
use kernel::space::{NurbsCurve3, Vec3};

// ── Polyline (old-style 3D heavy polyline) ────────────────────────────────────

fn tessellate_polyline(pl: &Polyline) -> RenderEntity {
    let pts: Vec<[f64; 3]> = pl
        .vertices
        .iter()
        .map(|v| [v.location.x, v.location.y, v.location.z])
        .collect();

    let mut points = pts.clone();
    if pl.flags.is_closed() && pts.len() >= 2 {
        points.push(pts[0]);
    }

    let key_verts = pts.clone();
    RenderEntity {
        pick_tris: Vec::new(),
        object: RenderObject::Lines(points),
        snap_pts: vec![],
        tangent_geoms: vec![],
        key_vertices: key_verts,
        fill_tris: vec![],
    }
}

impl RenderConvertible for Polyline {
    fn to_render(&self, _document: &codec::CadDocument) -> Option<RenderEntity> {
        Some(tessellate_polyline(self))
    }
}

impl Grippable for Polyline {
    fn grips(&self) -> Vec<GripDef> {
        self.vertices
            .iter()
            .enumerate()
            .map(|(i, v)| {
                square_grip(
                    i,
                    glam::DVec3::new(v.location.x, v.location.y, v.location.z),
                )
            })
            .collect()
    }

    fn apply_grip(&mut self, grip_id: usize, apply: GripApply) {
        if let Some(v) = self.vertices.get_mut(grip_id) {
            match apply {
                GripApply::Translate(d) => {
                    v.location.x += d.x as f64;
                    v.location.y += d.y as f64;
                    v.location.z += d.z as f64;
                }
                GripApply::Absolute(p) => {
                    v.location.x = p.x as f64;
                    v.location.y = p.y as f64;
                    v.location.z = p.z as f64;
                }
            }
        }
    }

    fn grip_menu(&self, _grip_id: usize) -> Vec<crate::scene::model::object::GripMenuItem> {
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        vec![
            GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            },
            GripMenuItem {
                label: "Add Vertex",
                action: GripMenuAction::AddVertex,
            },
            GripMenuItem {
                label: "Remove Vertex",
                action: GripMenuAction::RemoveVertex,
            },
        ]
    }

    fn apply_grip_menu(&mut self, grip_id: usize, action: crate::scene::model::object::GripMenuAction) {
        use crate::scene::model::object::GripMenuAction as A;
        let n = self.vertices.len();
        match action {
            A::AddVertex if grip_id < n => {
                if grip_id == n - 1 && !self.is_closed() {
                    self.vertices.push(self.vertices[grip_id].clone());
                    return;
                }
                let i1 = (grip_id + 1) % n;
                let v0 = self.vertices[grip_id].clone();
                let v1 = self.vertices[i1].clone();
                let mx = (v0.location.x + v1.location.x) * 0.5;
                let my = (v0.location.y + v1.location.y) * 0.5;
                let mz = (v0.location.z + v1.location.z) * 0.5;
                let mut new_v = v0.clone();
                new_v.location.x = mx;
                new_v.location.y = my;
                new_v.location.z = mz;
                let insert_at = (grip_id + 1).min(self.vertices.len());
                self.vertices.insert(insert_at, new_v);
            }
            A::RemoveVertex if grip_id < n && n > 2 => {
                self.vertices.remove(grip_id);
            }
            _ => {}
        }
    }
}

impl PropertyEditable for Polyline {
    fn geometry_properties(&self, _text_style_names: &[String]) -> Vec<PropSection> {
        vec![PropSection {
            title: t!("Geometry").into_owned(),
            props: vec![
                ro(t!("Vertices").as_ref(), "vertices", self.vertices.len().to_string()),
                Property {
                    label: t!("Closed").into_owned(),
                    field: "pl_closed",
                    value: PropValue::BoolToggle {
                        field: "pl_closed",
                        value: self.flags.is_closed(),
                    },
                },
            ],
        }]
    }

    fn apply_geom_prop(&mut self, field: &str, value: &str) {
        if field == "pl_closed" {
            let closed = if value == "toggle" {
                !self.flags.is_closed()
            } else {
                value == "true"
            };
            self.flags.set_closed(closed);
        }
    }
}

impl Transformable for Polyline {
    fn apply_transform(&mut self, t: &EntityTransform) {
        crate::scene::view::transform::apply_standard_entity_transform(self, t, |entity, p1, p2| {
            for v in &mut entity.vertices {
                crate::scene::view::transform::reflect_xy_point(
                    &mut v.location.x,
                    &mut v.location.y,
                    p1,
                    p2,
                );
            }
        });
    }
}

// ── Polyline2D (heavy 2D polyline with bulge) ─────────────────────────────────

/// The vertices a curve-/spline-fit 2D polyline actually DRAWS: the
/// fit-generated points (VertexFlags 8 / 1) plus any unflagged originals,
/// with the spline-frame CONTROL points (flag 16) dropped — those are editing
/// scaffolding shown only under SPLFRAME, and chaining through them draws
/// spokes across the fitted curve (#408). `None` = no fit data, draw the
/// stored vertices as-is. A fit-flagged polyline whose fit points are missing
/// falls back to the stored vertices rather than drawing nothing.
pub fn drawn_vertices2d(
    pl: &Polyline2D,
) -> Option<Vec<codec::entities::Vertex2D>> {
    use codec::entities::polyline::VertexFlags;
    let has_fit = pl.vertices.iter().any(|v| {
        v.flags.bits()
            & (VertexFlags::SPLINE_VERTEX.bits() | VertexFlags::EXTRA_VERTEX.bits())
            != 0
    });
    if !has_fit {
        return None;
    }
    let kept: Vec<_> = pl
        .vertices
        .iter()
        .filter(|v| v.flags.bits() & VertexFlags::SPLINE_CONTROL.bits() == 0)
        .cloned()
        .collect();
    (kept.len() >= 2).then_some(kept)
}

/// Indices of a polyline's frame vertices: those a curve or spline fit did not
/// generate (flags 1 and 8). A spline-fit polyline's frame is its spline frame
/// control points (flag 16); a plain polyline's frame is all its vertices.
pub(crate) fn frame_indices(pl: &Polyline2D) -> Vec<usize> {
    use codec::entities::polyline::VertexFlags;
    let generated = VertexFlags::EXTRA_VERTEX.bits() | VertexFlags::SPLINE_VERTEX.bits();
    pl.vertices
        .iter()
        .enumerate()
        .filter(|(_, vertex)| vertex.flags.bits() & generated == 0)
        .map(|(index, _)| index)
        .collect()
}

/// The vertices of a spline-fit polyline in AutoCAD's order: the first frame
/// vertex (flag 16), the generated points (flag 8), then the rest of the frame
/// (flag 16). Frame vertices lose their bulge and tangent; the curve is the
/// generated chain.
pub(crate) fn spline_fit_vertex_list(
    frame: Vec<codec::entities::Vertex2D>,
    generated: &[[f64; 2]],
    elevation: f64,
) -> Vec<codec::entities::Vertex2D> {
    use codec::entities::polyline::VertexFlags;
    let mut vertices = Vec::with_capacity(frame.len() + generated.len());
    for (index, mut vertex) in frame.into_iter().enumerate() {
        if index == 1 {
            vertices.extend(generated.iter().map(|point| {
                let mut generated_vertex = codec::entities::Vertex2D::new(codec::types::Vector3::new(
                    point[0],
                    point[1],
                    elevation,
                ));
                generated_vertex.flags = VertexFlags::from_bits(VertexFlags::SPLINE_VERTEX.bits());
                generated_vertex
            }));
        }
        vertex.flags = VertexFlags::from_bits(VertexFlags::SPLINE_CONTROL.bits());
        vertex.bulge = 0.0;
        vertex.curve_tangent = 0.0;
        vertices.push(vertex);
    }
    vertices
}

/// Regenerates a spline-fit polyline's generated vertices from its frame, after
/// a frame vertex moved. The SPLINETYPE is the polyline's smooth type, and the
/// segment count is the one it was made with, read back from the generated
/// count because the file does not store SPLINESEGS. Returns false, with the
/// polyline unchanged, when it is not spline-fit or its generated vertices do
/// not match a spline of its frame.
pub(crate) fn regenerate_spline_fit(pl: &mut Polyline2D) -> bool {
    use codec::entities::polyline::SmoothSurfaceType;
    if !pl.flags.is_spline_fit() {
        return false;
    }
    let spline_type: i16 = match pl.smooth_surface {
        SmoothSurfaceType::QuadraticBSpline => 5,
        SmoothSurfaceType::CubicBSpline => 6,
        _ => return false,
    };
    let closed = pl.flags.is_closed();
    let indices = frame_indices(pl);
    let frame_count = indices.len();
    if pl.vertices.len() < frame_count {
        return false;
    }
    let generated_count = pl.vertices.len() - frame_count;
    let spans = if closed {
        frame_count
    } else if spline_type == 6 && frame_count == 3 {
        1
    } else {
        frame_count.saturating_sub(if spline_type == 5 { 2 } else { 3 })
    };
    if spans == 0 {
        return false;
    }
    let (segments, expected) = if closed {
        let segments = generated_count / spans;
        (segments, spans * segments)
    } else {
        let segments = generated_count.saturating_sub(1) / spans;
        (segments, spans * segments + 1)
    };
    if segments == 0 || expected != generated_count {
        return false;
    }
    let Ok(segments) = i16::try_from(segments) else {
        return false;
    };
    let frame_points: Vec<[f64; 2]> = indices
        .iter()
        .map(|&index| [pl.vertices[index].location.x, pl.vertices[index].location.y])
        .collect();
    let Some(generated) = spline_fit_points(&frame_points, closed, spline_type, segments) else {
        return false;
    };
    let frame: Vec<codec::entities::Vertex2D> =
        indices.iter().map(|&index| pl.vertices[index].clone()).collect();
    pl.vertices = spline_fit_vertex_list(frame, &generated, pl.elevation);
    true
}

/// One vertex of a curve-fit POLYLINE: a frame vertex, or a fit point (flag 1)
/// where the two arcs of a segment meet. `bulge` is the arc that starts here.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct CurveFitPoint {
    pub(crate) point: [f64; 2],
    pub(crate) fit: bool,
    pub(crate) bulge: f64,
}

/// Refusal for a segment whose two arcs cannot be solved (their chords lie on
/// one line, so the joint is not determined).
pub(crate) const CURVE_FIT_NO_TWO_ARCS: &str =
    "PEDIT Fit: a segment cannot be fitted with two arcs; the polyline is unchanged.";

/// The vertices PEDIT Fit gives a polyline through `frame`, as AutoCAD writes
/// them. Every vertex has a tangent: an interior vertex's is the direction of
/// `w_in * u_(i-1) + w_out * u_i`, with `w_in = s_(i+1) * l_i` and
/// `w_out = s_(i-1) * l_(i-1)` (`u` the unit chords, `l` their lengths and
/// `s_i = |u_(i-1) x u_i|`, counting 1 at an open end). When both weights are
/// zero the vertex is a corner, arrived at along the incoming chord and left
/// along the outgoing one. An open end takes the tangent of the circle through
/// its three nearest vertices, oriented in travel direction (the chord when the
/// three are collinear). Each segment becomes two arcs meeting at a joint. Its
/// tangent is the chord when the end tangents lie on opposite sides of the
/// chord (a C segment); when both lie on one side (an S segment) it leaves the
/// chord by 2 atan(sqrt(tan|a1|/2 * tan|a2|/2)) on the side opposite a1. A
/// segment with a tangent along its chord at either end is straight, as AutoCAD
/// writes it. `tangents` overrides the tangent at frame indices.
pub(crate) fn curve_fit_points(
    frame: &[[f64; 2]],
    closed: bool,
    tangents: &[(usize, f64)],
) -> Result<Vec<CurveFitPoint>, &'static str> {
    let n = frame.len();
    if frame.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
        return Err("PEDIT Fit: a vertex is not a finite number.");
    }
    if tangents.iter().any(|(index, _)| *index >= n) {
        return Err("PEDIT Fit: a tangent is set at a vertex the polyline does not have.");
    }
    if tangents.iter().any(|(_, angle)| !angle.is_finite()) {
        return Err("PEDIT Fit: a tangent is not a finite angle.");
    }
    if closed && n < 3 {
        return Err("PEDIT Fit: a closed polyline needs at least three vertices.");
    }
    if n < 2 {
        return Err("PEDIT Fit: a curve fit needs at least two vertices.");
    }
    if n == 2 && !closed {
        // A two-vertex frame has no segment to fit: AutoCAD keeps its vertices.
        return Ok(frame
            .iter()
            .map(|point| CurveFitPoint { point: *point, fit: false, bulge: 0.0 })
            .collect());
    }
    let segs = if closed { n } else { n - 1 };
    let mut length = Vec::with_capacity(segs);
    let mut unit = Vec::with_capacity(segs);
    let mut angle = Vec::with_capacity(segs);
    for k in 0..segs {
        let (p, q) = (frame[k], frame[(k + 1) % n]);
        let (dx, dy) = (q[0] - p[0], q[1] - p[1]);
        let l = dx.hypot(dy);
        if !(l > 0.0) {
            return Err("PEDIT Fit: two consecutive vertices coincide.");
        }
        length.push(l);
        unit.push([dx / l, dy / l]);
        angle.push(dy.atan2(dx));
    }
    let longest = length.iter().copied().fold(0.0_f64, f64::max);
    let zero = 1e-12 * longest;
    // s_i = |u_(i-1) x u_i| at vertex i; the open ends count as 1.
    let sine = |i: usize| -> f64 {
        if !closed && (i == 0 || i == n - 1) {
            return 1.0;
        }
        fit_cross(unit[(i + segs - 1) % segs], unit[i % segs]).abs()
    };
    let mut tan_in = vec![0.0_f64; n];
    let mut tan_out = vec![0.0_f64; n];
    for i in 0..n {
        if !closed && i == 0 {
            tan_out[0] = fit_circle_tangent(frame[0], frame[1], frame[2], fit_sub(frame[1], frame[0]))
                .unwrap_or(angle[0]);
            continue;
        }
        if !closed && i == n - 1 {
            tan_in[i] = fit_circle_tangent(frame[i], frame[i - 1], frame[i - 2], fit_sub(frame[i], frame[i - 1]))
                .unwrap_or(angle[segs - 1]);
            continue;
        }
        let w_in = sine((i + 1) % n) * length[i % segs];
        let w_out = sine((i + n - 1) % n) * length[(i + segs - 1) % segs];
        if w_in <= zero && w_out <= zero {
            tan_in[i] = angle[(i + segs - 1) % segs];
            tan_out[i] = angle[i % segs];
            continue;
        }
        let a = unit[(i + segs - 1) % segs];
        let b = unit[i % segs];
        let d = [w_in * a[0] + w_out * b[0], w_in * a[1] + w_out * b[1]];
        if !(d[0].hypot(d[1]) > 1e-12 * (w_in + w_out)) {
            return Err("PEDIT Fit: a vertex turns back on itself; the polyline is unchanged.");
        }
        let t = d[1].atan2(d[0]);
        tan_in[i] = t;
        tan_out[i] = t;
    }
    for &(index, value) in tangents {
        tan_in[index] = value;
        tan_out[index] = value;
    }

    let mut points = Vec::with_capacity(n + segs);
    for k in 0..segs {
        let j = (k + 1) % n;
        let (ta, tb, c) = (tan_out[k], tan_in[j], angle[k]);
        let a1 = fit_wrap(ta - c);
        let a2 = fit_wrap(tb - c);
        let zero1 = a1.abs() <= 1e-9;
        let zero2 = a2.abs() <= 1e-9;
        // A tangent along the chord at either end leaves the segment straight:
        // AutoCAD writes no fit point there (probes with a user tangent).
        if zero1 || zero2 {
            points.push(CurveFitPoint { point: frame[k], fit: false, bulge: 0.0 });
            continue;
        }
        // C segment (end tangents on opposite sides of the chord): the joint
        // tangent is the chord. S segment (both on one side): the joint tangent
        // leaves the chord by 2 atan(sqrt(tan|a1|/2 * tan|a2|/2)) on the side
        // opposite a1, as AutoCAD's joint does.
        let joint_tangent = if a1 * a2 < 0.0 {
            c
        } else {
            let deviation = 2.0 * ((a1.abs() / 2.0).tan() * (a2.abs() / 2.0).tan()).sqrt().atan();
            c - a1.signum() * deviation
        };
        let s1 = fit_wrap(joint_tangent - ta);
        let s2 = fit_wrap(tb - joint_tangent);
        let chi1 = ta + s1 / 2.0;
        let chi2 = joint_tangent + s2 / 2.0;
        let d1 = [chi1.cos(), chi1.sin()];
        let d2 = [chi2.cos(), chi2.sin()];
        let det = fit_cross(d1, d2);
        let joint = if det.abs() > 1e-12 {
            let chord = fit_sub(frame[j], frame[k]);
            let mu = fit_cross(chord, d2) / det;
            [frame[k][0] + mu * d1[0], frame[k][1] + mu * d1[1]]
        } else if (s1 + s2).abs() <= 1e-9 {
            // Equal and opposite sweeps: the two arcs are symmetric about the
            // chord's midpoint, which is the joint (the rays are collinear).
            [(frame[k][0] + frame[j][0]) / 2.0, (frame[k][1] + frame[j][1]) / 2.0]
        } else {
            return Err(CURVE_FIT_NO_TWO_ARCS);
        };
        points.push(CurveFitPoint { point: frame[k], fit: false, bulge: (s1 / 4.0).tan() });
        points.push(CurveFitPoint { point: joint, fit: true, bulge: (s2 / 4.0).tan() });
    }
    if !closed {
        points.push(CurveFitPoint { point: frame[n - 1], fit: false, bulge: 0.0 });
    }
    if points.iter().any(|p| !p.point[0].is_finite() || !p.point[1].is_finite() || !p.bulge.is_finite()) {
        return Err("PEDIT Fit: a vertex is not a finite number.");
    }
    Ok(points)
}

/// Angle reduced to (-pi, pi].
fn fit_wrap(angle: f64) -> f64 {
    use std::f64::consts::{PI, TAU};
    let wrapped = (angle + PI).rem_euclid(TAU) - PI;
    if wrapped == -PI { PI } else { wrapped }
}

fn fit_sub(a: [f64; 2], b: [f64; 2]) -> [f64; 2] {
    [a[0] - b[0], a[1] - b[1]]
}

fn fit_cross(a: [f64; 2], b: [f64; 2]) -> f64 {
    a[0] * b[1] - a[1] * b[0]
}

/// Tangent direction (radians) at `a` of the circle through `a`, `b` and `c`,
/// oriented along `forward`. `None` when the three points are collinear.
fn fit_circle_tangent(a: [f64; 2], b: [f64; 2], c: [f64; 2], forward: [f64; 2]) -> Option<f64> {
    let d = 2.0 * (a[0] * (b[1] - c[1]) + b[0] * (c[1] - a[1]) + c[0] * (a[1] - b[1]));
    let scale = (b[0] - a[0]).hypot(b[1] - a[1]).max((c[0] - a[0]).hypot(c[1] - a[1]));
    if !(d.abs() > 1e-12 * scale * scale) {
        return None;
    }
    let (a2, b2, c2) = (a[0] * a[0] + a[1] * a[1], b[0] * b[0] + b[1] * b[1], c[0] * c[0] + c[1] * c[1]);
    let centre = [
        (a2 * (b[1] - c[1]) + b2 * (c[1] - a[1]) + c2 * (a[1] - b[1])) / d,
        (a2 * (c[0] - b[0]) + b2 * (a[0] - c[0]) + c2 * (b[0] - a[0])) / d,
    ];
    let radius = fit_sub(a, centre);
    let mut tangent = [-radius[1], radius[0]];
    if tangent[0] * forward[0] + tangent[1] * forward[1] < 0.0 {
        tangent = [-tangent[0], -tangent[1]];
    }
    Some(tangent[1].atan2(tangent[0]))
}

/// The points a PEDIT Spline generates from its frame, as AutoCAD writes them.
///
/// A closed frame is a periodic uniform B-spline: segment `i` runs from the
/// frame vertex `i` and gives `segments` samples, so the list has
/// `frame.len() * segments` points and does not repeat the start. An open
/// frame is a clamped uniform B-spline that starts on the first frame vertex
/// and ends on the last one: `segments` samples per span plus that end point.
/// An open cubic over exactly three vertices is the cubic through
/// `P0, P1, P1, P2`, where AutoCAD repeats the middle vertex.
///
/// `spline_type` is SPLINETYPE (5 quadratic, 6 cubic) and `segments` is
/// SPLINESEGS. `None` when the frame has fewer than three finite vertices or
/// the type or segment count is not one AutoCAD accepts.
pub fn spline_fit_points(
    frame: &[[f64; 2]],
    closed: bool,
    spline_type: i16,
    segments: i16,
) -> Option<Vec<[f64; 2]>> {
    let degree = match spline_type {
        5 => 2_usize,
        6 => 3_usize,
        _ => return None,
    };
    let segments = usize::try_from(segments).ok().filter(|count| *count >= 1)?;
    let count = frame.len();
    if count < 3 || frame.iter().any(|p| !p[0].is_finite() || !p[1].is_finite()) {
        return None;
    }
    if closed {
        let mut points = Vec::with_capacity(count * segments);
        for start in 0..count {
            for step in 0..segments {
                let weights = uniform_basis(degree, step as f64 / segments as f64);
                let mut point = [0.0, 0.0];
                for (offset, weight) in weights.iter().enumerate() {
                    let vertex = frame[(start + offset) % count];
                    point[0] += weight * vertex[0];
                    point[1] += weight * vertex[1];
                }
                points.push(point);
            }
        }
        return Some(points);
    }
    let control: Vec<[f64; 2]> = if degree == 3 && count == 3 {
        vec![frame[0], frame[1], frame[1], frame[2]]
    } else {
        frame.to_vec()
    };
    let control_count = control.len();
    let spans = control_count - degree;
    let mut knots = vec![0.0; degree + 1];
    knots.extend((1..spans).map(|index| index as f64));
    knots.extend(std::iter::repeat_n(spans as f64, degree + 1));
    let mut points = Vec::with_capacity(spans * segments + 1);
    for span in 0..spans {
        let (start, end) = (knots[degree + span], knots[degree + span + 1]);
        for step in 0..segments {
            let t = start + (end - start) * step as f64 / segments as f64;
            points.push(clamped_de_boor(&knots, &control, degree, t));
        }
    }
    points.push(control[control_count - 1]);
    Some(points)
}

/// Uniform B-spline basis weights for the segment starting at parameter `u`
/// (0 <= u < 1), over the `degree + 1` vertices from that segment's start.
fn uniform_basis(degree: usize, u: f64) -> Vec<f64> {
    match degree {
        2 => vec![(1.0 - u).powi(2) / 2.0, (-2.0 * u * u + 2.0 * u + 1.0) / 2.0, u * u / 2.0],
        _ => vec![
            (1.0 - u).powi(3) / 6.0,
            (3.0 * u.powi(3) - 6.0 * u * u + 4.0) / 6.0,
            (-3.0 * u.powi(3) + 3.0 * u * u + 3.0 * u + 1.0) / 6.0,
            u.powi(3) / 6.0,
        ],
    }
}

/// De Boor evaluation of a clamped B-spline at parameter `t` in its domain.
fn clamped_de_boor(knots: &[f64], control: &[[f64; 2]], degree: usize, t: f64) -> [f64; 2] {
    let count = control.len();
    let span = (degree..count)
        .find(|&i| knots[i] <= t && t < knots[i + 1])
        .unwrap_or(count - 1);
    let mut d: Vec<[f64; 2]> = (0..=degree).map(|j| control[j + span - degree]).collect();
    for r in 1..=degree {
        for j in (r..=degree).rev() {
            let i = j + span - degree;
            let den = knots[i + degree + 1 - r] - knots[i];
            let alpha = if den == 0.0 { 0.0 } else { (t - knots[i]) / den };
            d[j] = [
                (1.0 - alpha) * d[j - 1][0] + alpha * d[j][0],
                (1.0 - alpha) * d[j - 1][1] + alpha * d[j][1],
            ];
        }
    }
    d[degree]
}

fn tessellate_polyline2d(pl: &Polyline2D, fill_mode: bool) -> RenderEntity {
    let filtered = drawn_vertices2d(pl);
    let verts: &[codec::entities::Vertex2D] = filtered.as_deref().unwrap_or(&pl.vertices);
    if verts.is_empty() {
        return RenderEntity {
            pick_tris: Vec::new(),
            object: RenderObject::Lines(vec![]),
            snap_pts: vec![],
            tangent_geoms: vec![],
            key_vertices: vec![],
            fill_tris: vec![],
        };
    }

    let elev = pl.elevation;
    let normal = (pl.normal.x, pl.normal.y, pl.normal.z);
    let count = verts.len();
    let seg_count = if pl.is_closed() { count } else { count - 1 };
    let mut tangents: Vec<TangentGeom> = Vec::new();
    let mut key_verts: Vec<[f64; 3]> = Vec::new();

    let to_wcs = |x: f64, y: f64| -> (f64, f64, f64) {
        crate::scene::view::transform::ocs_point_to_wcs((x, y, elev), normal)
    };
    let to_pt = |v: &codec::entities::Vertex2D| -> [f64; 3] {
        let (wx, wy, wz) = to_wcs(v.location.x, v.location.y);
        [wx, wy, wz]
    };

    if !fill_mode {
        let continuous = pl.flags.bits()
            & codec::entities::PolylineFlags::LINETYPE_CONTINUOUS.bits()
            != 0;
        let mut boundary = crate::entities::common::wide_band_outline(
            &band_verts_2d(pl),
            pl.is_closed(),
            !continuous,
            &to_wcs,
        );
        if !boundary.points.is_empty() {
            if pl.thickness.abs() > 1e-10 {
                boundary = crate::entities::common::extrude_wide_band_outline(
                    boundary,
                    [
                        pl.thickness * normal.0,
                        pl.thickness * normal.1,
                        pl.thickness * normal.2,
                    ],
                );
            }
            let (tangent_geoms, key_vertices) =
                centerline_metadata_2d(verts, pl.is_closed(), &to_wcs, normal);
            return RenderEntity {
                pick_tris: Vec::new(),
                object: RenderObject::BoundaryLines {
                    points: boundary.points,
                    stations: boundary.stations,
                    point_segments: boundary.point_segments,
                    station_pieces: boundary.station_pieces,
                    source_length: boundary.source_length,
                    plinegen: continuous,
                },
                snap_pts: vec![],
                tangent_geoms,
                key_vertices,
                fill_tris: vec![],
            };
        }
    }

    if pl.thickness.abs() > 1e-10 {
        let (nx, ny, nz) = normal;
        let t = pl.thickness;
        let off = |p: [f64; 3]| -> [f64; 3] { [p[0] + t * nx, p[1] + t * ny, p[2] + t * nz] };
        let mut path: Vec<[f64; 3]> = Vec::new();
        let mut kv: Vec<[f64; 3]> = Vec::new();
        let mut tgs: Vec<TangentGeom> = Vec::new();
        let (w0x, w0y, w0z) = to_wcs(verts[0].location.x, verts[0].location.y);
        path.push([w0x, w0y, w0z]);
        kv.push([w0x, w0y, w0z]);
        for i in 0..seg_count {
            let va = &verts[i];
            let vb = &verts[(i + 1) % count];
            let (ox0, oy0) = (va.location.x, va.location.y);
            let (ox1, oy1) = (vb.location.x, vb.location.y);
            let bulge = va.bulge;
            if bulge.abs() < 1e-9 {
                let (wx, wy, wz) = to_wcs(ox1, oy1);
                path.push([wx, wy, wz]);
                let p1_pt = path[path.len() - 2];
                let p2_pt = *path.last().unwrap();
                tgs.push(TangentGeom::Line {
                    p1: p1_pt,
                    p2: p2_pt,
                });
            } else if let Some(arc) =
                crate::entities::common::BulgeArc::from_bulge([ox0, oy0], [ox1, oy1], bulge)
            {
                tgs.push(crate::entities::common::bulge_arc_to_tangent(&arc, &to_wcs, normal));
                for s in arc
                    .tessellate_angle(kernel::tessellation::DEFAULT_ANGLE)
                    .into_iter()
                    .skip(1)
                {
                    let (wx, wy, wz) = to_wcs(s[0], s[1]);
                    path.push([wx, wy, wz]);
                }
            }
            let (wbx, wby, wbz) = to_wcs(ox1, oy1);
            kv.push([wbx, wby, wbz]);
        }
        // A wide Polyline2D extrudes its whole band into a solid tube (walls +
        // caps), same as a thickened LwPolyline; a zero-width one falls through
        // to the centre-line extrusion below.
        let is_wide = pl.start_width > 1e-9
            || pl.end_width > 1e-9
            || pl
                .vertices
                .iter()
                .any(|v| v.start_width > 1e-9 || v.end_width > 1e-9);
        if is_wide {
            let (origin, fills) = wide_fills(pl);
            let (fill_tris, lines) =
                crate::entities::common::thick_band_tube(origin, &fills, t, normal, &to_wcs);
            return RenderEntity {
                pick_tris: fill_tris.clone(),
                object: RenderObject::Lines(lines),
                snap_pts: vec![],
                tangent_geoms: tgs,
                key_vertices: kv,
                fill_tris,
            };
        }
        let mut pts: Vec<[f64; 3]> = Vec::with_capacity(path.len() * 2 + kv.len() * 3 + 4);
        pts.extend_from_slice(&path);
        pts.push([f64::NAN; 3]);
        for &p in &path {
            pts.push(off(p));
        }
        if !kv.is_empty() {
            pts.push([f64::NAN; 3]);
            for (i, &pb) in kv.iter().enumerate() {
                pts.push(pb);
                pts.push(off(pb));
                if i + 1 < kv.len() {
                    pts.push([f64::NAN; 3]);
                }
            }
        }
        return RenderEntity {
            pick_tris: extrusion_wall_tris(&path, [t * nx, t * ny, t * nz]),
            object: RenderObject::Lines(pts),
            snap_pts: vec![],
            tangent_geoms: tgs,
            key_vertices: kv,
            fill_tris: vec![],
        };
    }

    for i in 0..seg_count {
        let v0 = &verts[i];
        let v1 = &verts[(i + 1) % count];
        let p0 = to_pt(v0);
        let p1 = to_pt(v1);
        let bulge = v0.bulge;

        if bulge.abs() < 1e-9 {
            tangents.push(TangentGeom::Line {
                p1: p0,
                p2: p1,
            });
        } else if let Some(arc) = crate::entities::common::BulgeArc::from_bulge(
            [v0.location.x, v0.location.y],
            [v1.location.x, v1.location.y],
            bulge,
        ) {
            tangents.push(crate::entities::common::bulge_arc_to_tangent(&arc, &to_wcs, normal));
        }

        if i == 0 {
            key_verts.push([p0[0], p0[1], p0[2]]);
        }
        key_verts.push([p1[0], p1[1], p1[2]]);
    }

    let band_verts = band_verts_2d(pl);
    let (fill_origin, fills) = wide_fills(pl);
    // A wide Polyline2D whose per-vertex widths VARY renders a smooth taper; a
    // uniform-width one keeps the constant-band Contour.
    let object = match tapered_band_verts_2d(&band_verts) {
        Some(band_verts) => {
            let (pts, widths) = crate::entities::common::tapered_band_points(
                band_verts,
                pl.is_closed(),
                &to_wcs,
            );
            RenderObject::TaperedLines(pts, widths)
        }
        None => RenderObject::Lines(
            crate::entities::curve::polyline2d_curve(pl)
                .map(|planar| crate::entities::curve::curve_points(&planar))
                .unwrap_or_default(),
        ),
    };
    RenderEntity {
        pick_tris: crate::entities::common::wide_band_tris(fill_origin, &fills),
        object,
        snap_pts: vec![],
        tangent_geoms: tangents,
        key_vertices: key_verts,
        fill_tris: vec![],
    }
}

/// Effective segment widths for a Polyline2D band.
fn band_verts_2d(
    pl: &codec::entities::Polyline2D,
) -> Vec<([f64; 2], f64, f64, f64)> {
    let default_start = pl.start_width;
    let default_end = pl.end_width;
    let filtered = drawn_vertices2d(pl);
    let verts: &[codec::entities::Vertex2D] = filtered.as_deref().unwrap_or(&pl.vertices);
    verts
        .iter()
        .map(|v| {
            let sw = if v.start_width > 1e-9 {
                v.start_width
            } else {
                default_start
            };
            let ew = if v.end_width > 1e-9 {
                v.end_width
            } else {
                default_end
            };
            ([v.location.x, v.location.y], v.bulge, sw, ew)
        })
        .collect()
}

fn tapered_band_verts_2d(
    band: &[([f64; 2], f64, f64, f64)],
) -> Option<&[([f64; 2], f64, f64, f64)]> {
    let w0 = band.first().map_or(0.0, |v| v.2);
    let varies = band
        .iter()
        .any(|&(_, _, sw, ew)| (sw - w0).abs() > 1e-9 || (ew - w0).abs() > 1e-9);
    if varies && w0.max(band.iter().map(|v| v.3).fold(0.0, f64::max)) > 1e-9 {
        Some(band)
    } else {
        None
    }
}

fn centerline_metadata_2d(
    verts: &[codec::entities::Vertex2D],
    closed: bool,
    to_wcs: &dyn Fn(f64, f64) -> (f64, f64, f64),
    normal: (f64, f64, f64),
) -> (Vec<TangentGeom>, Vec<[f64; 3]>) {
    let count = verts.len();
    let segment_count = if closed {
        count
    } else {
        count.saturating_sub(1)
    };
    let mut tangents = Vec::with_capacity(segment_count);
    let mut key_vertices = Vec::with_capacity(segment_count + 1);
    for index in 0..segment_count {
        let start = &verts[index];
        let end = &verts[(index + 1) % count];
        let p0 = to_wcs(start.location.x, start.location.y);
        let p1 = to_wcs(end.location.x, end.location.y);
        if start.bulge.abs() < 1e-9 {
            tangents.push(TangentGeom::Line {
                p1: [p0.0, p0.1, p0.2],
                p2: [p1.0, p1.1, p1.2],
            });
        } else if let Some(arc) = crate::entities::common::BulgeArc::from_bulge(
            [start.location.x, start.location.y],
            [end.location.x, end.location.y],
            start.bulge,
        ) {
            tangents.push(crate::entities::common::bulge_arc_to_tangent(&arc, to_wcs, normal));
        }
        if index == 0 {
            key_vertices.push([p0.0, p0.1, p0.2]);
        }
        key_vertices.push([p1.0, p1.1, p1.2]);
    }
    (tangents, key_vertices)
}

impl RenderConvertible for Polyline2D {
    fn to_render(&self, document: &codec::CadDocument) -> Option<RenderEntity> {
        let mut render = tessellate_polyline2d(self, document.header.fill_mode);
        // Arc segments offer their centres and quadrants.
        if self.vertices.iter().any(|v| v.bulge != 0.0) {
            let entity = codec::EntityType::Polyline2D(self.clone());
            render.snap_pts.extend(crate::entities::curve::arc_segment_snaps(&entity));
        }
        Some(render)
    }
}

/// Moves one vertex by a grip's translation, or to its absolute position.
fn move_vertex2d(v: &mut codec::entities::Vertex2D, apply: GripApply) {
    match apply {
        GripApply::Translate(d) => {
            v.location.x += d.x as f64;
            v.location.y += d.y as f64;
        }
        GripApply::Absolute(p) => {
            v.location.x = p.x as f64;
            v.location.y = p.y as f64;
        }
    }
}

impl Grippable for Polyline2D {
    fn grips(&self) -> Vec<GripDef> {
        let elev = self.elevation;
        // A spline-fit polyline shows its frame grips only; the generated
        // points follow the frame and are not edited directly.
        let indices: Vec<usize> = if self.flags.is_spline_fit() {
            frame_indices(self)
        } else {
            (0..self.vertices.len()).collect()
        };
        indices
            .iter()
            .enumerate()
            .map(|(grip, &index)| {
                let v = &self.vertices[index];
                square_grip(grip, glam::DVec3::new(v.location.x, v.location.y, elev))
            })
            .collect()
    }

    fn apply_grip(&mut self, grip_id: usize, apply: GripApply) {
        if self.flags.is_spline_fit() {
            // Move the frame vertex, then regenerate the curve from the frame;
            // a change the spline cannot follow leaves the polyline as it was.
            let Some(&index) = frame_indices(self).get(grip_id) else {
                return;
            };
            let mut moved = self.clone();
            move_vertex2d(&mut moved.vertices[index], apply);
            if regenerate_spline_fit(&mut moved) {
                *self = moved;
            }
            return;
        }
        if let Some(v) = self.vertices.get_mut(grip_id) {
            move_vertex2d(v, apply);
        }
    }

    fn grip_menu(&self, _grip_id: usize) -> Vec<crate::scene::model::object::GripMenuItem> {
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        if self.flags.is_spline_fit() {
            // Vertex add and remove would change the frame's meaning; only the
            // frame stretch is offered for a spline-fit polyline.
            return vec![GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            }];
        }
        vec![
            GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            },
            GripMenuItem {
                label: "Add Vertex",
                action: GripMenuAction::AddVertex,
            },
            GripMenuItem {
                label: "Remove Vertex",
                action: GripMenuAction::RemoveVertex,
            },
        ]
    }

    fn apply_grip_menu(&mut self, grip_id: usize, action: crate::scene::model::object::GripMenuAction) {
        use crate::scene::model::object::GripMenuAction as A;
        if self.flags.is_spline_fit() {
            return;
        }
        let n = self.vertices.len();
        match action {
            A::AddVertex if grip_id < n => {
                // The new vertex starts at the segment's midpoint; the grip driver
                // then moves it with the cursor and refits both pieces. The last
                // vertex of an open polyline extends the path from its end.
                let point = if self.is_closed() || grip_id + 1 < n {
                    segment_midpoint2d(self, grip_id)
                } else {
                    xy(&self.vertices[grip_id])
                };
                let _ = insert_polyline2d_vertex_after(self, grip_id, point);
            }
            A::RemoveVertex if grip_id < n && n > 2 => {
                self.vertices.remove(grip_id);
            }
            _ => {}
        }
    }
}

/// Effective start and end widths of a heavy polyline vertex. Each side that is
/// zero takes the polyline's default for that side, as the band is drawn.
pub(crate) fn polyline2d_vertex_segment_widths(
    vertex: &codec::entities::Vertex2D,
    default_start: f64,
    default_end: f64,
) -> (f64, f64) {
    (
        if vertex.start_width > 1e-9 { vertex.start_width } else { default_start },
        if vertex.end_width > 1e-9 { vertex.end_width } else { default_end },
    )
}

/// Turns the polyline's default widths into explicit vertex widths, so a later
/// change to one vertex's width leaves the others as they were.
pub(crate) fn materialize_polyline2d_widths(pline: &mut Polyline2D) {
    let (default_start, default_end) = (pline.start_width, pline.end_width);
    if default_start <= 1e-9 && default_end <= 1e-9 {
        return;
    }
    for vertex in &mut pline.vertices {
        let (start, end) = polyline2d_vertex_segment_widths(vertex, default_start, default_end);
        vertex.start_width = start;
        vertex.end_width = end;
    }
    pline.start_width = 0.0;
    pline.end_width = 0.0;
}

fn xy(vertex: &codec::entities::Vertex2D) -> [f64; 2] {
    [vertex.location.x, vertex.location.y]
}

/// Midpoint of the segment leaving `index`: the arc's midpoint or the chord's.
fn segment_midpoint2d(pline: &Polyline2D, index: usize) -> [f64; 2] {
    let start = xy(&pline.vertices[index]);
    let end = xy(&pline.vertices[(index + 1) % pline.vertices.len()]);
    let bulge = pline.vertices[index].bulge;
    if bulge.abs() >= 1e-9 {
        if let Some(arc) = crate::entities::common::BulgeArc::from_bulge(start, end, bulge) {
            return arc.sample(0.5);
        }
    }
    [(start[0] + end[0]) * 0.5, (start[1] + end[1]) * 0.5]
}

/// Inserts a vertex at `point` (OCS x, y) after vertex `index`, splitting that
/// vertex's segment, or extending an open polyline from its last vertex. The
/// pieces keep the segment's effective widths, interpolated linearly at the
/// point's split parameter. Shared by PEDIT Insert and the grip Add Vertex.
pub(crate) fn insert_polyline2d_vertex_after(
    pline: &mut Polyline2D,
    index: usize,
    point: [f64; 2],
) -> Result<(), &'static str> {
    let n = pline.vertices.len();
    if index >= n {
        return Err("No vertex at that position.");
    }
    if !point.iter().all(|value| value.is_finite()) {
        return Err("The new vertex position is not a finite point.");
    }
    let location = codec::Vector3::new(point[0], point[1], pline.elevation);
    if !pline.is_closed() && index + 1 == n {
        pline.vertices[index].bulge = 0.0;
        pline
            .vertices
            .push(codec::entities::Vertex2D::new(location));
        return Ok(());
    }
    let next = (index + 1) % n;
    let (start_width, end_width) = polyline2d_vertex_segment_widths(
        &pline.vertices[index],
        pline.start_width,
        pline.end_width,
    );
    let split = split_segment_at_point(
        xy(&pline.vertices[index]),
        point,
        xy(&pline.vertices[next]),
        pline.vertices[index].bulge,
    )
    .ok_or("This segment cannot be split at that point.")?;
    let middle = start_width + (end_width - start_width) * split.fraction;
    let mut inserted = codec::entities::Vertex2D::new(location);
    inserted.bulge = split.second_bulge;
    inserted.start_width = middle;
    inserted.end_width = end_width;
    let first = &mut pline.vertices[index];
    first.bulge = split.first_bulge;
    first.start_width = start_width;
    first.end_width = middle;
    pline.vertices.insert(index + 1, inserted);
    Ok(())
}

/// Opens or closes a heavy polyline. Closing drops a last vertex that coincides
/// with the first, as `close_lwpolyline` does for lightweight polylines.
pub(crate) fn close_polyline2d(pline: &mut Polyline2D, closed: bool) {
    if !closed {
        pline.flags.set_closed(false);
        return;
    }
    pline.close();
    if pline.vertices.len() <= 2 {
        return;
    }
    let points: Vec<[f64; 2]> = pline.vertices.iter().map(xy).collect();
    if ends_coincide(&points) {
        pline.vertices.pop();
    }
}

/// Refit the two pieces around a provisional vertex the grip driver is moving.
/// See `refit_added_arc_vertex` for `original_bulge`.
pub(crate) fn refit_inserted_vertex2d(
    pline: &mut Polyline2D,
    vertex_id: usize,
    original_bulge: f64,
) {
    let n = pline.vertices.len();
    if vertex_id == 0 || vertex_id >= n {
        return;
    }
    let next = if vertex_id + 1 < n {
        vertex_id + 1
    } else if pline.is_closed() {
        0
    } else {
        return;
    };
    let prev = vertex_id - 1;
    let Some(split) = split_segment_at_point(
        xy(&pline.vertices[prev]),
        xy(&pline.vertices[vertex_id]),
        xy(&pline.vertices[next]),
        original_bulge,
    ) else {
        return;
    };
    // The segment's outer widths are set at insertion and do not move with the drag.
    let (start_width, end_width) = (
        pline.vertices[prev].start_width,
        pline.vertices[vertex_id].end_width,
    );
    let middle = start_width + (end_width - start_width) * split.fraction;
    pline.vertices[prev].bulge = split.first_bulge;
    pline.vertices[prev].end_width = middle;
    pline.vertices[vertex_id].bulge = split.second_bulge;
    pline.vertices[vertex_id].start_width = middle;
}

pub(crate) fn polyline2d_global_width(pline: &Polyline2D) -> Option<f64> {
    let filtered = drawn_vertices2d(pline);
    let verts: &[codec::entities::Vertex2D] =
        filtered.as_deref().unwrap_or(&pline.vertices);
    let count = verts.len();
    let seg_count = if pline.is_closed() {
        count
    } else {
        count.saturating_sub(1)
    };
    if seg_count == 0 {
        if (pline.start_width - pline.end_width).abs() < 1e-6 {
            return Some(pline.start_width);
        } else {
            return None;
        }
    }
    let (w0_start, w0_end) =
        polyline2d_vertex_segment_widths(&verts[0], pline.start_width, pline.end_width);
    if (w0_start - w0_end).abs() > 1e-6 {
        return None;
    }
    let w0 = w0_start;
    for i in 1..seg_count {
        let (sw, ew) =
            polyline2d_vertex_segment_widths(&verts[i], pline.start_width, pline.end_width);
        if (sw - ew).abs() > 1e-6 || (sw - w0).abs() > 1e-6 {
            return None;
        }
    }
    Some(w0)
}

impl PropertyEditable for Polyline2D {
    fn geometry_properties(&self, _text_style_names: &[String]) -> Vec<PropSection> {
        let n = self.vertices.len();
        // Area and length are the drawn curve's, as AREA and LIST measure them: a
        // spline-fit polyline draws through its generated vertices and a curve-fit
        // one through its arcs; the frame control points are not on the curve.
        let (area, length) = crate::entities::curve::polyline2d_curve(self)
            .map_or((0.0, 0.0), |curve| {
                (curve.curve.chord_closed_area().map_or(0.0, f64::abs), curve.length())
            });

        let vi = if n == 0 {
            0
        } else {
            crate::scene::view::dispatch::prop_current_vertex().min(n - 1)
        };
        let v = self.vertices.get(vi);
        let vertex_x = v.map(|v| v.location.x).unwrap_or_default();
        let vertex_y = v.map(|v| v.location.y).unwrap_or_default();
        let (seg_start_w, seg_end_w) = v.map_or((0.0, 0.0), |v| {
            polyline2d_vertex_segment_widths(v, self.start_width, self.end_width)
        });
        let vertex_label = if n == 0 {
            "—".to_string()
        } else {
            format!("{} / {}", vi + 1, n)
        };

        let global_width_prop = match polyline2d_global_width(self) {
            Some(gw) => edit(t!("Global width").as_ref(), "pl2_start_w", gw),
            None => Property {
                label: t!("Global width").into_owned(),
                field: "pl2_start_w",
                value: PropValue::EditText(VARIES_LABEL.to_string()),
            },
        };

        vec![
            PropSection {
                title: t!("Geometry").into_owned(),
                props: vec![
                    stepper(t!("Current Vertex").as_ref(), "pl2_current_vertex", vertex_label),
                    edit(t!("Vertex X").as_ref(), "pl2_vertex_x", vertex_x),
                    edit(t!("Vertex Y").as_ref(), "pl2_vertex_y", vertex_y),
                    edit(t!("Start segment width").as_ref(), "pl2_seg_start_w", seg_start_w),
                    edit(t!("End segment width").as_ref(), "pl2_seg_end_w", seg_end_w),
                    global_width_prop,
                    edit(t!("Elevation").as_ref(), "pl2_elevation", self.elevation),
                    ro(t!("Area").as_ref(), "pl2_area", format_area(area)),
                    ro(t!("Length").as_ref(), "pl2_length", format_length(length)),
                ],
            },
            PropSection {
                title: t!("Misc").into_owned(),
                props: vec![
                    Property {
                        label: t!("Closed").into_owned(),
                        field: "pl2_closed",
                        value: PropValue::BoolToggle {
                            field: "pl2_closed",
                            value: self.is_closed(),
                        },
                    },
                    Property {
                        label: t!("Linetype generation").into_owned(),
                        field: "pl2_ltype_gen",
                        value: PropValue::BoolToggle {
                            field: "pl2_ltype_gen",
                            value: self.flags.bits() & 128 != 0,
                        },
                    },
                ],
            },
        ]
    }

    fn apply_geom_prop(&mut self, field: &str, value: &str) {
        // Per-vertex edits target the vertex the panel is focused on.
        let n = self.vertices.len();
        let vi = if n == 0 {
            0
        } else {
            crate::scene::view::dispatch::prop_current_vertex().min(n - 1)
        };
        match field {
            "pl2_closed" => {
                let closed = if value == "toggle" {
                    !self.is_closed()
                } else {
                    value == "true"
                };
                close_polyline2d(self, closed);
            }
            "pl2_elevation" => {
                if let Some(v) = parse_f64(value) {
                    self.elevation = v;
                }
            }
            "pl2_start_w" => {
                if let Some(v) = parse_f64(value) {
                    if v.is_finite() && v >= 0.0 {
                        self.start_width = v;
                        self.end_width = v;
                        for vtx in &mut self.vertices {
                            vtx.start_width = v;
                            vtx.end_width = v;
                        }
                    }
                }
            }
            "pl2_vertex_x" => {
                if let (Some(v), Some(vert)) = (parse_f64(value), self.vertices.get_mut(vi)) {
                    vert.location.x = v;
                }
            }
            "pl2_vertex_y" => {
                if let (Some(v), Some(vert)) = (parse_f64(value), self.vertices.get_mut(vi)) {
                    vert.location.y = v;
                }
            }
            "pl2_seg_start_w" => {
                if let Some(v) = parse_f64(value) {
                    if v.is_finite() && v >= 0.0 {
                        materialize_polyline2d_widths(self);
                        if let Some(vert) = self.vertices.get_mut(vi) {
                            vert.start_width = v;
                        }
                    }
                }
            }
            "pl2_seg_end_w" => {
                if let Some(v) = parse_f64(value) {
                    if v.is_finite() && v >= 0.0 {
                        materialize_polyline2d_widths(self);
                        if let Some(vert) = self.vertices.get_mut(vi) {
                            vert.end_width = v;
                        }
                    }
                }
            }
            "pl2_ltype_gen" => {
                let on = if value == "toggle" {
                    self.flags.bits() & 128 == 0
                } else {
                    value == "true"
                };
                let bits = if on {
                    self.flags.bits() | 128
                } else {
                    self.flags.bits() & !128
                };
                self.flags = codec::entities::polyline::PolylineFlags::from_bits(bits);
            }
            _ => {}
        }
    }
}

impl Transformable for Polyline2D {
    fn apply_transform(&mut self, t: &EntityTransform) {
        // The codec maps vertices through the polyline's extrusion frame and
        // negates the bulges of a reflection itself.
        crate::scene::view::transform::apply_standard_entity_transform(self, t, |entity, p1, p2| {
            codec::Entity::apply_mirror(
                entity,
                &crate::scene::view::transform::reflection_about_xy_line(p1, p2),
            );
        });
    }
}

// ── Polyline3D ────────────────────────────────────────────────────────────────

const POLY3D_SPLINE_POINT: i32 = 8;
const POLY3D_SPLINE_CONTROL: i32 = 16;
const POLY3D_VERTEX: i32 = 32;

fn polyline3d_control_indices(pl: &Polyline3D) -> Vec<usize> {
    if pl
        .vertices
        .iter()
        .any(|vertex| vertex.flags & POLY3D_SPLINE_CONTROL != 0)
    {
        return pl
            .vertices
            .iter()
            .enumerate()
            .filter_map(|(index, vertex)| {
                (vertex.flags & POLY3D_SPLINE_CONTROL != 0).then_some(index)
            })
            .collect();
    }

    let controls: Vec<usize> = pl
        .vertices
        .iter()
        .enumerate()
        .filter_map(|(index, vertex)| {
            (vertex.flags & POLY3D_SPLINE_POINT == 0).then_some(index)
        })
        .collect();
    if controls.is_empty() {
        (0..pl.vertices.len()).collect()
    } else {
        controls
    }
}

pub(crate) fn polyline3d_control_vertex_count(pl: &Polyline3D) -> usize {
    polyline3d_control_indices(pl).len()
}

pub(crate) fn polyline3d_controls(pl: &Polyline3D) -> Vec<codec::entities::Vertex3DPolyline> {
    polyline3d_control_indices(pl)
        .into_iter()
        .filter_map(|index| pl.vertices.get(index).cloned())
        .collect()
}

pub(crate) fn polyline3d_wire_points(pl: &Polyline3D) -> Vec<[f64; 3]> {
    let curve: Vec<[f64; 3]> = pl
        .vertices
        .iter()
        .filter(|vertex| vertex.flags & POLY3D_SPLINE_POINT != 0)
        .map(|vertex| [vertex.position.x, vertex.position.y, vertex.position.z])
        .collect();
    if !curve.is_empty() {
        curve
    } else {
        polyline3d_controls(pl)
            .iter()
            .map(|vertex| [vertex.position.x, vertex.position.y, vertex.position.z])
            .collect()
    }
}

fn polyline3d_length(pl: &Polyline3D) -> f64 {
    let points = polyline3d_wire_points(pl);
    let mut length = points
        .windows(2)
        .map(|pair| Vec3::from(pair[0]).distance(Vec3::from(pair[1])))
        .sum::<f64>();
    if pl.is_closed() && points.len() >= 2 {
        length += Vec3::from(points[0])
            .distance(Vec3::from(points[points.len() - 1]));
    }
    length
}

fn polyline3d_spline_samples(
    controls: &[[f64; 3]],
    degree: usize,
    closed: bool,
) -> Option<Vec<[f64; 3]>> {
    if !controls.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let curve = if closed {
        let mut periodic_controls = controls.to_vec();
        periodic_controls.extend(controls.iter().take(degree).copied());
        let knots = (0..periodic_controls.len() + degree + 1)
            .map(|index| index as f64)
            .collect();
        NurbsCurve3::new(degree, periodic_controls, knots, None)?.with_periodicity(true)
    } else {
        NurbsCurve3::new(degree, controls.to_vec(), Vec::new(), None)?
    };
    let mut samples = curve.tessellate_angle(kernel::tessellation::DEFAULT_ANGLE);
    if closed
        && samples.len() >= 2
        && Vec3::from(samples[0]).distance(Vec3::from(samples[samples.len() - 1])) <= 1.0e-9
    {
        samples.pop();
    }
    Some(samples)
}

fn rebuild_polyline3d_fit(pl: &mut Polyline3D) -> bool {
    use codec::entities::polyline3d::SmoothSurfaceType as SST;

    let mut controls = polyline3d_controls(pl);
    if pl.smooth_type == SST::None {
        for vertex in &mut controls {
            vertex.flags =
                (vertex.flags & !(POLY3D_SPLINE_POINT | POLY3D_SPLINE_CONTROL)) | POLY3D_VERTEX;
        }
        pl.vertices = controls;
        pl.flags.spline_fit = false;
        return true;
    }

    if pl.smooth_type == SST::Bezier {
        pl.smooth_type = SST::CubicBSpline;
    }
    let degree = match pl.smooth_type {
        SST::QuadraticBSpline => 2,
        SST::CubicBSpline => 3,
        SST::Bezier => unreachable!(),
        SST::None => unreachable!(),
    };
    if controls.len() <= degree {
        return false;
    }
    let points: Vec<[f64; 3]> = controls
        .iter()
        .map(|vertex| [vertex.position.x, vertex.position.y, vertex.position.z])
        .collect();
    let Some(samples) = polyline3d_spline_samples(&points, degree, pl.is_closed()) else {
        return false;
    };

    for vertex in &mut controls {
        vertex.flags = (vertex.flags & !(POLY3D_SPLINE_POINT | POLY3D_SPLINE_CONTROL))
            | POLY3D_VERTEX
            | POLY3D_SPLINE_CONTROL;
    }
    let vertex_layer = controls
        .first()
        .map(|vertex| vertex.layer.clone())
        .unwrap_or_else(|| "0".to_string());
    let curve_vertices = samples.into_iter().map(|point| {
        let mut vertex = codec::entities::Vertex3DPolyline::from_xyz(
            point[0], point[1], point[2],
        );
        vertex.layer = vertex_layer.clone();
        vertex.flags = POLY3D_VERTEX | POLY3D_SPLINE_POINT;
        vertex
    });
    controls.extend(curve_vertices);
    pl.vertices = controls;
    pl.flags.spline_fit = true;
    true
}

fn tessellate_polyline3d(pl: &Polyline3D) -> RenderEntity {
    let to_pt = |v: &codec::entities::Vertex3DPolyline| -> [f64; 3] {
        [v.position.x, v.position.y, v.position.z]
    };

    // Spline samples draw the wire; frame vertices remain snap points.
    let spline_curve: Vec<_> = pl
        .vertices
        .iter()
        .filter(|v| v.flags & POLY3D_SPLINE_POINT != 0)
        .collect();
    let ctrl_pts: Vec<_> = pl
        .vertices
        .iter()
        .filter(|v| v.flags & POLY3D_SPLINE_CONTROL != 0)
        .collect();

    let (wire_pts, key_verts) = if !spline_curve.is_empty() {
        let wire: Vec<[f64; 3]> = spline_curve.iter().map(|v| to_pt(v)).collect();
        let ctrl: Vec<[f64; 3]> = if ctrl_pts.is_empty() {
            polyline3d_controls(pl).iter().map(to_pt).collect()
        } else {
            ctrl_pts.iter().map(|v| to_pt(v)).collect()
        };
        (wire, ctrl)
    } else {
        let pts: Vec<[f64; 3]> = pl.vertices.iter().map(to_pt).collect();
        (pts.clone(), pts)
    };

    let mut points = wire_pts.clone();
    if pl.is_closed() && wire_pts.len() >= 2 {
        points.push(wire_pts[0]);
    }

    RenderEntity {
        pick_tris: Vec::new(),
        object: RenderObject::Lines(points),
        snap_pts: vec![],
        tangent_geoms: vec![],
        key_vertices: key_verts,
        fill_tris: vec![],
    }
}

impl RenderConvertible for Polyline3D {
    fn to_render(&self, _document: &codec::CadDocument) -> Option<RenderEntity> {
        Some(tessellate_polyline3d(self))
    }
}

impl Grippable for Polyline3D {
    fn grips(&self) -> Vec<GripDef> {
        polyline3d_control_indices(self)
            .into_iter()
            .filter_map(|index| self.vertices.get(index))
            .enumerate()
            .map(|(i, v)| {
                square_grip(
                    i,
                    glam::DVec3::new(v.position.x, v.position.y, v.position.z),
                )
            })
            .collect()
    }

    fn apply_grip(&mut self, grip_id: usize, apply: GripApply) {
        let raw_index = polyline3d_control_indices(self).get(grip_id).copied();
        if let Some(v) = raw_index.and_then(|index| self.vertices.get_mut(index)) {
            match apply {
                GripApply::Translate(d) => {
                    v.position.x += d.x as f64;
                    v.position.y += d.y as f64;
                    v.position.z += d.z as f64;
                }
                GripApply::Absolute(p) => {
                    v.position.x = p.x as f64;
                    v.position.y = p.y as f64;
                    v.position.z = p.z as f64;
                }
            }
            if self.smooth_type
                != codec::entities::polyline3d::SmoothSurfaceType::None
            {
                let _ = rebuild_polyline3d_fit(self);
            }
        }
    }

    fn grip_menu(&self, _grip_id: usize) -> Vec<crate::scene::model::object::GripMenuItem> {
        use crate::scene::model::object::{GripMenuAction, GripMenuItem};
        use codec::entities::polyline3d::SmoothSurfaceType as SST;

        let mut items = vec![
            GripMenuItem {
                label: "Stretch",
                action: GripMenuAction::Stretch,
            },
            GripMenuItem {
                label: "Add Vertex",
                action: GripMenuAction::AddVertex,
            },
        ];
        let minimum = match self.smooth_type {
            SST::None if self.is_closed() => 3,
            SST::None => 2,
            SST::QuadraticBSpline => 3,
            SST::CubicBSpline | SST::Bezier => 4,
        };
        if polyline3d_control_vertex_count(self) > minimum {
            items.push(GripMenuItem {
                label: "Remove Vertex",
                action: GripMenuAction::RemoveVertex,
            });
        }
        items
    }

    fn apply_grip_menu(&mut self, grip_id: usize, action: crate::scene::model::object::GripMenuAction) {
        use crate::scene::model::object::GripMenuAction as A;
        use codec::entities::polyline3d::SmoothSurfaceType as SST;

        let mut controls = polyline3d_controls(self);
        let n = controls.len();
        match action {
            A::AddVertex if grip_id < n => {
                if grip_id == n - 1 && !self.is_closed() {
                    let mut new_v = controls[grip_id].clone();
                    if n >= 2 {
                        let previous = &controls[n - 2].position;
                        let last = &controls[n - 1].position;
                        let next = Vec3::new(previous.x, previous.y, previous.z).lerp(
                            Vec3::new(last.x, last.y, last.z),
                            2.0,
                        );
                        new_v.position.x = next.x;
                        new_v.position.y = next.y;
                        new_v.position.z = next.z;
                    }
                    new_v.handle = codec::Handle::NULL;
                    controls.push(new_v);
                } else {
                    let i1 = (grip_id + 1) % n;
                    let v0 = &controls[grip_id];
                    let v1 = &controls[i1];
                    let midpoint = Vec3::new(v0.position.x, v0.position.y, v0.position.z).lerp(
                        Vec3::new(v1.position.x, v1.position.y, v1.position.z),
                        0.5,
                    );
                    let mut new_v = v0.clone();
                    new_v.position.x = midpoint.x;
                    new_v.position.y = midpoint.y;
                    new_v.position.z = midpoint.z;
                    new_v.handle = codec::Handle::NULL;
                    controls.insert(grip_id + 1, new_v);
                }
                self.vertices = controls;
                let _ = rebuild_polyline3d_fit(self);
            }
            A::RemoveVertex if grip_id < n => {
                let minimum = match self.smooth_type {
                    SST::None if self.is_closed() => 3,
                    SST::None => 2,
                    SST::QuadraticBSpline => 3,
                    SST::CubicBSpline | SST::Bezier => 4,
                };
                if n > minimum {
                    controls.remove(grip_id);
                    self.vertices = controls;
                    let _ = rebuild_polyline3d_fit(self);
                }
            }
            _ => {}
        }
    }
}

impl PropertyEditable for Polyline3D {
    fn geometry_properties(&self, _text_style_names: &[String]) -> Vec<PropSection> {
        use codec::entities::polyline3d::SmoothSurfaceType as SST;
        let control_indices = polyline3d_control_indices(self);
        let n = control_indices.len();
        let vi = if n == 0 {
            0
        } else {
            crate::scene::view::dispatch::prop_current_vertex().min(n - 1)
        };
        let vertex = control_indices
            .get(vi)
            .and_then(|index| self.vertices.get(*index));
        let vertex_x = vertex.map(|v| v.position.x).unwrap_or_default();
        let vertex_y = vertex.map(|v| v.position.y).unwrap_or_default();
        let vertex_z = vertex.map(|v| v.position.z).unwrap_or_default();
        let vertex_label = if n == 0 {
            "—".to_string()
        } else {
            format!("{} / {}", vi + 1, n)
        };
        let fit_smooth = match self.smooth_type {
            SST::None => "None",
            SST::QuadraticBSpline => "Quadratic",
            SST::CubicBSpline | SST::Bezier => "Cubic",
        };
        let mut smooth_options = vec!["None".to_string()];
        if n >= 3 {
            smooth_options.push("Quadratic".to_string());
        }
        if n >= 4 {
            smooth_options.push("Cubic".to_string());
        }

        vec![
            PropSection {
                title: t!("Geometry").into_owned(),
                props: vec![
                    stepper(
                        t!("Current Vertex").as_ref(),
                        "pl3_current_vertex",
                        vertex_label,
                    ),
                    edit(t!("Vertex X").as_ref(), "pl3_vertex_x", vertex_x),
                    edit(t!("Vertex Y").as_ref(), "pl3_vertex_y", vertex_y),
                    edit(t!("Vertex Z").as_ref(), "pl3_vertex_z", vertex_z),
                    ro(
                        t!("Length").as_ref(),
                        "pl3_length",
                        format_length(polyline3d_length(self)),
                    ),
                ],
            },
            PropSection {
                title: t!("Misc").into_owned(),
                props: vec![
                    Property {
                        label: t!("Fit/Smooth").into_owned(),
                        field: "pl3_smooth",
                        value: PropValue::Choice {
                            selected: fit_smooth.to_string(),
                            options: smooth_options,
                        },
                    },
                    Property {
                        label: t!("Closed").into_owned(),
                        field: "pl3_closed",
                        value: if n >= 3 {
                            PropValue::BoolToggle {
                                field: "pl3_closed",
                                value: self.is_closed(),
                            }
                        } else {
                            PropValue::ReadOnly("No".to_string())
                        },
                    },
                ],
            },
        ]
    }

    fn apply_geom_prop(&mut self, field: &str, value: &str) {
        match field {
            "pl3_closed" => {
                let closed = if value == "toggle" {
                    !self.is_closed()
                } else {
                    value == "true"
                };
                if closed && polyline3d_control_vertex_count(self) < 3 {
                    return;
                }
                if closed {
                    self.close();
                } else {
                    self.open();
                }
                if self.smooth_type
                    != codec::entities::polyline3d::SmoothSurfaceType::None
                {
                    let _ = rebuild_polyline3d_fit(self);
                }
            }
            "pl3_smooth" => {
                use codec::entities::polyline3d::SmoothSurfaceType as SST;
                let next = match value {
                    "None" => SST::None,
                    "Quadratic" => SST::QuadraticBSpline,
                    "Cubic" => SST::CubicBSpline,
                    _ => return,
                };
                let previous = self.smooth_type;
                self.smooth_type = next;
                if !rebuild_polyline3d_fit(self) {
                    self.smooth_type = previous;
                }
            }
            "pl3_vertex_x" => {
                let vi = crate::scene::view::dispatch::prop_current_vertex();
                let raw_index = polyline3d_control_indices(self).get(vi).copied();
                if let (Some(v), Some(vert)) = (
                    parse_f64(value).filter(|value| value.is_finite()),
                    raw_index.and_then(|index| self.vertices.get_mut(index)),
                ) {
                    vert.position.x = v;
                    let _ = rebuild_polyline3d_fit(self);
                }
            }
            "pl3_vertex_y" => {
                let vi = crate::scene::view::dispatch::prop_current_vertex();
                let raw_index = polyline3d_control_indices(self).get(vi).copied();
                if let (Some(v), Some(vert)) = (
                    parse_f64(value).filter(|value| value.is_finite()),
                    raw_index.and_then(|index| self.vertices.get_mut(index)),
                ) {
                    vert.position.y = v;
                    let _ = rebuild_polyline3d_fit(self);
                }
            }
            "pl3_vertex_z" => {
                let vi = crate::scene::view::dispatch::prop_current_vertex();
                let raw_index = polyline3d_control_indices(self).get(vi).copied();
                if let (Some(v), Some(vert)) = (
                    parse_f64(value).filter(|value| value.is_finite()),
                    raw_index.and_then(|index| self.vertices.get_mut(index)),
                ) {
                    vert.position.z = v;
                    let _ = rebuild_polyline3d_fit(self);
                }
            }
            _ => {}
        }
    }
}

impl Transformable for Polyline3D {
    fn apply_transform(&mut self, t: &EntityTransform) {
        crate::scene::view::transform::apply_standard_entity_transform(self, t, |entity, p1, p2| {
            for v in &mut entity.vertices {
                crate::scene::view::transform::reflect_xy_point(
                    &mut v.position.x,
                    &mut v.position.y,
                    p1,
                    p2,
                );
            }
        });
    }
}
/// Generate solid-fill boundary polygons for each wide segment of a Polyline2D.
/// Solid-fill bands for a wide Polyline2D, plus the `world_origin` they are
/// relative to (the first vertex). See `lwpolyline::wide_fills` — offsets are
/// f32 from `origin` so the band stays precise at UTM-scale coordinates.
pub(crate) fn wide_fills(pl: &codec::entities::Polyline2D) -> ([f64; 2], Vec<Vec<[f32; 2]>>) {
    // The stored widths are the band's FULL width and `polyline_segment_fill`
    // offsets ±hw about the centreline — halve them. See `lwpolyline::wide_fills`.
    let hw_default_start = pl.start_width as f32 * 0.5;
    let hw_default_end = pl.end_width as f32 * 0.5;
    let filtered = drawn_vertices2d(pl);
    let verts: &[codec::entities::Vertex2D] = filtered.as_deref().unwrap_or(&pl.vertices);
    let n = verts.len();
    if n < 2 {
        return ([0.0; 2], vec![]);
    }
    let origin = [verts[0].location.x, verts[0].location.y];
    let seg_count = if pl.is_closed() { n } else { n - 1 };
    let mut out = Vec::new();
    for i in 0..seg_count {
        let v0 = &verts[i];
        let v1 = &verts[(i + 1) % n];
        let hw0 = if v0.start_width > 1e-9 {
            v0.start_width as f32 * 0.5
        } else {
            hw_default_start
        };
        let hw1 = if v0.end_width > 1e-9 {
            v0.end_width as f32 * 0.5
        } else {
            hw_default_end
        };
        if hw0 < 1e-6 && hw1 < 1e-6 {
            continue;
        }
        let p0 = [
            (v0.location.x - origin[0]) as f32,
            (v0.location.y - origin[1]) as f32,
        ];
        let p1 = [
            (v1.location.x - origin[0]) as f32,
            (v1.location.y - origin[1]) as f32,
        ];
        if let Some(poly) =
            crate::entities::common::polyline_segment_fill(p0, p1, hw0, hw1, v0.bulge as f32)
        {
            out.push(poly);
        }
    }
    (origin, out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::traits::PropertyEditable;
    use codec::entities::{Polyline2D, Vertex2D};
    use codec::Vector3;

    fn make_test_polyline2d(count: usize, start_w: f64, end_w: f64) -> Polyline2D {
        let mut pl = Polyline2D::default();
        pl.start_width = start_w;
        pl.end_width = end_w;
        for i in 0..count {
            pl.vertices.push(Vertex2D::new(Vector3::new(i as f64 * 10.0, 0.0, 0.0)));
        }
        pl
    }

    #[test]
    fn test_polyline2d_uniform_width_shows_global_width() {
        let pl = make_test_polyline2d(3, 4.0, 4.0);
        assert_eq!(polyline2d_global_width(&pl), Some(4.0));

        let props = pl.geometry_properties(&[]);
        let geom_props = &props[0].props;
        let gw = geom_props.iter().find(|p| p.field == "pl2_start_w").unwrap();
        match &gw.value {
            PropValue::EditText(val) => assert_eq!(parse_f64(val), Some(4.0)),
            _ => panic!("expected EditText"),
        }
    }

    #[test]
    fn test_polyline2d_varying_vertex_width_shows_varies() {
        let mut pl = make_test_polyline2d(3, 4.0, 4.0);
        pl.vertices[0].start_width = 1.0;
        pl.vertices[0].end_width = 2.0;

        assert_eq!(polyline2d_global_width(&pl), None);

        let props = pl.geometry_properties(&[]);
        let geom_props = &props[0].props;
        let gw = geom_props.iter().find(|p| p.field == "pl2_start_w").unwrap();
        match &gw.value {
            PropValue::EditText(val) => assert_eq!(val, VARIES_LABEL),
            _ => panic!("expected EditText with VARIES_LABEL"),
        }
    }

    #[test]
    fn test_polyline2d_modifying_global_width_sets_all_vertex_widths() {
        let mut pl = make_test_polyline2d(3, 4.0, 4.0);
        pl.vertices[0].start_width = 1.0;
        pl.vertices[0].end_width = 2.0;

        pl.apply_geom_prop("pl2_start_w", "8.0");

        assert_eq!(pl.start_width, 8.0);
        assert_eq!(pl.end_width, 8.0);
        for v in &pl.vertices {
            assert_eq!(v.start_width, 8.0);
            assert_eq!(v.end_width, 8.0);
        }
        assert_eq!(polyline2d_global_width(&pl), Some(8.0));
    }

    #[test]
    fn test_polyline2d_modifying_segment_width_materializes_default_width() {
        let mut pl = make_test_polyline2d(3, 4.0, 4.0);
        assert_eq!(pl.vertices[0].start_width, 0.0);

        pl.apply_geom_prop("pl2_seg_start_w", "1.5");

        assert_eq!(pl.vertices[0].start_width, 1.5);
        assert_eq!(pl.vertices[0].end_width, 4.0);
        assert_eq!(pl.vertices[1].start_width, 4.0);
        assert_eq!(pl.vertices[1].end_width, 4.0);

        assert_eq!(polyline2d_global_width(&pl), None);
    }

    #[test]
    fn a_polyline2d_vertex_added_in_a_wide_band_keeps_the_rendered_widths() {
        use crate::entities::traits::Grippable;
        use crate::scene::model::object::GripMenuAction;

        let mut pl = make_test_polyline2d(3, 4.0, 2.0);
        // Vertex 0's Add Vertex inserts a vertex on segment 0.
        pl.apply_grip_menu(0, GripMenuAction::AddVertex);
        assert_eq!(pl.vertices.len(), 4);

        let band = band_verts_2d(&pl);
        for (index, vertex) in pl.vertices.iter().enumerate() {
            let shown = polyline2d_vertex_segment_widths(vertex, pl.start_width, pl.end_width);
            assert_eq!(shown, (band[index].2, band[index].3), "vertex {index}");
        }
        // The inserted vertex splits the taper 4 -> 2 at its midpoint, 3.
        assert_eq!(
            (pl.vertices[0].start_width, pl.vertices[0].end_width),
            (4.0, 3.0)
        );
        assert_eq!(
            (pl.vertices[1].start_width, pl.vertices[1].end_width),
            (3.0, 2.0)
        );
    }
}

#[cfg(test)]
mod spline_grip_tests {
    use super::*;
    use codec::entities::polyline::{PolylineFlags, SmoothSurfaceType};
    use codec::entities::Vertex2D;
    use codec::types::Vector3;

    const FRAME: [[f64; 2]; 5] = [[0.0, 0.0], [100.0, 0.0], [120.0, 80.0], [40.0, 120.0], [-30.0, 60.0]];

    /// A spline-fit POLYLINE made the way PEDIT Spline makes it: frame vertices
    /// (flag 16) with the generated vertices (flag 8) after the first one.
    fn spline_fit_open() -> Polyline2D {
        let generated = spline_fit_points(&FRAME, false, 6, 8).expect("a five-vertex frame generates");
        let frame: Vec<Vertex2D> = FRAME
            .iter()
            .map(|p| Vertex2D::new(Vector3::new(p[0], p[1], 0.0)))
            .collect();
        let mut polyline = Polyline2D::new();
        polyline.flags = PolylineFlags::from_bits(PolylineFlags::SPLINE_FIT.bits());
        polyline.smooth_surface = SmoothSurfaceType::CubicBSpline;
        polyline.vertices = spline_fit_vertex_list(frame, &generated, 0.0);
        polyline
    }

    /// A spline-fit polyline shows its frame grips only, in frame order.
    #[test]
    fn spline_fit_polyline_offers_frame_grips_only() {
        let polyline = spline_fit_open();
        let grips = polyline.grips();
        assert_eq!(grips.len(), FRAME.len());
        for (grip, point) in grips.iter().zip(FRAME) {
            assert!((grip.world.x - point[0]).abs() <= 1e-9 && (grip.world.y - point[1]).abs() <= 1e-9);
        }
    }

    /// Dragging a frame grip moves that frame vertex and regenerates the
    /// curve from the moved frame: the generated vertices are the spline of
    /// the new frame, and the count is unchanged.
    #[test]
    fn a_frame_grip_drag_regenerates_the_curve_from_the_moved_frame() {
        let mut polyline = spline_fit_open();
        let before = polyline.vertices.len();
        polyline.apply_grip(2, GripApply::Translate(glam::DVec3::new(10.0, 5.0, 0.0)));

        assert_eq!(polyline.vertices.len(), before, "the generated count is unchanged");
        let mut moved = FRAME;
        moved[2] = [130.0, 85.0];
        let expected = spline_fit_points(&moved, false, 6, 8).expect("the moved frame generates");
        let generated: Vec<[f64; 2]> = polyline
            .vertices
            .iter()
            .filter(|v| v.flags.bits() == codec::entities::polyline::VertexFlags::SPLINE_VERTEX.bits())
            .map(|v| [v.location.x, v.location.y])
            .collect();
        assert_eq!(generated.len(), expected.len());
        for (got, want) in generated.iter().zip(&expected) {
            assert!((got[0] - want[0]).abs() <= 1e-9 && (got[1] - want[1]).abs() <= 1e-9);
        }
        let drawn = drawn_vertices2d(&polyline).expect("the curve is drawn");
        assert_eq!(drawn.len(), expected.len(), "the curve is drawn through the generated points");
    }

    /// A spline-fit polyline has no vertex add or remove: its grip menu
    /// offers the stretch only, and the menu actions change nothing.
    #[test]
    fn spline_fit_polyline_refuses_vertex_add_and_remove_from_the_grip_menu() {
        use crate::scene::model::object::GripMenuAction;
        let mut polyline = spline_fit_open();
        let before = polyline.vertices.clone();
        assert_eq!(polyline.grip_menu(0).len(), 1);
        polyline.apply_grip_menu(0, GripMenuAction::AddVertex);
        polyline.apply_grip_menu(1, GripMenuAction::RemoveVertex);
        assert_eq!(polyline.vertices, before);
    }
}

#[cfg(test)]
mod spline_fit_dxf_tests {
    use std::io::Cursor;

    use codec::entities::polyline::{
        Polyline2D, PolylineFlags, SmoothSurfaceType, Vertex2D, VertexFlags,
    };
    use codec::entities::EntityType;
    use codec::types::Vector3;
    use codec::{CadDocument, DxfReader, DxfWriter};

    /// AutoCAD 2027 PEDIT Spline on the open three-vertex frame (SPLINETYPE 6,
    /// SPLINESEGS 8): the frame, then the generated vertices in DXF order.
    const FRAME: [[f64; 2]; 3] = [[0.0, 0.0], [100.0, 0.0], [40.0, 90.0]];
    const GENERATED: [[f64; 2]; 9] = [
        [0.0, 0.0],
        [32.890625, 0.17578125],
        [56.875, 1.40625],
        [72.421875, 4.74609375],
        [80.0, 11.25],
        [80.078125, 21.97265625],
        [73.125, 37.96875],
        [59.609375, 60.29296875],
        [40.0, 90.0],
    ];

    fn dxf_roundtrip(doc: &CadDocument) -> CadDocument {
        let bytes = DxfWriter::new(doc).write_to_vec().expect("DXF write failed");
        DxfReader::from_reader(Cursor::new(bytes))
            .expect("DXF reader init failed")
            .read()
            .expect("DXF read failed")
    }

    /// The spline-fit POLYLINE as the PEDIT Spline path makes it: frame vertex
    /// first, the generated vertices, then the rest of the frame.
    fn spline_fit_polyline() -> Polyline2D {
        let mut polyline = Polyline2D::new();
        polyline.flags = PolylineFlags::from_bits(PolylineFlags::SPLINE_FIT.bits());
        polyline.smooth_surface = SmoothSurfaceType::CubicBSpline;
        let vertex = |point: [f64; 2], flags: VertexFlags| {
            let mut vertex = Vertex2D::new(Vector3::new(point[0], point[1], 0.0));
            vertex.flags = flags;
            vertex
        };
        polyline.vertices.push(vertex(FRAME[0], VertexFlags::from_bits(VertexFlags::SPLINE_CONTROL.bits())));
        for point in GENERATED {
            polyline.vertices.push(vertex(point, VertexFlags::from_bits(VertexFlags::SPLINE_VERTEX.bits())));
        }
        for point in &FRAME[1..] {
            polyline.vertices.push(vertex(*point, VertexFlags::from_bits(VertexFlags::SPLINE_CONTROL.bits())));
        }
        polyline
    }

    fn assert_same_spline_fit(loaded: &Polyline2D, original: &Polyline2D) {
        assert_eq!(loaded.flags.bits(), original.flags.bits());
        assert_eq!(loaded.smooth_surface, original.smooth_surface);
        assert_eq!(loaded.vertices.len(), original.vertices.len());
        for (got, want) in loaded.vertices.iter().zip(&original.vertices) {
            assert_eq!(got.flags.bits(), want.flags.bits());
            assert!(
                (got.location.x - want.location.x).abs() <= 1e-12
                    && (got.location.y - want.location.y).abs() <= 1e-12,
                "vertex {:?} is not {:?}",
                got.location,
                want.location
            );
        }
    }

    #[test]
    fn spline_fit_polyline_keeps_frame_generated_vertices_and_flags_through_dxf() {
        let mut doc = CadDocument::new();
        doc.header.spline_type = 6;
        doc.header.spline_segments = 8;
        let original = spline_fit_polyline();
        doc.add_entity(EntityType::Polyline2D(original.clone())).unwrap();

        let loaded = dxf_roundtrip(&doc);
        assert_eq!(loaded.header.spline_type, 6);
        assert_eq!(loaded.header.spline_segments, 8);
        let polyline = loaded
            .entities()
            .find_map(|e| match e {
                EntityType::Polyline2D(p) => Some(p),
                _ => None,
            })
            .expect("the spline-fit POLYLINE is read back as a POLYLINE");
        assert_same_spline_fit(polyline, &original);
    }

    #[test]
    fn closed_spline_fit_polyline_keeps_its_closed_flag_through_dxf() {
        let mut doc = CadDocument::new();
        let mut original = spline_fit_polyline();
        original.flags = PolylineFlags::from_bits(PolylineFlags::SPLINE_FIT.bits() | PolylineFlags::CLOSED.bits());
        doc.add_entity(EntityType::Polyline2D(original.clone())).unwrap();
        let loaded = dxf_roundtrip(&doc);
        let polyline = loaded
            .entities()
            .find_map(|e| match e {
                EntityType::Polyline2D(p) => Some(p),
                _ => None,
            })
            .expect("the closed spline-fit POLYLINE is read back");
        assert!(polyline.flags.is_closed() && polyline.flags.is_spline_fit());
        assert_same_spline_fit(polyline, &original);
    }

    /// The same spline-fit POLYLINE, header values included, through a DWG
    /// write -> read round trip: the frame, the generated vertices, the flags
    /// and the curve type (group 75) come back.
    #[test]
    fn spline_fit_polyline_keeps_frame_generated_vertices_and_flags_through_dwg() {
        let mut doc = CadDocument::new();
        doc.header.spline_type = 6;
        doc.header.spline_segments = 8;
        let original = spline_fit_polyline();
        doc.add_entity(EntityType::Polyline2D(original.clone())).unwrap();

        let bytes = codec::DwgWriter::write_to_vec(&doc).expect("DWG write failed");
        let loaded = codec::DwgReader::from_stream(Cursor::new(bytes))
            .read()
            .expect("DWG read failed");
        assert_eq!(loaded.header.spline_type, 6);
        assert_eq!(loaded.header.spline_segments, 8);
        let polyline = loaded
            .entities()
            .find_map(|e| match e {
                EntityType::Polyline2D(p) => Some(p),
                _ => None,
            })
            .expect("the spline-fit POLYLINE is read back from DWG");
        assert_same_spline_fit(polyline, &original);
    }

    /// MIRROR of a 2D POLYLINE whose normal is -Z moves its OCS vertex (5,0,0)
    /// to the WCS image (0,-5,0) about y=x, and flips the bulge once.
    #[test]
    fn mirror_of_polyline2d_with_negative_normal_is_the_wcs_image() {
        use crate::command::EntityTransform;
        use crate::entities::traits::Transformable;
        let mut pl = Polyline2D::default();
        pl.normal = Vector3::new(0.0, 0.0, -1.0);
        pl.vertices.push(Vertex2D::new(Vector3::new(5.0, 0.0, 0.0)));
        pl.vertices.push(Vertex2D::new(Vector3::new(5.0, 2.0, 0.0)));
        pl.vertices[0].bulge = 0.5;
        let mirror = EntityTransform::Mirror {
            p1: glam::DVec3::ZERO,
            p2: glam::DVec3::new(1.0, 1.0, 0.0),
            working_normal: glam::DVec3::Z,
        };
        pl.apply_transform(&mirror);

        let v = pl.vertices[0].location;
        let (x, y, z) = crate::scene::view::transform::ocs_point_to_wcs(
            (v.x, v.y, v.z),
            (pl.normal.x, pl.normal.y, pl.normal.z),
        );
        assert!(
            glam::DVec3::new(x, y, z).abs_diff_eq(glam::DVec3::new(0.0, -5.0, 0.0), 1e-9),
            "{x} {y} {z}"
        );
        assert_eq!(pl.vertices[0].bulge, -0.5);
    }
}
