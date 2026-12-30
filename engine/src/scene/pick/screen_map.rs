//! An orthographic view's projection of one plane, shared by snap and pick.
//!
//! Frame coordinates map to screen pixels affinely under an orthographic view,
//! so a planar source curve projects to an exact curve. The map is computed in
//! f64 from the view matrix's own entries, the same mapping as `world_to_screen`
//! without its f32 intermediate.

use glam::{DVec3, Mat4};
use iced::Rectangle;
use kernel::geom2d::Curve;

/// An orthographic view's projection of one source plane. Frame coordinates map
/// to screen pixels affinely, so a planar source curve projects to an exact curve.
#[derive(Clone, Copy)]
pub(crate) struct ScreenMap {
    origin: [f64; 2],
    x: [f64; 2],
    y: [f64; 2],
}

impl ScreenMap {
    /// The curve as it appears on screen.
    pub(crate) fn project(&self, curve: &Curve) -> Option<Curve> {
        curve.transformed(&kernel::geom2d::Transform {
            x_axis: self.x.into(),
            y_axis: self.y.into(),
            origin: self.origin.into(),
        })
    }

    /// The frame point that lands at `screen`.
    pub(crate) fn unproject(&self, screen: [f64; 2]) -> [f64; 2] {
        let (dx, dy) = (screen[0] - self.origin[0], screen[1] - self.origin[1]);
        let det = self.x[0] * self.y[1] - self.x[1] * self.y[0];
        [
            (dx * self.y[1] - dy * self.y[0]) / det,
            (self.x[0] * dy - self.x[1] * dx) / det,
        ]
    }
}

/// Whether a view matrix is orthographic: its last row is (0, 0, 0, 1).
fn is_orthographic(view: &Mat4) -> bool {
    let m = view.to_cols_array_2d();
    m[0][3].abs() <= 1e-9
        && m[1][3].abs() <= 1e-9
        && m[2][3].abs() <= 1e-9
        && (m[3][3] - 1.0).abs() <= 1e-9
}

/// Whether a view is orthographic and seen from above, so a point's screen
/// position depends on its XY alone. A wire's XY box then projects exactly.
pub(crate) fn plan_projection(view: &Mat4) -> bool {
    is_orthographic(view) && view.z_axis.x.abs() < 1e-9 && view.z_axis.y.abs() < 1e-9
}

/// Screen pixels of a world point, computed in f64 from the view matrix's own
/// entries: the same mapping as `world_to_screen`, without its f32 intermediate.
/// A perspective view divides by the clip-space w, as the projection does.
pub(crate) fn project_view(view: &Mat4, eye: DVec3, bounds: Rectangle, point: DVec3) -> [f64; 2] {
    let m = view.to_cols_array_2d();
    let rel = point - eye;
    let clip = |row: usize| {
        m[0][row] as f64 * rel.x
            + m[1][row] as f64 * rel.y
            + m[2][row] as f64 * rel.z
            + m[3][row] as f64
    };
    let w = clip(3);
    let (x, y) = (clip(0) / w, clip(1) / w);
    [
        (x + 1.0) * 0.5 * bounds.width as f64,
        (1.0 - y) * 0.5 * bounds.height as f64,
    ]
}

/// Screen pixels of a world point, or `None` when the point is not in front of
/// the eye. A perspective view divides by a w that is not positive there, so
/// the point has no screen position.
pub(crate) fn project_in_front(
    view: &Mat4,
    eye: DVec3,
    bounds: Rectangle,
    point: DVec3,
) -> Option<[f64; 2]> {
    let m = view.to_cols_array_2d();
    let rel = point - eye;
    let w =
        m[0][3] as f64 * rel.x + m[1][3] as f64 * rel.y + m[2][3] as f64 * rel.z + m[3][3] as f64;
    (w.is_finite() && w > 0.0).then(|| project_view(view, eye, bounds, point))
}

/// The largest sag, in pixels, to which a source curve projected through a
/// perspective view is sampled. A sampled screen curve stays within this distance
/// of the projected curve at the midpoint of each of its sub-pieces.
pub(crate) const PERSPECTIVE_SAG_PX: f64 = 0.01;

/// Uniform pieces a sampled source curve starts from, before the sag test.
const SAMPLE_PIECES: usize = 16;

/// Deepest sag-driven split of one piece, so a piece yields at most
/// `SAMPLE_PIECES << SAMPLE_DEPTH` samples.
const SAMPLE_DEPTH: u32 = 14;

/// A source curve projected through a perspective view, as a polyline. `params[k]`
/// is the source parameter of `screen[k]`, so a point on the polyline maps back to
/// the curve it samples.
pub(crate) struct SampledCurve {
    pub(crate) screen: Vec<[f64; 2]>,
    pub(crate) params: Vec<f64>,
}

