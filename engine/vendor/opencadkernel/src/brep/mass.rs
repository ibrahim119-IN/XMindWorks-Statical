//! Exact mass properties for analytic closed solids.

use super::topology::FaceKey;
use super::{Body, Surface};
use crate::geom2d::Curve;
use crate::space::Vec3;
use std::f64::consts::{FRAC_PI_2, PI};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MassProperties {
    pub volume: f64,
    pub centroid: [f64; 3],
    pub moment_of_inertia: [f64; 3],
    pub principal_directions: [f64; 9],
    pub principal_moments: [f64; 3],
    pub product_of_inertia: [f64; 3],
    pub radii_of_gyration: [f64; 3],
    /// How closely these numbers follow the exact body.
    pub accuracy: MassAccuracy,
}

/// How closely a set of mass properties follows the body it describes.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum MassAccuracy {
    /// Closed form over the body's own surfaces.
    Exact,
    /// Integrated over a kernel tessellation: facets at most `angle` radians
    /// across, with chordal deflection `chord`, both in model units or radians.
    /// The tolerances follow the body's size, never a display setting, so the
    /// numbers are the same at every display. The error is that of the facets.
    Integrated { angle: f64, chord: f64 },
    /// Integrated over the triangles of a mesh, which is all it knows about.
    Triangles,
}

/// Facet angle for the integrated path, the finest the tessellator completes
/// on a torus. Its error falls with the square of this angle.
const MASS_ANGLE: f64 = PI / 72.0;
/// Angle for the coarse pass that sizes the body before the fine one.
const SIZING_ANGLE: f64 = PI / 8.0;
/// Chordal tolerance of the integrated path, as a fraction of the body's size.
const BODY_CHORD_FRACTION: f64 = 1e-4;

/// Mass properties of a body that do not depend on any display setting.
///
/// The closed form is used where [`analytic_mass_properties`] covers the body.
/// Otherwise the body is integrated over a kernel tessellation at the tolerances
/// above, and [`MassProperties::accuracy`] says so. `None` when the body cannot
/// be tessellated completely, so no number is reported for a partial solid.
pub fn body_mass_properties(body: &Body) -> Option<MassProperties> {
    if let Some(exact) = analytic_mass_properties(body) {
        return Some(exact);
    }
    use super::mesh::{tessellate, TessellationTolerance};
    let sizing = tessellate(body, TessellationTolerance::new(SIZING_ANGLE, 1e-9));
    if !sizing.is_complete() {
        return None;
    }
    let (low, high) = sizing.mesh.positions.iter().fold(
        ([f64::INFINITY; 3], [f64::NEG_INFINITY; 3]),
        |(low, high), point| {
            (
                [0, 1, 2].map(|axis| low[axis].min(point[axis])),
                [0, 1, 2].map(|axis| high[axis].max(point[axis])),
            )
        },
    );
    let size = Vec3::from(high).distance(Vec3::from(low));
    if !(size.is_finite() && size > 0.0) {
        return None;
    }
    let chord = size * BODY_CHORD_FRACTION;
    let fine = tessellate(body, TessellationTolerance::new(MASS_ANGLE, chord));
    if !fine.is_complete() {
        return None;
    }
    let mut properties = fine.mesh.inertial_properties()?;
    properties.accuracy = MassAccuracy::Integrated {
        angle: MASS_ANGLE,
        chord,
    };
    Some(properties)
}

