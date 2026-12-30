// Shared B-spline utilities for modify commands (TRIM, BREAK, OFFSET, LENGTHEN).
//
// The evaluation lives in opencadkernel; this file converts a drawing's SPLINE
// entity to and from it and keeps the knot-domain call shapes the commands
// were written against.
//
// Weights are carried through now. The previous path evaluated splines with a
// non-rational B-spline and cleared the weights on every split, which turns a
// piece of a NURBS circle into a piece of a parabola — a change that looks
// fine until it is measured.

use codec::entities::Spline;
use codec::types::Vector3;
use codec::Handle;
use kernel::geom2d::{NurbsCurve, Parameterization};
use kernel::space::{Plane, Vec3};

/// The drawing plane a spline sits on.
///
/// Read from whichever point list the spline actually stores: a fit-point
/// spline carries no control points, and defaulting its elevation to zero
/// would drop every such spline to the ground plane on the first edit.
fn elevation(spl: &Spline) -> f64 {
    spl.control_points
        .first()
        .or_else(|| spl.fit_points.first())
        .map(|v| v.z)
        .unwrap_or(0.0)
}

// ── Conversion ─────────────────────────────────────────────────────────────

/// Convert an opencadcodec `Spline` to a kernel `NurbsCurve`, weights included.
///
/// A SPLINE is stored one of two ways and both turn up: a control polygon the
/// curve approaches, or fit points it must pass through with optional end
/// tangents. Control points win when they describe a curve; otherwise the fit
/// points are interpolated into one, so a fit-point spline is as editable as
/// any other instead of failing every command that touches it.
///
/// `None` only when neither form has enough points to describe a curve.
///
/// Reads the stored points as XY directly, which is right for the splines the
/// editing commands work on — they run in the world frame. A spline on an
/// extruded plane needs [`spline_to_nurbs_on`] instead.
pub fn spline_to_nurbs(spl: &Spline) -> Option<NurbsCurve> {
    spline_to_nurbs_with(spl, |p| [p.x, p.y], |v| [v.x, v.y])
}

/// [`spline_to_nurbs`] with the points expressed in `plane`'s coordinates.
///
/// The two differ only for a spline whose extrusion normal is not +Z. Where
/// it is, the projection reduces to reading X and Y, so this is the same
/// conversion with the frame made explicit.
///
/// `None` additionally when the plane is degenerate, since there is then no
/// coordinate to express the points in.
pub fn spline_to_nurbs_on(spl: &Spline, plane: &Plane) -> Option<NurbsCurve> {
    let point = |p: &Vector3| plane.project([p.x, p.y, p.z]).unwrap_or([p.x, p.y]);
    let vector = |v: &Vector3| plane.project_vector([v.x, v.y, v.z]).unwrap_or([v.x, v.y]);
    plane.normal()?;
    spline_to_nurbs_with(spl, point, vector)
}

