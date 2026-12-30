//! Adapters between the editing commands and `opencadkernel`'s plane geometry.
//!
//! The kernel takes points as `[f64; 2]` and hands tessellation back as
//! `[f64; 3]`. The commands here grew up passing loose `x, y` scalars and
//! feeding preview wires. These wrappers absorb that difference in one place so
//! the maths itself lives once, in the kernel.
//!
//! Points stay `f64`: a preview wire takes them through
//! [`WireModel::solid_f64`](crate::scene::model::wire_model::WireModel::solid_f64),
//! which splits each into a high/low pair, so previews stay exact at large
//! coordinates.

use kernel::geom2d::{self, closest_point, BulgeArc, Curve, Ellipse};

/// Re-exported unchanged: these already speak in plain `f64`, so there is no
/// call-shape difference for this module to absorb.
pub use kernel::geom2d::{arc_parameter, ellipse_closest_parameter, lerp, normalize_angle};

/// Preview geometry keeps the density the commands have always used.
const SEGMENTS_PER_RADIAN: f64 = geom2d::DEFAULT_SEGMENTS_PER_RADIAN;

/// Where two infinite lines cross, as `(t, u)`; `None` when parallel.
///
/// Both parameters are unbounded, so EXTEND can use a crossing that lies past
/// the end of either line.
#[allow(clippy::too_many_arguments)]
pub fn line_line(
    px: f64,
    py: f64,
    dx: f64,
    dy: f64,
    qx: f64,
    qy: f64,
    ex: f64,
    ey: f64,
) -> Option<(f64, f64)> {
    geom2d::line_line([px, py], [dx, dy], [qx, qy], [ex, ey])
}

pub fn line_points(start: [f64; 3], end: [f64; 3]) -> Vec<[f64; 3]> {
    vec![start, end]
}

/// A circular arc sampled counter-clockwise, in f64 for a preview wire.
pub fn arc_points(cx: f64, cy: f64, r: f64, a0: f64, a1: f64, z: f64) -> Vec<[f64; 3]> {
    geom2d::arc([cx, cy], r, a0, a1, z, SEGMENTS_PER_RADIAN)
}

/// An elliptical arc sampled between two of the ellipse's own parameters, in
/// f64 for a preview wire.
///
/// Components come back as `[x, y, z]`. The hand-rolled version this replaces
/// wrote them as `[x, z, y]`, which flattened ELLIPSE trim previews onto
/// `y = 0` and displaced them along Z.
#[allow(clippy::too_many_arguments)]
pub fn ellipse_points(
    cx: f64,
    cy: f64,
    a: f64,
    b: f64,
    nx: f64,
    ny: f64,
    t0: f64,
    t1: f64,
    z: f64,
) -> Vec<[f64; 3]> {
    let ellipse = Ellipse {
        centre: [cx, cy],
        major_radius: a,
        minor_radius: b,
        major_axis: [nx, ny],
    };
    geom2d::ellipse_arc(&ellipse, t0, t1, z, SEGMENTS_PER_RADIAN)
}

/// The curve a polyline segment is drawn along: its bulge arc when `bulge` is
/// non-zero, otherwise the chord.
///
/// Picks and hover measure against this curve, so a bulged segment is hit
/// where it is drawn rather than where its chord runs.
pub fn polyline_segment_curve(first: [f64; 2], second: [f64; 2], bulge: f64) -> Curve {
    match BulgeArc::from_bulge(first, second, bulge) {
        Some(arc) => {
            let (start_angle, end_angle) = if arc.sweep >= 0.0 {
                (arc.start_angle, arc.end_angle)
            } else {
                (arc.end_angle, arc.start_angle)
            };
            Curve::Arc(geom2d::Arc {
                centre: arc.center,
                radius: arc.radius,
                start_angle,
                end_angle,
            })
        }
        None => Curve::Line(geom2d::Line {
            start: first,
            end: second,
        }),
    }
}

/// Distance from `point` to the segment's curve (see [`polyline_segment_curve`]).
pub fn polyline_segment_distance(
    first: [f64; 2],
    second: [f64; 2],
    bulge: f64,
    point: [f64; 2],
) -> f64 {
    if first == second {
        return (point[0] - first[0]).hypot(point[1] - first[1]);
    }
    closest_point(&polyline_segment_curve(first, second, bulge), point).distance
}

/// Index of the polyline segment nearest `click`, where segment `i` runs from
/// vertex `i` to vertex `i + 1` (wrapping when `closed`) and carries
/// `bulges[i]`. Each segment is measured on its own curve. Equal distances keep
/// the earlier segment. `None` with fewer than two vertices.
pub fn nearest_polyline_segment(
    points: &[[f64; 2]],
    bulges: &[f64],
    closed: bool,
    click: [f64; 2],
) -> Option<usize> {
    if points.len() < 2 {
        return None;
    }
    let count = if closed { points.len() } else { points.len() - 1 };
    (0..count)
        .map(|index| {
            let distance = polyline_segment_distance(
                points[index],
                points[(index + 1) % points.len()],
                bulges.get(index).copied().unwrap_or(0.0),
                click,
            );
            (index, distance)
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}