/// A plain ring torus, one torus face with its tube inside the ring, in closed
/// form. The centroid is the centre; about the ring's axis the inertia is
/// `V (R^2 + 3 r^2 / 4)`, and about any axis through the centre in its plane,
/// `V (R^2 / 2 + 5 r^2 / 8)`.
fn torus_properties(body: &Body) -> Option<MassProperties> {
    let mut tori = Vec::new();
    for face_key in body.face_keys() {
        let face = body.faces.get(face_key)?;
        match body.surfaces.get(face.surface)? {
            Surface::Torus(torus) => tori.push(*torus),
            _ => return None,
        }
    }
    let [torus] = tori.as_slice() else {
        return None;
    };
    let (major, minor) = (torus.major_radius, torus.minor_radius);
    if !(minor > 0.0 && major > minor && major.is_finite()) {
        return None;
    }
    let x = Vec3::from(torus.frame.x_axis).normalize()?;
    let y = Vec3::from(torus.frame.y_axis).normalize()?;
    let axis = x.cross(y).normalize()?;
    let centre = torus.frame.origin;
    let volume = 2.0 * PI * PI * major * minor * minor;
    let about_axis = volume * (major * major + 0.75 * minor * minor);
    let across = volume * (0.5 * major * major + 0.625 * minor * minor);
    let n = axis.to_array();
    // The inertia tensor about the world origin: the centroid tensor, then the
    // parallel-axis shift to the centre, as `analytic_mass_properties` does.
    let c2 = Vec3::from(centre).dot(Vec3::from(centre));
    let mut tensor = [[0.0; 3]; 3];
    for row in 0..3 {
        for column in 0..3 {
            let delta = if row == column { 1.0 } else { 0.0 };
            let central = across * delta + (about_axis - across) * n[row] * n[column];
            tensor[row][column] = central
                + volume * (delta * c2 - centre[row] * centre[column]);
        }
    }
    let moment_of_inertia = [tensor[0][0], tensor[1][1], tensor[2][2]];
    let product_of_inertia = [tensor[0][1], tensor[1][2], tensor[2][0]];
    let radii_of_gyration = moment_of_inertia.map(|moment| (moment.max(0.0) / volume).sqrt());
    let (x, y) = (x.to_array(), y.to_array());
    Some(MassProperties {
        volume,
        centroid: centre,
        moment_of_inertia,
        principal_directions: [x[0], x[1], x[2], y[0], y[1], y[2], n[0], n[1], n[2]],
        principal_moments: [across, across, about_axis],
        product_of_inertia,
        radii_of_gyration,
        accuracy: MassAccuracy::Exact,
    })
}

impl MassProperties {
    /// Return the same body translated in world space.
    pub fn translated(mut self, delta: [f64; 3]) -> Self {
        let old = self.centroid;
        let new = [old[0] + delta[0], old[1] + delta[1], old[2] + delta[2]];
        let square_change = |axis| delta[axis] * (2.0 * old[axis] + delta[axis]);
        self.moment_of_inertia[0] += self.volume * (square_change(1) + square_change(2));
        self.moment_of_inertia[1] += self.volume * (square_change(0) + square_change(2));
        self.moment_of_inertia[2] += self.volume * (square_change(0) + square_change(1));
        let product_change = |first, second| {
            old[first] * delta[second] + old[second] * delta[first] + delta[first] * delta[second]
        };
        self.product_of_inertia[0] -= self.volume * product_change(0, 1);
        self.product_of_inertia[1] -= self.volume * product_change(1, 2);
        self.product_of_inertia[2] -= self.volume * product_change(2, 0);
        self.radii_of_gyration = self
            .moment_of_inertia
            .map(|moment| (moment.max(0.0) / self.volume).sqrt());
        self.centroid = new;
        self
    }
}

/// Exact properties for complete analytic spheres and circular cylinders,
/// including the concentric closed shells produced by [`super::shell`].
pub fn analytic_mass_properties(body: &Body) -> Option<MassProperties> {
    sphere_properties(body)
        .or_else(|| cylindrical_sector_properties(body))
        .or_else(|| cylinder_properties(body))
        .or_else(|| torus_properties(body))
}