fn spline_to_nurbs_with(
    spl: &Spline,
    point: impl Fn(&Vector3) -> [f64; 2],
    vector: impl Fn(&Vector3) -> [f64; 2],
) -> Option<NurbsCurve> {
    let degree = (spl.degree.max(1)) as usize;
    let control_points: Vec<[f64; 2]> = spl.control_points.iter().map(&point).collect();
    // A stored curve is used as it is stored or not at all. A knot vector of the
    // wrong length or weights that are not positive are refused rather than
    // replaced: a replacement would draw a different curve from the one the
    // drawing holds, without saying so.
    let weights = if spl.weights.is_empty() {
        vec![1.0; control_points.len()]
    } else {
        spl.weights.clone()
    };

    if let Some(curve) =
        NurbsCurve::new_strict(degree, control_points, spl.knots.clone(), weights)
    {
        return Some(curve);
    }

    // No usable control polygon, so this is a fit-point spline.
    let mut fit: Vec<[f64; 2]> = spl.fit_points.iter().map(&point).collect();
    let parameterization = match spl.knot_parameterization {
        2 => Parameterization::Uniform,
        1 => Parameterization::Centripetal,
        _ => Parameterization::Chord,
    };
    if spl.flags.periodic {
        return NurbsCurve::interpolate_periodic(&fit, parameterization);
    }
    if spl.flags.closed {
        // The interpolation is a clamped solve and does not model a wrap, so
        // a closed spline came back as an open curve that never returned to
        // its start — and a TRIM against it then cut nothing along the seam.
        // Repeating the first point closes it. The seam is C¹ rather than the
        // C² the rest of the curve has, which is the honest limit of a
        // clamped solve; the alternative was a curve with a gap in it.
        if let (Some(&first), Some(&last)) = (fit.first(), fit.last()) {
            if first != last {
                fit.push(first);
            }
        }
    }
    let tangent = |v: &Vector3| {
        let flat = vector(v);
        (flat[0] * flat[0] + flat[1] * flat[1] > 1e-18).then_some(flat)
    };
    let start_tangent = tangent(&spl.begin_tangent);
    let end_tangent = tangent(&spl.end_tangent);
    NurbsCurve::interpolate(
        &fit,
        start_tangent,
        end_tangent,
        parameterization,
    )
}

/// Rebuild an opencadcodec `Spline` from a kernel curve.
///
/// The `template` supplies entity common data and the Z elevation; splines
/// here are planar, so the kernel's 2D points are lifted back onto it.
pub fn nurbs_to_spline(curve: &NurbsCurve, template: &Spline) -> Spline {
    let z = elevation(template);
    let mut spl = template.clone();
    spl.common.handle = Handle::NULL;
    spl.degree = curve.degree() as i32;
    spl.knots = curve.knots().to_vec();
    spl.control_points = curve
        .control_points()
        .iter()
        .map(|p| Vector3::new(p[0], p[1], z))
        .collect();
    spl.weights = if curve.is_rational() {
        curve.weights().to_vec()
    } else {
        Vec::new()
    };
    // Fit points and their tangents describe the original interpolation, which
    // a piece of it no longer satisfies. What comes back is a control-point
    // spline.
    spl.fit_points.clear();
    spl.begin_tangent = Vector3::new(0.0, 0.0, 0.0);
    spl.end_tangent = Vector3::new(0.0, 0.0, 0.0);
    spl
}

// ── Domain and splitting ───────────────────────────────────────────────────

/// The knot values the spline is defined over, `(start, end)`.
pub fn spline_range(spl: &Spline) -> Option<(f64, f64)> {
    Some(spline_to_nurbs(spl)?.domain())
}

/// Split a spline at knot value `t`, returning `(left, right)`.
///
/// Both halves are exact — the kernel raises the cut to full knot
/// multiplicity rather than refitting — and a rational spline stays rational.
/// `None` when the cut falls at or outside an end.
pub fn spline_cut(spl: &Spline, t: f64) -> Option<(Spline, Spline)> {
    let curve = spline_to_nurbs(spl)?;
    let (start, end) = curve.domain();
    if (end - start).abs() < 1e-12 {
        return None;
    }
    let normalised = (t - start) / (end - start);
    let (left, right) = curve.split_at(normalised)?;
    Some((
        nurbs_to_spline(&left, spl),
        nurbs_to_spline(&right, spl),
    ))
}

// ── The spline's own plane ─────────────────────────────────────────────────