/// Samples the projection of a curve whose parameter `t` in `[0, 1]` maps to the
/// screen point `screen_at(t)`, splitting each piece until its midpoint lies
/// within [`PERSPECTIVE_SAG_PX`] of the chord. `None` when a sample is not in
/// front of the eye, or the curve needs more samples than the split allows.
pub(crate) fn sample_projected(
    screen_at: &dyn Fn(f64) -> Option<[f64; 2]>,
) -> Option<SampledCurve> {
    let mut out = SampledCurve {
        screen: Vec::new(),
        params: Vec::new(),
    };
    let mut start = (0.0, screen_at(0.0)?);
    out.screen.push(start.1);
    out.params.push(start.0);
    for piece in 1..=SAMPLE_PIECES {
        let end = if piece == SAMPLE_PIECES {
            1.0
        } else {
            piece as f64 / SAMPLE_PIECES as f64
        };
        let end = (end, screen_at(end)?);
        split_sample(screen_at, start, end, 0, &mut out)?;
        start = end;
    }
    Some(out)
}

fn split_sample(
    screen_at: &dyn Fn(f64) -> Option<[f64; 2]>,
    (t0, p0): (f64, [f64; 2]),
    (t1, p1): (f64, [f64; 2]),
    depth: u32,
    out: &mut SampledCurve,
) -> Option<()> {
    let tm = 0.5 * (t0 + t1);
    let pm = screen_at(tm)?;
    let sag = (pm[0] - 0.5 * (p0[0] + p1[0])).hypot(pm[1] - 0.5 * (p0[1] + p1[1]));
    if !sag.is_finite() {
        return None;
    }
    if sag <= PERSPECTIVE_SAG_PX {
        out.screen.push(p1);
        out.params.push(t1);
        return Some(());
    }
    if depth >= SAMPLE_DEPTH {
        return None;
    }
    split_sample(screen_at, (t0, p0), (tm, pm), depth + 1, out)?;
    split_sample(screen_at, (tm, pm), (t1, p1), depth + 1, out)
}

/// The orthographic projection of the plane through `origin` spanned by
/// `axis_x` and `axis_y`, or `None` for a perspective view or a plane seen
/// edge-on, which has no projection to cross.
pub(crate) fn screen_map(
    view: &Mat4,
    eye: DVec3,
    bounds: Rectangle,
    origin: DVec3,
    axis_x: DVec3,
    axis_y: DVec3,
) -> Option<ScreenMap> {
    if !is_orthographic(view) {
        return None;
    }
    let project = |point: DVec3| project_view(view, eye, bounds, point);
    let origin_px = project(origin);
    let along = |direction: DVec3| {
        let p = project(origin + direction);
        [p[0] - origin_px[0], p[1] - origin_px[1]]
    };
    let (x, y) = (along(axis_x), along(axis_y));
    let det = x[0] * y[1] - x[1] * y[0];
    let scale = (x[0].hypot(x[1]) * y[0].hypot(y[1])).max(f64::MIN_POSITIVE);
    (det.abs() > 1e-12 * scale).then_some(ScreenMap {
        origin: origin_px,
        x,
        y,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds() -> Rectangle {
        Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        }
    }

    #[test]
    fn a_perspective_view_has_no_screen_map() {
        // The last row is no longer (0, 0, 0, 1): the z column leaks into w.
        let perspective = Mat4::from_cols_array(&[
            1.0, 0.0, 0.0, 0.0, //
            0.0, 1.0, 0.0, 0.0, //
            0.0, 0.0, 1.0, 0.5, //
            0.0, 0.0, 0.0, 0.0,
        ]);
        assert!(screen_map(
            &perspective,
            DVec3::ZERO,
            bounds(),
            DVec3::ZERO,
            DVec3::X,
            DVec3::Y
        )
        .is_none());
    }

    #[test]
    fn a_plan_view_maps_a_frame_point_to_its_pixel() {
        // Plan view at 0.005 NDC per unit: world (x, y) lands at pixel
        // (400 + 2x, 300 - 1.5y) in the 800 by 600 pane.
        let plan = Mat4::from_diagonal(glam::Vec4::new(0.005, 0.005, 0.005, 1.0));
        let map = screen_map(
            &plan,
            DVec3::ZERO,
            bounds(),
            DVec3::ZERO,
            DVec3::X,
            DVec3::Y,
        )
        .expect("a plan view has a map");
        let origin = project_view(&plan, DVec3::ZERO, bounds(), DVec3::ZERO);
        assert!((origin[0] - 400.0).abs() < 1e-9 && (origin[1] - 300.0).abs() < 1e-9);
        let unit = map.unproject([402.0, 298.5]);
        assert!(
            (unit[0] - 1.0).abs() < 1e-6 && (unit[1] - 1.0).abs() < 1e-6,
            "{unit:?}"
        );
    }
}