fn cylindrical_sector_properties(body: &Body) -> Option<MassProperties> {
    let mut cylinders = Vec::new();
    for face_key in body.face_keys() {
        let face = body.faces.get(face_key)?;
        match body.surfaces.get(face.surface)? {
            Surface::Cylinder(cylinder) => cylinders.push((face_key, *cylinder)),
            Surface::Plane(_) => {}
            _ => return None,
        }
    }
    if cylinders.len() != 2 {
        return None;
    }
    cylinders.sort_by(|left, right| right.1.radius.total_cmp(&left.1.radius));
    let (outer_face, outer) = cylinders[0];
    let (inner_face, inner) = cylinders[1];
    let axis = Vec3::from(outer.base.normal()?).normalize()?;
    let inner_axis = Vec3::from(inner.base.normal()?).normalize()?;
    let scale = outer.radius.abs().max(1.0);
    let outer_origin = Vec3::from(outer.base.origin);
    let inner_origin = Vec3::from(inner.base.origin);
    let inner_lateral = inner_origin - axis * (inner_origin - outer_origin).dot(axis);
    if !outer.radius.is_finite()
        || !inner.radius.is_finite()
        || inner.radius <= 0.0
        || inner.radius >= outer.radius
        || inner_axis.dot(axis).abs() < 1.0 - 1e-8
        || inner_lateral.distance(outer_origin) > scale * 1e-8
    {
        return None;
    }
    let patch = super::thicken::rectangular_patch(body, outer_face, &Surface::Cylinder(outer))?;
    let inner_patch =
        super::thicken::rectangular_patch(body, inner_face, &Surface::Cylinder(inner))?;
    let inner_bottom = inner_origin + inner_axis * inner_patch.v_start;
    let inner_top = inner_bottom + inner_axis * inner_patch.v_sweep;
    let outer_bottom = patch.v_start;
    let outer_top = patch.v_start + patch.v_sweep;
    let z0 = (inner_bottom - outer_origin).dot(axis);
    let z1 = (inner_top - outer_origin).dot(axis);
    if (z0.min(z1) - outer_bottom).abs() > scale * 1e-8
        || (z0.max(z1) - outer_top).abs() > scale * 1e-8
        || (inner_patch.u_sweep - patch.u_sweep).abs() > 1e-8
        || body.edges.iter().any(|(_, edge)| edge.coedges.len() != 2)
    {
        return None;
    }
    let outer_mid = Vec3::from(outer.base.vector_at([
        (patch.u_start + patch.u_sweep * 0.5).cos(),
        (patch.u_start + patch.u_sweep * 0.5).sin(),
    ]))
    .normalize()?;
    let inner_mid = Vec3::from(inner.base.vector_at([
        (inner_patch.u_start + inner_patch.u_sweep * 0.5).cos(),
        (inner_patch.u_start + inner_patch.u_sweep * 0.5).sin(),
    ]))
    .normalize()?;
    if patch.u_sweep < 2.0 * PI - 1e-8 && outer_mid.distance(inner_mid) > 1e-8 {
        return None;
    }
    let angle = patch.u_sweep;
    let height = patch.v_sweep;
    if !angle.is_finite()
        || !height.is_finite()
        || angle <= 0.0
        || angle > 2.0 * PI + 1e-8
        || height <= 0.0
    {
        return None;
    }

    let radial_square = outer.radius.powi(2) - inner.radius.powi(2);
    let radial_cube = outer.radius.powi(3) - inner.radius.powi(3);
    let radial_fourth = outer.radius.powi(4) - inner.radius.powi(4);
    let area = 0.5 * radial_square * angle;
    let half = angle * 0.5;
    let centroid_radius = if (angle - 2.0 * PI).abs() <= 1e-8 {
        0.0
    } else {
        4.0 * half.sin() * radial_cube / (3.0 * angle * radial_square)
    };
    let volume = area * height;
    let middle = patch.u_start + half;
    let radial = Vec3::from(outer.base.vector_at([middle.cos(), middle.sin()])).normalize()?;
    let tangent = axis.cross(radial).normalize()?;
    let centre_on_axis = outer_origin + axis * (patch.v_start + height * 0.5);
    let centroid = (centre_on_axis + radial * centroid_radius).to_array();

    let factor = radial_fourth * 0.25;
    let radial_second = factor * (angle * 0.5 + angle.sin() * 0.5);
    let tangent_second = factor * (angle * 0.5 - angle.sin() * 0.5);
    let height_second = area * height.powi(3) / 12.0;
    let radial_moment = height * tangent_second + height_second;
    let tangent_moment = height * (radial_second - area * centroid_radius.powi(2)) + height_second;
    let axial_moment = height * (radial_second + tangent_second - area * centroid_radius.powi(2));
    assemble(
        volume,
        centroid,
        [radial_moment, tangent_moment, axial_moment],
        [radial.to_array(), tangent.to_array(), axis.to_array()],
    )
}

