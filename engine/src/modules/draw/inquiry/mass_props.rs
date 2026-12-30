//! Mass properties of a region from its exact boundary: area, perimeter, bounds,
//! centroid, the second moments about the drawing's axes through the origin and
//! about the centroid (the principal moments MASSPROP reports).
//!
//! Green's theorem turns each area integral into a sum along the boundary:
//! `∫∫ u dA = ∮ u²/2 dv`, `∫∫ v dA = −∮ v²/2 du`, `∫∫ u² dA = ∮ u³/3 dv`,
//! `∫∫ v² dA = −∮ v³/3 du` and `∫∫ uv dA = ∮ u²v/2 dv`. Every boundary piece is
//! integrated along its own parameter: a line exactly, an arc, an ellipse or a
//! spline by Gauss–Legendre panels refined until they agree. Nothing is
//! tessellated, so arcs and bulges are as exact as the curves themselves.
//!
//! Each loop is oriented by its own signed area before it is summed. A loop
//! inside an odd number of other loops is a hole and runs clockwise; the others
//! run counter-clockwise. The direction a loop is stored in is never trusted.

use codec::entities::Region;
use kernel::geom2d::{Curve, Transform};
use kernel::space::Plane;

/// Five-point Gauss–Legendre nodes and weights on `[-1, 1]`.
const GAUSS: [(f64, f64); 5] = [
    (-0.906_179_845_938_664, 0.236_926_885_056_189),
    (-0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.0, 0.568_888_888_888_889),
    (0.538_469_310_105_683, 0.478_628_670_499_366),
    (0.906_179_845_938_664, 0.236_926_885_056_189),
];

/// Panels a curved piece starts with, and the most it is refined to.
const FIRST_PANELS: usize = 16;
const MAX_PANELS: usize = 1 << 12;
const RELATIVE_TOLERANCE: f64 = 1e-10;
/// Samples per curve when its extremes are searched for, and the bisection steps
/// that place each extreme.
const EXTREME_SAMPLES: usize = 64;
const BISECTION_STEPS: usize = 60;

/// Green's-theorem sums over the boundary: area, `∫∫u`, `∫∫v`, `∫∫u²`, `∫∫v²`,
/// `∫∫uv`, and the length.
const SUMS: usize = 7;
type Sums = [f64; SUMS];

/// Second moments of an area: `∫∫ u²`, `∫∫ v²` and `∫∫ uv`.
#[derive(Clone, Copy, Debug)]
pub struct SecondMoments {
    pub uu: f64,
    pub vv: f64,
    pub uv: f64,
}

/// A region's mass properties in its own frame: `u` and `v` are the frame's x
/// and y directions, and `frame` maps them to the drawing.
#[derive(Clone, Debug)]
pub struct RegionMass {
    pub area: f64,
    pub perimeter: f64,
    /// The lower-left and upper-right corners of the boundary, in frame coordinates.
    pub bounds: [[f64; 2]; 2],
    /// The centroid in frame coordinates.
    pub centroid: [f64; 2],
    /// Second moments about the frame's origin: the moments of inertia about the
    /// X and Y axes and the product of inertia, as AutoCAD reports them.
    pub about_origin: SecondMoments,
    /// Second moments about the centroid: the principal moments.
    pub about_centroid: SecondMoments,
    pub frame: Plane,
}

impl RegionMass {
    /// The centroid in drawing coordinates.
    pub fn centroid_world(&self) -> [f64; 3] {
        self.frame.point_at(self.centroid)
    }

    /// The moment of inertia about the frame's X axis (`∫∫ v²`) and about its Y
    /// axis (`∫∫ u²`), both through the origin.
    pub fn moments_of_inertia(&self) -> [f64; 2] {
        [self.about_origin.vv, self.about_origin.uu]
    }

    /// The product of inertia in AutoCAD's sign: minus `∫∫ uv` through the origin.
    pub fn product_of_inertia(&self) -> f64 {
        -self.about_origin.uv
    }

    /// Radius of gyration about the X axis and about the Y axis, from the moments
    /// about the origin.
    pub fn radii_of_gyration(&self) -> [f64; 2] {
        [(self.about_origin.vv / self.area).sqrt(), (self.about_origin.uu / self.area).sqrt()]
    }