/// The plane a spline's points lie on.
///
/// The stored normal is used when it describes every point; a spline stored
/// with a wrong or default normal gets its plane from its points instead, since
/// other programs write the normal carelessly. `None` when no plane contains
/// every point and every fit tangent, or when there are no finite points.
pub fn spline_plane(spl: &Spline) -> Option<Plane> {
    let points: Vec<[f64; 3]> = spl
        .control_points
        .iter()
        .chain(spl.fit_points.iter())
        .map(|p| [p.x, p.y, p.z])
        .collect();
    let first = *points.first()?;
    if !points.iter().flatten().all(|value| value.is_finite()) {
        return None;
    }
    let tolerance = kernel::space::coplanarity_tolerance(&points);
    let origin = Vec3::from(first);
    let fits = |normal: Vec3| {
        points
            .iter()
            .all(|p| ((Vec3::from(*p) - origin).dot(normal)).abs() <= tolerance)
    };
    let stored = Vec3::new(spl.normal.x, spl.normal.y, spl.normal.z).normalize();
    let normal = match stored.filter(|normal| fits(*normal)) {
        Some(normal) => normal,
        None => planar_normal(&points)?,
    };
    for tangent in [spl.begin_tangent, spl.end_tangent] {
        let tangent = Vec3::new(tangent.x, tangent.y, tangent.z);
        if tangent.length_squared() > 1e-18
            && tangent.dot(normal).abs() > 1e-9 * tangent.length().max(1.0)
        {
            return None;
        }
    }
    let plane = crate::entities::curve::ocs_plane(
        codec::types::Vector3::new(normal.x, normal.y, normal.z),
        origin.dot(normal),
    );
    points
        .iter()
        .all(|p| plane.contains(*p, tolerance))
        .then_some(plane)
}

/// A normal of the plane through `points`, taken from their extent. A set of
/// collinear points lies in every plane through its line, so the upright one
/// is taken.
fn planar_normal(points: &[[f64; 3]]) -> Option<Vec3> {
    let origin = Vec3::from(*points.first()?);
    let offsets: Vec<Vec3> = points.iter().map(|p| Vec3::from(*p) - origin).collect();
    let far = offsets
        .iter()
        .copied()
        .max_by(|a, b| a.length().total_cmp(&b.length()))?;
    if far.length() <= 0.0 {
        return None;
    }
    let (cross, offset) = offsets
        .iter()
        .map(|offset| (far.cross(*offset), *offset))
        .max_by(|a, b| a.0.length().total_cmp(&b.0.length()))?;
    if cross.length() <= 1e-12 * far.length() * offset.length().max(1e-300) {
        return Some(far.cross(Vec3::Z).normalize().unwrap_or(Vec3::Y));
    }
    cross.normalize()
}

/// A spline's plane and its curve in that plane's coordinates.
///
/// Mapping the spline's points into the plane is affine, so the curve here is
/// exactly the spline, not a projection of it onto XY. Cutting it and lifting the
/// pieces back with [`Plane::point_at`] keeps the true shape, Z included, for a
/// spline on any plane.
pub struct SplineFrame {
    pub plane: Plane,
    pub curve: NurbsCurve,
}

impl SplineFrame {
    /// The frame of `spl`, `None` when the spline is not planar.
    pub fn of(spl: &Spline) -> Option<Self> {
        let plane = spline_plane(spl)?;
        let curve = spline_to_nurbs_on(spl, &plane)?;
        Some(Self { plane, curve })
    }

    /// The knot values the spline is defined over.
    pub fn domain(&self) -> (f64, f64) {
        self.curve.domain()
    }

    /// The knot parameter of the point on the spline nearest `point`.
    pub fn nearest_t(&self, point: [f64; 3]) -> Option<f64> {
        let [x, y] = self.plane.project(point)?;
        let (t0, t1) = self.curve.domain();
        Some(t0 + self.curve.parameter_at([x, y]) * (t1 - t0))
    }

    /// Split at knot value `t`, returning `(left, right)` as splines on the
    /// same plane. Both halves are exact; `None` when the cut is at an end.
    pub fn cut(&self, template: &Spline, t: f64) -> Option<(Spline, Spline)> {
        let (start, end) = self.curve.domain();
        if (end - start).abs() < 1e-12 {
            return None;
        }
        let (left, right) = self.curve.split_at((t - start) / (end - start))?;
        Some((self.lift(&left, template), self.lift(&right, template)))
    }