fn sphere_properties(body: &Body) -> Option<MassProperties> {
    let mut spheres = Vec::new();
    for face_key in body.face_keys() {
        let face = body.faces.get(face_key)?;
        let Surface::Sphere(sphere) = body.surfaces.get(face.surface)? else {
            return None;
        };
        spheres.push(*sphere);
    }
    if !(1..=2).contains(&spheres.len()) {
        return None;
    }
    spheres.sort_by(|left, right| right.radius.total_cmp(&left.radius));
    let center = Vec3::from(spheres[0].frame.origin);
    let scale = spheres[0].radius.abs().max(1.0);
    if spheres.iter().any(|sphere| {
        !sphere.radius.is_finite()
            || sphere.radius <= 0.0
            || center.distance(Vec3::from(sphere.frame.origin)) > scale * 1e-8
    }) {
        return None;
    }
    let outer = spheres[0].radius;
    let inner = spheres.get(1).map_or(0.0, |sphere| sphere.radius);
    if inner >= outer {
        return None;
    }
    let volume = 4.0 * PI * (outer.powi(3) - inner.powi(3)) / 3.0;
    let principal = 8.0 * PI * (outer.powi(5) - inner.powi(5)) / 15.0;
    assemble(
        volume,
        center.to_array(),
        [principal; 3],
        [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
    )
}

fn cylinder_properties(body: &Body) -> Option<MassProperties> {
    let mut cylinders = Vec::new();
    let mut planes = Vec::new();
    for face_key in body.face_keys() {
        let face = body.faces.get(face_key)?;
        match body.surfaces.get(face.surface)? {
            Surface::Cylinder(cylinder) => cylinders.push(*cylinder),
            Surface::Plane(plane) => planes.push(*plane),
            _ => return None,
        }
    }
    if cylinders.is_empty() || planes.is_empty() {
        return None;
    }
    cylinders.sort_by(|left, right| right.radius.total_cmp(&left.radius));
    let outer = cylinders[0];
    let axis = Vec3::from(outer.base.normal()?).normalize()?;
    let x = Vec3::from(outer.base.x_axis).normalize()?;
    let x = (x - axis * x.dot(axis)).normalize()?;
    let y = axis.cross(x).normalize()?;
    let reference = Vec3::from(outer.base.origin);
    let reference_lateral = reference - axis * reference.dot(axis);
    let scale = outer.radius.abs().max(1.0);
    if cylinders.iter().any(|cylinder| {
        if !cylinder.radius.is_finite() || cylinder.radius <= 0.0 {
            return true;
        }
        let Some(candidate_normal) = cylinder.base.normal() else {
            return true;
        };
        let Some(candidate_axis) = Vec3::from(candidate_normal).normalize() else {
            return true;
        };
        let origin = Vec3::from(cylinder.base.origin);
        let lateral = origin - axis * origin.dot(axis);
        candidate_axis.dot(axis).abs() < 1.0 - 1e-8
            || lateral.distance(reference_lateral) > scale * 1e-8
    }) {
        return None;
    }
    cylinders.dedup_by(|left, right| (left.radius - right.radius).abs() <= scale * 1e-8);
    if !(1..=2).contains(&cylinders.len()) {
        return None;
    }
    let mut positions = planes
        .iter()
        .map(|plane| {
            let normal = Vec3::from(plane.normal()?);
            (normal.dot(axis).abs() >= 1.0 - 1e-8)
                .then(|| (Vec3::from(plane.origin) - reference).dot(axis))
        })
        .collect::<Option<Vec<_>>>()?;
    positions.sort_by(f64::total_cmp);
    let tolerance = positions
        .iter()
        .map(|value| value.abs())
        .fold(scale, f64::max)
        * 1e-8;
    positions.dedup_by(|left, right| (*left - *right).abs() <= tolerance);
    if positions.len() != cylinders.len() * 2 {
        return None;
    }

    let outer_min = positions[0];
    let outer_max = *positions.last()?;
    let outer_height = outer_max - outer_min;
    if outer_height <= 0.0 {
        return None;
    }
    let outer_volume = PI * outer.radius.powi(2) * outer_height;
    let outer_center = (outer_min + outer_max) * 0.5;

    let (inner_radius, inner_height, inner_volume, inner_center) = if cylinders.len() == 2 {
        let inner = cylinders[1];
        if inner.radius >= outer.radius {
            return None;
        }
        let inner_min = positions[1];
        let inner_max = positions[2];
        let height = inner_max - inner_min;
        if height <= 0.0 {
            return None;
        }
        (
            inner.radius,
            height,
            PI * inner.radius.powi(2) * height,
            (inner_min + inner_max) * 0.5,
        )
    } else {
        (0.0, 0.0, 0.0, outer_center)
    };
    let volume = outer_volume - inner_volume;
    if !volume.is_finite() || volume <= 0.0 {
        return None;
    }
    let center_at = (outer_volume * outer_center - inner_volume * inner_center) / volume;
    let centroid = (reference + axis * center_at).to_array();
    let axial = 0.5 * (outer_volume * outer.radius.powi(2) - inner_volume * inner_radius.powi(2));
    let transverse = outer_volume * (3.0 * outer.radius.powi(2) + outer_height.powi(2)) / 12.0
        + outer_volume * (outer_center - center_at).powi(2)
        - inner_volume * (3.0 * inner_radius.powi(2) + inner_height.powi(2)) / 12.0
        - inner_volume * (inner_center - center_at).powi(2);
    assemble(
        volume,
        centroid,
        [transverse, transverse, axial],
        [x.to_array(), y.to_array(), axis.to_array()],
    )
}

fn assemble(
    volume: f64,
    centroid: [f64; 3],
    principal_moments: [f64; 3],
    axes: [[f64; 3]; 3],
) -> Option<MassProperties> {
    if !volume.is_finite()
        || volume <= 0.0
        || centroid
            .iter()
            .chain(principal_moments.iter())
            .any(|value| !value.is_finite())
    {
        return None;
    }
    let mut central = [[0.0; 3]; 3];
    for principal in 0..3 {
        for row in 0..3 {
            for column in 0..3 {
                central[row][column] +=
                    principal_moments[principal] * axes[principal][row] * axes[principal][column];
            }
        }
    }
    let c = Vec3::from(centroid);
    let c2 = c.dot(c);
    let mut origin = central;
    for row in 0..3 {
        for column in 0..3 {
            origin[row][column] +=
                volume * (if row == column { c2 } else { 0.0 } - centroid[row] * centroid[column]);
        }
    }
    let moment_of_inertia = [origin[0][0], origin[1][1], origin[2][2]];
    let product_of_inertia = [origin[0][1], origin[1][2], origin[2][0]];
    let radii_of_gyration = moment_of_inertia.map(|moment| (moment.max(0.0) / volume).sqrt());
    Some(MassProperties {
        volume,
        centroid,
        moment_of_inertia,
        principal_directions: [
            axes[0][0], axes[0][1], axes[0][2], axes[1][0], axes[1][1], axes[1][2], axes[2][0],
            axes[2][1], axes[2][2],
        ],
        principal_moments,
        product_of_inertia,
        radii_of_gyration,
        accuracy: MassAccuracy::Exact,
    })
}

/// The surface area of a body, integrated over each face's trimmed domain.
///
/// On a plane, cylinder, cone, sphere or torus the area element `J` depends
/// only on `v` (or is constant), so with `K` an antiderivative of `J` in `v`
/// Green's theorem turns a face's area into `-∮ K(v) du` over its UV boundary.
/// Each boundary piece is integrated in its own parameter; a loop's pieces sum
/// to the area it encloses, signed by its orientation, so the face's area is
/// the outer loop's less its holes'. Every piece is integrated by adaptive
/// five-point Gauss–Legendre to a relative 1e-12, the rule the kernel's arc
/// length and enclosed-area measures already use, so the result is exact to
/// that tolerance and is never read from a display mesh. The bound is a
/// relative 1e-12 of each piece's own magnitude, so the total's error is at
/// most the sum of those bounds.
///
/// `Err` names what this route cannot integrate exactly, so the caller keeps
/// its display-mesh area and says why: a NURBS surface, a trim that is a
/// sampled polyline, a surface whose frame is not orthonormal, or a trim past
/// the range where the element holds.
pub fn surface_area(body: &Body) -> Result<f64, &'static str> {
    let tolerance = super::bounds::operation_tolerance(&[body]);
    let mut total = 0.0;
    for face_key in body.face_keys() {
        total += face_area(body, face_key, tolerance)?;
    }
    Ok(total)
}

