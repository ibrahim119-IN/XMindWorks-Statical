// Kernel B-rep construction and display tessellation.

use std::collections::HashMap;

use glam::{DVec2, DVec3};
use kernel::brep::{self, Body, Circle3, Curve3, Ellipse3, EdgeKey, FaceKey, Surface};

use crate::scene::hidden_line::HiddenLines;
use crate::scene::model::mesh_model::{MeshLodSet, MeshModel};
use crate::scene::model::wire_model::WireModel;

/// What counts as the same point when the kernel checks a body over.
const TOL: f64 = 1e-9;

fn tessellation(body: &Body) -> brep::mesh::BodyMesh {
    brep::mesh::tessellate(
        body,
        brep::mesh::TessellationTolerance::new(
            kernel::tessellation::DEFAULT_ANGLE,
            TOL,
        ),
    )
}

fn display_tessellation(
    body: &Body,
    facet_resolution: f64,
    chordal_deflection: Option<f64>,
    isolines: [usize; 2],
    planar_isolines: bool,
) -> brep::mesh::BodyMesh {
    let resolution = if facet_resolution.is_finite() && facet_resolution > 0.0 {
        facet_resolution.clamp(0.01, 10.0)
    } else {
        1.0
    };
    let max_angle = chordal_deflection.map_or_else(
        || kernel::tessellation::angle_for_resolution(resolution),
        |_| kernel::tessellation::display_angle_for_resolution(resolution),
    );
    let mut tolerance = brep::mesh::TessellationTolerance::new(max_angle, TOL)
        .with_uv_isolines(isolines[0], isolines[1])
        .with_planar_isolines(planar_isolines);
    if let Some(deflection) = chordal_deflection {
        tolerance = tolerance.with_chordal_deflection(deflection);
    }
    brep::mesh::tessellate(body, tolerance)
}

/// Axis-aligned box from its center and full extents.
pub fn box_solid(center: [f64; 3], length: f64, width: f64, height: f64) -> Option<Body> {
    brep::make::cuboid(
        [
            center[0] - length / 2.0,
            center[1] - width / 2.0,
            center[2] - height / 2.0,
        ],
        [length, width, height],
    )
}

/// Right triangular prism (wedge): right-triangle cross-section in XZ,
/// extruded along Y. `origin` is the min corner, ramp rising in +X/+Z.
pub fn wedge_solid(origin: [f64; 3], length: f64, width: f64, height: f64) -> Option<Body> {
    brep::make::wedge(origin, length, width, height)
}

/// Solid cylinder standing on the z = base plane.
pub fn cylinder_solid(center: [f64; 3], radius: f64, height: f64) -> Option<Body> {
    brep::make::cylinder(center, radius, height)
}

/// Circular or elliptical cone/frustum standing on the z = base plane.
pub fn cone_frustum_solid(
    center: [f64; 3],
    base_x_radius: f64,
    base_y_radius: f64,
    top_radius: f64,
    height: f64,
) -> Option<Body> {
    brep::make::frustum(
        center,
        base_x_radius,
        base_y_radius,
        top_radius,
        height,
    )
}

/// Circular or elliptical cylinder standing on the local z = base plane.
pub fn elliptical_cylinder_solid(
    center: [f64; 3],
    major_radius: f64,
    minor_radius: f64,
    height: f64,
) -> Option<Body> {
    brep::make::elliptical_cylinder(center, major_radius, minor_radius, height)
}

/// Solid sphere about `center`.
pub fn sphere_solid(center: [f64; 3], radius: f64) -> Option<Body> {
    brep::make::sphere(center, radius)
}

/// Solid torus in the z = base plane (tube revolved about the Z axis).
pub fn torus_solid(center: [f64; 3], major: f64, minor: f64) -> Option<Body> {
    brep::make::torus(center, major, minor)
}

/// Solid pyramid on a regular polygon of `sides` corners.
pub fn pyramid_solid(center: [f64; 3], radius: f64, height: f64, sides: usize) -> Option<Body> {
    brep::make::pyramid(center, radius, height, sides)
}

/// Solid pyramid or polygonal frustum on a regular polygon of `sides` corners.
pub fn pyramid_frustum_solid(
    center: [f64; 3],
    base_radius: f64,
    top_radius: f64,
    height: f64,
    sides: usize,
) -> Option<Body> {
    brep::make::pyramid_frustum(center, base_radius, top_radius, height, sides)
}

// ── Placement ───────────────────────────────────────────────────────────────

/// Moves a body by a rigid transform, given as three axes and an origin.
///
/// The Model tab builds every primitive in its own upright frame and then
/// puts it on the working plane, which is the only reason this exists. A
/// body carries analytic surfaces, so moving it moves their frames rather
/// than any points.
pub fn placed(
    body: &Body,
    x: [f64; 3],
    y: [f64; 3],
    z: [f64; 3],
    origin: [f64; 3],
) -> Option<Body> {
    brep::transform(
        body,
        &brep::Placement {
            x_axis: x,
            y_axis: y,
            z_axis: z,
            origin,
        },
    )
}

/// Turns a body about one of the world axes, through the point `about`.
pub fn turned(body: &Body, axis: usize, angle: f64, about: [f64; 3]) -> Option<Body> {
    let (sin, cos) = angle.sin_cos();
    // The rotation's columns, written out per axis rather than assembled from
    // a general formula: three cases are shorter than the axis-angle one and
    // there is nothing to get subtly wrong in them.
    let (x, y, z) = match axis {
        0 => ([1.0, 0.0, 0.0], [0.0, cos, sin], [0.0, -sin, cos]),
        1 => ([cos, 0.0, -sin], [0.0, 1.0, 0.0], [sin, 0.0, cos]),
        _ => ([cos, sin, 0.0], [-sin, cos, 0.0], [0.0, 0.0, 1.0]),
    };
    placed(body, x, y, z, about_origin(x, y, z, about))
}