    /// The two principal moments about the centroid, smaller first, each with its
    /// axis direction in frame coordinates (unit length, first non-zero component
    /// positive).
    pub fn principal_moments(&self) -> [(f64, [f64; 2]); 2] {
        let m = self.about_centroid;
        let (a, c, b) = (m.vv, m.uu, -m.uv);
        let half_gap = (a - c) * 0.5;
        let root = half_gap.hypot(b);
        let mean = (a + c) * 0.5;
        [mean - root, mean + root].map(|lambda| (lambda, principal_direction(a, b, c, lambda)))
    }
}

/// The eigenvector of `[[a, b], [b, c]]` for `lambda`, from whichever of its two
/// spanning rows is better conditioned.
fn principal_direction(a: f64, b: f64, c: f64, lambda: f64) -> [f64; 2] {
    let first = [b, lambda - a];
    let second = [lambda - c, b];
    let pick = if first[0].hypot(first[1]) >= second[0].hypot(second[1]) { first } else { second };
    let length = pick[0].hypot(pick[1]);
    if length == 0.0 || !length.is_finite() {
        return [1.0, 0.0];
    }
    let mut direction = [pick[0] / length, pick[1] / length];
    let flip = if direction[0].abs() > 1e-12 { direction[0] < 0.0 } else { direction[1] < 0.0 };
    if flip {
        direction = [-direction[0], -direction[1]];
    }
    direction
}