fn face_area(body: &Body, face_key: FaceKey, tolerance: f64) -> Result<f64, &'static str> {
    let face = body.faces.get(face_key).ok_or("a face with no record")?;
    let surface = body
        .surfaces
        .get(face.surface)
        .ok_or("a face with no surface")?;
    let (element, valid) = area_element(surface)?;
    let pieces = super::pcurve::face_boundary_parts(body, face_key, tolerance)
        .ok_or("a trim with no UV image")?;
    let mut loops = Vec::with_capacity(face.loops.len());
    for ring_key in &face.loops {
        let ring = body.loops.get(*ring_key).ok_or("a loop with no record")?;
        let mut ring_pieces = Vec::with_capacity(ring.coedges.len());
        for coedge in &ring.coedges {
            let (_, piece) = pieces
                .iter()
                .find(|(key, _)| key == coedge)
                .ok_or("a coedge with no UV piece")?;
            ring_pieces.push(piece);
        }
        let mut sum = 0.0;
        for (index, piece) in ring_pieces.iter().enumerate() {
            sum += piece_integral(piece, element.as_ref(), valid)?;
            let next = ring_pieces[(index + 1) % ring_pieces.len()];
            sum += pole_closure(piece, next, element.as_ref(), valid)?;
        }
        loops.push(sum.abs());
    }
    let (outer, holes) = loops.split_first().ok_or("a face with no boundary")?;
    let area = outer - holes.iter().sum::<f64>();
    if !area.is_finite() {
        return Err("a face whose area is not finite");
    }
    Ok(area)
}