    /// Express a curve in this frame's coordinates as a spline in 3D.
    pub fn lift(&self, curve: &NurbsCurve, template: &Spline) -> Spline {
        let normal = self.plane.normal().unwrap_or([0.0, 0.0, 1.0]);
        let mut spl = template.clone();
        spl.common.handle = Handle::NULL;
        spl.degree = curve.degree() as i32;
        spl.knots = curve.knots().to_vec();
        spl.control_points = curve
            .control_points()
            .iter()
            .map(|p| {
                let q = self.plane.point_at(*p);
                Vector3::new(q[0], q[1], q[2])
            })
            .collect();
        spl.weights = if curve.is_rational() {
            curve.weights().to_vec()
        } else {
            Vec::new()
        };
        spl.normal = Vector3::new(normal[0], normal[1], normal[2]);
        spl.fit_points.clear();
        spl.begin_tangent = Vector3::new(0.0, 0.0, 0.0);
        spl.end_tangent = Vector3::new(0.0, 0.0, 0.0);
        spl
    }
}

/// Whether the spline lies flat on a plane parallel to the drawing plane.
/// Plan-view edits (TRIM, EXTEND) intersect in XY, which is exact only then.
pub fn spline_is_horizontal(spl: &Spline) -> bool {
    spline_plane(spl)
        .and_then(|plane| plane.normal())
        .is_some_and(|normal| normal[2].abs() > 1.0 - 1e-12)
}

// ── Sampling ───────────────────────────────────────────────────────────────

/// Sample the spline's XY projection at `n+1` evenly spaced knot values.
/// Returns `(knot_params, xy_points)`, both of length `n+1`.
pub fn spline_sample_xy(spl: &Spline, n: usize) -> (Vec<f64>, Vec<[f64; 2]>) {
    let Some(curve) = spline_to_nurbs(spl) else {
        return (vec![], vec![]);
    };
    let (t0, t1) = curve.domain();
    let ts: Vec<f64> = (0..=n)
        .map(|i| t0 + (t1 - t0) * (i as f64 / n as f64))
        .collect();
    let pts: Vec<[f64; 2]> = ts.iter().map(|t| curve.point_at_knot(*t)).collect();
    (ts, pts)
}

/// The knot parameter closest to the XY point `(x, y)`.
pub fn spline_nearest_t(spl: &Spline, x: f64, y: f64) -> Option<f64> {
    Some(spline_nearest_t_on(&spline_to_nurbs(spl)?, x, y))
}

/// [`spline_nearest_t`] on a curve the caller has already built from the spline,
/// so one cursor event builds the curve once rather than once per helper.
pub fn spline_nearest_t_on(curve: &NurbsCurve, x: f64, y: f64) -> f64 {
    let (t0, t1) = curve.domain();
    t0 + curve.parameter_at([x, y]) * (t1 - t0)
}

/// Normalise an actual knot parameter into `0..=1` over `[t0, t1]`.
pub fn t_to_rel(t_actual: f64, t0: f64, t1: f64) -> f64 {
    if (t1 - t0).abs() < 1e-12 {
        return 0.0;
    }
    ((t_actual - t0) / (t1 - t0)).clamp(0.0, 1.0)
}

// ── Wire preview ───────────────────────────────────────────────────────────

/// World-space wire points for a Spline.
///
/// Sampled per knot span rather than uniformly, so a curve whose knots bunch
/// up is cut finely where its shape actually changes.
pub fn spline_pts_wire(spl: &Spline) -> Vec<[f64; 3]> {
    let Some(frame) = SplineFrame::of(spl) else {
        // A spline that is not in one plane still has an exact 3D curve; its wire
        // is that curve, so previews of it are never empty.
        return spatial_wire(spl);
    };
    frame
        .curve
        .tessellate(16)
        .iter()
        .map(|p| {
            let q = frame.plane.point_at(*p);
            [q[0], q[1], q[2]]
        })
        .collect()
}