/// The mass properties of a region, or `None` when its boundary cannot be read
/// exactly (a legacy wire-only region, a degenerate or unbounded boundary).
pub fn region_mass(region: &Region) -> Option<RegionMass> {
    let (plane, loops, true) = crate::scene::model::presspull_model::profile_geometry(
        &codec::EntityType::Region(region.clone()),
    )?
    else {
        return None;
    };
    let frame = Plane::orthonormal(plane.origin, plane.x_axis, plane.normal()?)?;
    let to_frame = Transform {
        origin: frame.project(plane.origin)?.into(),
        x_axis: frame.project_vector(plane.x_axis)?.into(),
        y_axis: frame.project_vector(plane.y_axis)?.into(),
    };
    let loops = loops
        .iter()
        .map(|boundary| {
            boundary
                .iter()
                .map(|curve| curve.transformed(&to_frame))
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    region_mass_of_loops(&loops, frame)
}

/// The mass properties of a region whose boundary loops are already in `frame`'s
/// coordinates. Each loop is oriented by its own signed area, so the direction a
/// loop was stored in does not matter.
pub fn region_mass_of_loops(loops: &[Vec<Curve>], frame: Plane) -> Option<RegionMass> {
    // Measure from a boundary point, so survey coordinates do not cancel.
    let [ox, oy] = loops.first()?.first()?.point_at(0.0);
    let to_origin = Transform {
        origin: [-ox, -oy].into(),
        x_axis: [1.0, 0.0].into(),
        y_axis: [0.0, 1.0].into(),
    };
    let shifted = loops
        .iter()
        .map(|boundary| {
            boundary
                .iter()
                .map(|curve| curve.transformed(&to_origin))
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;

    let mut loop_sums: Vec<Sums> = Vec::with_capacity(shifted.len());
    for boundary in &shifted {
        let mut sum: Sums = [0.0; SUMS];
        for curve in boundary {
            for (total, piece) in sum.iter_mut().zip(integrate_piece(curve)?) {
                *total += piece;
            }
        }
        loop_sums.push(sum);
    }

    // A loop inside an odd number of other loops is a hole and must run clockwise;
    // the others must run counter-clockwise. Each loop's sums are flipped to its
    // wanted direction. The length does not depend on direction.
    let mut total: Sums = [0.0; SUMS];
    for (index, boundary) in shifted.iter().enumerate() {
        let start = boundary.first()?.point_at(0.0);
        let mut depth = 0usize;
        for (other_index, other) in shifted.iter().enumerate() {
            if other_index == index {
                continue;
            }
            let mut winding = 0.0;
            for curve in other {
                winding += winding_about(curve, start)?;
            }
            if winding.abs() > 0.5 {
                depth += 1;
            }
        }
        let wanted = if depth % 2 == 0 { 1.0 } else { -1.0 };
        let stored = loop_sums[index][0];
        if stored == 0.0 || !stored.is_finite() {
            return None;
        }
        let scale = wanted / stored.signum();
        for (k, sum) in loop_sums[index].iter().enumerate() {
            total[k] += if k == SUMS - 1 { *sum } else { scale * sum };
        }
    }

    let area = total[0];
    if !(area > 0.0) || !area.is_finite() {
        return None;
    }
    // Shifted moments: first moments and second moments about the measuring origin.
    let (mean_u, mean_v) = (total[1] / area, total[2] / area);
    let (sum_uu, sum_vv, sum_uv) = (total[3], total[4], total[5]);
    // Central second moments are shift-free, so they are formed first.
    let about_centroid = SecondMoments {
        uu: sum_uu - area * mean_u * mean_u,
        vv: sum_vv - area * mean_v * mean_v,
        uv: sum_uv - area * mean_u * mean_v,
    };
    let (cu, cv) = (ox + mean_u, oy + mean_v);
    // Parallel axes: back from the centroid to the frame's origin.
    let about_origin = SecondMoments {
        uu: about_centroid.uu + area * cu * cu,
        vv: about_centroid.vv + area * cv * cv,
        uv: about_centroid.uv + area * cu * cv,
    };

    let mut bounds = [[f64::INFINITY; 2], [f64::NEG_INFINITY; 2]];
    for curve in loops.iter().flatten() {
        let [low, high] = curve_bounds(curve)?;
        for axis in 0..2 {
            bounds[0][axis] = bounds[0][axis].min(low[axis]);
            bounds[1][axis] = bounds[1][axis].max(high[axis]);
        }
    }

    let mass = RegionMass {
        area,
        perimeter: total[SUMS - 1],
        bounds,
        centroid: [cu, cv],
        about_origin,
        about_centroid,
        frame,
    };
    let finite = [
        mass.area,
        mass.perimeter,
        mass.about_origin.uu,
        mass.about_origin.vv,
        mass.about_origin.uv,
        mass.about_centroid.uu,
        mass.about_centroid.vv,
        mass.about_centroid.uv,
    ]
    .iter()
    .chain(mass.centroid.iter())
    .chain(mass.bounds.iter().flatten())
    .all(|value| value.is_finite());
    finite.then_some(mass)
}

/// The Green's-theorem sums of one boundary piece, over its own `0..=1` parameter.
fn integrate_piece(curve: &Curve) -> Option<Sums> {
    match curve {
        Curve::Ray(_) | Curve::XLine(_) => None,
        Curve::Polyline(_) => {
            let mut total: Sums = [0.0; SUMS];
            for segment in curve.segments() {
                for (sum, value) in total.iter_mut().zip(integrate_piece(&segment)?) {
                    *sum += value;
                }
            }
            Some(total)
        }
        // A line's integrand is a polynomial of degree at most three in `t`, which
        // one five-point panel integrates exactly.
        Curve::Line(_) => panel_totals(1, &|t| integrand(curve, t)),
        _ => refined(FIRST_PANELS, &|t| integrand(curve, t)),
    }
}

/// The winding number of a closed boundary about `p`, as an exact integral along
/// the curve: `±1` for a point inside the loop, `0` outside. Zero for a polyline's
/// segments is handled by summing them.
fn winding_about(curve: &Curve, p: [f64; 2]) -> Option<f64> {
    if let Curve::Polyline(_) = curve {
        let mut total = 0.0;
        for segment in curve.segments() {
            total += winding_about(&segment, p)?;
        }
        return Some(total);
    }
    let sums = refined(FIRST_PANELS, &|t| {
        let [x, y] = curve.point_at(t);
        let [dx, dy] = derivative(curve, t)?;
        let (rx, ry) = (x - p[0], y - p[1]);
        let r2 = rx * rx + ry * ry;
        if !(r2 > 0.0 && r2.is_finite()) {
            return None;
        }
        Some([(rx * dy - ry * dx) / r2 / std::f64::consts::TAU])
    })?;
    Some(sums[0])
}

/// The box around a curve, exact up to the root tolerance: the endpoints, and the
/// parameter values where a coordinate's derivative changes sign.
fn curve_bounds(curve: &Curve) -> Option<[[f64; 2]; 2]> {
    if let Curve::Polyline(_) = curve {
        let mut bounds: Option<[[f64; 2]; 2]> = None;
        for segment in curve.segments() {
            let piece = curve_bounds(&segment)?;
            bounds = Some(match bounds {
                None => piece,
                Some([low, high]) => [
                    [low[0].min(piece[0][0]), low[1].min(piece[0][1])],
                    [high[0].max(piece[1][0]), high[1].max(piece[1][1])],
                ],
            });
        }
        return bounds;
    }
    let mut low = [f64::INFINITY; 2];
    let mut high = [f64::NEG_INFINITY; 2];
    let mut take = |point: [f64; 2]| {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    };
    take(curve.point_at(0.0));
    take(curve.point_at(1.0));
    let step = 1.0 / EXTREME_SAMPLES as f64;
    for axis in 0..2 {
        let slope = |t: f64| derivative(curve, t).map(|d| d[axis]);
        let mut before_t = 0.0;
        let mut before = slope(0.0)?;
        for sample in 1..=EXTREME_SAMPLES {
            let t = sample as f64 * step;
            let now = slope(t)?;
            if before == 0.0 {
                take(curve.point_at(before_t));
            } else if before.signum() != now.signum() && now != 0.0 {
                let (mut lo, mut hi) = (before_t, t);
                for _ in 0..BISECTION_STEPS {
                    let mid = 0.5 * (lo + hi);
                    if slope(mid)?.signum() == before.signum() {
                        lo = mid;
                    } else {
                        hi = mid;
                    }
                }
                take(curve.point_at(0.5 * (lo + hi)));
            }
            before_t = t;
            before = now;
        }
    }
    Some([low, high])
}

/// Gauss–Legendre sums, refined by doubling the panels until they agree.
fn refined<const N: usize>(first: usize, sample: &dyn Fn(f64) -> Option<[f64; N]>) -> Option<[f64; N]> {
    let mut panels = first;
    let mut previous = panel_totals(panels, sample)?;
    loop {
        panels *= 2;
        let next = panel_totals(panels, sample)?;
        let converged = next
            .iter()
            .zip(previous.iter())
            .all(|(now, before)| (now - before).abs() <= RELATIVE_TOLERANCE * (1.0 + now.abs()));
        if converged {
            return Some(next);
        }
        if panels >= MAX_PANELS {
            return None;
        }
        previous = next;
    }
}

/// Gauss–Legendre totals over `panels` equal panels of the `0..=1` parameter.
fn panel_totals<const N: usize>(panels: usize, sample: &dyn Fn(f64) -> Option<[f64; N]>) -> Option<[f64; N]> {
    let width = 1.0 / panels as f64;
    let mut total = [0.0; N];
    for panel in 0..panels {
        let start = panel as f64 * width;
        for (node, weight) in GAUSS {
            let t = start + width * (node + 1.0) * 0.5;
            let values = sample(t)?;
            let scale = weight * width * 0.5;
            for (sum, value) in total.iter_mut().zip(values) {
                *sum += scale * value;
            }
        }
    }
    total.iter().all(|value| value.is_finite()).then_some(total)
}

/// The boundary integrand at parameter `t`: the Green's-theorem terms and the
/// speed, from the curve's point and its exact derivative.
fn integrand(curve: &Curve, t: f64) -> Option<Sums> {
    let [u, v] = curve.point_at(t);
    let [du, dv] = derivative(curve, t)?;
    Some([
        0.5 * (u * dv - v * du),
        0.5 * u * u * dv,
        -0.5 * v * v * du,
        u * u * u / 3.0 * dv,
        -v * v * v / 3.0 * du,
        0.5 * u * u * v * dv,
        du.hypot(dv),
    ])
}

/// `dP/dt` of a curve over its `0..=1` parameter.
fn derivative(curve: &Curve, t: f64) -> Option<[f64; 2]> {
    let slope = match curve {
        Curve::Line(line) => line.direction(),
        Curve::Circle(circle) => {
            let angle = t * std::f64::consts::TAU;
            let scale = circle.radius * std::f64::consts::TAU;
            [-scale * angle.sin(), scale * angle.cos()]
        }
        Curve::Arc(arc) => {
            let angle = arc.start_angle + t * arc.sweep();
            let scale = arc.radius * arc.sweep();
            [-scale * angle.sin(), scale * angle.cos()]
        }
        Curve::Ellipse(arc) => {
            let parameter = arc.start_parameter + t * arc.sweep();
            let slope = arc.ellipse.derivative_at(parameter);
            [slope[0] * arc.sweep(), slope[1] * arc.sweep()]
        }
        Curve::Nurbs(nurbs) => nurbs.derivative_at(t),
        Curve::Polyline(_) | Curve::Ray(_) | Curve::XLine(_) => return None,
    };
    slope.iter().all(|value| value.is_finite()).then_some(slope)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ring(points: &[[f64; 2]]) -> Vec<Curve> {
        points
            .iter()
            .copied()
            .zip(points.iter().copied().cycle().skip(1))
            .take(points.len())
            .map(|(start, end)| Curve::Line(kernel::geom2d::Line { start, end }))
            .collect()
    }

    fn disc(centre: [f64; 2], radius: f64) -> Vec<Curve> {
        vec![Curve::Circle(kernel::geom2d::Circle { centre, radius })]
    }

    fn drawing_plane() -> Plane {
        Plane::from_axes([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0])
    }

    fn mass_of(loops: &[Vec<Curve>]) -> RegionMass {
        region_mass_of_loops(loops, drawing_plane()).expect("the loops are measured exactly")
    }

    /// A 50 x 30 rectangle from x 400 to 450: the moments about the origin are
    /// `∫∫ v² = 450000`, `∫∫ u² = 271250000` and `∫∫ uv = 9562500`, and about the
    /// centroid (425, 15) the principal moments are 112500 along X and 312500 along Y.
    #[test]
    fn rectangle_has_its_area_centroid_and_moments_about_the_origin() {
        let mass = mass_of(&[ring(&[[400.0, 0.0], [450.0, 0.0], [450.0, 30.0], [400.0, 30.0]])]);
        assert!((mass.area - 1500.0).abs() < 1e-9, "{}", mass.area);
        assert!((mass.perimeter - 160.0).abs() < 1e-9, "{}", mass.perimeter);
        assert!((mass.centroid[0] - 425.0).abs() < 1e-9 && (mass.centroid[1] - 15.0).abs() < 1e-9);
        assert!((mass.bounds[0][0] - 400.0).abs() < 1e-9 && (mass.bounds[1][0] - 450.0).abs() < 1e-9);
        assert!((mass.bounds[0][1] - 0.0).abs() < 1e-9 && (mass.bounds[1][1] - 30.0).abs() < 1e-9);
        let [x_moment, y_moment] = mass.moments_of_inertia();
        assert!((x_moment - 450_000.0).abs() < 1e-6, "{x_moment}");
        assert!((y_moment - 271_250_000.0).abs() < 1e-3, "{y_moment}");
        assert!((mass.product_of_inertia() + 9_562_500.0).abs() < 1e-3, "{}", mass.product_of_inertia());
        let [kx, ky] = mass.radii_of_gyration();
        assert!((kx - 300f64.sqrt()).abs() < 1e-9, "{kx}");
        assert!((ky - (271_250_000.0f64 / 1500.0).sqrt()).abs() < 1e-9, "{ky}");
        let [(low, low_axis), (high, high_axis)] = mass.principal_moments();
        assert!((low - 112_500.0).abs() < 1e-6 && (high - 312_500.0).abs() < 1e-6, "{low} {high}");
        assert!((low_axis[0] - 1.0).abs() < 1e-12 && low_axis[1].abs() < 1e-12, "{low_axis:?}");
        assert!(high_axis[0].abs() < 1e-12 && (high_axis[1] - 1.0).abs() < 1e-12, "{high_axis:?}");
    }

    /// A disc of radius 10 at the origin: area and perimeter are exact (100π, 20π),
    /// and its moment about the X axis through the origin is πr⁴/4.
    #[test]
    fn a_disc_region_gives_the_exact_area_and_moments() {
        let mass = mass_of(&[disc([0.0, 0.0], 10.0)]);
        let pi = std::f64::consts::PI;
        assert!((mass.area - 100.0 * pi).abs() < 1e-7, "{}", mass.area);
        assert!((mass.perimeter - 20.0 * pi).abs() < 1e-7, "{}", mass.perimeter);
        assert!((mass.moments_of_inertia()[0] - pi * 10f64.powi(4) / 4.0).abs() < 1e-4);
        assert!(mass.centroid[0].abs() < 1e-9 && mass.centroid[1].abs() < 1e-9);
    }

    /// The hole is subtracted whichever way it is stored: the same square with
    /// the hole stored clockwise and with the hole stored like the outer loop.
    #[test]
    fn a_hole_is_subtracted_whichever_way_it_is_stored() {
        let outer = ring(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]]);
        let hole_same_way = ring(&[[2.0, 2.0], [4.0, 2.0], [4.0, 4.0], [2.0, 4.0]]);
        let hole_opposite = ring(&[[2.0, 2.0], [2.0, 4.0], [4.0, 4.0], [4.0, 2.0]]);
        let same = mass_of(&[outer.clone(), hole_same_way]);
        let opposite = mass_of(&[outer, hole_opposite]);
        assert!((same.area - 96.0).abs() < 1e-9, "{}", same.area);
        assert!((opposite.area - 96.0).abs() < 1e-9, "{}", opposite.area);
        let expected_centroid = (5.0 * 100.0 - 3.0 * 4.0) / 96.0;
        for mass in [&same, &opposite] {
            assert!((mass.centroid[0] - expected_centroid).abs() < 1e-9, "{:?}", mass.centroid);
            assert!((mass.centroid[1] - expected_centroid).abs() < 1e-9, "{:?}", mass.centroid);
        }
        assert!((same.moments_of_inertia()[0] - opposite.moments_of_inertia()[0]).abs() < 1e-6);
        assert!((same.moments_of_inertia()[1] - opposite.moments_of_inertia()[1]).abs() < 1e-6);
        assert!((same.product_of_inertia() - opposite.product_of_inertia()).abs() < 1e-6);
    }

    /// An island inside a hole is solid again: a 10 x 10 square with a 6 x 6 hole
    /// and a 2 x 2 island in it, all stored clockwise, has area 100 - 36 + 4.
    #[test]
    fn an_island_inside_a_hole_is_added_back_whatever_its_direction() {
        let outer = ring(&[[0.0, 0.0], [0.0, 10.0], [10.0, 10.0], [10.0, 0.0]]);
        let hole = ring(&[[2.0, 2.0], [2.0, 8.0], [8.0, 8.0], [8.0, 2.0]]);
        let island = ring(&[[4.0, 4.0], [4.0, 6.0], [6.0, 6.0], [6.0, 4.0]]);
        let mass = mass_of(&[outer, hole, island]);
        assert!((mass.area - 68.0).abs() < 1e-9, "{}", mass.area);
    }

    /// The region of the MASSPROP example: a 10 x 5 rectangle from (20, 10) with
    /// a radius-1 disc at (23, 12) taken out.
    #[test]
    fn a_disc_taken_out_of_a_rectangle_gives_the_example_measures() {
        let mass = mass_of(&[
            ring(&[[20.0, 10.0], [30.0, 10.0], [30.0, 15.0], [20.0, 15.0]]),
            disc([23.0, 12.0], 1.0),
        ]);
        let pi = std::f64::consts::PI;
        assert!((mass.area - (50.0 - pi)).abs() < 1e-9, "{}", mass.area);
        assert!((mass.perimeter - (30.0 + 2.0 * pi)).abs() < 1e-9, "{}", mass.perimeter);
        assert!((mass.product_of_inertia() + (15_625.0 - 276.0 * pi)).abs() < 1e-6);
        assert!((mass.moments_of_inertia()[0] - (7_916.666_666_666_7 - 453.174_6)).abs() < 1e-3);
        assert!((mass.bounds[0][0] - 20.0).abs() < 1e-9 && (mass.bounds[1][1] - 15.0).abs() < 1e-9);
    }

    #[test]
    fn principal_direction_of_a_diagonal_tensor_is_an_axis() {
        assert_eq!(principal_direction(2.0, 0.0, 5.0, 2.0), [1.0, 0.0]);
        assert_eq!(principal_direction(2.0, 0.0, 5.0, 5.0), [0.0, 1.0]);
    }
}