/// A surface's area element as `K`, an antiderivative in `v` of the factor
/// multiplying `du dv`, with the `v` range over which that factor holds.
fn area_element(surface: &Surface) -> Result<(Box<dyn Fn(f64) -> f64>, (f64, f64)), &'static str> {
    const ORTHONORMAL: &str = "a surface whose frame is not orthonormal";
    let all = (f64::NEG_INFINITY, f64::INFINITY);
    match surface {
        Surface::Plane(plane) => {
            let scale = Vec3::from(plane.x_axis)
                .cross(Vec3::from(plane.y_axis))
                .length();
            if !(scale.is_finite() && scale > 0.0) {
                return Err("a plane with no area");
            }
            Ok((Box::new(move |v| scale * v), all))
        }
        Surface::Cylinder(cylinder) => {
            let r = cylinder.radius;
            if !(r.is_finite() && r > 0.0 && cylinder.base.is_orthonormal()) {
                return Err(ORTHONORMAL);
            }
            Ok((Box::new(move |v| r * v), all))
        }
        Surface::Cone(cone) => {
            let (r, t) = (cone.radius, cone.half_angle.tan());
            if !(r.is_finite() && r > 0.0 && t.is_finite() && cone.base.is_orthonormal()) {
                return Err(ORTHONORMAL);
            }
            // The radius at `v` is `r - v t`, and the element is that radius
            // times the slant factor; it holds where the radius is positive.
            let slant = (1.0 + t * t).sqrt();
            let range = if t > 0.0 {
                (f64::NEG_INFINITY, r / t)
            } else if t < 0.0 {
                (r / t, f64::INFINITY)
            } else {
                all
            };
            Ok((Box::new(move |v| slant * (r * v - 0.5 * t * v * v)), range))
        }
        Surface::Sphere(sphere) => {
            let radius = sphere.radius;
            if !(radius.is_finite() && radius > 0.0 && sphere.frame.is_orthonormal()) {
                return Err(ORTHONORMAL);
            }
            let square = radius * radius;
            // The element is `R² cos v`, which is nonnegative between the poles.
            Ok((Box::new(move |v| square * v.sin()), (-FRAC_PI_2, FRAC_PI_2)))
        }
        Surface::Torus(torus) => {
            let (major, minor) = (torus.major_radius, torus.minor_radius);
            if !(minor > 0.0 && major > minor && major.is_finite()) || !torus.frame.is_orthonormal()
            {
                return Err("a torus that is not a ring, or whose frame is not orthonormal");
            }
            // The element is `minor (major + minor cos v)`, positive for a ring.
            Ok((
                Box::new(move |v| minor * (major * v + minor * v.sin())),
                all,
            ))
        }
        Surface::Nurbs(_) => Err("NURBS surface"),
    }
}

/// `∫ -K(v) du` along one boundary piece, in the piece's own parameter.
fn piece_integral(
    piece: &Curve,
    element: &dyn Fn(f64) -> f64,
    valid: (f64, f64),
) -> Result<f64, &'static str> {
    match piece {
        Curve::Line(_) | Curve::Circle(_) | Curve::Arc(_) | Curve::Ellipse(_) | Curve::Nurbs(_) => {
        }
        _ => return Err("a trim that is a sampled polyline, a ray or an unbounded line"),
    }
    let slack = |bound: f64| 1e-9 * (1.0 + bound.abs());
    for step in 0..=16 {
        let v = piece.point_at(step as f64 / 16.0)[1];
        if !(v >= valid.0 - slack(valid.0) && v <= valid.1 + slack(valid.1)) {
            return Err("a trim past the range where the surface's area element holds");
        }
    }
    let integrand = |t: f64| -element(piece.point_at(t)[1]) * piece.tangent_at(t)[0];
    let scale = (0..=8)
        .map(|step| integrand(step as f64 / 8.0).abs())
        .fold(0.0, f64::max);
    adaptive(&integrand, 0.0, 1.0, scale * 1e-13, 12)
        .filter(|value| value.is_finite())
        .ok_or("a trim the quadrature does not resolve")
}