/// The exact 3D curve of a spline, from its control points (or the curve through
/// its fit points), for a spline that is not in one plane.
fn spatial_curve(spl: &Spline) -> Option<kernel::space::NurbsCurve3> {
    if crate::entities::spline::uses_fit_method(spl) {
        return crate::entities::spline::fit_nurbs3(spl);
    }
    let degree = usize::try_from(spl.degree).ok()?;
    let weights = if spl.weights.is_empty() {
        vec![1.0; spl.control_points.len()]
    } else {
        spl.weights.clone()
    };
    kernel::space::NurbsCurve3::new_strict(
        degree,
        spl.control_points.iter().map(|p| [p.x, p.y, p.z]).collect(),
        spl.knots.clone(),
        weights,
    )
    .map(|curve| curve.with_periodicity(spl.flags.periodic))
}

/// Wire points of a spline that is not in one plane: its 3D curve evaluated in
/// f64 and sampled per knot span, as the planar wire is, kept in f64 for the preview.
/// A spline whose stored data is not a curve is shown as its control polygon.
fn spatial_wire(spl: &Spline) -> Vec<[f64; 3]> {
    const PER_SPAN: usize = 16;
    let Some(curve) = spatial_curve(spl) else {
        // The stored data does not describe a curve (a malformed knot vector or
        // weights), so it is shown as its control polygon: visible, and visibly
        // not the curve. A spline is never drawn as a different curve silently.
        return spl
            .control_points
            .iter()
            .map(|p| [p.x, p.y, p.z])
            .collect();
    };
    let (from, to) = curve.domain();
    let mut bounds = vec![from];
    bounds.extend(curve.knots().iter().copied().filter(|k| *k > from && *k < to));
    bounds.push(to);
    bounds.sort_by(f64::total_cmp);
    bounds.dedup();
    let mut points = Vec::new();
    for pair in bounds.windows(2) {
        for step in 0..PER_SPAN {
            let u = pair[0] + (pair[1] - pair[0]) * step as f64 / PER_SPAN as f64;
            points.push(curve.point_at_knot(u));
        }
    }
    points.push(curve.point_at_knot(to));
    points
}

#[cfg(test)]
mod wire_tests {
    use super::*;

    /// A spline whose points do not share one plane has no plane frame; its wire
    /// is still the exact 3D curve, and every point of it lies on that curve.
    #[test]
    fn a_spline_off_every_plane_still_has_a_wire_on_its_3d_curve() {
        let mut spl = Spline::new();
        spl.degree = 3;
        let controls = [
            [0.0, 0.0, 0.0],
            [2.0, 1.0, 4.0],
            [5.0, 0.0, -3.0],
            [8.0, 2.0, 5.0],
            [10.0, 0.0, 0.0],
        ];
        spl.control_points = controls.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect();
        spl.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        assert!(SplineFrame::of(&spl).is_none(), "the test spline is not planar");

        let wire = spline_pts_wire(&spl);
        assert!(wire.len() > controls.len(), "the wire is a curve, not the control polygon");
        let reference = kernel::space::NurbsCurve3::new_strict(
            3,
            controls.to_vec(),
            spl.knots.clone(),
            vec![1.0; controls.len()],
        )
        .expect("a valid cubic");
        let (from, to) = reference.domain();
        let first = reference.point_at_knot(from);
        let last = reference.point_at_knot(to);
        let p0 = wire[0];
        let pn = wire[wire.len() - 1];
        assert!((p0[0] as f64 - first[0]).abs() < 1e-5 && (p0[2] as f64 - first[2]).abs() < 1e-5);
        assert!((pn[0] as f64 - last[0]).abs() < 1e-5 && (pn[2] as f64 - last[2]).abs() < 1e-5);
        for p in &wire {
            let point = [p[0] as f64, p[1] as f64, p[2] as f64];
            let on = reference.point_at_knot(reference.parameter_at(point));
            let distance = ((on[0] - point[0]).powi(2)
                + (on[1] - point[1]).powi(2)
                + (on[2] - point[2]).powi(2))
            .sqrt();
            assert!(distance < 1e-5, "wire point {point:?} is {distance} off the 3D curve");
        }
    }
}