/// Reflects a body in the plane across one of the world axes, through `about`.
///
/// The kernel puts the mirrored solid back the right way out; a reflection
/// left alone lights black.
pub fn mirrored(body: &Body, axis: usize, about: [f64; 3]) -> Option<Body> {
    let mut columns = [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
    columns[axis][axis] = -1.0;
    let [x, y, z] = columns;
    placed(body, x, y, z, about_origin(x, y, z, about))
}

/// Moves a body by a transform given as a column-major 4×4, which is what a
/// frame-to-frame solve produces.
pub fn by_matrix(body: &Body, matrix: [f64; 16]) -> Option<Body> {
    placed(
        body,
        [matrix[0], matrix[1], matrix[2]],
        [matrix[4], matrix[5], matrix[6]],
        [matrix[8], matrix[9], matrix[10]],
        [matrix[12], matrix[13], matrix[14]],
    )
}

/// Where a transform's origin has to sit for it to act about `about` rather
/// than about the world origin: `about − M·about`.
fn about_origin(x: [f64; 3], y: [f64; 3], z: [f64; 3], about: [f64; 3]) -> [f64; 3] {
    let mut origin = about;
    for axis in 0..3 {
        origin[axis] -= x[axis] * about[0] + y[axis] * about[1] + z[axis] * about[2];
    }
    origin
}

/// The box a body occupies, from its mesh.
pub fn extent(body: &Body) -> Option<([f64; 3], [f64; 3])> {
    let mesh = tessellation(body).mesh;
    if mesh.positions.is_empty() {
        return None;
    }
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for axis in 0..3 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    Some((low, high))
}

/// Where an axis-aligned plane cuts a body, as line segments.
///
/// Taken off the mesh rather than the surfaces: a section of a cone by a
/// slanted plane is a conic, of a torus a quartic, and the answer wanted here
/// is a set of Line entities either way. Each triangle the plane crosses
/// contributes the one segment where it does.
pub fn section(body: &Body, axis: usize, value: f64) -> Vec<([f64; 3], [f64; 3])> {
    let mesh = tessellation(body).mesh;
    let mut out = Vec::new();
    for triangle in &mesh.triangles {
        let corners: Vec<[f64; 3]> = triangle.iter().map(|i| mesh.positions[*i]).collect();
        // Where each edge of the triangle meets the plane. A triangle with a
        // corner exactly on it contributes that corner twice, which collapses
        // to nothing and is dropped below.
        let mut hits: Vec<[f64; 3]> = Vec::new();
        for step in 0..3 {
            let (from, to) = (corners[step], corners[(step + 1) % 3]);
            let (a, b) = (from[axis] - value, to[axis] - value);
            if (a > 0.0) == (b > 0.0) || a == b {
                continue;
            }
            let along = a / (a - b);
            hits.push([
                from[0] + (to[0] - from[0]) * along,
                from[1] + (to[1] - from[1]) * along,
                from[2] + (to[2] - from[2]) * along,
            ]);
        }
        if hits.len() == 2 {
            let span = (hits[0][0] - hits[1][0]).abs()
                + (hits[0][1] - hits[1][1]).abs()
                + (hits[0][2] - hits[1][2]).abs();
            if span > 1e-9 {
                out.push((hits[0], hits[1]));
            }
        }
    }
    out
}

/// The entity that draws one exact section curve, in world coordinates.
///
/// `start` and `end` are the edge's parameters on `curve`. Lines, circles,
/// arcs and ellipses have exact entities; `None` for a spline, which has none
/// here yet, so the caller reports it instead of drawing a chord.
pub fn section_entity(curve: &Curve3, start: f64, end: f64) -> Option<codec::EntityType> {
    use codec::types::{Matrix3, Vector3};
    use codec::EntityType;
    use std::f64::consts::{FRAC_PI_2, TAU};
    let world = |v: DVec3| Vector3::new(v.x, v.y, v.z);
    match curve {
        Curve3::Line(line) => {
            let origin = DVec3::from_array(line.origin);
            let direction = DVec3::from_array(line.direction);
            let at = |t: f64| world(origin + direction * t);
            Some(EntityType::Line(codec::entities::Line::from_points(
                at(start),
                at(end),
            )))
        }
        Curve3::Circle(circle) => {
            // Circle and arc coordinates are stored in the entity's own frame,
            // the one `Matrix3::arbitrary_axis` gives for its normal.
            let normal = DVec3::from_array(circle.plane.normal()?);
            let frame = Matrix3::arbitrary_axis(world(normal));
            let object_x = frame.transform_point(Vector3::new(1.0, 0.0, 0.0));
            let object_y = frame.transform_point(Vector3::new(0.0, 1.0, 0.0));
            let (ox, oy) = (
                DVec3::new(object_x.x, object_x.y, object_x.z),
                DVec3::new(object_y.x, object_y.y, object_y.z),
            );
            let to_object = |p: DVec3| world(DVec3::new(p.dot(ox), p.dot(oy), p.dot(normal)));
            let centre = to_object(DVec3::from_array(circle.plane.origin));
            if (end - start).abs() >= TAU - 1e-9 {
                let mut entity = codec::entities::Circle::new();
                entity.center = centre;
                entity.radius = circle.radius;
                entity.normal = world(normal);
                return Some(EntityType::Circle(entity));
            }
            let x_axis = DVec3::from_array(circle.plane.x_axis);
            let y_axis = DVec3::from_array(circle.plane.y_axis);
            let first = x_axis * start.cos() + y_axis * start.sin();
            let start_angle = first.dot(oy).atan2(first.dot(ox));
            let mut entity = codec::entities::Arc::new();
            entity.center = centre;
            entity.radius = circle.radius;
            entity.start_angle = start_angle;
            entity.end_angle = start_angle + (end - start);
            entity.normal = world(normal);
            Some(EntityType::Arc(entity))
        }
        Curve3::Ellipse(ellipse) => {
            // ELLIPSE coordinates are world coordinates. Its own parameter runs
            // from the major axis, so a minor major axis turns the parameter by
            // a quarter turn to keep the same points.
            let frame = &ellipse.plane;
            let normal = DVec3::from_array(frame.normal()?);
            let x_axis = DVec3::from_array(frame.x_axis);
            let y_axis = DVec3::from_array(frame.y_axis);
            let (a, b) = (ellipse.major_radius, ellipse.minor_radius);
            let (major, ratio, shift) = if a >= b {
                (x_axis * a, b / a, 0.0)
            } else {
                (y_axis * b, a / b, FRAC_PI_2)
            };
            let mut entity = codec::entities::Ellipse::new();
            entity.center = world(DVec3::from_array(frame.origin));
            entity.major_axis = world(major);
            entity.minor_axis_ratio = ratio;
            entity.start_parameter = start - shift;
            entity.end_parameter = end - shift;
            entity.normal = world(normal);
            Some(EntityType::Ellipse(entity))
        }
        _ => None,
    }
}

/// Angle a curved edge is tested over between hidden-line samples, and the most
/// samples one edge gets. A straight edge is one exact test.
const FLAT_CHORD_ANGLE: f64 = std::f64::consts::PI / 72.0;
const FLAT_MAX_CHORDS: usize = 4096;

/// What hidden-line removal tests against: the body's faces seen from above,
/// and the drawing samples of each of its edges, all from one export
/// tessellation.
struct Occlusion {
    faces: HiddenLines,
    samples: HashMap<EdgeKey, brep::mesh::EdgeMesh>,
}

/// The faces of a body, seen from above, for hidden-line removal. `None` when
/// the body cannot be triangulated, so nothing can be tested against it.
fn hidden_lines(body: &Body) -> Option<Occlusion> {
    let (tessellation, size) = export_tessellation(body)?;
    let mut faces = HiddenLines::new(size * 1e-7);
    let mesh = &tessellation.mesh;
    for triangle in &mesh.triangles {
        let corners = triangle.map(|index| {
            let p = mesh.positions[index];
            ([p[0], p[1]], p[2])
        });
        faces.push_face(corners);
    }
    let samples = tessellation
        .drawing_edges
        .into_iter()
        .map(|edge| (edge.edge, edge))
        .collect();
    Some(Occlusion { faces, samples })
}

/// The parameter runs of `curve` from `start` to `end` that no face hides, as
/// seen from above, in order and merged where they touch.
///
/// A line is tested once, exactly. A curve is tested over the drawing samples
/// of its edge, the same points its faces were triangulated from. Those points
/// are on the faces' own boundaries, so a curve lying on a face's edge is not
/// judged hidden by rounding; its run ends are exact to that sampling. An edge
/// without samples is tested over chords of the curve instead.
fn visible_runs(
    curve: &Curve3,
    start: f64,
    end: f64,
    samples: Option<&brep::mesh::EdgeMesh>,
    faces: &HiddenLines,
) -> Vec<(f64, f64)> {
    let mut pieces: Vec<(f64, f64)> = Vec::new();
    let mut test = |a: [f64; 3], ta: f64, b: [f64; 3], tb: f64| {
        for (u0, u1) in faces.visible([a[0], a[1]], a[2], [b[0], b[1]], b[2]) {
            let at = |u: f64| ta + (tb - ta) * u;
            let (s0, s1) = (at(u0), at(u1));
            pieces.push((s0.min(s1), s0.max(s1)));
        }
    };
    match (curve, samples) {
        (Curve3::Line(_), _) => test(curve.point_at(start), start, curve.point_at(end), end),
        (_, Some(edge))
            if edge.positions.len() >= 2 && edge.parameters.len() == edge.positions.len() =>
        {
            for k in 0..edge.positions.len() - 1 {
                test(
                    edge.positions[k],
                    edge.parameters[k],
                    edge.positions[k + 1],
                    edge.parameters[k + 1],
                );
            }
        }
        _ => {
            let wanted = ((end - start).abs() / FLAT_CHORD_ANGLE).ceil();
            let chords = (wanted.max(2.0) as usize).min(FLAT_MAX_CHORDS);
            let at = |k: usize| start + (end - start) * k as f64 / chords as f64;
            for chord in 0..chords {
                let (ta, tb) = (at(chord), at(chord + 1));
                test(curve.point_at(ta), ta, curve.point_at(tb), tb);
            }
        }
    }
    pieces.sort_by(|x, y| x.0.total_cmp(&y.0));
    let mut runs: Vec<(f64, f64)> = Vec::new();
    for (s0, s1) in pieces {
        match runs.last_mut() {
            Some(last) if s0 - last.1 <= 1e-12 => last.1 = last.1.max(s1),
            _ => runs.push((s0, s1)),
        }
    }
    runs
}

/// The exact projection of a body's edges onto the plane z = 0, with the hidden
/// ones removed.
///
/// A line stays a line, and a vertical edge is a point and is dropped. A circle
/// or ellipse projects to the exact conic of its shadow: an ellipse, a circle
/// when the edge lies flat, or a segment when it stands on edge. An edge is kept
/// only where no face of the body stands between it and the viewer above. `None`
/// when an edge is a spline, which is not projected exactly yet, or the body
/// cannot be triangulated for the hidden-line test; the caller reports the
/// approximate fallback instead.
pub fn flat_entities(body: &Body) -> Option<Vec<codec::EntityType>> {
    use codec::types::Vector3;
    use codec::EntityType;
    let occlusion = hidden_lines(body)?;
    let mut out = Vec::new();
    for (key, edge) in body.edges.iter() {
        let curve = body.curves.get(edge.curve)?;
        let (start, end) = (edge.start_parameter, edge.end_parameter);
        let runs = visible_runs(
            curve,
            start,
            end,
            occlusion.samples.get(&key),
            &occlusion.faces,
        );
        match curve {
            Curve3::Line(_) => {
                for (t0, t1) in runs {
                    let (p, q) = (curve.point_at(t0), curve.point_at(t1));
                    if (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9 {
                        let flat = |v: [f64; 3]| Vector3::new(v[0], v[1], 0.0);
                        out.push(EntityType::Line(codec::entities::Line::from_points(
                            flat(p),
                            flat(q),
                        )));
                    }
                }
            }
            Curve3::Circle(circle) => {
                for (t0, t1) in runs {
                    flat_conic(&mut out, &circle.plane, circle.radius, circle.radius, t0, t1)?;
                }
            }
            Curve3::Ellipse(ellipse) => {
                for (t0, t1) in runs {
                    flat_conic(
                        &mut out,
                        &ellipse.plane,
                        ellipse.major_radius,
                        ellipse.minor_radius,
                        t0,
                        t1,
                    )?;
                }
            }
            _ => return None,
        }
    }
    Some(out)
}

/// The projection of a body's display chords onto z = 0, with the hidden ones
/// removed. Used for a body with a spline edge, where each chord is an
/// approximation of its edge. `None` when the body cannot be triangulated.
pub fn flat_chord_lines(body: &Body) -> Option<Vec<codec::EntityType>> {
    use codec::types::Vector3;
    use codec::EntityType;
    let occlusion = hidden_lines(body)?;
    let mut out = Vec::new();
    for wire in edge_wires(body) {
        for segment in wire.points.windows(2) {
            let (a, b) = (segment[0], segment[1]);
            for (u0, u1) in occlusion.faces.visible([a.x, a.y], a.z, [b.x, b.y], b.z) {
                let at = |u: f64| [a.x + (b.x - a.x) * u, a.y + (b.y - a.y) * u];
                let (p, q) = (at(u0), at(u1));
                if (q[0] - p[0]).hypot(q[1] - p[1]) > 1e-9 {
                    out.push(EntityType::Line(codec::entities::Line::from_points(
                        Vector3::new(p[0], p[1], 0.0),
                        Vector3::new(q[0], q[1], 0.0),
                    )));
                }
            }
        }
    }
    Some(out)
}

/// Projects the conic `origin + a cos t x + b sin t y`, for `t` from `start` to
/// `end`, onto z = 0 and pushes its exact entity.
fn flat_conic(
    out: &mut Vec<codec::EntityType>,
    frame: &kernel::space::Plane,
    a: f64,
    b: f64,
    start: f64,
    end: f64,
) -> Option<()> {
    use std::f64::consts::{PI, TAU};
    // The shadow is `centre + M (cos t, sin t)`, with the projected semi-axes as
    // the columns of M. Its singular vectors are the shadow's own axes.
    let centre = DVec2::new(frame.origin[0], frame.origin[1]);
    let column_a = DVec2::new(frame.x_axis[0], frame.x_axis[1]) * a;
    let column_b = DVec2::new(frame.y_axis[0], frame.y_axis[1]) * b;
    let image = |v: DVec2| column_a * v.x + column_b * v.y;
    let (aa, ab, bb) = (
        column_a.dot(column_a),
        column_a.dot(column_b),
        column_b.dot(column_b),
    );
    let mean = (aa + bb) / 2.0;
    let spread = (((aa - bb) / 2.0).powi(2) + ab * ab).sqrt();
    let sigma1 = (mean + spread).max(0.0).sqrt();
    let sigma2 = (mean - spread).max(0.0).sqrt();
    if !(sigma1 > 1e-12) || !sigma1.is_finite() {
        return None;
    }
    // The direction of the larger singular value, from either row of S - λI.
    let first = {
        let by_row_one = DVec2::new(ab, mean + spread - aa);
        let by_row_two = DVec2::new(mean + spread - bb, ab);
        let pick = if by_row_one.length() >= by_row_two.length() {
            by_row_one
        } else {
            by_row_two
        };
        if pick.length() > 0.0 {
            pick.normalize()
        } else {
            DVec2::X
        }
    };
    let second = DVec2::new(-first.y, first.x);
    let theta = first.y.atan2(first.x);
    let u1 = image(first) / sigma1;

    if sigma2 <= 1e-9 * sigma1 {
        // Standing on edge: the shadow is the segment along u1 that the
        // conic's cosine covers over its own parameter range.
        let (low_t, high_t) = (start.min(end), start.max(end));
        let along = |t: f64| (t - theta).cos();
        let crosses = |angle: f64| {
            let k = ((low_t - angle) / TAU).ceil();
            angle + k * TAU <= high_t
        };
        let mut low = along(low_t).min(along(high_t));
        let mut high = along(low_t).max(along(high_t));
        if crosses(theta) {
            high = high.max(1.0);
        }
        if crosses(theta + PI) {
            low = low.min(-1.0);
        }
        let (p, q) = (centre + u1 * (low * sigma1), centre + u1 * (high * sigma1));
        if (q - p).length() > 1e-9 {
            let flat = |v: DVec2| codec::types::Vector3::new(v.x, v.y, 0.0);
            out.push(codec::EntityType::Line(codec::entities::Line::from_points(
                flat(p),
                flat(q),
            )));
        }
        return Some(());
    }

    let u2 = image(second) / sigma2;
    let shadow = kernel::space::Plane {
        origin: [centre.x, centre.y, 0.0],
        x_axis: [u1.x, u1.y, 0.0],
        y_axis: [u2.x, u2.y, 0.0],
    };
    // The shadow's own parameter is the original one turned by `theta`.
    let (first_t, last_t) = (start - theta, end - theta);
    let curve = if sigma1 - sigma2 <= 1e-9 * sigma1 {
        Curve3::Circle(Circle3 {
            plane: shadow,
            radius: sigma1,
        })
    } else {
        Curve3::Ellipse(Ellipse3 {
            plane: shadow,
            major_radius: sigma1,
            minor_radius: sigma2,
        })
    };
    out.push(section_entity(&curve, first_t, last_t)?);
    Some(())
}

// ── Edge extraction (pick geometry + wireframe overlay) ─────────────────────

/// Tessellate the solid's B-rep edges into opencadcodec `Wire`s. Stored on the
/// `Solid3D`/result entity for picking.
pub fn edge_wires(body: &Body) -> Vec<codec::entities::Wire> {
    use codec::types::Vector3;
    tessellation(body)
        .edges
        .iter()
        .map(|edge| {
            codec::entities::Wire::from_points(
                edge.positions
                    .iter()
                    .map(|p| Vector3::new(p[0], p[1], p[2]))
                    .collect(),
            )
        })
        .collect()
}

/// White wireframe used while a solid-history grip is hot. Surface previews
/// include the requested construction isolines so their cage follows the edit.
///
/// This deliberately does not touch the resident solid mesh or its entity
/// wires: the selected source stays visible in blue while the candidate body
/// is presented as a separate, non-pickable outline until placement.
pub fn grip_preview_wires(
    body: &Body,
    handle: codec::Handle,
    isolines: [usize; 2],
    planar_isolines: bool,
) -> Vec<WireModel> {
    let tessellation = brep::mesh::tessellate(
        body,
        brep::mesh::TessellationTolerance::new(
            kernel::tessellation::DEFAULT_ANGLE,
            TOL,
        )
        .with_uv_isolines(isolines[0], isolines[1])
        .with_planar_isolines(planar_isolines),
    );
    tessellation
        .edges
        .into_iter()
        .map(|edge| edge.positions)
        .chain(
            tessellation
                .isolines
                .into_iter()
                .map(|isoline| isoline.positions),
        )
        .filter(|positions| positions.len() >= 2)
        .map(|positions| {
            WireModel::solid_f64(
                format!("{}-GRIP-PREVIEW", handle.value()),
                positions,
                WireModel::WHITE,
                false,
            )
        })
        .collect()
}

/// B-rep edge nearest a world-space surface pick.
pub fn nearest_edge(body: &Body, pick: [f64; 3]) -> Option<EdgeKey> {
    let pick = kernel::space::Vec3::from(pick);
    body.edge_keys()
        .filter_map(|key| {
            let edge = body.edges.get(key)?;
            let curve = body.curves.get(edge.curve)?;
            let nearest = if matches!(curve, Curve3::Line(_)) {
                let start = kernel::space::Vec3::from(curve.point_at(edge.start_parameter));
                let end = kernel::space::Vec3::from(curve.point_at(edge.end_parameter));
                let span = end - start;
                let length2 = span.dot(span);
                let along = if length2 > 0.0 {
                    (pick - start).dot(span) / length2
                } else {
                    0.0
                }
                .clamp(0.0, 1.0);
                pick.distance(start + span * along)
            } else {
                (0..=64)
                    .map(|step| {
                        let t = edge.start_parameter
                            + (edge.end_parameter - edge.start_parameter) * step as f64 / 64.0;
                        pick.distance(kernel::space::Vec3::from(curve.point_at(t)))
                    })
                    .fold(f64::INFINITY, f64::min)
            };
            Some((key, nearest))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key)
}

/// Planar face nearest a world-space surface pick.
pub fn nearest_planar_face(body: &Body, pick: [f64; 3]) -> Option<FaceKey> {
    let face = body
        .face_keys()
        .filter_map(|key| {
            let face = body.faces.get(key)?;
            let surface = body.surfaces.get(face.surface)?;
            Some((key, surface.distance_to(pick).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(key, _)| key)?;
    let node = body.faces.get(face)?;
    matches!(body.surfaces.get(node.surface)?, Surface::Plane(_)).then_some(face)
}

/// Outward normal of a planar face.
pub fn planar_face_normal(body: &Body, face: FaceKey) -> Option<[f64; 3]> {
    let face = body.faces.get(face)?;
    let Surface::Plane(plane) = body.surfaces.get(face.surface)? else {
        return None;
    };
    let normal = kernel::space::Vec3::from(plane.normal()?);
    Some(if face.forward { normal } else { -normal }.to_array())
}

/// Construct a UCS aligned with a solid's planar face:
/// - Origin snaps to the face vertex closest to the pick point.
/// - X-axis aligns along the boundary edge emanating from that vertex closest to the pick point.
/// - Z-axis is the face's outward normal.
/// - Y-axis is Z × X (in-plane, right-handed).
pub fn planar_face_ucs(
    body: &Body,
    face: FaceKey,
    pick: [f64; 3],
) -> Option<codec::tables::Ucs> {
    let normal = planar_face_normal(body, face)?;
    let z = DVec3::from_array(normal).normalize_or_zero();
    if z.length_squared() < 1e-12 {
        return None;
    }
    let pick_vec = DVec3::from_array(pick);

    // 1. Origin: snap to nearest face vertex to the pick point.
    let mut best_origin: Option<(kernel::brep::VertexKey, DVec3, f64)> = None;
    for coedge_key in body.face_coedges(face) {
        let Some((va, vb)) = body.coedge_vertices(coedge_key) else {
            continue;
        };
        for vk in [va, vb] {
            let Some(v) = body.vertices.get(vk) else {
                continue;
            };
            let pt = DVec3::from_array(v.point);
            if !pt.is_finite() {
                continue;
            }
            let dist_sq = pt.distance_squared(pick_vec);
            match best_origin {
                None => best_origin = Some((vk, pt, dist_sq)),
                Some((_, _, best_sq)) if dist_sq < best_sq => {
                    best_origin = Some((vk, pt, dist_sq));
                }
                _ => {}
            }
        }
    }

    let (origin, origin_key) = match best_origin {
        Some((vk, pt, _)) => (pt, Some(vk)),
        None => (pick_vec, None),
    };

    // 2. X-axis: align along the boundary edge emanating from origin closest to pick.
    let mut best_edge_dir: Option<DVec3> = None;
    let mut best_edge_dist_sq = f64::INFINITY;

    if let Some(origin_vk) = origin_key {
        for coedge_key in body.face_coedges(face) {
            let Some((va, vb)) = body.coedge_vertices(coedge_key) else {
                continue;
            };
            if va != origin_vk && vb != origin_vk {
                continue;
            }
            let Some(coedge) = body.coedges.get(coedge_key) else {
                continue;
            };
            let Some(edge) = body.edges.get(coedge.edge) else {
                continue;
            };

            let other_vk = if va == origin_vk { vb } else { va };
            if other_vk != origin_vk {
                if let Some(other_v) = body.vertices.get(other_vk) {
                    let other_pt = DVec3::from_array(other_v.point);
                    let seg = other_pt - origin;
                    let seg_len_sq = seg.length_squared();
                    if seg_len_sq > 1e-12 {
                        let t = ((pick_vec - origin).dot(seg) / seg_len_sq).clamp(0.0, 1.0);
                        let closest = origin + seg * t;
                        let dist_sq = pick_vec.distance_squared(closest);
                        if dist_sq < best_edge_dist_sq {
                            best_edge_dist_sq = dist_sq;
                            best_edge_dir = Some(seg);
                        }
                    }
                }
            } else {
                // Closed edge sharing start and end vertex (e.g. circle seam).
                if let Some(curve) = body.curves.get(edge.curve) {
                    let tangent = DVec3::from_array(curve.tangent_at(edge.start_parameter));
                    let dir = if coedge.forward { tangent } else { -tangent };
                    let dist_sq = pick_vec.distance_squared(origin);
                    if dist_sq < best_edge_dist_sq {
                        best_edge_dist_sq = dist_sq;
                        best_edge_dir = Some(dir);
                    }
                }
            }
        }
    }

    // Project candidate X onto face plane and orthogonalize against normal Z.
    let x = best_edge_dir
        .and_then(|dir| {
            let in_plane = dir - z * dir.dot(z);
            let unit_x = in_plane.normalize_or_zero();
            (unit_x.length_squared() > 1e-6).then_some(unit_x)
        })
        .unwrap_or_else(|| {
            let ((xx, xy, xz), _) = crate::scene::view::transform::ocs_axes((z.x, z.y, z.z));
            DVec3::new(xx, xy, xz)
        });

    let y = z.cross(x).normalize_or_zero();

    let mut ucs = codec::tables::Ucs::new("*ACTIVE*");
    ucs.origin = codec::types::Vector3::new(origin.x, origin.y, origin.z);
    ucs.x_axis = codec::types::Vector3::new(x.x, x.y, x.z);
    ucs.y_axis = codec::types::Vector3::new(y.x, y.y, y.z);
    Some(ucs)
}

/// Centre candidates for the face-centre snaps, one per face that has one.
///
/// A planar face's candidate is the area centroid of its boundary: exact along
/// lines, circles, ellipses and arcs, by quadrature along a spline. A curved
/// face's candidate is the middle of its parameter domain, read on the surface.
/// A face gets no candidate when that point would not lie on the face, such as
/// the centroid of an annulus, which falls in its hole, or when the body gives
/// no answer, such as a sphere's pole.
pub fn face_centers(body: &Body) -> Vec<[f64; 3]> {
    body.face_keys()
        .filter_map(|face| face_centre(body, face))
        .collect()
}

/// Four-point Gauss-Legendre nodes and weights on [-1, 1]. Each segment below
/// spans at most an eighth of a turn, where four points integrate the trig
/// terms of a circle or an ellipse to well below the snap tolerance.
const GAUSS: [(f64, f64); 4] = [
    (-0.861_136_311_594_052_6, 0.347_854_845_137_453_8),
    (-0.339_981_043_584_856_3, 0.652_145_154_862_546_1),
    (0.339_981_043_584_856_3, 0.652_145_154_862_546_1),
    (0.861_136_311_594_052_6, 0.347_854_845_137_453_8),
];
/// Largest parameter span one quadrature segment covers.
const SEGMENT_SPAN: f64 = std::f64::consts::PI / 8.0;
/// Segments per edge at most. A line needs one; a long spline gets this many.
const MAX_SEGMENTS: usize = 256;

fn face_centre(body: &Body, face: FaceKey) -> Option<[f64; 3]> {
    let face_data = body.faces.get(face)?;
    let surface = body.surfaces.get(face_data.surface)?;
    match surface {
        Surface::Plane(plane) => planar_face_centre(body, face, plane),
        _ => curved_face_centre(body, face, surface),
    }
}

/// The coedges of each loop of `face`, outer loop first.
fn face_rings(body: &Body, face: FaceKey) -> Option<Vec<Vec<kernel::brep::CoedgeKey>>> {
    body.faces
        .get(face)?
        .loops
        .iter()
        .map(|key| body.loops.get(*key).map(|ring| ring.coedges.clone()))
        .collect()
}

/// The curve a coedge runs along and the parameter span it covers, in the order
/// the loop traverses it.
fn coedge_span(body: &Body, coedge: kernel::brep::CoedgeKey) -> Option<(&Curve3, f64, f64)> {
    let coedge = body.coedges.get(coedge)?;
    let edge = body.edges.get(coedge.edge)?;
    let curve = body.curves.get(edge.curve)?;
    Some(if coedge.forward {
        (curve, edge.start_parameter, edge.end_parameter)
    } else {
        (curve, edge.end_parameter, edge.start_parameter)
    })
}

/// Quadrature nodes along `from..to`: each is a parameter with the weight that
/// multiplies the integrand there, the Jacobian of the mapping included.
fn quadrature_nodes(from: f64, to: f64) -> Option<Vec<(f64, f64)>> {
    if !(from.is_finite() && to.is_finite()) {
        return None;
    }
    let span = (to - from).abs();
    let segments = ((span / SEGMENT_SPAN).ceil() as usize).clamp(1, MAX_SEGMENTS);
    let step = (to - from) / segments as f64;
    let mut nodes = Vec::with_capacity(segments * GAUSS.len());
    for segment in 0..segments {
        let mid = from + step * (segment as f64 + 0.5);
        let half = step * 0.5;
        for (x, w) in GAUSS {
            nodes.push((mid + half * x, half * w));
        }
    }
    Some(nodes)
}

fn planar_face_centre(body: &Body, face: FaceKey, plane: &kernel::space::Plane) -> Option<[f64; 3]> {
    // Green's theorem over the boundary, in the plane's own (u, v): the area is
    // the integral of u dv, the first moment about u is the integral of
    // u^2 dv / 2, and about v it is the integral of -v^2 du / 2. The loops are
    // summed as traversed. The centroid is a ratio, so a face whose loops are
    // all reversed gives the same point.
    let mut area = 0.0;
    let mut moment_u = 0.0;
    let mut moment_v = 0.0;
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
    for ring in face_rings(body, face)? {
        let mut polygon = Vec::new();
        for coedge in ring {
            let (curve, from, to) = coedge_span(body, coedge)?;
            for (t, weight) in quadrature_nodes(from, to)? {
                let [u, v] = plane.project(curve.point_at(t))?;
                let [du, dv] = plane.project_vector(curve.tangent_at(t))?;
                area += weight * (u * dv - v * du) * 0.5;
                moment_u += weight * (u * u * 0.5) * dv;
                moment_v += weight * (-(v * v) * 0.5) * du;
                polygon.push([u, v]);
            }
        }
        rings.push(polygon);
    }
    if !(area.is_finite() && area != 0.0) {
        return None;
    }
    let centre = [moment_u / area, moment_v / area];
    if !centre.iter().all(|c| c.is_finite()) || !inside_rings(&rings, centre) {
        return None;
    }
    Some(plane.point_at(centre))
}

fn curved_face_centre(body: &Body, face: FaceKey, surface: &Surface) -> Option<[f64; 3]> {
    // A periodic surface's u wraps, so each ring is unwrapped to run
    // continuously round itself and each hole ring is brought a turn near the
    // outer ring. A spline surface's parameters do not wrap.
    let periodic = matches!(
        surface,
        Surface::Cylinder(_) | Surface::Cone(_) | Surface::Sphere(_) | Surface::Torus(_)
    );
    let mut rings: Vec<Vec<[f64; 2]>> = Vec::new();
    for ring in face_rings(body, face)? {
        let mut uv: Vec<[f64; 2]> = Vec::new();
        for coedge in ring {
            let (curve, from, to) = coedge_span(body, coedge)?;
            for (t, _) in quadrature_nodes(from, to)? {
                let (u, v) = surface.parameters_at(curve.point_at(t))?;
                let u = match uv.last() {
                    Some(previous) if periodic => unwrap_near(u, previous[0]),
                    _ => u,
                };
                uv.push([u, v]);
            }
        }
        if let (true, Some(outer_start)) = (periodic, rings.first().and_then(|outer| outer.first())) {
            let first = *uv.first()?;
            let shift = unwrap_near(first[0], outer_start[0]) - first[0];
            for point in &mut uv {
                point[0] += shift;
            }
        }
        rings.push(uv);
    }
    let outer = rings.first()?;
    let (mut u_low, mut u_high) = (f64::INFINITY, f64::NEG_INFINITY);
    let (mut v_low, mut v_high) = (f64::INFINITY, f64::NEG_INFINITY);
    for point in outer {
        u_low = u_low.min(point[0]);
        u_high = u_high.max(point[0]);
        v_low = v_low.min(point[1]);
        v_high = v_high.max(point[1]);
    }
    if !(u_low.is_finite() && v_low.is_finite()) {
        return None;
    }
    let centre = [(u_low + u_high) * 0.5, (v_low + v_high) * 0.5];
    if !inside_rings(&rings, centre) {
        return None;
    }
    let point = surface.point_at(centre[0], centre[1]);
    point.iter().all(|c| c.is_finite()).then_some(point)
}

/// `angle` moved by whole turns to lie within half a turn of `reference`.
fn unwrap_near(angle: f64, reference: f64) -> f64 {
    let turn = std::f64::consts::TAU;
    angle - turn * ((angle - reference) / turn).round()
}

/// Whether `point` lies inside the region the closed `rings` bound, by the
/// even-odd rule: a hole ring turns the inside back into outside.
fn inside_rings(rings: &[Vec<[f64; 2]>], point: [f64; 2]) -> bool {
    let mut crossings = 0usize;
    for ring in rings {
        if ring.is_empty() {
            continue;
        }
        for (k, &a) in ring.iter().enumerate() {
            let b = ring[(k + 1) % ring.len()];
            if (a[1] > point[1]) != (b[1] > point[1])
                && a[0] + (point[1] - a[1]) * (b[0] - a[0]) / (b[1] - a[1]) > point[0]
            {
                crossings += 1;
            }
        }
    }
    crossings % 2 == 1
}


// ── Boolean operations ──────────────────────────────────────────────────────

/// Which CSG to apply. Mirrors `model::boolean_cmd::BoolOp` but kept local so
/// this scene module has no dependency on the UI module.
#[derive(Clone, Copy)]
pub enum Bool {
    Union,
    Subtract,
    Intersect,
}

/// Combine two solids. `Subtract` removes `b` from `a`.
///
/// `None` when the kernel refuses — a face pair it has no closed form for, a
/// cut it cannot make. It refuses rather than returning a solid with a wall
/// missing, and passing that on unchanged is the point: a half-done boolean
/// looks finished.
pub fn boolean(op: Bool, a: &Body, b: &Body) -> Option<Body> {
    boolean_result(op, a, b).ok()
}

/// Combine two solids while retaining the kernel's exact refusal reason.
pub fn boolean_result(op: Bool, a: &Body, b: &Body) -> Result<Body, brep::Snag> {
    let how = match op {
        Bool::Union => brep::Operation::Union,
        Bool::Subtract => brep::Operation::Difference,
        Bool::Intersect => brep::Operation::Intersection,
    };
    let tolerance = brep::operation_tolerance(&[a, b]);
    brep::combine(a.clone(), b.clone(), how, tolerance)
}

// ── Tessellation ────────────────────────────────────────────────────────────

fn mesh_from_tessellation(
    tessellation: brep::mesh::BodyMesh,
    color: [f32; 4],
) -> Option<MeshLodSet> {
    let silhouette = tessellation.silhouette_source();
    let mesh = tessellation.mesh;
    if mesh.is_empty() {
        return None;
    }
    // The renderer holds each position as a coarse float plus a fine
    // correction, so a survey coordinate keeps its last millimetres instead
    // of losing them to f32.
    let mut verts = Vec::with_capacity(mesh.positions.len());
    let mut verts_low = Vec::with_capacity(mesh.positions.len());
    for point in &mesh.positions {
        let high = [point[0] as f32, point[1] as f32, point[2] as f32];
        verts.push(high);
        verts_low.push([
            (point[0] - high[0] as f64) as f32,
            (point[1] - high[1] as f64) as f32,
            (point[2] - high[2] as f64) as f32,
        ]);
    }
    let normals = mesh
        .normals
        .iter()
        .map(|n| [n[0] as f32, n[1] as f32, n[2] as f32])
        .collect();
    let indices = mesh
        .triangles
        .iter()
        .flat_map(|t| [t[0] as u32, t[1] as u32, t[2] as u32])
        .collect();
    let mut set = MeshLodSet::from_single(MeshModel {
        name: String::new(),
        verts,
        verts_low,
        normals,
        indices,
        triangle_material_handles: Vec::new(),
        triangle_colors: Vec::new(),
        color,
        selected: false,
    });
    for positions in tessellation
        .edges
        .into_iter()
        .map(|edge| edge.positions)
        .chain(tessellation.isolines.into_iter().map(|line| line.positions))
    {
        for segment in positions.windows(2) {
            for point in segment {
                let high = [point[0] as f32, point[1] as f32, point[2] as f32];
                set.edge_verts.push(high);
                set.edge_verts_low.push([
                    (point[0] - high[0] as f64) as f32,
                    (point[1] - high[1] as f64) as f32,
                    (point[2] - high[2] as f64) as f32,
                ]);
            }
        }
    }
    set.complete = tessellation.missing_faces.is_empty();
    set.curved_gens.push(super::mesh_model::CurvedGen { source: silhouette });
    Some(set)
}

pub fn display_from_solid(
    body: &Body,
    color: [f32; 4],
    facet_resolution: f64,
    chordal_deflection: Option<f64>,
    isolines: [usize; 2],
    planar_isolines: bool,
) -> Option<(MeshLodSet, Vec<codec::entities::Wire>, [f64; 3])> {
    use codec::types::Vector3;
    let tessellation = display_tessellation(
        body,
        facet_resolution,
        chordal_deflection,
        isolines,
        planar_isolines,
    );
    let center = mesh_center(&tessellation.mesh)?;
    let wires = tessellation
        .edges
        .iter()
        .map(|edge| {
            codec::entities::Wire::from_points(
                edge.positions
                    .iter()
                    .map(|point| Vector3::new(point[0], point[1], point[2]))
                    .collect(),
            )
        })
        .collect();
    let mut mesh = mesh_from_tessellation(tessellation, color)?;
    // The mass comes from the body, never from the display triangles, so it
    // is the same at every facet setting. A body with no complete mass shows
    // none rather than a mesh estimate.
    match kernel::brep::body_mass_properties(body) {
        Some(properties) => mesh.apply_mass_properties(properties),
        None => mesh.clear_mass_properties(),
    }
    // The surface area is the kernel's too when every face has an exact form;
    // otherwise the display mesh's stays, labelled with what forced it.
    match kernel::brep::mass::surface_area(body) {
        Ok(area) => mesh.apply_surface_area(area),
        Err(reason) => mesh.refuse_surface_area(reason),
    }
    Some((mesh, wires, center))
}

/// The middle of a body, for a caller needing a point to turn or scale about.
///
/// Read off the mesh rather than `body_bounds`, which refuses a face that
/// wraps a closed surface — a sphere is one such face and has no box at all.
pub fn centre(body: &Body) -> Option<[f64; 3]> {
    mesh_center(&tessellation(body).mesh)
}

fn mesh_center(mesh: &brep::mesh::Mesh) -> Option<[f64; 3]> {
    if mesh.positions.is_empty() {
        return None;
    }
    let mut low = [f64::INFINITY; 3];
    let mut high = [f64::NEG_INFINITY; 3];
    for point in &mesh.positions {
        for axis in 0..3 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    Some([
        (low[0] + high[0]) * 0.5,
        (low[1] + high[1]) * 0.5,
        (low[2] + high[2]) * 0.5,
    ])
}

// ── Export ──────────────────────────────────────────────────────────────────

/// Angle of an export triangulation: finer than the display's 7.5 degrees, so a
/// file is not coarser than the body.
const EXPORT_ANGLE: f64 = std::f64::consts::PI / 72.0;
/// Chordal tolerance of an export triangulation, as a fraction of the body's
/// size. The export depends on the body, never on a display setting.
const EXPORT_CHORD_FRACTION: f64 = 1e-4;

/// What a solid export left out of the drawing, by count (F3D-008).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ExportLeftOut {
    /// Open surfaces: not solids, so not written.
    pub surfaces: usize,
    /// Regions: planar faces, not solids, so not written.
    pub regions: usize,
    /// Mesh entities: not solids, so not written.
    pub meshes: usize,
    /// Objects on off or frozen layers, or hidden.
    pub hidden: usize,
}

impl ExportLeftOut {
    pub fn is_empty(&self) -> bool {
        *self == Self::default()
    }

    /// The kinds left out and their counts, or `None` when nothing was left out.
    pub fn describe(&self) -> Option<String> {
        let parts: Vec<String> = [
            (self.surfaces, "surface"),
            (self.regions, "region"),
            (self.meshes, "mesh"),
            (self.hidden, "hidden object"),
        ]
        .into_iter()
        .filter(|(count, _)| *count > 0)
        .map(|(count, kind)| format!("{count} {kind}(s)"))
        .collect();
        (!parts.is_empty()).then(|| format!("left out {}", parts.join(", ")))
    }
}

/// The solids an export writes, and what it left out.
pub(crate) struct SolidExport {
    pub solids: Vec<ExportSolid>,
    pub left_out: ExportLeftOut,
}

/// One solid or surface an export writes, in world coordinates.
#[derive(Clone)]
pub enum ExportSolid {
    /// A kernel body: written from its own faces where the writer can, and
    /// triangulated from the body otherwise.
    Body(Body),
    /// The display mesh of a mesh entity, written as exports have always
    /// written it.
    Mesh(MeshModel),
}

/// The body triangulated at the export tolerance, and the size it was sized
/// by. `None` for a body with no extent to triangulate.
fn export_tessellation(body: &Body) -> Option<(brep::mesh::BodyMesh, f64)> {
    let (low, high) = tessellation(body).mesh.positions.iter().fold(
        ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
        |(low, high), point| {
            (
                [0, 1, 2].map(|axis| low[axis].min(point[axis])),
                [0, 1, 2].map(|axis| high[axis].max(point[axis])),
            )
        },
    );
    let size = DVec3::from_array(high).distance(DVec3::from_array(low));
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    let tessellation = brep::mesh::tessellate(
        body,
        brep::mesh::TessellationTolerance::new(EXPORT_ANGLE, TOL)
            .with_chordal_deflection(size * EXPORT_CHORD_FRACTION),
    );
    Some((tessellation, size))
}

/// The body triangulated at the export tolerance. `None` when the body cannot
/// be triangulated completely, so an export never writes a solid with a hole.
pub fn export_mesh(body: &Body) -> Option<MeshModel> {
    let (tessellation, _) = export_tessellation(body)?;
    if !tessellation.is_complete() {
        return None;
    }
    let mesh = tessellation.mesh;
    let mut verts = Vec::with_capacity(mesh.positions.len());
    let mut verts_low = Vec::with_capacity(mesh.positions.len());
    for point in &mesh.positions {
        let high = point.map(|v| v as f32);
        verts.push(high);
        verts_low.push([0, 1, 2].map(|axis| (point[axis] - high[axis] as f64) as f32));
    }
    Some(MeshModel {
        name: String::new(),
        verts,
        verts_low,
        normals: mesh.normals.iter().map(|n| n.map(|v| v as f32)).collect(),
        indices: mesh
            .triangles
            .iter()
            .flat_map(|t| [t[0] as u32, t[1] as u32, t[2] as u32])
            .collect(),
        triangle_material_handles: Vec::new(),
        triangle_colors: Vec::new(),
        color: [1.0; 4],
        selected: false,
    })
}

/// A body moved by an INSERT's transform, as a body where the transform keeps
/// the kernel's surfaces exact (a rigid move or a uniform scale). `None` for a
/// transform the kernel cannot apply exactly.
fn transformed_body(body: &Body, xform: &codec::types::Transform) -> Option<Body> {
    use codec::types::Vector3;
    let origin = xform.apply(Vector3::new(0.0, 0.0, 0.0));
    let axis = |v: Vector3| {
        let p = xform.apply(v);
        [p.x - origin.x, p.y - origin.y, p.z - origin.z]
    };
    let place = brep::Placement {
        x_axis: axis(Vector3::new(1.0, 0.0, 0.0)),
        y_axis: axis(Vector3::new(0.0, 1.0, 0.0)),
        z_axis: axis(Vector3::new(0.0, 0.0, 1.0)),
        origin: [origin.x, origin.y, origin.z],
    };
    brep::transform(body, &place)
}

/// A display mesh moved by an INSERT's transform, for an instance whose body
/// the kernel cannot move exactly.
fn transformed_mesh(mesh: &MeshModel, xform: &codec::types::Transform) -> MeshModel {
    use codec::types::Vector3;
    let origin = xform.apply(Vector3::new(0.0, 0.0, 0.0));
    let linear = |n: [f32; 3]| {
        let p = xform.apply(Vector3::new(n[0] as f64, n[1] as f64, n[2] as f64));
        [
            (p.x - origin.x) as f32,
            (p.y - origin.y) as f32,
            (p.z - origin.z) as f32,
        ]
    };
    let mut verts = Vec::with_capacity(mesh.verts.len());
    let mut verts_low = Vec::with_capacity(mesh.verts.len());
    for (index, high) in mesh.verts.iter().enumerate() {
        let low = mesh.verts_low.get(index).copied().unwrap_or([0.0; 3]);
        let point = xform.apply(Vector3::new(
            high[0] as f64 + low[0] as f64,
            high[1] as f64 + low[1] as f64,
            high[2] as f64 + low[2] as f64,
        ));
        let split = [point.x, point.y, point.z].map(|v| v as f32);
        verts.push(split);
        verts_low.push([
            (point.x - split[0] as f64) as f32,
            (point.y - split[1] as f64) as f32,
            (point.z - split[2] as f64) as f32,
        ]);
    }
    MeshModel {
        name: mesh.name.clone(),
        verts,
        verts_low,
        normals: mesh.normals.iter().map(|n| linear(*n)).collect(),
        indices: mesh.indices.clone(),
        triangle_material_handles: mesh.triangle_material_handles.clone(),
        triangle_colors: mesh.triangle_colors.clone(),
        color: mesh.color,
        selected: false,
    }
}

impl crate::scene::Scene {
    /// The solids a solid export writes for the current layout, and what it left
    /// out. With a selection, the selected solids and the block solids of the
    /// selected INSERTs, as AutoCAD's STLOUT exports them; with none, the visible
    /// solids and the block solids of every INSERT. Surfaces, Regions and mesh
    /// entities are not solids: they are counted, not written. Off and frozen
    /// layers and hidden entities are left out, as on screen, and counted.
    pub(crate) fn export_solid_set(&self, selected: &[codec::Handle]) -> SolidExport {
        let target = self.current_layout_block_handle();
        let mut candidates: Vec<codec::Handle> = if selected.is_empty() {
            self.meshes.keys().copied().collect()
        } else {
            selected.to_vec()
        };
        candidates.sort_by_key(|handle| handle.value());
        candidates.dedup();
        let mut left_out = ExportLeftOut::default();
        let mut top = Vec::new();
        for handle in candidates {
            let Some(entity) = self.document.get_entity(handle) else {
                continue;
            };
            // Only an object with a display can be exported; any other selected
            // object is not a solid, surface or mesh, and is not counted.
            if !self.meshes.contains_key(&handle) {
                continue;
            }
            if !self.mesh_entity_visible(handle) {
                left_out.hidden += 1;
                continue;
            }
            if !self.belongs_to_visible_block(handle, entity.common().owner_handle, target) {
                continue;
            }
            match entity {
                codec::EntityType::Solid3D(_) => top.push(handle),
                codec::EntityType::Surface(_) => left_out.surfaces += 1,
                codec::EntityType::Region(_) => left_out.regions += 1,
                codec::EntityType::Mesh(_)
                | codec::EntityType::PolygonMesh(_)
                | codec::EntityType::PolyfaceMesh(_) => left_out.meshes += 1,
                _ => {}
            }
        }
        let mut out = Vec::new();
        for handle in top {
            if let Some(body) = self.solid_models.get(&handle) {
                out.push(ExportSolid::Body(body.clone()));
            } else if let Some(mesh) = self.meshes.get(&handle).and_then(|set| set.lods.first()) {
                out.push(ExportSolid::Mesh(mesh.clone()));
            }
        }
        let scale = if self.current_layout == "Model" {
            self.displayed_annotation_scale_handle()
        } else {
            self.paper_annotation_scale_handle()
        };
        // Block solids at each INSERT, as the screen draws them, with the
        // live section left out: an export takes the whole solid.
        for set in self.instanced_block_meshes(
            target,
            None,
            scale,
            self.annotation_all_visible(),
            None,
            None,
        ) {
            let (Some(source), Some(xform)) = (set.instance_source.as_ref(), set.instance_transform)
            else {
                continue;
            };
            if !selected.is_empty()
                && !set.instance_handle.is_some_and(|insert| selected.contains(&insert))
            {
                continue;
            }
            if !self.mesh_definition_entity_visible(source.handle) {
                continue;
            }
            if let Some(body) = self.solid_models.get(&source.handle) {
                if let Some(placed) = transformed_body(body, &xform) {
                    out.push(ExportSolid::Body(placed));
                    continue;
                }
            }
            if let Some(mesh) = source.lods.first() {
                out.push(ExportSolid::Mesh(transformed_mesh(mesh, &xform)));
            }
        }
        SolidExport { solids: out, left_out }
    }

    /// The solids of the current layout for an export with no selection.
    #[cfg(test)]
    pub(crate) fn export_solids(&self) -> Vec<ExportSolid> {
        self.export_solid_set(&[]).solids
    }
}

/// How much a body encloses, from its mesh.
///
/// The divergence theorem over triangles wound outwards, which is what makes
/// it a check rather than only a measurement: a solid built inside out
/// reports a negative volume rather than a plausible one, and one missing a
/// face reports far too little. Nothing in the app measures volume yet, so it
/// exists to test with.
#[cfg(test)]
pub fn volume(body: &Body) -> f64 {
    use kernel::space::Vec3;
    let mesh = tessellation(body).mesh;
    let Some(middle) = centre(body) else {
        return 0.0;
    };
    // About the body's own middle: at survey coordinates the tetrahedra
    // reaching back to the origin are enormous and nearly cancel, and a
    // cubic millimetre read off a sum of billions is noise.
    let middle = Vec3::from(middle);
    mesh.triangles
        .iter()
        .map(|triangle| {
            let at = |index: usize| Vec3::from(mesh.positions[triangle[index]]) - middle;
            at(0).cross(at(1)).dot(at(2)) / 6.0
        })
        .sum()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tri_count(body: &Body) -> usize {
        display_from_solid(body, [0.7, 0.7, 0.7, 1.0], 1.0, None, [0; 2], false)
            .map(|(m, _, _)| m.lods[0].indices.len() / 3)
            .unwrap_or(0)
    }

    #[test]
    fn all_primitives_triangulate() {
        let c = [0.0, 0.0, 0.0];
        assert!(tri_count(&box_solid(c, 10.0, 10.0, 10.0).unwrap()) >= 12, "box");
        assert!(tri_count(&wedge_solid(c, 10.0, 10.0, 10.0).unwrap()) >= 6, "wedge");
        assert!(tri_count(&cylinder_solid(c, 5.0, 12.0).unwrap()) > 20, "cylinder");
        assert!(tri_count(&cone_frustum_solid(c, 5.0, 5.0, 0.0, 12.0).unwrap()) > 10, "cone");
        assert!(tri_count(&sphere_solid(c, 5.0).unwrap()) > 50, "sphere");
        assert!(tri_count(&torus_solid(c, 8.0, 2.0).unwrap()) > 50, "torus");
        assert!(tri_count(&pyramid_solid(c, 5.0, 9.0, 6).unwrap()) >= 8, "pyramid");
    }

    #[test]
    fn planar_display_uses_independent_isoline_counts() {
        let body = box_solid([0.0; 3], 10.0, 10.0, 10.0).unwrap();
        let display = |counts, planar| {
            display_from_solid(&body, [0.7, 0.7, 0.7, 1.0], 1.0, None, counts, planar)
                .unwrap()
                .0
                .edge_verts
                .len()
        };
        let boundaries = display([0, 0], false);

        assert_eq!(display([1, 0], true) - boundaries, 12);
        assert_eq!(display([0, 2], true) - boundaries, 24);
        assert_eq!(display([2, 2], false), boundaries);
    }

    /// The mass rows come from the body, so a facet setting changes the
    /// triangles and nothing else about the reported mass.
    #[test]
    fn mass_numbers_do_not_depend_on_the_facet_setting() {
        let body = kernel::brep::make::cone([0.0; 3], 5.0, 12.0).unwrap();
        let metrics = |resolution| {
            display_from_solid(&body, [0.7, 0.7, 0.7, 1.0], resolution, None, [0; 2], false)
                .unwrap()
                .0
                .metrics
        };
        let coarse = metrics(0.5);
        let fine = metrics(5.0);
        assert!(coarse.mass_accuracy.is_some());
        assert_eq!(coarse.volume, fine.volume);
        assert_eq!(coarse.centroid, fine.centroid);
        assert_eq!(coarse.moment_of_inertia, fine.moment_of_inertia);
        assert_eq!(coarse.principal_moments, fine.principal_moments);
    }

    /// The surface area is the kernel's, so a facet setting changes the triangles
    /// and never the area. A body with a NURBS wall keeps the display mesh's area
    /// and says which face forced it.
    #[test]
    fn surface_area_does_not_depend_on_the_facet_setting() {
        use crate::scene::model::mesh_model::SurfaceAreaSource;
        let body = kernel::brep::make::cone([0.0; 3], 5.0, 12.0).unwrap();
        let metrics = |resolution| {
            display_from_solid(&body, [0.7, 0.7, 0.7, 1.0], resolution, None, [0; 2], false)
                .unwrap()
                .0
                .metrics
        };
        let coarse = metrics(0.5);
        let fine = metrics(5.0);
        assert_eq!(coarse.surface_area_source, SurfaceAreaSource::Kernel);
        assert_eq!(coarse.surface_area, fine.surface_area);
        let expected = std::f64::consts::PI * 5.0 * (5.0_f64.powi(2) + 12.0_f64.powi(2)).sqrt()
            + std::f64::consts::PI * 25.0;
        assert!((coarse.surface_area - expected).abs() <= 1e-9 * expected);
    }

    #[test]
    fn a_nurbs_wall_keeps_the_display_area_and_names_the_face() {
        use crate::scene::model::mesh_model::SurfaceAreaSource;
        use kernel::geom2d::{Curve, NurbsCurve};
        use kernel::space::{Parameterization, Plane};
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .unwrap();
        let sheet =
            kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0])
                .unwrap();
        let metrics = display_from_solid(&sheet, [0.7, 0.7, 0.7, 1.0], 1.0, None, [0; 2], false)
            .unwrap()
            .0
            .metrics;
        assert_eq!(
            metrics.surface_area_source,
            SurfaceAreaSource::DisplayMesh(Some("NURBS surface"))
        );
    }

    /// A file-sourced header `$ISOLINES` bypasses `SETVAR` entirely, so the
    /// consumption side must clamp too: `prepare_solid_model_display` hands
    /// the header count to the kernel for every curved face, and 32767
    /// isolines on a cylinder is a ~100k-vertex preview rebuilt per cursor
    /// event.
    #[test]
    fn header_isolines_are_clamped_before_display_tessellation() {
        let measure = |value: i16| {
            let mut scene = crate::scene::Scene::new();
            scene.document.header.isolines = value;
            let body = cylinder_solid([0.0; 3], 5.0, 12.0).unwrap();
            scene
                .prepare_solid_model_display(codec::Handle::new(0xDEAD), &body)
                .expect("cylinder display")
                .0
                .edge_verts
                .len()
        };

        // A hostile file-sourced header must render exactly like the
        // largest value the Options slider can request — and a negative
        // one exactly like zero.
        let hostile = measure(i16::MAX);
        assert_eq!(
            hostile,
            measure(crate::entities::solid3d::MAX_HEADER_ISOLINES),
            "header.isolines must be clamped before tessellation"
        );
        assert_eq!(measure(-5), measure(0));
        assert!(
            hostile < 20_000,
            "even the ceiling must stay a bounded preview: {hostile} vertices"
        );
    }

    #[test]
    fn box_face_centers_are_six() {
        let body = box_solid([0.0, 0.0, 0.0], 10.0, 10.0, 10.0).unwrap();
        let centers = face_centers(&body);
        assert_eq!(centers.len(), 6, "a box has six faces: {centers:?}");
        for expected in [
            [5.0, 0.0, 0.0],
            [-5.0, 0.0, 0.0],
            [0.0, 5.0, 0.0],
            [0.0, -5.0, 0.0],
            [0.0, 0.0, 5.0],
            [0.0, 0.0, -5.0],
        ] {
            assert!(
                centers.iter().any(|c| {
                    (c[0] - expected[0]).abs() < 1e-9
                        && (c[1] - expected[1]).abs() < 1e-9
                        && (c[2] - expected[2]).abs() < 1e-9
                }),
                "missing face center {expected:?} in {centers:?}"
            );
        }
    }

    /// A cylinder's side gets its centre at mid height on the side itself, and
    /// each cap its circle's centre. A cap centre lies on the axis, so only the
    /// side's candidate is a distance from it.
    #[test]
    fn cylinder_face_centres_lie_on_their_faces() {
        let body = cylinder_solid([0.0, 0.0, 0.0], 5.0, 10.0).unwrap();
        let centers = face_centers(&body);
        let (mut sides, mut caps) = (0, 0);
        for c in &centers {
            let radial = c[0].hypot(c[1]);
            if (radial - 5.0).abs() < 1e-6 {
                assert!((c[2] - 5.0).abs() < 1e-6, "side centre not at mid height: {c:?}");
                sides += 1;
            } else {
                assert!(radial < 1e-9, "a candidate is off the side and the axis: {c:?}");
                assert!(
                    c[2].abs() < 1e-9 || (c[2] - 10.0).abs() < 1e-9,
                    "a cap centre is not on a cap: {c:?}"
                );
                caps += 1;
            }
        }
        assert_eq!((sides, caps), (1, 2), "{centers:?}");
    }

    /// Every sphere candidate lies on the sphere.
    #[test]
    fn sphere_face_centres_lie_on_the_sphere() {
        let body = sphere_solid([1.0, 2.0, 3.0], 5.0).unwrap();
        for c in face_centers(&body) {
            let distance = ((c[0] - 1.0).powi(2) + (c[1] - 2.0).powi(2) + (c[2] - 3.0).powi(2)).sqrt();
            assert!((distance - 5.0).abs() < 1e-9, "{c:?} is {distance} from the centre");
        }
    }

    /// A box with a through hole: the top and bottom faces are annuli whose area
    /// centroid lies in the hole, so they get no candidate, and every candidate
    /// that is left lies on a face of the body.
    #[test]
    fn a_face_whose_centroid_falls_in_a_hole_gets_no_candidate() {
        let outer = box_solid([0.0, 0.0, 5.0], 10.0, 10.0, 10.0).unwrap();
        let hole = cylinder_solid([0.0, 0.0, -1.0], 3.0, 12.0).unwrap();
        let body = boolean(Bool::Subtract, &outer, &hole).expect("a through hole");
        let centers = face_centers(&body);
        for c in &centers {
            let on_cap = c[2].abs() < 1e-9 || (c[2] - 10.0).abs() < 1e-9;
            assert!(!(on_cap && c[0].hypot(c[1]) < 3.0), "a cap candidate lies in the hole: {c:?}");
        }
        // Four square sides, the hole's wall, and nothing on the annular caps.
        assert_eq!(centers.len(), 5, "{centers:?}");
    }

    #[test]
    fn every_primitive_is_the_size_it_was_asked_for() {
        // Triangle counts say a mesh exists; the volume says it is the right
        // shape and the right way out. A face left out reads far too small
        // and one wound inwards reads negative, and neither shows up in a
        // count.
        use std::f64::consts::PI;
        let c = [0.0, 0.0, 0.0];
        let cases: [(Body, f64); 5] = [
            (box_solid(c, 10.0, 4.0, 6.0).unwrap(), 240.0),
            (cylinder_solid(c, 5.0, 12.0).unwrap(), PI * 25.0 * 12.0),
            (
                cone_frustum_solid(c, 5.0, 5.0, 0.0, 12.0).unwrap(),
                PI * 25.0 * 12.0 / 3.0,
            ),
            (sphere_solid(c, 5.0).unwrap(), 4.0 / 3.0 * PI * 125.0),
            (torus_solid(c, 8.0, 2.0).unwrap(), 2.0 * PI * PI * 8.0 * 4.0),
        ];
        for (body, expected) in cases {
            let got = volume(&body);
            assert!(got > 0.0, "wound inwards: {got}");
            // Close either way, rather than short and never over. A chord does
            // lie inside the surface it spans, so a convex solid can only read
            // short — but a torus is not convex, and across the inside of its
            // tube the chords fall outside the material and add a little. What
            // is being checked is that the mesh is the shape asked for, and a
            // per cent covers both.
            assert!(
                (got - expected).abs() < 0.01 * expected,
                "{got} vs {expected}"
            );
        }
    }

    #[test]
    fn booleans_produce_solids() {
        let a = box_solid([0.0, 0.0, 0.0], 10.0, 10.0, 10.0).unwrap();
        let b = box_solid([5.0, 5.0, 5.0], 10.0, 10.0, 10.0).unwrap();
        for (op, label) in [
            (Bool::Union, "union"),
            (Bool::Subtract, "subtract"),
            (Bool::Intersect, "intersect"),
        ] {
            let r = boolean(op, &a, &b);
            let n = r.as_ref().map(tri_count).unwrap_or(0);
            assert!(r.is_some() && n > 0, "{label} produced nothing");
        }
    }

    #[test]
    fn box_exposes_edges() {
        assert!(edge_wires(&box_solid([0.0, 0.0, 0.0], 10.0, 10.0, 10.0).unwrap()).len() >= 12);
    }

    #[test]
    fn placing_a_body_moves_it_without_changing_its_size() {
        let body = box_solid([0.0, 0.0, 0.0], 10.0, 4.0, 6.0).unwrap();
        // A quarter turn about Z, then five along X.
        let moved = placed(
            &body,
            [0.0, 1.0, 0.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [5.0, 0.0, 0.0],
        )
        .expect("a turned box");
        assert!((volume(&moved) - 240.0).abs() < 1e-6, "{}", volume(&moved));
        // Centred on the origin to begin with, so the turn leaves it there
        // and the move puts it five along x.
        let middle = centre(&moved).unwrap();
        assert!((middle[0] - 5.0).abs() < 1e-9, "{middle:?}");
        // And ten along x really did become ten along y.
        let (low, high) = extent(&moved).unwrap();
        assert!((high[1] - low[1] - 10.0).abs() < 1e-9, "{low:?} {high:?}");
        assert!((high[0] - low[0] - 4.0).abs() < 1e-9, "{low:?} {high:?}");
    }
}

/// Test fixtures for a solid's surface area (X1-026).
#[cfg(test)]
pub(crate) mod area_fixtures {
    use kernel::brep::Body;
    use kernel::geom2d::{Curve, NurbsCurve};
    use kernel::space::{Parameterization, Plane};

    /// An extruded NURBS wall: the kernel cannot integrate its area exactly yet,
    /// so a solid made of it keeps the display mesh's area and says why.
    pub(crate) fn nurbs_wall() -> Body {
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .unwrap();
        kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0]).unwrap()
    }
}