/// The segment a loop leaves out where one piece ends and the next begins at a
/// point with no length of its own in space: the apex of a cone, a sphere's
/// pole. Both pieces meet there, but at different `u` in parameter space, and
/// the missing segment runs along the constant `v` between them, contributing
/// `-K(v) du` like any other piece. Pieces that meet in space and parameter
/// space contribute nothing here; pieces that part in `v` are refused.
fn pole_closure(
    end: &Curve,
    start: &Curve,
    element: &dyn Fn(f64) -> f64,
    valid: (f64, f64),
) -> Result<f64, &'static str> {
    let (from, to) = (end.point_at(1.0), start.point_at(0.0));
    let (du, dv) = (to[0] - from[0], to[1] - from[1]);
    let meets = |gap: f64, at: f64| gap.abs() <= 1e-9 * (1.0 + at.abs());
    if meets(dv, from[1]) {
        if meets(du, from[0]) {
            return Ok(0.0);
        }
        if !(from[1] >= valid.0 - 1e-9 * (1.0 + valid.0.abs())
            && from[1] <= valid.1 + 1e-9 * (1.0 + valid.1.abs()))
        {
            return Err("a pole past the range where the surface's area element holds");
        }
        return Ok(-element(from[1]) * du);
    }
    Err("a loop whose pieces do not meet in its parameter space")
}

/// Adaptive five-point Gauss–Legendre on `[a, b]`. A panel is accepted when
/// its two halves agree with it to 1e-12 relative, or within `floor` per unit
/// of length; otherwise it is halved. `None` when the depth runs out first.
fn adaptive(f: &dyn Fn(f64) -> f64, a: f64, b: f64, floor: f64, depth: u32) -> Option<f64> {
    let whole = gauss5(f, a, b);
    let middle = 0.5 * (a + b);
    let split = gauss5(f, a, middle) + gauss5(f, middle, b);
    if (split - whole).abs() <= 1e-12 * split.abs() + floor * (b - a) {
        return Some(split);
    }
    if depth == 0 {
        return None;
    }
    Some(adaptive(f, a, middle, floor, depth - 1)? + adaptive(f, middle, b, floor, depth - 1)?)
}

fn gauss5(f: &dyn Fn(f64) -> f64, a: f64, b: f64) -> f64 {
    const NODES: [(f64, f64); 5] = [
        (0.0, 0.568_888_888_888_889),
        (-0.538_469_310_105_683, 0.478_628_670_499_366),
        (0.538_469_310_105_683, 0.478_628_670_499_366),
        (-0.906_179_845_938_664, 0.236_926_885_056_189),
        (0.906_179_845_938_664, 0.236_926_885_056_189),
    ];
    let (centre, half) = (0.5 * (a + b), 0.5 * (b - a));
    half * NODES
        .iter()
        .map(|(x, w)| w * f(centre + half * x))
        .sum::<f64>()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::brep::make;

    #[test]
    fn a_translated_sphere_has_exact_mass_properties() {
        let body = make::sphere([2.0, -3.0, 5.0], 2.0).unwrap();
        let properties = analytic_mass_properties(&body).unwrap();

        assert!((properties.volume - 32.0 * PI / 3.0).abs() < 1e-10);
        assert_eq!(properties.centroid, [2.0, -3.0, 5.0]);
        let central = 2.0 * properties.volume * 4.0 / 5.0;
        assert!(properties
            .principal_moments
            .iter()
            .all(|moment| (*moment - central).abs() < 1e-10));
    }

    #[test]
    fn a_cylinder_has_exact_volume_centroid_and_principal_moments() {
        let body = make::cylinder([1.0, 2.0, 3.0], 2.0, 6.0).unwrap();
        let properties = analytic_mass_properties(&body).unwrap();

        let volume = 24.0 * PI;
        assert!((properties.volume - volume).abs() < 1e-10);
        assert_eq!(properties.centroid, [1.0, 2.0, 6.0]);
        assert!((properties.principal_moments[0] - 4.0 * volume).abs() < 1e-10);
        assert!((properties.principal_moments[1] - 4.0 * volume).abs() < 1e-10);
        assert!((properties.principal_moments[2] - 2.0 * volume).abs() < 1e-10);
    }

    #[test]
    fn translating_properties_matches_translating_the_body() {
        let properties = analytic_mass_properties(&make::sphere([2.0, -3.0, 5.0], 2.0).unwrap())
            .unwrap()
            .translated([7.0, 11.0, -13.0]);
        let expected =
            analytic_mass_properties(&make::sphere([9.0, 8.0, -8.0], 2.0).unwrap()).unwrap();

        assert_eq!(properties.centroid, expected.centroid);
        for (actual, expected) in properties
            .moment_of_inertia
            .into_iter()
            .chain(properties.product_of_inertia)
            .zip(
                expected
                    .moment_of_inertia
                    .into_iter()
                    .chain(expected.product_of_inertia),
            )
        {
            assert!((actual - expected).abs() < 1e-9);
        }
    }

    #[test]
    fn a_torus_matches_its_closed_form_exactly_at_any_size() {
        for scale in [1.0, 1e-4, 1e4] {
            let (major, minor) = (5.0 * scale, scale);
            let body = make::torus([1.0 * scale, 0.0, 0.0], major, minor).unwrap();
            let properties = body_mass_properties(&body).unwrap();
            assert_eq!(properties.accuracy, MassAccuracy::Exact);
            let volume = 2.0 * PI * PI * major * minor * minor;
            assert!((properties.volume - volume).abs() < 1e-12 * volume, "scale {scale}");
            assert!((properties.centroid[0] - scale).abs() < 1e-12 * major, "{:?}", properties.centroid);
            let about_axis = volume * (major * major + 0.75 * minor * minor);
            let across = volume * (0.5 * major * major + 0.625 * minor * minor);
            let mut moments = properties.principal_moments;
            moments.sort_by(f64::total_cmp);
            assert!((moments[0] - across).abs() < 1e-12 * across);
            assert!((moments[2] - about_axis).abs() < 1e-12 * about_axis);
        }
    }

    #[test]
    fn a_cone_is_integrated_to_its_closed_form() {
        let body = make::cone([0.0; 3], 2.0, 6.0).unwrap();
        let properties = body_mass_properties(&body).unwrap();
        assert!(matches!(properties.accuracy, MassAccuracy::Integrated { .. }));
        let volume = PI * 4.0 * 6.0 / 3.0;
        // Facets at 2.5 degrees: the error is well under a tenth of a percent.
        assert!((properties.volume - volume).abs() < 1e-3 * volume, "{}", properties.volume);
        // The centroid of a solid cone sits a quarter of its height above the base.
        assert!((properties.centroid[2] - 1.5).abs() < 1e-3 * 6.0, "{:?}", properties.centroid);
    }

    #[test]
    fn a_closed_form_solid_reports_exact_accuracy() {
        let properties = body_mass_properties(&make::cylinder([0.0; 3], 2.0, 6.0).unwrap()).unwrap();
        assert_eq!(properties.accuracy, MassAccuracy::Exact);
    }

    /// Relative agreement to 1e-9, the tolerance the measure answers are held to.
    fn assert_area(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= 1e-9 * expected.abs(),
            "area {actual} is not {expected}"
        );
    }

    #[test]
    fn a_cylinder_area_is_its_two_caps_and_its_wall() {
        let body = make::cylinder([0.0; 3], 2.0, 5.0).unwrap();
        assert_area(surface_area(&body).unwrap(), 2.0 * PI * 2.0 * (2.0 + 5.0));
    }

    #[test]
    fn a_sphere_area_is_four_pi_r_squared() {
        let body = make::sphere([1.0, -2.0, 3.0], 3.0).unwrap();
        assert_area(surface_area(&body).unwrap(), 4.0 * PI * 9.0);
    }

    #[test]
    fn a_box_with_a_through_hole_has_the_trimmed_area_of_its_faces() {
        let block = make::cuboid([0.0; 3], [10.0; 3]).unwrap();
        let hole = make::cylinder([5.0, 5.0, -1.0], 2.0, 12.0).unwrap();
        let tolerance = crate::brep::operation_tolerance(&[&block, &hole]);
        let body = crate::brep::combine(block, hole, crate::brep::Operation::Difference, tolerance)
            .unwrap();
        // Six faces less the two holes' discs, plus the hole's wall.
        assert_area(
            surface_area(&body).unwrap(),
            600.0 - 2.0 * PI * 4.0 + 2.0 * PI * 2.0 * 10.0,
        );
    }

    #[test]
    fn a_cone_area_is_its_slant_wall_and_its_base() {
        let body = make::cone([0.0; 3], 2.0, 6.0).unwrap();
        let slant = (2.0_f64.powi(2) + 6.0_f64.powi(2)).sqrt();
        assert_area(surface_area(&body).unwrap(), PI * 2.0 * slant + PI * 4.0);
    }

    #[test]
    fn a_torus_area_is_four_pi_squared_major_minor() {
        let body = make::torus([0.0; 3], 5.0, 1.0).unwrap();
        assert_area(surface_area(&body).unwrap(), 4.0 * PI * PI * 5.0);
    }

    /// A NURBS wall has no closed-form area element, so the route refuses it by
    /// name and the caller keeps the display-mesh area with that reason.
    #[test]
    fn a_nurbs_wall_is_refused_by_name() {
        use crate::geom2d::{Curve, NurbsCurve};
        use crate::space::{Parameterization, Plane};
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .unwrap();
        let sheet =
            crate::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0])
                .unwrap();
        let reason = surface_area(&sheet).unwrap_err();
        assert!(reason.contains("NURBS"), "{reason}");
    }
}
