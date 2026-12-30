// Trim / Extend — ribbon definitions + full command implementations.
//
// TRIM  (TR): Click the segment you want to remove. The command finds all
//             intersections of that entity with every other entity and trims
//             out the clicked interval. Stays active — click more segments,
//             press Enter to finish.
//
// EXTEND (EX): Click near one end of an entity.  The command extends that
//              endpoint to the nearest intersecting boundary. Stays active.

use std::f64::consts::TAU;

// The plane geometry these commands run on lives in opencadkernel; `geom` adapts
// its call shapes to the loose scalars and f64 preview points used here.
use super::geom;
use super::geom::{
    arc_parameter as arc_t, arc_points as arc_pts, ellipse_closest_parameter,
    ellipse_points as ellipse_pts, lerp as lerp2, normalize_angle as norm,
};

use crate::modules::draw::fence::{crossing_box_preview, FencePick};

use codec::entities::{
    Arc as ArcEnt, Circle as CircleEnt, Ellipse as EllipseEnt, Line as LineEnt, LwPolyline,
    LwVertex, Ray as RayEnt, Spline as SplineEnt, XLine as XLineEnt,
};
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;
use kernel::geom2d::{
    analytic_curve_bounds, intersect as kernel_intersect, trim_spans as kernel_trim_spans, Arc as KernelArc,
    BulgeArc, Circle as KernelCircle, Curve, Extent as KernelExtent,
    Ellipse as KernelEllipse, EllipseArc as KernelEllipseArc, Line as KernelLine,
    NurbsCurve, Ray as KernelRay, Tolerance as KernelTolerance, XLine as KernelXLine,
};

use crate::entities::curve::{entity_curve_xy, entity_with_lwpolyline_world_xy};
use crate::scene::convert::tess::entity_world_aabb_f64;

use crate::command::{CadCommand, CmdResult};
use crate::modules::draw::modify::spline_ops::{
    nurbs_to_spline, spline_cut, spline_is_horizontal, spline_nearest_t_on, spline_pts_wire,
    spline_to_nurbs, t_to_rel,
};
use crate::modules::IconKind;
use crate::scene::model::wire_model::WireModel;
use crate::t;

use crate::modules::draw::defaults;
use super::entity_index::{fill_placeholder_handles, ModifyEntityIndex};
use rustc_hash::{FxHashMap, FxHashSet};
use crate::scene::pick::quadtree::QuadTree;

// ── Dropdown constants ─────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "trim_extend";
pub const ICON: IconKind = IconKind::Svg(include_bytes!("../../../../assets/icons/trim.svg"));

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    (
        "TRIM",
        "Trim",
        IconKind::Svg(include_bytes!("../../../../assets/icons/trim.svg")),
    ),
    (
        "EXTEND",
        "Extend",
        IconKind::Svg(include_bytes!("../../../../assets/icons/extend.svg")),
    ),
];

// ══════════════════════════════════════════════════════════════════════════
// Geometry helpers
// ══════════════════════════════════════════════════════════════════════════

// ── Boundary geometry ─────────────────────────────────────────────────────

/// Virtual extent used to represent infinite ends of Ray / XLine.
const TRIM_EXTENT: f64 = 1_000_000.0;

/// Sampling density for the plan-view point lists the fence and preview
/// passes walk. The renderer's own figure, so a preview cut lands where the
/// drawn geometry is rather than a chord away from it.
const SAMPLE_SEGMENTS_PER_RADIAN: f64 = kernel::geom2d::DEFAULT_SEGMENTS_PER_RADIAN;
/// If a trim interval endpoint is beyond this threshold it is treated as "infinite".

#[derive(Clone)]
enum Geo {
    Line {
        handle: Handle,
        p1: [f64; 2],
        p2: [f64; 2],
    },
    Arc {
        handle: Handle,
        cx: f64,
        cy: f64,
        r: f64,
        a0: f64,
        a1: f64,
    },
    Circle {
        handle: Handle,
        cx: f64,
        cy: f64,
        r: f64,
    },
    /// Semi-infinite line from base in +direction.
    Ray {
        handle: Handle,
        bx: f64,
        by: f64,
        dx: f64,
        dy: f64,
    },
    /// Fully-infinite line through base along direction.
    InfLine {
        handle: Handle,
        bx: f64,
        by: f64,
        dx: f64,
        dy: f64,
    },
    /// Ellipse arc: center, semi-axes, unit major-axis direction, parameter range [t0,t1].
    Ellipse {
        handle: Handle,
        cx: f64,
        cy: f64,
        a: f64,  // semi-major
        b: f64,  // semi-minor
        nx: f64, // unit major-axis X
        ny: f64, // unit major-axis Y
        t0: f64, // start parameter
        t1: f64, // end parameter (may be > 2π if wrapped)
    },
    /// A NURBS boundary, carried exactly.
    Spline {
        handle: Handle,
        curve: Box<NurbsCurve>,
    },
}

impl Geo {
    fn handle(&self) -> Handle {
        match self {
            Self::Line { handle, .. }
            | Self::Arc { handle, .. }
            | Self::Circle { handle, .. }
            | Self::Ray { handle, .. }
            | Self::InfLine { handle, .. }
            | Self::Ellipse { handle, .. }
            | Self::Spline { handle, .. } => *handle,
        }
    }

    /// Whether this geometry reaches past its object's own box, so the broad
    /// phase must check it on every query. An implied straight edge is infinite,
    /// a Ray is semi-infinite, and an implied arc (Edge Extend) is the whole
    /// circle, which the short arc's box does not hold.
    fn reaches_past_its_box(&self) -> bool {
        match self {
            Self::InfLine { .. } | Self::Ray { .. } => true,
            Self::Arc { a0, a1, .. } => *a1 - *a0 >= TAU,
            _ => false,
        }
    }

    fn endpoints(&self) -> Vec<[f64; 2]> {
        match self {
            Self::Line { p1, p2, .. } => vec![*p1, *p2],
            Self::Arc { cx, cy, r, a0, a1, .. } => vec![
                [cx + r * a0.cos(), cy + r * a0.sin()],
                [cx + r * a1.cos(), cy + r * a1.sin()],
            ],
            Self::Ray { bx, by, .. } => vec![[*bx, *by]],
            Self::Ellipse { cx, cy, a, b, nx, ny, t0, t1, .. } => {
                if (t1 - t0).abs() < TAU - 1e-6 {
                    let pt_at = |t: f64| {
                        let ct = t.cos();
                        let st = t.sin();
                        [
                            cx + nx * a * ct - ny * b * st,
                            cy + ny * a * ct + nx * b * st,
                        ]
                    };
                    vec![pt_at(*t0), pt_at(*t1)]
                } else {
                    vec![]
                }
            }
            Self::Spline { curve, .. } => vec![
                curve.point_at(0.0),
                curve.point_at(1.0),
            ],
            Self::Circle { .. } | Self::InfLine { .. } => vec![],
        }
    }
}
pub fn is_trim_boundary_entity(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::Line(_)
            | EntityType::Arc(_)
            | EntityType::Circle(_)
            | EntityType::Ellipse(_)
            | EntityType::Ray(_)
            | EntityType::XLine(_)
            | EntityType::Spline(_)
            | EntityType::LwPolyline(_)
            | EntityType::Polyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Polyline3D(_)
    )
}
fn build_geos(entities: &[EntityType]) -> Vec<Geo> {
    let mut out = Vec::new();
    for e in entities {
        let h = e.common().handle;
        match e {
            // A polyline acts as a boundary through its constituent edges, so
            // a Line/Arc/… can be trimmed against it. Explode into Line + Arc
            // segments and tag each with the polyline's own handle (so trim
            // still excludes it as the click target).
            EntityType::LwPolyline(_)
            | EntityType::Polyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Polyline3D(_) => {
                for seg in crate::modules::draw::modify::explode::explode_polyline_segments(e) {
                    if let Some(g) = geo_from_entity(h, &seg) {
                        out.push(g);
                    }
                }
            }
            _ => {
                if let Some(g) = geo_from_entity(h, e) {
                    out.push(g);
                }
            }
        }
    }
    out
}

/// Whether an entity is a polyline on a tilted plane. Its vertices are in its own
/// frame, not plan coordinates, and it has no single plan curve, so the plan-view
/// edit commands refuse it instead of reading the wrong numbers.
pub(crate) fn lies_on_tilted_plane(entity: &EntityType) -> bool {
    matches!(entity, EntityType::LwPolyline(p) if p.normal.x.abs() > 1e-12 || p.normal.y.abs() > 1e-12)
}

/// The plan-view curve an edge takes in trimming: the shared converter's, or,
/// for a straight edge that slopes, its endpoints projected straight down
/// (UCS projection). The converter has no plan shape for a sloped line, since
/// its plane is upright, so without this such an edge would be silently ignored.
/// A vertical edge has no plan shape at all and still gives none.
fn plan_curve(entity: &EntityType) -> Option<Curve> {
    if let Some(curve) = entity_curve_xy(entity) {
        return Some(curve);
    }
    match entity {
        EntityType::Line(line) => {
            let start = [line.start.x, line.start.y];
            let end = [line.end.x, line.end.y];
            let (dx, dy) = (end[0] - start[0], end[1] - start[1]);
            (dx * dx + dy * dy > 0.0)
                .then(|| Curve::Line(kernel::geom2d::Line { start, end }))
        }
        _ => None,
    }
}

/// Tolerance for a height to count as the same plane.
const FLAT_TOLERANCE: f64 = 1e-9;

/// The height of an edge that lies flat, in a plane z = h: a line that does
/// not slope, an arc or circle whose normal is Z (its centre's height), or a
/// polyline (its elevation). None for an edge that is not flat, or whose
/// height is not read here.
fn flat_height(entity: &EntityType) -> Option<f64> {
    fn z_normal(normal: Vector3) -> bool {
        normal.x.abs() <= FLAT_TOLERANCE && normal.y.abs() <= FLAT_TOLERANCE
    }
    match entity {
        EntityType::Line(line) => {
            ((line.start.z - line.end.z).abs() <= FLAT_TOLERANCE).then_some(line.start.z)
        }
        EntityType::Arc(arc) if z_normal(arc.normal) => Some(arc.center.z),
        EntityType::Circle(circle) if z_normal(circle.normal) => Some(circle.center.z),
        EntityType::Ellipse(ellipse) if z_normal(ellipse.normal) => Some(ellipse.center.z),
        EntityType::Spline(spline) if spline_is_horizontal(spline) => spline
            .control_points
            .first()
            .or_else(|| spline.fit_points.first())
            .map(|point| point.z),
        EntityType::LwPolyline(poly) => Some(poly.elevation),
        EntityType::Polyline2D(poly) if z_normal(poly.normal) => Some(poly.elevation),
        _ => None,
    }
}

/// The boundaries that take part in cutting or extending `target` under the
/// PROJMODE setting. Ucs, and a plan View, take every boundary on the drawing
/// plane as before. None keeps only the flat boundaries at the target's own
/// height, the only ones that meet it in 3D; a sloped boundary that meets the
/// target in plan cannot be checked here, so it is refused by name instead of
/// being guessed at. An oblique View would project arcs as ellipses, which the
/// trim geometry does not carry, so it is refused too.
fn projected_geos<'a>(
    all: &[EntityType],
    target: Handle,
    geos: std::borrow::Cow<'a, [Geo]>,
    mode: defaults::ProjectMode,
    view_plan: Option<bool>,
) -> Result<std::borrow::Cow<'a, [Geo]>, String> {
    use crate::modules::draw::defaults::ProjectMode;
    match mode {
        ProjectMode::Ucs => Ok(geos),
        ProjectMode::View => match view_plan {
            Some(true) => Ok(geos),
            Some(false) => Err(t!(
                "Project View needs a plan view; this view is oblique, so use UCS or None."
            )
            .into_owned()),
            None => Err(t!("Project View needs the active view; use UCS or None.").into_owned()),
        },
        ProjectMode::None => {
            let Some(target_entity) = all.iter().find(|e| e.common().handle == target) else {
                return Ok(geos);
            };
            let Some(height) = flat_height(target_entity) else {
                return Err(t!(
                    "Project None cannot check this object in 3D, since it is not flat; use UCS."
                )
                .into_owned());
            };
            let target_curve = plan_curve(target_entity);
            let mut kept = Vec::new();
            for geo in geos.iter() {
                let handle = geo_handle(geo);
                if handle == target {
                    continue;
                }
                let boundary_height = all
                    .iter()
                    .find(|e| e.common().handle == handle)
                    .and_then(flat_height);
                match boundary_height {
                    Some(z) if (z - height).abs() <= FLAT_TOLERANCE => kept.push(geo.clone()),
                    // Flat at another height: it never meets the object in 3D.
                    Some(_) => {}
                    None => {
                        let meets = match (&target_curve, geo_to_curve(geo)) {
                            (Some(target_curve), Some(boundary)) => !kernel_intersect(
                                target_curve,
                                &boundary,
                                KernelTolerance::new(CUT_TOLERANCE),
                            )
                            .is_empty(),
                            _ => true,
                        };
                        if meets {
                            return Err(t!(
                                "Project None cannot check the sloped edge that meets this object in 3D; use UCS."
                            )
                            .into_owned());
                        }
                    }
                }
            }
            Ok(std::borrow::Cow::Owned(kept))
        }
    }
}

/// Whether a view from `eye` at `target` is a plan view: it looks straight
/// down the world Z axis, so the drawing plane is the view plane.
pub fn view_is_plan(eye: DVec3, target: DVec3) -> bool {
    let direction = target - eye;
    let length = direction.length();
    length > 0.0 && direction.x.abs() <= 1e-6 * length && direction.y.abs() <= 1e-6 * length
}

/// The projection prompt for TRIM or EXTEND, showing the current setting.
fn project_prompt(command: &str) -> String {
    let current = match defaults::get_project_mode() {
        defaults::ProjectMode::None => "None",
        defaults::ProjectMode::Ucs => "Ucs",
        defaults::ProjectMode::View => "View",
    };
    crate::tf!(
        "{command}  Enter a projection option [None/Ucs/View] <{current}>:",
        command = command,
        current = current
    )
    .into_owned()
}

/// The answer at the projection prompt sets PROJMODE for this and later
/// commands. An empty answer keeps the setting; a wrong one is named.
fn apply_project_answer(text: &str) -> Result<(), String> {
    use crate::modules::draw::defaults::ProjectMode;
    let typed = text.trim();
    match typed.to_uppercase().as_str() {
        "" => Ok(()),
        "N" | "NONE" => Ok(defaults::set_project_mode(ProjectMode::None)),
        "U" | "UCS" => Ok(defaults::set_project_mode(ProjectMode::Ucs)),
        "V" | "VIEW" => Ok(defaults::set_project_mode(ProjectMode::View)),
        _ => Err(crate::tf!(
            "\"{typed}\" is not a projection; enter None, Ucs or View.",
            typed = typed
        )
        .into_owned()),
    }
}

/// Fence and Crossing pick by area, not per object, so the projection cannot
/// be applied to them here: under None, or an oblique View, they are refused.
fn area_pick_projection_refusal(view_plan: Option<bool>) -> Option<String> {
    use crate::modules::draw::defaults::ProjectMode;
    match defaults::get_project_mode() {
        ProjectMode::None => Some(
            t!("Project None works with picked edges; Fence and Crossing need UCS or View.")
                .into_owned(),
        ),
        ProjectMode::View if view_plan != Some(true) => Some(
            t!("Project View with Fence or Crossing needs a plan view.").into_owned(),
        ),
        _ => None,
    }
}

/// Convert a simple boundary entity (Line / Arc / Circle / Ray / XLine /
/// Ellipse / Spline) into a `Geo`, tagged with `h`. Returns `None` for types
/// that do not act as trim boundaries.
fn geo_from_entity(h: Handle, e: &EntityType) -> Option<Geo> {
    // The geometry itself comes from the one converter, in plan-view
    // coordinates. What is left here is only the shape of the boundary
    // record, which the edit options need to mutate — `imply_edge_geos` turns
    // a segment into an infinite line and opens an arc into a full circle,
    // neither of which a bare curve says.
    match plan_curve(e)? {
        Curve::Line(line) => Some(Geo::Line {
            handle: h,
            p1: line.start,
            p2: line.end,
        }),
        Curve::Arc(arc) => Some(Geo::Arc {
            handle: h,
            cx: arc.centre[0],
            cy: arc.centre[1],
            r: arc.radius,
            a0: arc.start_angle,
            a1: arc.end_angle,
        }),
        Curve::Circle(circle) => Some(Geo::Circle {
            handle: h,
            cx: circle.centre[0],
            cy: circle.centre[1],
            r: circle.radius,
        }),
        Curve::Ray(ray) => Some(Geo::Ray {
            handle: h,
            bx: ray.origin[0],
            by: ray.origin[1],
            dx: ray.direction[0],
            dy: ray.direction[1],
        }),
        Curve::XLine(line) => Some(Geo::InfLine {
            handle: h,
            bx: line.base[0],
            by: line.base[1],
            dx: line.direction[0],
            dy: line.direction[1],
        }),
        Curve::Ellipse(arc) => {
            let ellipse = arc.ellipse;
            if ellipse.major_radius < 1e-9 {
                return None;
            }
            let t0 = arc.start_parameter;
            let mut t1 = arc.end_parameter;
            if t1 <= t0 {
                t1 += TAU;
            }
            Some(Geo::Ellipse {
                handle: h,
                cx: ellipse.centre[0],
                cy: ellipse.centre[1],
                a: ellipse.major_radius,
                b: ellipse.minor_radius,
                nx: ellipse.major_axis[0],
                ny: ellipse.major_axis[1],
                t0,
                t1,
            })
        }
        Curve::Nurbs(curve) => Some(Geo::Spline {
            handle: h,
            curve: Box::new(curve),
        }),
        // A polyline reaches here already taken apart into its segments.
        Curve::Polyline(_) => None,
    }
}

// ── Intersection helpers ──────────────────────────────────────────────────

// ── Boundary crossings ────────────────────────────────────────────────────
//
// Every cut a trim or extend makes comes from one question: where does the
// entity being edited meet the boundaries picked as cutting edges. The kernel
// answers it for any pair of curves, so these four just describe the target as
// a `Curve` and hand it over.

/// The entity a boundary came from, so a curve is never cut by itself.
fn geo_handle(geo: &Geo) -> Handle {
    match geo {
        Geo::Line { handle, .. }
        | Geo::Arc { handle, .. }
        | Geo::Circle { handle, .. }
        | Geo::Ray { handle, .. }
        | Geo::InfLine { handle, .. }
        | Geo::Ellipse { handle, .. }
        | Geo::Spline { handle, .. } => *handle,
    }
}

/// A boundary as a kernel curve.
fn geo_to_curve(geo: &Geo) -> Option<Curve> {
    Some(match geo {
        Geo::Line { p1, p2, .. } => Curve::Line(KernelLine {
            start: *p1,
            end: *p2,
        }),
        Geo::Arc { cx, cy, r, a0, a1, .. } => Curve::Arc(KernelArc {
            centre: [*cx, *cy],
            radius: *r,
            start_angle: *a0,
            end_angle: *a1,
        }),
        Geo::Circle { cx, cy, r, .. } => Curve::Circle(KernelCircle {
            centre: [*cx, *cy],
            radius: *r,
        }),
        Geo::Ray { bx, by, dx, dy, .. } => Curve::Ray(KernelRay {
            origin: [*bx, *by],
            direction: [*dx, *dy],
        }),
        Geo::InfLine { bx, by, dx, dy, .. } => Curve::XLine(KernelXLine {
            base: [*bx, *by],
            direction: [*dx, *dy],
        }),
        Geo::Ellipse {
            cx, cy, a, b, nx, ny, t0, t1, ..
        } => Curve::Ellipse(KernelEllipseArc {
            ellipse: KernelEllipse {
                centre: [*cx, *cy],
                major_radius: *a,
                minor_radius: *b,
                major_axis: [*nx, *ny],
            },
            start_parameter: *t0,
            end_parameter: *t1,
        }),
        // Exactly, not through its sampling. The kernel intersects a NURBS by
        // subdivision against a bounding box, so a boundary spline cuts where
        // it actually runs rather than where a 64-chord approximation of it
        // does.
        Geo::Spline { curve, .. } => Curve::Nurbs((**curve).clone()),
    })
}

#[cfg(test)]
thread_local! {
    /// Boundaries that `cut_params` has scanned on this thread. The tests read it
    /// to bound the work a cut takes, not its wall time.
    static CUT_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The boundaries scanned by cuts on this thread so far (tests only).
#[cfg(test)]
pub(crate) fn cut_tests_made() -> usize {
    CUT_TESTS.with(|count| count.get())
}

/// Where `target` is cut by every boundary except its own entity, as
/// parameters along it in `0..=1`.
fn cut_params(target: &Curve, handle: Handle, geos: &[Geo]) -> Vec<f64> {
    #[cfg(test)]
    CUT_TESTS.with(|count| count.set(count.get() + geos.len()));
    let tolerance = KernelTolerance::new(CUT_TOLERANCE);
    // A bounded target's parameters are pinned to its own span, as every
    // caller here expects. An unbounded one — a ray shot out to find the
    // nearest boundary — has to keep whatever it comes back with, since the
    // whole point is how far away the crossing is.
    let bounded = matches!(target.extent(), KernelExtent::Bounded);
    let mut ts: Vec<f64> = geos
        .iter()
        .filter(|geo| geo_handle(geo) != handle)
        .filter_map(geo_to_curve)
        .flat_map(|boundary| {
            kernel_intersect(target, &boundary, tolerance)
                .into_iter()
                .map(|hit| if bounded { hit.t_a.clamp(0.0, 1.0) } else { hit.t_a })
                .collect::<Vec<_>>()
        })
        .collect();

    // ── Endpoint contact detection ──
    // When a boundary entity terminates on (or within snap tolerance of) the
    // target curve, register that contact point as a cut parameter.
    const ENDPOINT_TOLERANCE: f64 = CUT_TOLERANCE;
    let mut contacts = Vec::new();

    for geo in geos.iter().filter(|g| geo_handle(g) != handle) {
        // 1. Boundary endpoints touching target
        for pt in geo.endpoints() {
            let t = target.parameter_at(pt);
            let valid_t = if bounded {
                let slack = CUT_TOLERANCE;
                if (-slack..=1.0 + slack).contains(&t) {
                    Some(t.clamp(0.0, 1.0))
                } else {
                    None
                }
            } else {
                Some(t)
            };

            if let Some(t_cand) = valid_t {
                let proj = target.point_at(t_cand);
                let dx = pt[0] - proj[0];
                let dy = pt[1] - proj[1];
                if (dx * dx + dy * dy) <= ENDPOINT_TOLERANCE * ENDPOINT_TOLERANCE {
                    contacts.push(t_cand);
                }
            }
        }

        // 2. Target endpoints touching boundary
        if bounded && !target.is_closed() {
            if let Some(boundary_curve) = geo_to_curve(geo) {
                let boundary_bounded = matches!(boundary_curve.extent(), KernelExtent::Bounded);
                for &t_end in &[0.0, 1.0] {
                    let pt = target.point_at(t_end);
                    let u = boundary_curve.parameter_at(pt);
                    let valid_u = if boundary_bounded {
                        let slack = CUT_TOLERANCE;
                        if (-slack..=1.0 + slack).contains(&u) {
                            Some(u.clamp(0.0, 1.0))
                        } else {
                            None
                        }
                    } else {
                        Some(u)
                    };
                    if let Some(u_cand) = valid_u {
                        let proj = boundary_curve.point_at(u_cand);
                        let dx = pt[0] - proj[0];
                        let dy = pt[1] - proj[1];
                        if (dx * dx + dy * dy) <= ENDPOINT_TOLERANCE * ENDPOINT_TOLERANCE {
                            contacts.push(t_end);
                        }
                    }
                }
            }
        }
    }

    // Prioritize exact endpoint contact parameters over raw ray intersections,
    // ensuring trimmed endpoints match boundary endpoints down to machine precision.
    let is_closed = target.is_closed();
    for t_contact in contacts {
        if let Some(pos) = ts.iter().position(|&t| {
            let diff = (t - t_contact).abs();
            let cyclic = if is_closed { diff.min(1.0 - diff) } else { diff };
            cyclic < 1e-6
        }) {
            ts[pos] = t_contact;
        } else {
            ts.push(t_contact);
        }
    }

    ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    ts.dedup_by(|a, b| {
        let diff = (*a - *b).abs();
        let cyclic = if is_closed { diff.min(1.0 - diff) } else { diff };
        cyclic < 1e-6
    });

    // For closed curves, ensure the first and last cuts don't duplicate across the 0/1 seam
    if is_closed && ts.len() >= 2 {
        let seam_diff = (ts[ts.len() - 1] - (ts[0] + 1.0)).abs();
        if seam_diff < 1e-6 {
            ts.pop();
        }
    }

    ts
}

/// A Ray entity as the kernel curve it is, so its parameter is the ray's own
/// rather than a fraction of some invented length.
fn ray_curve(r: &RayEnt) -> Curve {
    Curve::Ray(KernelRay {
        origin: [r.base_point.x, r.base_point.y],
        direction: [r.direction.x, r.direction.y],
    })
}

/// An XLine entity as the kernel curve it is.
fn xline_curve(x: &XLineEnt) -> Curve {
    Curve::XLine(KernelXLine {
        base: [x.base_point.x, x.base_point.y],
        direction: [x.direction.x, x.direction.y],
    })
}

/// How close two points have to be to count as a crossing.
///
/// Loose enough that a boundary drawn to meet an entity still registers when
/// its endpoint is a rounding step away, which is the usual case in a drawing
/// that was snapped together rather than computed.
const CUT_TOLERANCE: f64 = 1e-7;

fn line_seg_ts(ax: f64, ay: f64, bx: f64, by: f64, target: Handle, geos: &[Geo]) -> Vec<f64> {
    cut_params(
        &Curve::Line(KernelLine {
            start: [ax, ay],
            end: [bx, by],
        }),
        target,
        geos,
    )
}

fn polyline_seg_ts(
    p0: [f64; 2],
    p1: [f64; 2],
    bulge: f64,
    target: Handle,
    geos: &[Geo],
) -> Vec<f64> {
    if let Some(ba) = BulgeArc::from_bulge(p0, p1, bulge) {
        let (from, to) = if ba.sweep >= 0.0 {
            (ba.start_angle, ba.start_angle + ba.sweep)
        } else {
            (ba.end_angle, ba.end_angle - ba.sweep)
        };
        let arc_curve = Curve::Arc(KernelArc {
            centre: ba.center,
            radius: ba.radius,
            start_angle: from,
            end_angle: to,
        });
        let ts = cut_params(&arc_curve, target, geos);
        let mut u_ts: Vec<f64> = if ba.sweep >= 0.0 {
            ts
        } else {
            ts.into_iter().map(|t| (1.0 - t).clamp(0.0, 1.0)).collect()
        };
        u_ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        u_ts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        u_ts
    } else {
        line_seg_ts(p0[0], p0[1], p1[0], p1[1], target, geos)
    }
}

fn arc_seg_ts(
    cx: f64,
    cy: f64,
    r: f64,
    a0: f64,
    a1: f64,
    target: Handle,
    geos: &[Geo],
) -> Vec<f64> {
    cut_params(
        &Curve::Arc(KernelArc {
            centre: [cx, cy],
            radius: r,
            start_angle: a0,
            end_angle: a1,
        }),
        target,
        geos,
    )
}

#[allow(clippy::too_many_arguments)]
fn ellipse_seg_ts(
    cx: f64,
    cy: f64,
    a: f64,
    b: f64,
    nx: f64,
    ny: f64,
    t0: f64,
    t1: f64,
    target: Handle,
    geos: &[Geo],
) -> Vec<f64> {
    cut_params(
        &Curve::Ellipse(KernelEllipseArc {
            ellipse: KernelEllipse {
                centre: [cx, cy],
                major_radius: a,
                minor_radius: b,
                major_axis: [nx, ny],
            },
            start_parameter: t0,
            end_parameter: t1,
        }),
        target,
        geos,
    )
}

/// Cuts on a spline, solved against the true curve rather than a sampling of
/// it. The kernel subdivides and converges, so a cut lands where the boundary
/// actually crosses instead of where a fixed number of samples said it did.
fn spline_seg_ts(spl: &SplineEnt, target: Handle, geos: &[Geo]) -> Vec<f64> {
    let Some(curve) = spline_to_nurbs(spl) else {
        return vec![];
    };
    spline_seg_ts_on(spl, &curve, target, geos)
}

/// [`spline_seg_ts`] on a curve already built from `spl`.
fn spline_seg_ts_on(spl: &SplineEnt, curve: &NurbsCurve, target: Handle, geos: &[Geo]) -> Vec<f64> {
    // Cutting edges are plan-view curves, which meet a spline exactly only when
    // the spline is flat on the drawing plane. Off it, no cut is reported.
    if !spline_is_horizontal(spl) {
        return vec![];
    }
    cut_params(&Curve::Nurbs(curve.clone()), target, geos)
}

/// The pick's place along `curve`, the spline built once for this cursor event,
/// as a fraction of its domain.
fn spline_pick_rel(curve: &NurbsCurve, px: f64, py: f64) -> f64 {
    let (t0, t1) = curve.domain();
    t_to_rel(spline_nearest_t_on(curve, px, py), t0, t1)
}

/// Trim an Ellipse entity. Returns the surviving ellipse-arc segments.
fn trim_ellipse(orig: &EllipseEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let t0 = orig.start_parameter;
    let mut t1 = orig.end_parameter;
    if t1 <= t0 {
        t1 += TAU;
    }
    let span = t1 - t0;
    let angle_at = |t: f64| t0 + span * t;

    // A closed ellipse has no ends for `trim_intervals` to anchor on. Handing
    // it one makes it invent cuts at the parameter seam, so the survivor comes
    // back as two arcs either side of the seam instead of one joined across
    // it — and if the click lands in the wrapping piece, the wrong side goes.
    // Circles avoid this by treating the cuts cyclically; see `trim_circle`.
    if (span - TAU).abs() < 1e-9 {
        if ts.len() < 2 {
            return vec![];
        }
        let click = t_click.rem_euclid(1.0);
        // The gap holding the click, with the last one wrapping past 1.0 back
        // to the first cut.
        let gap = (0..ts.len()).find_map(|i| {
            let from = ts[i];
            let to = if i + 1 < ts.len() {
                ts[i + 1]
            } else {
                ts[0] + 1.0
            };
            let holds = |t: f64| t >= from && t < to;
            (holds(click) || holds(click + 1.0)).then_some((from, to))
        });
        let Some((from, to)) = gap else {
            return vec![];
        };
        // The survivor runs from the far edge of the removed gap all the way
        // round to its near edge. Leaving the end below the start is what
        // signals the wrap to everything downstream.
        let mut e = orig.clone();
        e.common.handle = Handle::NULL;
        e.start_parameter = angle_at(to % 1.0);
        e.end_parameter = angle_at(from % 1.0);
        return vec![EntityType::Ellipse(e)];
    }

    let major_radius = orig.major_axis.x.hypot(orig.major_axis.y);
    if major_radius < 1e-9 {
        return vec![];
    }
    let curve = Curve::Ellipse(KernelEllipseArc {
        ellipse: KernelEllipse {
            centre: [orig.center.x, orig.center.y],
            major_radius,
            minor_radius: major_radius * orig.minor_axis_ratio,
            major_axis: [
                orig.major_axis.x / major_radius,
                orig.major_axis.y / major_radius,
            ],
        },
        start_parameter: t0,
        end_parameter: t1,
    });
    trim_intervals(&curve, ts, t_click)
        .into_iter()
        .filter_map(|(ta, tb)| {
            if (tb - ta).abs() < 1e-6 {
                return None;
            }
            let mut e = orig.clone();
            e.common.handle = Handle::NULL;
            e.start_parameter = angle_at(ta);
            e.end_parameter = angle_at(tb);
            Some(EntityType::Ellipse(e))
        })
        .collect()
}

/// Extend an Ellipse arc to the nearest boundary (along the arc direction).
fn extend_ellipse(orig: &EllipseEnt, t_click: f64, geos: &[Geo]) -> Option<EntityType> {
    let t0 = orig.start_parameter;
    let mut t1 = orig.end_parameter;
    if t1 <= t0 {
        t1 += TAU;
    }
    let span = t1 - t0;
    if span >= TAU - 1e-9 {
        return None; // a closed ellipse has no end
    }
    let a = (orig.major_axis.x.powi(2) + orig.major_axis.y.powi(2)).sqrt();
    if a < 1e-9 {
        return None;
    }
    let b = a * orig.minor_axis_ratio;
    let (nx, ny) = (orig.major_axis.x / a, orig.major_axis.y / a);
    let cx = orig.center.x;
    let cy = orig.center.y;
    // Crossings around the FULL period, re-expressed relative to the arc's own
    // span exactly as extend_arc does: t in [0,1] lies on the arc, t > 1 walks
    // past its end and wraps round toward its start.
    let ts: Vec<f64> = ellipse_seg_ts(cx, cy, a, b, nx, ny, t0, t0 + TAU, orig.common.handle, geos)
        .into_iter()
        .map(|t| t * TAU / span)
        .collect();
    let extend_end = t_click >= 0.5;

    let best = if extend_end {
        // First crossing past the end.
        ts.iter()
            .copied()
            .filter(|&t| t > 1.0 + 1e-6)
            .min_by(|x, y| x.partial_cmp(y).unwrap())
    } else {
        // First crossing before the start: the largest wrapped t outside the arc.
        ts.iter()
            .copied()
            .filter(|&t| t > 1.0 + 1e-6)
            .max_by(|x, y| x.partial_cmp(y).unwrap())
    };

    let best_t = best?;
    let new_param = t0 + span * best_t;
    let mut e = orig.clone();
    e.common.handle = Handle::NULL;
    if extend_end {
        e.end_parameter = new_param;
    } else {
        e.start_parameter = new_param;
    }
    Some(EntityType::Ellipse(e))
}

// ── Spline trim / extend ──────────────────────────────────────────────────

/// Trim a Spline entity. Returns surviving spline pieces (one or two).
fn trim_spline(spl: &SplineEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let Some(curve) = spline_to_nurbs(spl) else {
        return vec![];
    };
    let (t0, t1) = curve.domain();
    let closed = curve.is_closed();
    let curve = Curve::Nurbs(curve);

    // A closed spline's cuts are cyclic. When the removed gap holds the start
    // point, the kept arc runs from the first cut to the last one; the open
    // split would instead keep the piece before the first cut.
    let spans = match closed.then(|| closed_gap_keep(ts, t_click)).flatten() {
        Some(span) => vec![span],
        None => trim_intervals(&curve, ts, t_click),
    };
    let piece_between = |ta: f64, tb: f64| -> Option<SplineEnt> {
        let t_lo = t0 + ta * (t1 - t0);
        let t_hi = t0 + tb * (t1 - t0);
        if t_hi - t_lo < 1e-9 {
            return None;
        }
        let mut piece = spline_span(spl, t_lo, t_hi);
        // A piece of a closed spline is an open curve.
        piece.flags.closed = false;
        piece.flags.periodic = false;
        Some(piece)
    };
    // Kept arcs on both sides of the start point meet at the seam: they are one
    // open spline from the later arc round the seam to the earlier one, as BREAK
    // joins them, not two pieces.
    if closed && spans.len() == 2 && spans[0].0 <= 1e-9 && spans[1].1 >= 1.0 - 1e-9 {
        if let (Some(left), Some(right)) = (
            piece_between(spans[0].0, spans[0].1),
            piece_between(spans[1].0, spans[1].1),
        ) {
            if let Some(joined) = join_seam_sides(&right, &left) {
                return vec![EntityType::Spline(joined)];
            }
            return vec![EntityType::Spline(left), EntityType::Spline(right)];
        }
    }
    spans
        .into_iter()
        .filter_map(|(ta, tb)| piece_between(ta, tb).map(EntityType::Spline))
        .collect()
}

/// The two sides of a closed spline's seam, `right` ending at the seam and
/// `left` starting there, as one open spline. Each side is built through
/// `nurbs3`, the same constructor the spline's own curve uses, and clamped at its
/// seam end (an exact change of description) so the kernel's join can meet
/// them there. `None` when the sides do not meet or cannot be joined.
fn join_seam_sides(right: &SplineEnt, left: &SplineEnt) -> Option<SplineEnt> {
    use kernel::space::source_join::join_nurbs_curves;
    let side = |spl: &SplineEnt| crate::entities::spline::nurbs3(spl)?.clamped_ends();
    let joined = join_nurbs_curves(&side(right)?, &side(left)?, 1e-9)?;
    let mut spline = right.clone();
    spline.degree = joined.degree() as i32;
    spline.control_points = joined
        .control_points()
        .iter()
        .map(|p| Vector3::new(p[0], p[1], p[2]))
        .collect();
    spline.knots = joined.knots().to_vec();
    spline.weights = joined.weights().to_vec();
    spline.fit_points.clear();
    spline.flags.rational = joined.is_rational();
    spline.flags.planar = kernel::space::are_coplanar(joined.control_points(), &[]);
    spline.begin_tangent = Vector3::new(0.0, 0.0, 0.0);
    spline.end_tangent = Vector3::new(0.0, 0.0, 0.0);
    Some(spline)
}

/// For a closed curve cut at the relative parameters `ts`, the kept span
/// `(first, last)` when the gap holding `t_click` wraps past the start point:
/// the arc from the first cut to the last. `None` when that gap does not wrap,
/// or when there are fewer than two cuts.
fn closed_gap_keep(ts: &[f64], t_click: f64) -> Option<(f64, f64)> {
    let mut cuts: Vec<f64> = ts.iter().map(|t| t.clamp(0.0, 1.0)).collect();
    cuts.sort_by(f64::total_cmp);
    let (first, last) = (*cuts.first()?, *cuts.last()?);
    if cuts.len() < 2 {
        return None;
    }
    let click = t_click.rem_euclid(1.0);
    (click < first || click >= last).then_some((first, last))
}

/// The part of `spl` between the knot values `t_lo` and `t_hi`, cut exactly at
/// both ends.
fn spline_span(spl: &SplineEnt, t_lo: f64, t_hi: f64) -> SplineEnt {
    // Cut away everything before the interval, then everything after it,
    // leaving [t_lo, t_hi]. Either cut is a no-op when the interval already
    // reaches that end of the curve — dropping the piece there would delete
    // the half the user meant to keep.
    let after_low = match spline_cut(spl, t_lo) {
        Some((_, right)) => right,
        None => spl.clone(),
    };
    match spline_cut(&after_low, t_hi) {
        Some((middle, _)) => middle,
        // The interval reaches the far end, so nothing is left to cut.
        None => after_low,
    }
}

/// Extend a Spline toward the nearest boundary beyond the end nearer the pick.
///
/// AutoCAD's rule: the end leaves along its end tangent in a straight line to
/// the boundary. The extension adds `degree` control points stepping from the
/// old end to the boundary point on that tangent, evenly spaced, so the new
/// span is a straight line. The knot at the old end drops to multiplicity
/// `degree` and the end knot moves one old span further, which keeps every
/// point of the original span unchanged. The result is a control-vertex spline.
/// A closed spline has no end to extend; when the tangent misses every boundary,
/// `None` is returned and the caller refuses.
fn extend_spline(spl: &SplineEnt, t_click: f64, geos: &[Geo]) -> Option<EntityType> {
    if spl.flags.closed || spl.flags.periodic || !spline_is_horizontal(spl) {
        return None;
    }
    let curve = spline_to_nurbs(spl)?;
    let extend_end = t_click >= 0.5;
    // Work on the end being extended, so "beyond the end" is always the
    // increasing-parameter direction of `base`.
    let base = if extend_end {
        curve
    } else {
        curve.reversed()
    };
    let degree = base.degree();
    let controls = base.control_points().to_vec();
    let weights = base.weights().to_vec();
    let knots = base.knots().to_vec();
    let n = controls.len();
    if degree == 0 || n < 2 || weights.len() != n {
        return None;
    }
    // The clamped end is `degree + 1` copies of the last knot, preceded by an
    // earlier knot. Anything else is not an end this rule can extend.
    let tail = degree + 1;
    if knots.len() < tail + 1 {
        return None;
    }
    let (_, t1) = base.domain();
    let split = knots.len() - tail;
    let previous = knots[split - 1];
    if knots[split..].iter().any(|knot| *knot != t1) || !(previous < t1) {
        return None;
    }
    let span = t1 - previous;
    if !(span.is_finite() && span > 0.0) {
        return None;
    }

    let end = controls[n - 1];
    let before = controls[n - 2];
    let leg = [end[0] - before[0], end[1] - before[1]];
    let leg_len = leg[0].hypot(leg[1]);
    if !(leg_len.is_finite() && leg_len > 1e-12) {
        return None;
    }
    let direction = [leg[0] / leg_len, leg[1] / leg_len];
    let shot = Curve::Ray(KernelRay {
        origin: end,
        direction,
    });
    let reach = cut_params(&shot, spl.common.handle, geos)
        .into_iter()
        .filter(|&t| t > 1e-6)
        .reduce(f64::min)?;
    let far = [end[0] + direction[0] * reach, end[1] + direction[1] * reach];

    let mut new_controls = controls;
    let mut new_weights = weights.clone();
    let last_weight = weights[n - 1];
    for step in 1..=degree {
        let f = step as f64 / degree as f64;
        new_controls.push([end[0] + (far[0] - end[0]) * f, end[1] + (far[1] - end[1]) * f]);
        new_weights.push(last_weight);
    }
    let mut new_knots: Vec<f64> = knots[..split].to_vec();
    new_knots.extend(std::iter::repeat(t1).take(degree));
    new_knots.extend(std::iter::repeat(t1 + span).take(tail));
    let extended = NurbsCurve::new_strict(degree, new_controls, new_knots, new_weights)?;
    let kept = if extend_end {
        extended
    } else {
        extended.reversed()
    };
    let mut replacement = nurbs_to_spline(&kept, spl);
    replacement.weights = kept.weights().to_vec();
    Some(EntityType::Spline(replacement))
}

// ── Trim helpers ──────────────────────────────────────────────────────────

fn trim_intervals(curve: &Curve, ts: &[f64], t_click: f64) -> Vec<(f64, f64)> {
    kernel_trim_spans(
        curve,
        ts,
        t_click,
        KernelTolerance::new(CUT_TOLERANCE),
    )
    .into_iter()
    .map(|span| (span[0], span[1]))
    .collect()
}

/// Trim a Line entity. Returns the surviving line segments.
/// The elevation of a 3D line at its parameter `t` (0 at start, 1 at end). The
/// plan cut and the elevation share this one parameter, since the map is affine.
fn line_z_at(orig: &LineEnt, t: f64) -> f64 {
    orig.start.z + t * (orig.end.z - orig.start.z)
}

fn trim_line(orig: &LineEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let p1 = [orig.start.x, orig.start.y];
    let p2 = [orig.end.x, orig.end.y];
    let curve = Curve::Line(KernelLine { start: p1, end: p2 });
    trim_intervals(&curve, ts, t_click)
        .into_iter()
        .filter_map(|(ta, tb)| {
            let a = lerp2(p1, p2, ta);
            let b = lerp2(p1, p2, tb);
            if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-6 {
                return None;
            }
            let mut l = orig.clone();
            l.common.handle = Handle::NULL;
            l.start = Vector3::new(a[0], a[1], line_z_at(orig, ta));
            l.end = Vector3::new(b[0], b[1], line_z_at(orig, tb));
            Some(EntityType::Line(l))
        })
        .collect()
}

/// Extend a clicked Arc end along its circle to the nearest boundary
/// crossing (#409). `t_click` ∈ [0,1] within the current span picks the end:
/// ≥ 0.5 extends the end angle CCW, < 0.5 extends the start angle CW.
fn extend_arc(orig: &ArcEnt, t_click: f64, geos: &[Geo]) -> Option<EntityType> {
    let cx = orig.center.x;
    let cy = orig.center.y;
    let r = orig.radius;
    if r < 1e-9 {
        return None;
    }
    let a0 = orig.start_angle;
    let a1 = orig.end_angle;
    let span = {
        let s = norm(a1) - norm(a0);
        if s <= 0.0 {
            s + TAU
        } else {
            s
        }
    };
    if span >= TAU - 1e-9 {
        return None; // already a full circle
    }
    // Boundary crossings around the FULL circle, then re-expressed relative
    // to the arc's own span: t ∈ [0,1] lies on the arc, t > 1 walks CCW past
    // the end and wraps around toward the start.
    let ts: Vec<f64> = arc_seg_ts(cx, cy, r, a0, a0 + TAU, orig.common.handle, geos)
        .into_iter()
        .map(|t| t * TAU / span)
        .collect();
    let extend_end = t_click >= 0.5;
    let best = if extend_end {
        // First crossing CCW past the end.
        ts.iter()
            .copied()
            .filter(|&t| t > 1.0 + 1e-6)
            .min_by(|x, y| x.partial_cmp(y).unwrap())
    } else {
        // First crossing CW before the start — in wrapped span-relative
        // coordinates that is the LARGEST t outside the arc.
        ts.iter()
            .copied()
            .filter(|&t| t > 1.0 + 1e-6)
            .max_by(|x, y| x.partial_cmp(y).unwrap())
    }?;
    // Stored in one turn, as AutoCAD keeps arc angles.
    let ang = norm(norm(a0) + span * best);
    let mut a = orig.clone();
    a.common.handle = Handle::NULL;
    if extend_end {
        a.end_angle = ang;
    } else {
        a.start_angle = ang;
    }
    Some(EntityType::Arc(a))
}

/// Trim an Arc entity. Returns the surviving arc segments.
fn trim_arc(orig: &ArcEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let a0 = orig.start_angle;
    let a1 = orig.end_angle;
    let span = {
        let s = norm(a1) - norm(a0);
        if s <= 0.0 {
            s + TAU
        } else {
            s
        }
    };
    // Stored in one turn, as AutoCAD keeps arc angles.
    let angle_at = |t: f64| norm(norm(a0) + span * t);
    let curve = Curve::Arc(KernelArc {
        centre: [orig.center.x, orig.center.y],
        radius: orig.radius,
        start_angle: a0,
        end_angle: a1,
    });

    trim_intervals(&curve, ts, t_click)
        .into_iter()
        .filter_map(|(ta, tb)| {
            if (tb - ta).abs() < 1e-6 {
                return None;
            }
            let mut a = orig.clone();
            a.common.handle = Handle::NULL;
            a.start_angle = angle_at(ta);
            a.end_angle = angle_at(tb);
            Some(EntityType::Arc(a))
        })
        .collect()
}

/// Trim a clicked Circle. A full circle has no endpoints, so it needs ≥2
/// boundary crossings: the arc segment containing the click is removed and the
/// circle becomes a single Arc spanning the rest. With fewer than two crossings
/// there is nothing to cut, so an empty result leaves the circle unchanged.
///
/// `ts` are the cut parameters in [0,1) around the circle (angle / TAU), sorted.
fn trim_circle(orig: &CircleEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    if ts.len() < 2 {
        return vec![];
    }
    let tc = t_click.rem_euclid(1.0);
    // Find the cyclic gap (ta, tb) between adjacent cuts that holds the click;
    // the last gap wraps past 1.0 back to the first cut.
    let n = ts.len();
    let mut removed: Option<(f64, f64)> = None;
    for i in 0..n {
        let ta = ts[i];
        let tb = if i + 1 < n { ts[i + 1] } else { ts[0] + 1.0 };
        if (tc >= ta && tc < tb) || (tc + 1.0 >= ta && tc + 1.0 < tb) {
            removed = Some((ta, tb));
            break;
        }
    }
    let (ta, tb) = match removed {
        Some(g) => g,
        None => return vec![],
    };

    // Surviving arc runs CCW from the far edge of the removed gap all the way
    // around to its near edge.
    let mut arc = ArcEnt::new();
    arc.common = orig.common.clone();
    arc.common.handle = Handle::NULL;
    arc.center = orig.center;
    arc.radius = orig.radius;
    arc.thickness = orig.thickness;
    arc.normal = orig.normal;
    arc.start_angle = (tb % 1.0) * TAU;
    arc.end_angle = (ta % 1.0) * TAU;
    vec![EntityType::Arc(arc)]
}

/// Extract a sub-polyline between parameter `s0` and `s1` (`s0 < s1`).
/// Preserves and proportionally scales arc bulges on partial segments.
fn extract_sub_polyline(poly: &LwPolyline, s0: f64, s1: f64) -> Option<LwPolyline> {
    if s1 <= s0 + 1e-9 {
        return None;
    }
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }
    let closed = poly.is_closed;
    let seg_count = if closed { n } else { n - 1 };
    if seg_count == 0 {
        return None;
    }

    let vx = |i: usize| -> [f64; 2] {
        let v = &poly.vertices[i % n];
        [v.location.x, v.location.y]
    };
    let seg_bulge = |i: usize| -> f64 {
        poly.vertices[i % n].bulge
    };

    let mut raw_verts: Vec<(f64, f64, f64)> = Vec::new();
    let mut curr = s0;
    while curr < s1 - 1e-9 {
        let seg_idx_unwrapped = curr.floor() as usize;
        let next_int = (seg_idx_unwrapped + 1) as f64;
        let end_curr = s1.min(next_int);
        let seg = seg_idx_unwrapped % seg_count;
        let u_a = (curr - seg_idx_unwrapped as f64).clamp(0.0, 1.0);
        let u_b = (end_curr - seg_idx_unwrapped as f64).clamp(0.0, 1.0);
        if u_b > u_a + 1e-9 {
            let p0 = vx(seg);
            let p1 = vx(seg + 1);
            let b = seg_bulge(seg);
            let (start_pt, sub_bulge) = if let Some(ba) = BulgeArc::from_bulge(p0, p1, b) {
                let sp = ba.sample(u_a);
                let sub_b = if (u_a - 0.0).abs() < 1e-9 && (u_b - 1.0).abs() < 1e-9 {
                    b
                } else {
                    let sweep = ba.sweep * (u_b - u_a);
                    (sweep * 0.25).tan()
                };
                (sp, sub_b)
            } else {
                let sp = [
                    p0[0] + u_a * (p1[0] - p0[0]),
                    p0[1] + u_a * (p1[1] - p0[1]),
                ];
                (sp, 0.0)
            };
            raw_verts.push((start_pt[0], start_pt[1], sub_bulge));
        }
        curr = end_curr;
    }

    // End point of the last sub-segment
    let end_pt = {
        let seg_idx_unwrapped = (s1 - 1e-9).floor() as usize;
        let seg = seg_idx_unwrapped % seg_count;
        let u = (s1 - seg_idx_unwrapped as f64).clamp(0.0, 1.0);
        let p0 = vx(seg);
        let p1 = vx(seg + 1);
        let b = seg_bulge(seg);
        if let Some(ba) = BulgeArc::from_bulge(p0, p1, b) {
            ba.sample(u)
        } else {
            [p0[0] + u * (p1[0] - p0[0]), p0[1] + u * (p1[1] - p0[1])]
        }
    };
    raw_verts.push((end_pt[0], end_pt[1], 0.0));

    // Filter out coincident consecutive points to prevent degenerate zero-length segments
    let mut clean_verts: Vec<(f64, f64, f64)> = Vec::new();
    for (x, y, b) in raw_verts {
        if let Some(last) = clean_verts.last_mut() {
            if (last.0 - x).hypot(last.1 - y) < 1e-6 {
                if last.2 == 0.0 {
                    last.2 = b;
                }
                continue;
            }
        }
        clean_verts.push((x, y, b));
    }

    if let Some(last) = clean_verts.last_mut() {
        last.2 = 0.0;
    }

    if clean_verts.len() < 2 {
        return None;
    }

    let mut new_poly = poly.clone();
    new_poly.common.handle = Handle::NULL;
    new_poly.is_closed = false;
    new_poly.vertices = clean_verts
        .into_iter()
        .map(|(x, y, b)| {
            let mut v = LwVertex::from_coords(x, y);
            v.bulge = b;
            v
        })
        .collect();
    Some(new_poly)
}

/// Kernel curve for one LwPolyline segment.
///
/// The boolean tells whether the kernel curve runs opposite to the polyline's
/// own segment direction. Negative-bulge arcs are represented by the kernel as
/// a positive-sweep arc, so their intersection parameter has to be reversed
/// back to the polyline's local 0..1 parameter.
fn lwpoly_segment_curve(
    poly: &LwPolyline,
    segment: usize,
) -> Option<(Curve, bool)> {
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }

    let a = &poly.vertices[segment % n];
    let b = &poly.vertices[(segment + 1) % n];

    let p0 = [a.location.x, a.location.y];
    let p1 = [b.location.x, b.location.y];

    if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) < 1e-12 {
        return None;
    }

    if let Some(arc) = BulgeArc::from_bulge(p0, p1, a.bulge) {
        if arc.sweep >= 0.0 {
            Some((
                Curve::Arc(KernelArc {
                    centre: arc.center,
                    radius: arc.radius,
                    start_angle: arc.start_angle,
                    end_angle: arc.start_angle + arc.sweep,
                }),
                false,
            ))
        } else {
            Some((
                Curve::Arc(KernelArc {
                    centre: arc.center,
                    radius: arc.radius,
                    start_angle: arc.end_angle,
                    end_angle: arc.end_angle - arc.sweep,
                }),
                true,
            ))
        }
    } else {
        Some((
            Curve::Line(KernelLine {
                start: p0,
                end: p1,
            }),
            false,
        ))
    }
}

/// Global polyline parameters at which non-adjacent segments of the same
/// polyline intersect.
///
/// Segment neighbours are deliberately excluded: their common vertex is a
/// normal polyline vertex, not a self-intersection. A polyline cuts itself
/// only when it is one of the cutting edges.
fn lwpoly_self_cut_params(poly: &LwPolyline, geos: &[Geo]) -> Vec<f64> {
    let n = poly.vertices.len();
    if n < 3 || !geos.iter().any(|geo| geo.handle() == poly.common.handle) {
        return Vec::new();
    }

    let closed = poly.is_closed;
    let segment_count = if closed { n } else { n - 1 };
    let total = segment_count as f64;

    let mut cuts = Vec::new();

    // Each segment with its box. Only segments whose boxes meet are intersected:
    // the boxes are swept in x, so an ordinary polyline costs about linear work
    // instead of a kernel test for every pair of segments.
    const BOX_SLOP: f64 = 1e-6;
    let segments: Vec<Option<(Curve, bool, ([f64; 2], [f64; 2]))>> = (0..segment_count)
        .map(|i| {
            let (curve, reverse) = lwpoly_segment_curve(poly, i)?;
            let bounds = analytic_curve_bounds(std::slice::from_ref(&curve))?;
            Some((curve, reverse, bounds))
        })
        .collect();
    let mut order: Vec<(f64, usize)> = segments
        .iter()
        .enumerate()
        .filter_map(|(i, segment)| segment.as_ref().map(|(_, _, (min, _))| (min[0], i)))
        .collect();
    order.sort_by(|a, b| a.0.total_cmp(&b.0));

    for (pos, &(_, i)) in order.iter().enumerate() {
        let Some((_, _, (min_i, max_i))) = segments[i].as_ref() else {
            continue;
        };
        for &(min_x_j, j) in &order[pos + 1..] {
            if min_x_j > max_i[0] + BOX_SLOP {
                break;
            }
            let Some((_, _, (min_j, max_j))) = segments[j].as_ref() else {
                continue;
            };
            if max_j[1] < min_i[1] - BOX_SLOP || min_j[1] > max_i[1] + BOX_SLOP {
                continue;
            }

            // The pair in index order, as the cuts are recorded per segment.
            let (lo, hi) = if i < j { (i, j) } else { (j, i) };
            // Ordinary neighbouring segments meet at their common vertex.
            let adjacent = hi == lo + 1 || (closed && lo == 0 && hi + 1 == segment_count);
            if adjacent {
                continue;
            }
            let (Some((curve_lo, reverse_lo, _)), Some((curve_hi, reverse_hi, _))) =
                (segments[lo].as_ref(), segments[hi].as_ref())
            else {
                continue;
            };

            let hits = kernel_intersect(
                curve_lo,
                curve_hi,
                KernelTolerance::new(CUT_TOLERANCE),
            );

            for hit in hits {
                let mut ua = hit.t_a;
                let mut ub = hit.t_b;

                if *reverse_lo {
                    ua = 1.0 - ua;
                }
                if *reverse_hi {
                    ub = 1.0 - ub;
                }

                if !ua.is_finite()
                    || !ub.is_finite()
                    || ua < -1e-7
                    || ua > 1.0 + 1e-7
                    || ub < -1e-7
                    || ub > 1.0 + 1e-7
                {
                    continue;
                }

                ua = ua.clamp(0.0, 1.0);
                ub = ub.clamp(0.0, 1.0);

                // If both sides only touch at existing vertices, those
                // vertices already act as trim limits below.
                let a_endpoint = ua <= 1e-7 || ua >= 1.0 - 1e-7;
                let b_endpoint = ub <= 1e-7 || ub >= 1.0 - 1e-7;

                if a_endpoint && b_endpoint {
                    continue;
                }

                let pa = lo as f64 + ua;
                let pb = hi as f64 + ub;

                cuts.push(if closed {
                    pa.rem_euclid(total)
                } else {
                    pa
                });

                cuts.push(if closed {
                    pb.rem_euclid(total)
                } else {
                    pb
                });
            }
        }
    }

    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    cuts
}

/// Trim a clicked LwPolyline: remove the portion containing the click, bounded
/// by the nearest boundary intersections on each side. A closed polyline needs
/// ≥2 cuts and becomes an open polyline (the surviving arc); an open one yields
/// the surviving piece(s). Bulges on surviving arc segments are preserved
/// with proportionally scaled curvature.
fn trim_lwpolyline(poly: &LwPolyline, cx: f64, cy: f64, geos: &[Geo]) -> Option<Vec<EntityType>> {
    let handle = poly.common.handle;
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }
    let closed = poly.is_closed;
    let seg_count = if closed { n } else { n - 1 };
    let total = seg_count as f64;

    let vx = |i: usize| -> [f64; 2] {
        let v = &poly.vertices[i % n];
        [v.location.x, v.location.y]
    };
    let seg_bulge = |i: usize| -> f64 {
        poly.vertices[i % n].bulge
    };

    // External boundary cuts as global params (segment index + local u).
    let mut cuts: Vec<f64> = Vec::new();

    for i in 0..seg_count {
        let p0 = vx(i);
        let p1 = vx(i + 1);
        let b = seg_bulge(i);

        for u in polyline_seg_ts(p0, p1, b, handle, geos) {
            let param = i as f64 + u.clamp(0.0, 1.0);

            cuts.push(if closed {
                param.rem_euclid(total)
            } else {
                param
            });
        }
    }

    // A polyline can also cut itself. These are intersections between
    // non-adjacent segments belonging to this same LwPolyline. Its vertices
    // are not cuts: the trimmed piece runs on past corners to the next
    // cutting edge, and a polyline no edge crosses is left alone.
    cuts.extend(lwpoly_self_cut_params(poly, geos));

    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    if cuts.is_empty() {
        return None;
    }

    // Click param: nearest point on the polyline.
    let mut best = (f64::INFINITY, 0.0_f64);
    for i in 0..seg_count {
        let p0 = vx(i);
        let p1 = vx(i + 1);
        let b = seg_bulge(i);
        let (d, u) = if let Some(ba) = BulgeArc::from_bulge(p0, p1, b) {
            let angle = (cy - ba.center[1]).atan2(cx - ba.center[0]);
            let (travelled, sweep) = if ba.sweep >= 0.0 {
                ((angle - ba.start_angle).rem_euclid(TAU), ba.sweep)
            } else {
                ((ba.start_angle - angle).rem_euclid(TAU), -ba.sweep)
            };
            let u = if sweep < 1e-12 {
                0.0
            } else if travelled <= sweep {
                (travelled / sweep).clamp(0.0, 1.0)
            } else {
                let gap = TAU - sweep;
                let past_end = travelled - sweep;
                if past_end <= gap * 0.5 {
                    1.0
                } else {
                    0.0
                }
            };
            let pt = ba.sample(u);
            let dist2 = (pt[0] - cx).powi(2) + (pt[1] - cy).powi(2);
            (dist2, u)
        } else {
            let (dx, dy) = (p1[0] - p0[0], p1[1] - p0[1]);
            let len2 = dx * dx + dy * dy;
            let u = if len2 > 1e-12 {
                (((cx - p0[0]) * dx + (cy - p0[1]) * dy) / len2).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let px = p0[0] + u * dx;
            let py = p0[1] + u * dy;
            let dist2 = (px - cx).powi(2) + (py - cy).powi(2);
            (dist2, u)
        };
        if d < best.0 {
            best = (d, i as f64 + u);
        }
    }
    let t_click = best.1;

    let mut out: Vec<EntityType> = Vec::new();
    if closed {
        if cuts.len() < 2 {
            return None;
        }
        let n = cuts.len();
        let mut removed = None;
        for i in 0..n {
            let a = cuts[i];
            let b = if i + 1 < n { cuts[i + 1] } else { cuts[0] + total };
            if (t_click >= a && t_click < b) || (t_click + total >= a && t_click + total < b) {
                removed = Some((a, b));
                break;
            }
        }
        let Some((lo, hi)) = removed else {
            return None;
        };
        let mut s1 = lo;
        while s1 <= hi {
            s1 += total;
        }
        if let Some(piece) = extract_sub_polyline(poly, hi, s1) {
            out.push(EntityType::LwPolyline(piece));
        }
    } else {
        let mut bounds = vec![0.0];
        bounds.extend(cuts.iter().copied());
        bounds.push(total);
        bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
        let n = bounds.len();
        let mut removed = None;
        for i in 0..n - 1 {
            let a = bounds[i];
            let b = bounds[i + 1];
            if (t_click >= a && t_click < b) || (i + 2 == n && t_click <= b) {
                removed = Some((a, b));
                break;
            }
        }
        let Some((lo, hi)) = removed else {
            return None;
        };
        if lo > 1e-6 {
            if let Some(piece) = extract_sub_polyline(poly, 0.0, lo) {
                out.push(EntityType::LwPolyline(piece));
            }
        }
        if hi < total - 1e-6 {
            if let Some(piece) = extract_sub_polyline(poly, hi, total) {
                out.push(EntityType::LwPolyline(piece));
            }
        }
    }

    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

// ── Extend helpers ────────────────────────────────────────────────────────

/// Extend the first or last segment of an LwPolyline to the nearest boundary.
/// Click point (DXF XY) determines which end to extend.
/// The nearest boundary crossing past one end of a segment.
///
/// `t` runs on the infinite line through `from` → `to`: zero at `from`, one
/// at `to`. Extending the far end wants the smallest `t` above one; extending
/// the near end wants the largest `t` below zero. `None` when nothing lies
/// that way.
///
/// The crossings come from `cut_params`, which is the same kernel call every
/// other cut in this file uses. What was here instead was a match over every
/// `Geo` variant with its own line-line, line-circle and line-ellipse test —
/// twice, once for a line and once for a polyline's terminal segment — and a
/// boundary spline was walked as sixty-four chords rather than intersected.
fn extension_hit(
    from: [f64; 2],
    to: [f64; 2],
    handle: Handle,
    geos: &[Geo],
    beyond_end: bool,
) -> Option<f64> {
    let direction = [to[0] - from[0], to[1] - from[1]];
    if direction[0].hypot(direction[1]) < 1e-9 {
        return None;
    }
    // An infinite line rather than the segment: the crossing being looked for
    // is by definition off the end of the drawn part.
    let ray = Curve::XLine(KernelXLine {
        base: from,
        direction,
    });
    let hits = cut_params(&ray, handle, geos);
    if beyond_end {
        hits.into_iter()
            .filter(|t| *t > 1.0 + 1e-6)
            .min_by(f64::total_cmp)
    } else {
        hits.into_iter()
            .filter(|t| *t < -1e-6)
            .max_by(f64::total_cmp)
    }
}

/// Extends an arc segment past its end `to` along its own circle, to the
/// nearest boundary crossing in the stretch the arc does not yet cover.
///
/// The arc runs from `from` to `to` with `bulge`. Returns the new end point and
/// the bulge of the arc from `from` to it, which lies on the same circle. `None`
/// when no boundary is crossed before the circle comes back to `from`.
fn extend_arc_end(
    from: [f64; 2],
    to: [f64; 2],
    bulge: f64,
    handle: Handle,
    geos: &[Geo],
) -> Option<([f64; 2], f64)> {
    let arc = BulgeArc::from_bulge(from, to, bulge)?;
    let direction = arc.sweep.signum();
    let covered = arc.sweep.abs();
    // The stretch of the circle past `to` that is not part of the arc.
    let free = TAU - covered;
    let to_angle = (to[1] - arc.center[1]).atan2(to[0] - arc.center[0]);
    // Crossings around the whole circle, as angles, measured from `to` along
    // the arc's own direction. Only those inside the free stretch count.
    let circle = Curve::Arc(KernelArc {
        centre: arc.center,
        radius: arc.radius,
        start_angle: 0.0,
        end_angle: TAU,
    });
    let (along, angle) = cut_params(&circle, handle, geos)
        .into_iter()
        .map(|t| t * TAU)
        .filter_map(|angle| {
            let along = if direction > 0.0 {
                (angle - to_angle).rem_euclid(TAU)
            } else {
                (to_angle - angle).rem_euclid(TAU)
            };
            (along > 1e-9 && along < free - 1e-9).then_some((along, angle))
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))?;
    let point = [
        arc.center[0] + arc.radius * angle.cos(),
        arc.center[1] + arc.radius * angle.sin(),
    ];
    // The bulge is tan of a quarter of the signed sweep, which now covers the
    // old arc and the extension.
    let sweep = direction * (covered + along);
    Some((point, (0.25 * sweep).tan()))
}

fn extend_lwpoly(
    poly: &LwPolyline,
    click_x: f64,
    click_y: f64,
    geos: &[Geo],
) -> Option<EntityType> {
    let n = poly.vertices.len();
    // A closed polyline has no end; moving a corner would skew the loop.
    if n < 2 || poly.is_closed {
        return None;
    }

    let first = &poly.vertices[0];
    let second = &poly.vertices[1];
    let last = &poly.vertices[n - 1];
    let prev = &poly.vertices[n - 2];

    let d_first = (first.location.x - click_x).hypot(first.location.y - click_y);
    let d_last = (last.location.x - click_x).hypot(last.location.y - click_y);
    let extend_end = d_last <= d_first;

    // The terminal segment's bulge belongs to the vertex that starts it. An arc
    // end runs on along its own circle, so the arc keeps its shape and only its
    // end and bulge change.
    let terminal_bulge = if extend_end { prev.bulge } else { first.bulge };
    if terminal_bulge != 0.0 {
        let (end_point, bulge) = if extend_end {
            extend_arc_end(
                [prev.location.x, prev.location.y],
                [last.location.x, last.location.y],
                prev.bulge,
                poly.common.handle,
                geos,
            )?
        } else {
            // The start is the end of the same arc walked backwards.
            let (point, reversed_bulge) = extend_arc_end(
                [second.location.x, second.location.y],
                [first.location.x, first.location.y],
                -first.bulge,
                poly.common.handle,
                geos,
            )?;
            (point, -reversed_bulge)
        };
        let mut new_poly = poly.clone();
        new_poly.common.handle = Handle::NULL;
        if extend_end {
            let last_v = new_poly.vertices.last_mut()?;
            last_v.location.x = end_point[0];
            last_v.location.y = end_point[1];
            new_poly.vertices[n - 2].bulge = bulge;
        } else {
            let first_v = new_poly.vertices.first_mut()?;
            first_v.location.x = end_point[0];
            first_v.location.y = end_point[1];
            first_v.bulge = bulge;
        }
        return Some(EntityType::LwPolyline(new_poly));
    }

    // Extract the terminal segment as a virtual line.
    let (ax, ay, bx, by) = if extend_end {
        (
            prev.location.x,
            prev.location.y,
            last.location.x,
            last.location.y,
        )
    } else {
        (
            second.location.x,
            second.location.y,
            first.location.x,
            first.location.y,
        )
    };

    let (dx, dy) = (bx - ax, by - ay);
    let len2 = dx * dx + dy * dy;
    if len2 < 1e-12 {
        return None;
    }

    let best_t = extension_hit([ax, ay], [bx, by], poly.common.handle, geos, true)?;

    let new_x = ax + best_t * dx;
    let new_y = ay + best_t * dy;
    let mut new_poly = poly.clone();
    new_poly.common.handle = Handle::NULL;
    if extend_end {
        let last_v = new_poly.vertices.last_mut()?;
        last_v.location.x = new_x;
        last_v.location.y = new_y;
    } else {
        let first_v = new_poly.vertices.first_mut()?;
        first_v.location.x = new_x;
        first_v.location.y = new_y;
    }
    Some(EntityType::LwPolyline(new_poly))
}

/// Extend a Line to the nearest boundary on the extended side.
/// t_click < 0.5 → extend start (look for t < 0); t_click ≥ 0.5 → extend end (t > 1).
fn extend_line(orig: &LineEnt, t_click: f64, geos: &[Geo]) -> Option<EntityType> {
    let ax = orig.start.x;
    let ay = orig.start.y;
    let bx = orig.end.x;
    let by = orig.end.y;
    let (dx, dy) = (bx - ax, by - ay);
    let extend_end = t_click >= 0.5;
    let best_t = extension_hit([ax, ay], [bx, by], orig.common.handle, geos, extend_end)?;

    let mut line = orig.clone();
    line.common.handle = Handle::NULL;
    let new_x = ax + best_t * dx;
    let new_y = ay + best_t * dy;
    let new_z = line_z_at(orig, best_t);
    if extend_end {
        line.end = Vector3::new(new_x, new_y, new_z);
    } else {
        line.start = Vector3::new(new_x, new_y, new_z);
    }
    Some(EntityType::Line(line))
}

/// Trim a Ray entity.
///
/// The parameter is the ray's own: `t = 0` at the base and advancing by one
/// `direction` per unit, unbounded above. A surviving piece that reaches
/// infinity stays a Ray; one with two ends becomes a Line.
fn trim_ray(orig: &RayEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let bx = orig.base_point.x;
    let by = orig.base_point.y;
    let bz = orig.base_point.z;
    let dx = orig.direction.x;
    let dy = orig.direction.y;
    let dz = orig.direction.z;
    let pt = |t: f64| [bx + t * dx, by + t * dy, bz + t * dz];

    let curve = ray_curve(orig);
    trim_intervals(&curve, ts, t_click)
        .into_iter()
        .filter_map(|(ta, tb)| {
            let pa = pt(ta);
            let pb = pt(tb);
            if tb.is_finite() && (pb[0] - pa[0]).hypot(pb[1] - pa[1]) < 1e-6 {
                return None;
            }

            if tb.is_infinite() {
                // Still extends to infinity → remains a Ray with new base
                let r = RayEnt::new(Vector3::new(pa[0], pa[1], pa[2]), Vector3::new(dx, dy, dz));
                let mut r = r;
                r.common = orig.common.clone();
                r.common.handle = Handle::NULL;
                Some(EntityType::Ray(r))
            } else {
                // Finite segment → Line
                let mut l = LineEnt {
                    common: orig.common.clone(),
                    ..LineEnt::new()
                };
                l.common.handle = Handle::NULL;
                l.start = Vector3::new(pa[0], pa[1], pa[2]);
                l.end = Vector3::new(pb[0], pb[1], pb[2]);
                Some(EntityType::Line(l))
            }
        })
        .collect()
}

/// Trim an XLine entity.
///
/// The parameter is the line's own: `t = 0` at the base point, advancing by
/// one `direction` per unit and running both ways without limit. A surviving
/// piece keeps whichever ends reach infinity — both, and it is still an XLine;
/// one, and it is a Ray; neither, and it is a Line.
fn trim_xline(orig: &XLineEnt, ts: &[f64], t_click: f64) -> Vec<EntityType> {
    let bx = orig.base_point.x;
    let by = orig.base_point.y;
    let bz = orig.base_point.z;
    let dx = orig.direction.x;
    let dy = orig.direction.y;
    let dz = orig.direction.z;
    let pt = |t: f64| [bx + t * dx, by + t * dy, bz + t * dz];

    let curve = xline_curve(orig);
    trim_intervals(&curve, ts, t_click)
        .into_iter()
        .filter_map(|(ta, tb)| {
            let pa = pt(ta);
            let pb = pt(tb);
            let ext_neg = ta.is_infinite();
            let ext_pos = tb.is_infinite();

            match (ext_neg, ext_pos) {
                (true, true) => {
                    // Whole XLine survived (shouldn't happen after a real trim)
                    let mut x = orig.clone();
                    x.common.handle = Handle::NULL;
                    Some(EntityType::XLine(x))
                }
                (true, false) => {
                    // Extends toward -infinity: Ray at pb pointing in -dir
                    let r = RayEnt::new(
                        Vector3::new(pb[0], pb[1], pb[2]),
                        Vector3::new(-dx, -dy, -dz),
                    );
                    let mut r = r;
                    r.common = orig.common.clone();
                    r.common.handle = Handle::NULL;
                    Some(EntityType::Ray(r))
                }
                (false, true) => {
                    // Extends toward +infinity: Ray at pa pointing in +dir
                    let r =
                        RayEnt::new(Vector3::new(pa[0], pa[1], pa[2]), Vector3::new(dx, dy, dz));
                    let mut r = r;
                    r.common = orig.common.clone();
                    r.common.handle = Handle::NULL;
                    Some(EntityType::Ray(r))
                }
                (false, false) => {
                    // Finite segment
                    let mut l = LineEnt {
                        common: orig.common.clone(),
                        ..LineEnt::new()
                    };
                    l.common.handle = Handle::NULL;
                    l.start = Vector3::new(pa[0], pa[1], pa[2]);
                    l.end = Vector3::new(pb[0], pb[1], pb[2]);
                    Some(EntityType::Line(l))
                }
            }
        })
        .collect()
}

// ── Point-generation helpers ──────────────────────────────────────────────

const DIM_RED: [f32; 4] = [1.0, 0.3, 0.3, 0.6];

fn line_pts(l: &LineEnt) -> Vec<[f64; 3]> {
    geom::line_points(
        [l.start.x, l.start.y, l.start.z],
        [l.end.x, l.end.y, l.end.z],
    )
}

fn entity_pts(e: &EntityType) -> Vec<[f64; 3]> {
    match e {
        EntityType::Line(l) => line_pts(l),
        EntityType::Arc(a) => arc_pts(
            a.center.x,
            a.center.y,
            a.radius,
            a.start_angle,
            a.end_angle,
            a.center.z,
        ),
        EntityType::Ellipse(e) => {
            let a = (e.major_axis.x.powi(2) + e.major_axis.y.powi(2)).sqrt();
            if a < 1e-9 {
                return vec![];
            }
            let b = a * e.minor_axis_ratio;
            let (nx, ny) = (e.major_axis.x / a, e.major_axis.y / a);
            let t0 = e.start_parameter;
            let mut t1 = e.end_parameter;
            if t1 <= t0 {
                t1 += TAU;
            }
            ellipse_pts(e.center.x, e.center.y, a, b, nx, ny, t0, t1, e.center.z)
        }
        EntityType::Spline(s) => spline_pts_wire(s),
        EntityType::LwPolyline(p) => {
            let elev = p.elevation;
            let xy_pts = preview_sample_xy(e);
            xy_pts
                .into_iter()
                .map(|pt| [pt[0], pt[1], elev])
                .collect()
        }
        // For preview, show a 20-unit section of semi-infinite results
        EntityType::Ray(r) => {
            let bx = r.base_point.x;
            let by = r.base_point.y;
            let bz = r.base_point.z;
            let far_x = bx + r.direction.x * 20.0;
            let far_y = by + r.direction.y * 20.0;
            let far_z = bz + r.direction.z * 20.0;
            vec![
                [bx, by, bz],
                [far_x, far_y, far_z],
            ]
        }
        _ => vec![],
    }
}

// ══════════════════════════════════════════════════════════════════════════
// TrimCommand
// ══════════════════════════════════════════════════════════════════════════


// ── TRIM / EXTEND option machinery (#336) ─────────────────────────────────

/// Sub-mode of the TRIM / EXTEND commands (#336). `Pick` is the quick mode;
/// the others are entered through the option keywords.
enum TrimMode {
    Pick,
    /// Collecting cutting/boundary edges; Enter returns to Pick.
    SelectEdges,
    /// Collecting fence points; Enter runs the fence pass.
    Fence(FencePick),
    /// Crossing: waiting for the first rectangle corner.
    CrossFirst,
    /// Crossing: first corner picked, waiting for the second.
    CrossSecond([f64; 2]),
    /// Erase mode: each pick deletes the object; Enter returns to Pick. `picked`
    /// is set once an object has been erased, which changes the prompt.
    Erase { picked: bool },
    /// Project option: asks for None, Ucs or View; the answer is remembered.
    Project,
    /// mOde option: asks for Quick or Standard. `return_to_edges` is set when
    /// the option was given while the cutting or boundary edges were chosen.
    ChooseMode { return_to_edges: bool },
    /// Edge option (Standard): asks for Extend or No extend.
    ChooseEdge,
}

/// The sub-mode a TRIM or EXTEND starts in: Standard takes the cutting or
/// boundary edges first (Enter takes them all), Quick goes straight to the
/// pick, unless edges were already selected.
fn starting_mode(edges_given: bool) -> TrimMode {
    if !edges_given && defaults::get_trim_extend_mode() == defaults::EditMode::Standard {
        TrimMode::SelectEdges
    } else {
        TrimMode::Pick
    }
}

/// The settings line AutoCAD prints when TRIM or EXTEND starts.
fn settings_text(implied_edges: bool) -> String {
    let projection = match defaults::get_project_mode() {
        defaults::ProjectMode::None => "None",
        defaults::ProjectMode::Ucs => "UCS",
        defaults::ProjectMode::View => "View",
    };
    let edge = if implied_edges { "Extend" } else { "None" };
    format!(
        "Current settings: Projection={projection}, Edge={edge}, Mode={}",
        mode_name(defaults::get_trim_extend_mode())
    )
}

fn mode_name(mode: defaults::EditMode) -> &'static str {
    match mode {
        defaults::EditMode::Quick => "Quick",
        defaults::EditMode::Standard => "Standard",
    }
}

/// The answer at the mOde prompt: Quick or Standard, remembered for TRIM and
/// EXTEND alike (TRIMEXTENDMODE). An empty answer keeps the mode.
fn apply_mode_answer(text: &str) -> Result<(), String> {
    let typed = text.trim();
    match typed.to_uppercase().as_str() {
        "" => Ok(()),
        "Q" | "QUICK" => Ok(defaults::set_trim_extend_mode(defaults::EditMode::Quick)),
        "S" | "STANDARD" => Ok(defaults::set_trim_extend_mode(defaults::EditMode::Standard)),
        _ => Err(format!("\"{typed}\" is not a mode; enter Quick or Standard.")),
    }
}

/// The answer at the Edge prompt. An empty answer keeps the setting.
fn apply_edge_answer(text: &str, current: bool) -> Result<bool, String> {
    let typed = text.trim();
    match typed.to_uppercase().as_str() {
        "" => Ok(current),
        "E" | "EXTEND" => Ok(true),
        "N" | "NO" | "NO EXTEND" => Ok(false),
        _ => Err(format!("\"{typed}\" is not an edge option; enter Extend or No extend.")),
    }
}

/// The prompt of a TRIM or EXTEND pick, in the sub-mode and mode it is in.
/// Keywords are the capital letters of the AutoCAD option names.
fn pick_prompt(command: &str, trimming: bool, quick: bool, undoable: bool) -> String {
    let undo = if undoable { "/Undo" } else { "" };
    match (trimming, quick) {
        (true, true) => format!(
            "{command}  Select object to trim or shift-select to extend or [cuTting edges/Crossing/mOde/Project/eRase{undo}]:"
        ),
        (true, false) => format!(
            "{command}  Select object to trim or shift-select to extend or [cuTting edges/Fence/Crossing/mOde/Project/Edge/eRase{undo}]:"
        ),
        (false, true) => format!(
            "{command}  Select object to extend or shift-select to trim or [Boundary edges/Crossing/mOde/Project{undo}]:"
        ),
        (false, false) => format!(
            "{command}  Select object to extend or shift-select to trim or [Boundary edges/Fence/Crossing/mOde/Project/Edge{undo}]:"
        ),
    }
}

/// The answer AutoCAD gives to a keyword that is not offered in this mode.
fn invalid_keyword_message(trimming: bool, quick: bool) -> String {
    let options = match (trimming, quick) {
        (true, true) => "Crossing/cuTting edges/mOde/Project/eRase",
        (true, false) => "Fence/cuTting edges/Crossing/mOde/Project/Edge/eRase",
        (false, true) => "Boundary edges/Crossing/mOde/Project",
        (false, false) => "Boundary edges/Fence/Crossing/mOde/Project/Edge",
    };
    format!("*Invalid selection*\nExpects a point or {options}")
}

/// The mOde prompt, with the current mode as the default shown.
fn mode_prompt(command: &str, verb: &str) -> String {
    let current = mode_name(defaults::get_trim_extend_mode());
    format!("{command}  Enter a {verb} mode option [Quick/Standard] <{current}>:")
}

/// The Edge prompt, Standard mode only, with the current setting as the default.
fn edge_prompt(command: &str, implied: bool) -> String {
    let current = if implied { "Extend" } else { "No extend" };
    format!("{command}  Enter an implied edge extension mode [Extend/No extend] <{current}>:")
}

#[derive(Clone, Copy)]
struct CrossingWindow {
    min: [f64; 2],
    max: [f64; 2],
}

fn segment_window_range(
    p1: [f64; 2],
    p2: [f64; 2],
    window: CrossingWindow,
) -> Option<(f64, f64)> {
    let mut lo: f64 = 0.0;
    let mut hi: f64 = 1.0;
    for axis in 0..2 {
        let d = p2[axis] - p1[axis];
        if d.abs() < 1e-12 {
            if p1[axis] < window.min[axis] - 1e-9
                || p1[axis] > window.max[axis] + 1e-9
            {
                return None;
            }
            continue;
        }
        let mut a = (window.min[axis] - p1[axis]) / d;
        let mut b = (window.max[axis] - p1[axis]) / d;
        if a > b {
            std::mem::swap(&mut a, &mut b);
        }
        lo = lo.max(a);
        hi = hi.min(b);
        if lo > hi + 1e-9 {
            return None;
        }
    }
    Some((lo.clamp(0.0, 1.0), hi.clamp(0.0, 1.0)))
}

/// The parameter range of a bulged segment that lies inside `window`, decided
/// exactly rather than by sampling. The arc's crossings with the four sides of
/// the window cut it into spans; each span is inside or outside by its middle
/// point, and the range runs over the inside spans, as the straight-segment
/// range does. `None` when no part of the arc is inside.
fn arc_window_range(arc: &BulgeArc, window: CrossingWindow) -> Option<(f64, f64)> {
    let (from, to) = if arc.sweep >= 0.0 {
        (arc.start_angle, arc.start_angle + arc.sweep)
    } else {
        (arc.end_angle, arc.end_angle - arc.sweep)
    };
    let circle = Curve::Arc(KernelArc {
        centre: arc.center,
        radius: arc.radius,
        start_angle: from,
        end_angle: to,
    });
    let corners = [
        [window.min[0], window.min[1]],
        [window.max[0], window.min[1]],
        [window.max[0], window.max[1]],
        [window.min[0], window.max[1]],
    ];
    let tolerance = KernelTolerance::new(CUT_TOLERANCE);
    let mut cuts = vec![0.0, 1.0];
    for k in 0..4 {
        let side = Curve::Line(KernelLine {
            start: corners[k],
            end: corners[(k + 1) % 4],
        });
        cuts.extend(kernel_intersect(&circle, &side, tolerance).into_iter().map(|hit| {
            // The kernel parameter runs from `from` to `to`; the segment runs
            // from its first endpoint, which is `to` for a clockwise sweep.
            let along = hit.t_a.clamp(0.0, 1.0);
            if arc.sweep >= 0.0 {
                along
            } else {
                1.0 - along
            }
        }));
    }
    cuts.sort_by(f64::total_cmp);
    cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-9);
    let mut range: Option<(f64, f64)> = None;
    for span in cuts.windows(2) {
        let (lo, hi) = (span[0], span[1]);
        let mid = arc.sample(0.5 * (lo + hi));
        let inside = mid[0] >= window.min[0] - 1e-9
            && mid[0] <= window.max[0] + 1e-9
            && mid[1] >= window.min[1] - 1e-9
            && mid[1] <= window.max[1] + 1e-9;
        if inside {
            range = Some(match range {
                None => (lo, hi),
                Some((first, last)) => (first.min(lo), last.max(hi)),
            });
        }
    }
    range
}

/// Crossing selection trims LwPolyline segments independently. A segment that
/// lies inside the selection rectangle but never meets a cutting edge must
/// survive; otherwise a rectangle loses its far vertical edge (#588).
fn crossing_trim_lwpolyline(
    poly: &LwPolyline,
    geos: &[Geo],
    window: CrossingWindow,
) -> Option<Vec<EntityType>> {
    let handle = poly.common.handle;
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }
    let closed = poly.is_closed;
    let seg_count = if closed { n } else { n - 1 };
    let total = seg_count as f64;
    let vertex_xy = |i: usize| {
        let v = &poly.vertices[i % n];
        [v.location.x, v.location.y]
    };
    let seg_bulge = |i: usize| -> f64 {
        poly.vertices[i % n].bulge
    };

    let mut removed = Vec::<(f64, f64)>::new();

    // Compute the polyline's own non-adjacent segment intersections once.
    // These global parameters will later be mapped back into each source segment.
    let self_cuts = lwpoly_self_cut_params(poly, geos);

    for i in 0..seg_count {
        let a = vertex_xy(i);
        let b = vertex_xy(i + 1);
        let bulge = seg_bulge(i);
        let window_range = if let Some(ba) = BulgeArc::from_bulge(a, b, bulge) {
            arc_window_range(&ba, window)
        } else {
            segment_window_range(a, b, window)
        };
        let Some((inside_lo, inside_hi)) = window_range else {
            continue;
        };
        // External intersections on this segment.
        let mut cuts = polyline_seg_ts(a, b, bulge, handle, geos);

        // Also include self-intersections belonging to this source segment.
        // `lwpoly_self_cut_params()` stores them as global polyline parameters:
        //     segment_index + local_parameter
        //
        // Convert the ones belonging to segment `i` back to local 0..1.
        let seg_start = i as f64;
        let seg_end = seg_start + 1.0;

        for global_t in self_cuts.iter().copied() {
            if global_t > seg_start + 1e-6
                && global_t < seg_end - 1e-6
            {
                cuts.push(global_t - seg_start);
            }
        }

        // The source segment endpoints are also valid trim limits.
        cuts.push(0.0);
        cuts.push(1.0);

        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < 1e-6);

        // Remove every trim span that is actually touched by the selection box.
        //
        // A single source segment may contain several sub-spans when external
        // boundaries cross it. Only the sub-spans overlapping the window are removed.
        for span in cuts.windows(2) {
            let lo = span[0].clamp(0.0, 1.0);
            let hi = span[1].clamp(0.0, 1.0);

            if hi - lo <= 1e-6 {
                continue;
            }

            // This trim span participates when its parameter interval overlaps the
            // portion of the source segment lying inside the crossing rectangle.
            let overlaps_window =
                hi >= inside_lo - 1e-6 && lo <= inside_hi + 1e-6;

            if overlaps_window {
                removed.push((
                    i as f64 + lo,
                    i as f64 + hi,
                ));
            }
        }
    }
    if removed.is_empty() {
        return None;
    }

    removed.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let mut merged = Vec::<(f64, f64)>::new();
    for span in removed {
        if let Some(last) = merged.last_mut() {
            if span.0 <= last.1 + 1e-6 {
                last.1 = last.1.max(span.1);
                continue;
            }
        }
        merged.push(span);
    }

    let mut kept = Vec::<(f64, f64)>::new();
    if closed {
        for i in 0..merged.len() {
            let start = merged[i].1;
            let mut end = merged[(i + 1) % merged.len()].0;
            if i + 1 == merged.len() {
                end += total;
            }
            if end - start > 1e-6 {
                kept.push((start, end));
            }
        }
    } else {
        let mut cursor = 0.0;
        for &(start, end) in &merged {
            if start - cursor > 1e-6 {
                kept.push((cursor, start));
            }
            cursor = cursor.max(end);
        }
        if total - cursor > 1e-6 {
            kept.push((cursor, total));
        }
    }

    Some(
        kept.into_iter()
            .filter_map(|(start, end)| extract_sub_polyline(poly, start, end).map(EntityType::LwPolyline))
            .collect(),
    )
}

/// Quick-mode trim at a click/crossing point: the surviving pieces, or `None`
/// when the pick doesn't intersect any boundary (or the type is unsupported).
fn pick_trim_at(
    all: &[EntityType],
    geos: &[Geo],
    handle: Handle,
    px: f64,
    py: f64,
) -> Option<Vec<EntityType>> {
    let entity = all.iter().find(|e| e.common().handle == handle);
    let result: Option<Vec<EntityType>> = match entity {
            Some(EntityType::Line(l)) => {
                let ax = l.start.x;
                let ay = l.start.y;
                let bx = l.end.x;
                let by = l.end.y;
                let ts = line_seg_ts(ax, ay, bx, by, handle, geos);
                if ts.is_empty() {
                    return None;
                }
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                let t_click = if len2 > 1e-12 {
                    ((px - ax) * dx + (py - ay) * dy) / len2
                } else {
                    0.5
                };
                Some(trim_line(l, &ts, t_click))
            }
            Some(EntityType::Arc(a)) => {
                let cx = a.center.x;
                let cy = a.center.y;
                let a0 = a.start_angle;
                let a1 = a.end_angle;
                let ts = arc_seg_ts(cx, cy, a.radius, a0, a1, handle, geos);
                if ts.is_empty() {
                    return None;
                }
                let click_angle = (py - cy).atan2(px - cx);
                let t_click = arc_t(click_angle, a0, a1);
                Some(trim_arc(a, &ts, t_click))
            }
            Some(EntityType::Circle(c)) => {
                let cx = c.center.x;
                let cy = c.center.y;
                let ts = arc_seg_ts(cx, cy, c.radius, 0.0, TAU, handle, geos);
                if ts.len() < 2 {
                    return None;
                }
                let click_angle = (py - cy).atan2(px - cx);
                let t_click = arc_t(click_angle, 0.0, TAU);
                let survivors = trim_circle(c, &ts, t_click);
                if survivors.is_empty() {
                    return None;
                }
                Some(survivors)
            }
            Some(EntityType::Ray(r)) => {
                let curve = ray_curve(r);
                let ts = cut_params(&curve, handle, geos);
                if ts.is_empty() {
                    return None;
                }
                let t_click = curve.parameter_at([px, py]);
                Some(trim_ray(r, &ts, t_click))
            }
            Some(EntityType::XLine(x)) => {
                let curve = xline_curve(x);
                let ts = cut_params(&curve, handle, geos);
                if ts.is_empty() {
                    return None;
                }
                let t_click = curve.parameter_at([px, py]);
                Some(trim_xline(x, &ts, t_click))
            }
            Some(EntityType::Ellipse(e)) => {
                let a = (e.major_axis.x.powi(2) + e.major_axis.y.powi(2)).sqrt();
                if a < 1e-9 {
                    return None;
                }
                let b = a * e.minor_axis_ratio;
                if b < 1e-9 {
                    return None;
                }
                let (nx, ny) = (e.major_axis.x / a, e.major_axis.y / a);
                let t0 = e.start_parameter;
                let mut t1 = e.end_parameter;
                if t1 <= t0 {
                    t1 += TAU;
                }
                let ts = ellipse_seg_ts(
                    e.center.x, e.center.y, a, b, nx, ny, t0, t1, handle, geos,
                );
                // A closed ellipse needs two crossings to leave a piece, as a
                // circle does; a single touch refuses rather than erasing it.
                let closed = (t1 - t0 - TAU).abs() < 1e-9;
                if ts.is_empty() || (closed && ts.len() < 2) {
                    return None;
                }
                // t_click: project mouse onto ellipse local param
                let rx = px - e.center.x;
                let ry = py - e.center.y;
                let xl = rx * nx + ry * ny;
                let yl = -rx * ny + ry * nx;
                let t_ell = ellipse_closest_parameter(a, b, xl, yl);
                let t_click = arc_t(t_ell, t0, t1);
                let survivors = trim_ellipse(e, &ts, t_click);
                if survivors.is_empty() {
                    return None;
                }
                Some(survivors)
            }
            Some(EntityType::Spline(s)) => {
                let curve = spline_to_nurbs(s)?;
                let ts = spline_seg_ts_on(s, &curve, handle, geos);
                if ts.is_empty() {
                    return None;
                }
                let t_click = spline_pick_rel(&curve, px, py);
                Some(trim_spline(s, &ts, t_click))
            }
            Some(EntityType::LwPolyline(p)) => trim_lwpolyline(p, px, py, geos),
            _ => None,
        };
    result
}

/// Quick-mode extend at a click/crossing point: the lengthened entity, or
/// `None` when no boundary lies beyond that end (or the type is unsupported).
fn pick_extend_at(
    all: &[EntityType],
    geos: &[Geo],
    handle: Handle,
    px: f64,
    py: f64,
) -> Option<EntityType> {
    let entity = all.iter().find(|e| e.common().handle == handle);
    let result: Option<EntityType> = match entity {
            Some(EntityType::Line(l)) => {
                let ax = l.start.x;
                let ay = l.start.y;
                let bx = l.end.x;
                let by = l.end.y;
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                let t_click = if len2 > 1e-12 {
                    ((px - ax) * dx + (py - ay) * dy) / len2
                } else {
                    0.5
                };
                extend_line(l, t_click, geos)
            }
            Some(EntityType::Arc(a)) => {
                let ang = (py - a.center.y).atan2(px - a.center.x);
                let t_click = arc_t(ang, a.start_angle, a.end_angle);
                extend_arc(a, t_click, geos)
            }
            Some(EntityType::Ellipse(e)) => {
                let t0 = e.start_parameter;
                let mut t1 = e.end_parameter;
                if t1 <= t0 {
                    t1 += TAU;
                }
                let span = t1 - t0;
                let a = (e.major_axis.x.powi(2) + e.major_axis.y.powi(2)).sqrt();
                if a < 1e-9 {
                    return None;
                }
                let b = a * e.minor_axis_ratio;
                if b < 1e-9 {
                    return None;
                }
                let (nx, ny) = (e.major_axis.x / a, e.major_axis.y / a);
                let rx = px - e.center.x;
                let ry = py - e.center.y;
                let xl = rx * nx + ry * ny;
                let yl = -rx * ny + ry * nx;
                let t_ell = ellipse_closest_parameter(a, b, xl, yl);
                let t_click = arc_t(t_ell, t0, t1);
                let _ = span;
                extend_ellipse(e, t_click, geos)
            }
            Some(EntityType::LwPolyline(p)) => {
                extend_lwpoly(p, px, py, geos)
            }
            Some(EntityType::Spline(s)) => {
                let t_click = spline_to_nurbs(s).map_or(0.5, |curve| spline_pick_rel(&curve, px, py));
                extend_spline(s, t_click, geos)
            }
            _ => None,
        };
    result
}

/// What TRIM says when the pick cuts nothing: the object is gone, has no
/// cutting edge through the pick, or is a type TRIM does not cut.
fn trim_refusal(entity: Option<&EntityType>) -> String {
    match entity {
        None => crate::t!("TRIM: the picked object is not in the drawing.").into_owned(),
        Some(EntityType::Spline(spline)) if !spline_is_horizontal(spline) => {
            crate::t!("TRIM: a spline that is not flat on the drawing plane cannot be trimmed; use BREAK.")
                .into_owned()
        }
        Some(
            EntityType::Line(_)
            | EntityType::Arc(_)
            | EntityType::Circle(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_)
            | EntityType::LwPolyline(_)
            | EntityType::Ray(_)
            | EntityType::XLine(_),
        ) => crate::t!("TRIM: no cutting edge crosses this object at the pick point.").into_owned(),
        Some(_) => crate::t!("TRIM: this object type cannot be trimmed.").into_owned(),
    }
}

/// Whether a control-point spline's knot vector is clamped at both ends, so its
/// first and last control points are on the curve. A knot vector of the wrong
/// length is replaced by a clamped one when the curve is built, so only a
/// well-formed unclamped vector counts as unclamped. Fit-point splines are
/// interpolated into a clamped curve.
fn spline_clamped(spline: &SplineEnt) -> bool {
    let count = spline.control_points.len();
    let degree = spline.degree.max(1) as usize;
    let knots = &spline.knots;
    if count == 0 || knots.len() != count + degree + 1 {
        return true;
    }
    knots[..=degree].iter().all(|knot| *knot == knots[0])
        && knots[count..].iter().all(|knot| *knot == knots[count])
}

/// What EXTEND says when the pick has nothing to extend to: the object is
/// gone, closed, has no boundary beyond the picked end, or is a type EXTEND
/// does not lengthen.
fn extend_refusal(entity: Option<&EntityType>) -> String {
    match entity {
        None => crate::t!("EXTEND: the picked object is not in the drawing.").into_owned(),
        Some(EntityType::Spline(spline)) if spline.flags.closed || spline.flags.periodic => {
            crate::t!("EXTEND: a closed spline cannot be extended.").into_owned()
        }
        Some(EntityType::Spline(spline)) if !spline_is_horizontal(spline) => {
            crate::t!(
                "EXTEND: a spline that is not flat on the drawing plane cannot be extended."
            )
            .into_owned()
        }
        Some(EntityType::Spline(spline)) if !spline_clamped(spline) => {
            crate::t!(
                "EXTEND: a spline whose knots are not clamped at its ends cannot be extended."
            )
            .into_owned()
        }
        Some(EntityType::LwPolyline(poly)) if poly.is_closed => {
            crate::t!("EXTEND: a closed polyline has no end to extend.").into_owned()
        }
        Some(
            EntityType::Line(_)
            | EntityType::Arc(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_)
            | EntityType::LwPolyline(_),
        ) => crate::t!("EXTEND: no boundary is reached beyond that end.").into_owned(),
        Some(_) => crate::t!("EXTEND: this object type cannot be extended.").into_owned(),
    }
}

/// Edge option (#336): treat boundary edges as implied — straight edges run
/// on past their endpoints and arcs close to full circles, so objects trim /
/// extend to the boundary's extrapolation, not only its drawn extent.
fn imply_edge_geos(geos: &mut [Geo]) {
    for g in geos.iter_mut() {
        match g {
            Geo::Line { handle, p1, p2 } => {
                let (dx, dy) = (p2[0] - p1[0], p2[1] - p1[1]);
                if dx.hypot(dy) > 1e-9 {
                    // An implied edge cuts wherever the boundary's line would
                    // reach, which is what an infinite line is. Stretching the
                    // segment to a stand-in length instead both invents a
                    // limit and, at survey coordinates, is no larger than the
                    // coordinates themselves.
                    *g = Geo::InfLine {
                        handle: *handle,
                        bx: p1[0],
                        by: p1[1],
                        dx,
                        dy,
                    };
                }
            }
            Geo::Arc { a0, a1, .. } => {
                *a0 = 0.0;
                *a1 = TAU;
            }
            _ => {}
        }
    }
}

/// Dense XY sampling for the fence pass — covers the types the quick pick
/// supports (adds Circle / Ray / XLine over `sample_entity_xy`).
fn fence_sample_xy(e: &EntityType) -> Vec<[f64; 2]> {
    match e {
        // The two unbounded kinds, which `sample_entity_xy` declines to
        // guess a length for. Here there is one: as far as a trim reaches.
        EntityType::Ray(r) => vec![
            [r.base_point.x, r.base_point.y],
            [
                r.base_point.x + r.direction.x * TRIM_EXTENT,
                r.base_point.y + r.direction.y * TRIM_EXTENT,
            ],
        ],
        EntityType::XLine(x) => vec![
            [
                x.base_point.x - x.direction.x * TRIM_EXTENT,
                x.base_point.y - x.direction.y * TRIM_EXTENT,
            ],
            [
                x.base_point.x + x.direction.x * TRIM_EXTENT,
                x.base_point.y + x.direction.y * TRIM_EXTENT,
            ],
        ],
        _ => sample_entity_xy(e),
    }
}

/// Every crossing point of `e` with the fence polyline, in traversal order.
/// Each drives the same per-type pick as a direct click, so the actual cuts
/// happen at the exact boundary intersections.
fn fence_cross_points(e: &EntityType, fence_geos: &[Geo]) -> Vec<[f64; 2]> {
    let pts = fence_sample_xy(e);
    let mut out = Vec::new();
    for w in pts.windows(2) {
        // NOTE: the exclusion handle must differ from the fence geos' own —
        // passing NULL against NULL-handle geos excluded the whole fence.
        let mut ts = line_seg_ts(w[0][0], w[0][1], w[1][0], w[1][1], Handle::new(FENCE_PROBE), fence_geos);
        ts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        for t in ts {
            out.push(lerp2(w[0], w[1], t));
        }
    }
    out
}

/// Trim/extend one entity at EVERY fence crossing: the pick is re-applied to
/// the surviving pieces until no crossing bites (a fence across both
/// overhanging ends of one line clears both). Returns `None` when nothing
/// changed. Pieces carry NULL handles for the ReplaceMany placeholder flow.
fn fence_pieces(
    e: &EntityType,
    geos: &[Geo],
    fence_geos: &[Geo],
    window: Option<CrossingWindow>,
    extend: bool,
) -> Option<Vec<EntityType>> {
    if !extend {
        if let (EntityType::LwPolyline(poly), Some(window)) = (e, window) {
            return crossing_trim_lwpolyline(poly, geos, window);
        }
    }

    let target = e.common().handle;
    let mut pieces = vec![e.clone()];
    let mut changed = false;
    // Each round cuts one crossing out of every piece still crossing the fence,
    // so the rounds needed never exceed the crossings the object has. Stop when
    // a round changes nothing; a fixed round count would leave later crossings.
    let rounds = fence_cross_points(e, fence_geos).len().max(1) + 1;
    for _round in 0..rounds {
        let mut next: Vec<EntityType> = Vec::new();
        let mut any = false;
        for piece in &pieces {
            let mut tmp = piece.clone();
            tmp.as_entity_mut().set_handle(target);
            let tmp_all = [tmp];
            let mut consumed = false;
            let mut cps = fence_cross_points(&tmp_all[0], fence_geos);
            // Crossing works like a crossing SELECTION: an object wholly
            // inside the window is picked too — synthesize the click at a
            // sampled point inside it.
            if cps.is_empty() {
                if let Some(window) = window {
                    if let Some(p) = fence_sample_xy(&tmp_all[0]).into_iter().find(|p| {
                        p[0] >= window.min[0]
                            && p[0] <= window.max[0]
                            && p[1] >= window.min[1]
                            && p[1] <= window.max[1]
                    }) {
                        cps.push(p);
                    }
                }
            }
            for cp in cps {
                let res = if extend {
                    pick_extend_at(&tmp_all, geos, target, cp[0], cp[1])
                        .map(|x| vec![x])
                } else {
                    pick_trim_at(&tmp_all, geos, target, cp[0], cp[1])
                };
                if let Some(mut sub) = res {
                    for sp in &mut sub {
                        sp.as_entity_mut().set_handle(Handle::NULL);
                    }
                    next.extend(sub);
                    any = true;
                    changed = true;
                    consumed = true;
                    break;
                }
            }
            if !consumed {
                next.push(piece.clone());
            }
        }
        pieces = next;
        if !any {
            break;
        }
    }
    if changed { Some(pieces) } else { None }
}

/// Fence / Crossing pass (#336): every object crossing the fence polyline is
/// trimmed (or extended) at each of its crossing points; the cuts land on the
/// boundary-edge intersections, the fence only selects.
/// Boundary/edge-selection highlight colour (the EXTRIM boundary yellow).
const OPT_YELLOW: [f32; 4] = [1.0, 0.90, 0.15, 1.0];

/// Sentinel handles for the fence pass: the fence's own geos and the probe
/// handle used against them must never collide with a real entity handle (or
/// with each other — `line_seg_ts` drops geos matching the probe handle).
const FENCE_GEO: u64 = u64::MAX - 8;
const FENCE_PROBE: u64 = u64::MAX - 9;

fn build_fence_geos(fence: &[[f64; 2]]) -> Vec<Geo> {
    fence
        .windows(2)
        .map(|w| Geo::Line {
            handle: Handle::new(FENCE_GEO),
            p1: w[0],
            p2: w[1],
        })
        .collect()
}

/// Live result preview of a fence / crossing pass: each affected original in
/// red, its surviving pieces in cyan — the same convention as the pick hover.
#[cfg(test)]
fn fence_result_preview(
    all: &[EntityType],
    geos: &[Geo],
    fence: &[[f64; 2]],
    window: Option<CrossingWindow>,
    extend: bool,
    implied_edges: bool,
) -> Vec<WireModel> {
    // A test builds its own index; the commands keep theirs and call the `_with` form.
    let entities = ModifyEntityIndex::build(all);
    let slots = GeoSlots::build(geos);
    let reach = BoundaryReach {
        entities: &entities,
        slots: &slots,
    };
    fence_result_preview_with(
        all,
        geos,
        Some(reach),
        &entities,
        fence,
        window,
        extend,
        implied_edges,
    )
}

/// [`fence_result_preview`] over the broad phase the caller already holds: a
/// hover preview runs on every mouse move, so it must not rebuild the index.
#[allow(clippy::too_many_arguments)]
fn fence_result_preview_with(
    all: &[EntityType],
    geos: &[Geo],
    boundary_reach: Option<BoundaryReach<'_>>,
    entities: &ModifyEntityIndex,
    fence: &[[f64; 2]],
    window: Option<CrossingWindow>,
    extend: bool,
    implied_edges: bool,
) -> Vec<WireModel> {
    let fence_geos = build_fence_geos(fence);
    let reach = fence_reach(fence, window);
    let extents = if extend { drawing_extents(all) } else { [0.0; 4] };
    let mut out = Vec::new();
    for e in all {
        if e.common().handle.is_null() {
            continue;
        }
        // An object whose box misses the fence and window cannot be crossed, so it
        // is not tessellated for the preview.
        if let Some(bounds) = entity_world_aabb_f64(e) {
            if bounds[0] > reach[2] || bounds[2] < reach[0] || bounds[1] > reach[3] || bounds[3] < reach[1] {
                continue;
            }
        }
        if !fence_can_touch(e, &fence_geos, window) {
            continue;
        }
        let boundaries = match &boundary_reach {
            Some(boundary_reach) if extend => {
                boundary_reach.of_extension(all, geos, e.common().handle, extents)
            }
            Some(boundary_reach) => boundary_reach.of(all, geos, e.common().handle),
            None => std::borrow::Cow::Borrowed(geos),
        };
        if let Some(pieces) = fence_pieces(e, &boundaries, &fence_geos, window, extend) {
            out.push(WireModel::solid_f64(
                "trim_rm".into(),
                entity_pts(e),
                DIM_RED,
                false,
            ));
            for (i, pe) in pieces.iter().enumerate() {
                out.push(WireModel::solid_f64(
                    format!("trim_keep_{i}"),
                    entity_pts(pe),
                    WireModel::PREVIEW,
                    false,
                ));
                if extend {
                    if let Some(t) = extend_tail_preview(e, pe, "extend_tail") {
                        out.push(t);
                    }
                }
            }
            if implied_edges {
                let cuts = piece_cut_points(e, &pieces);
                out.extend(implied_cut_guides(all, entities, e.common().handle, &cuts));
            }
        }
    }
    out
}

/// The box `[min_x, min_y, max_x, max_y]` that holds the fence and, when there
/// is one, the crossing window, with a small margin.
fn fence_reach(fence: &[[f64; 2]], window: Option<CrossingWindow>) -> [f64; 4] {
    let mut reach = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    let mut take = |p: [f64; 2]| {
        reach[0] = reach[0].min(p[0]);
        reach[1] = reach[1].min(p[1]);
        reach[2] = reach[2].max(p[0]);
        reach[3] = reach[3].max(p[1]);
    };
    fence.iter().copied().for_each(&mut take);
    if let Some(window) = window {
        take(window.min);
        take(window.max);
    }
    let margin = 1e-6;
    [reach[0] - margin, reach[1] - margin, reach[2] + margin, reach[3] + margin]
}

/// What a fence or crossing pass that cuts nothing says on the command line.
fn fence_nothing_message(extend: bool) -> String {
    if extend {
        crate::t!("Fence crosses nothing to extend.").into_owned()
    } else {
        crate::t!("Fence crosses nothing to trim.").into_owned()
    }
}

#[cfg(test)]
fn fence_pass(
    all: &[EntityType],
    geos: &[Geo],
    fence: &[[f64; 2]],
    window: Option<CrossingWindow>,
    extend: bool,
) -> Vec<(Handle, Vec<EntityType>)> {
    // A test builds its own broad phase; the commands keep theirs and call `fence_pass_with`.
    let entities = ModifyEntityIndex::build(all);
    let slots = GeoSlots::build(geos);
    let reach = BoundaryReach {
        entities: &entities,
        slots: &slots,
    };
    fence_pass_with(all, geos, Some(reach), fence, window, extend)
}

/// [`fence_pass`] over the broad phase the caller already holds, so a command
/// that keeps its index does not rebuild it for each pass.
/// Whether a fence pass can change `e` at all: it must cross the fence, or lie
/// in the crossing window. Only those objects read their boundaries, so a fence
/// over a large drawing costs the crossed objects, not every object it passes.
fn fence_can_touch(e: &EntityType, fence_geos: &[Geo], window: Option<CrossingWindow>) -> bool {
    window.is_some() || !fence_cross_points(e, fence_geos).is_empty()
}

fn fence_pass_with(
    all: &[EntityType],
    geos: &[Geo],
    reach: Option<BoundaryReach<'_>>,
    fence: &[[f64; 2]],
    window: Option<CrossingWindow>,
    extend: bool,
) -> Vec<(Handle, Vec<EntityType>)> {
    let fence_geos: Vec<Geo> = build_fence_geos(fence);
    let extents = if extend { drawing_extents(all) } else { [0.0; 4] };
    let mut out = Vec::new();
    for e in all {
        let h = e.common().handle;
        if h.is_null() || !fence_can_touch(e, &fence_geos, window) {
            continue;
        }
        let boundaries = match reach {
            Some(reach) if extend => reach.of_extension(all, geos, h, extents),
            Some(reach) => reach.of(all, geos, h),
            None => std::borrow::Cow::Borrowed(geos),
        };
        if let Some(pieces) = fence_pieces(e, &boundaries, &fence_geos, window, extend) {
            out.push((h, pieces));
        }
    }
    out
}

/// The ADDED tail of an extend result, dashed — the slice of the extended
/// curve beyond the original endpoint, so the preview shows the extension
/// itself rather than only a recolored whole (#336). Generic over entity
/// type via the sampled points.
fn extend_tail_preview(orig: &EntityType, ext: &EntityType, name: &str) -> Option<WireModel> {
    let op = entity_pts(orig);
    let ep = entity_pts(ext);
    if op.len() < 2 || ep.len() < 2 {
        return None;
    }
    let d2 = |a: &[f64; 3], b: &[f64; 3]| {
        let dx = a[0] - b[0];
        let dy = a[1] - b[1];
        dx * dx + dy * dy
    };
    let nearest_idx = |pts: &[[f64; 3]], q: &[f64; 3]| {
        let mut best = 0usize;
        let mut bd = f64::MAX;
        for (i, p) in pts.iter().enumerate() {
            let d = d2(p, q);
            if d < bd {
                bd = d;
                best = i;
            }
        }
        best
    };
    let of = op.first().unwrap();
    let ol = op.last().unwrap();
    let ef = ep.first().unwrap();
    let el = ep.last().unwrap();
    let tail: Vec<[f64; 3]> = if d2(ol, el) > 1e-10 {
        let i = nearest_idx(&ep, ol);
        ep[i..].to_vec()
    } else if d2(of, ef) > 1e-10 {
        let i = nearest_idx(&ep, of);
        ep[..=i].to_vec()
    } else {
        return None;
    };
    if tail.len() < 2 {
        return None;
    }
    let mut w = WireModel::solid_f64(name.into(), tail, [0.3, 1.0, 1.0, 1.0], false);
    w.pattern_length = 0.8;
    w.pattern = [0.5, -0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    w.line_weight_px = 1.6;
    Some(w)
}

/// Distance from `q` to the drawn (sampled) body of `e`.
fn dist_to_drawn(e: &EntityType, q: [f64; 2]) -> f64 {
    let pts = fence_sample_xy(e);
    let mut best = f64::MAX;
    for w in pts.windows(2) {
        let (a, b) = (w[0], w[1]);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len2 = dx * dx + dy * dy;
        let t = if len2 > 1e-12 {
            (((q[0] - a[0]) * dx + (q[1] - a[1]) * dy) / len2).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let px = a[0] + dx * t;
        let py = a[1] + dy * t;
        best = best.min((q[0] - px).hypot(q[1] - py));
    }
    best
}

/// Endpoints of the surviving pieces that are NOT endpoints of the original —
/// i.e. the actual cut points of a trim result.
fn piece_cut_points(orig: &EntityType, pieces: &[EntityType]) -> Vec<[f64; 2]> {
    let op = entity_pts(orig);
    if op.len() < 2 {
        return vec![];
    }
    let f = op.first().unwrap();
    let l = op.last().unwrap();
    let closed = (f[0] - l[0]).abs() < 1e-6 && (f[1] - l[1]).abs() < 1e-6;
    let ends: Vec<[f64; 3]> = if closed { vec![] } else { vec![*f, *l] };
    let mut out = Vec::new();
    for pe in pieces {
        let pp = entity_pts(pe);
        if pp.len() < 2 {
            continue;
        }
        for q in [pp.first().unwrap(), pp.last().unwrap()] {
            let is_orig_end = ends.iter().any(|e| {
                let dx = e[0] - q[0];
                let dy = e[1] - q[1];
                dx * dx + dy * dy < 1e-6
            });
            if !is_orig_end {
                out.push([q[0], q[1]]);
            }
        }
    }
    out
}

/// Edge: Extend guides (#336): for every cut point that does NOT lie on a
/// boundary's drawn body, draw a dashed guide along the boundary's implied
/// extension — from its drawn end to the cut — so the user sees WHICH edge
/// causes the cut there. Lines get a straight guide, arcs follow the circle.
fn implied_cut_guides(
    all: &[EntityType],
    entities: &ModifyEntityIndex,
    target: Handle,
    cuts: &[[f64; 2]],
) -> Vec<WireModel> {
    let mut out = Vec::new();
    'cuts: for (ci, cp) in cuts.iter().enumerate() {
        let tol = 1e-6 * (1.0 + cp[0].abs() + cp[1].abs());
        // Attributed to a drawn body → nothing implied to explain. A body within
        // `tol` of the cut has a box that reaches the cut, so only those are read.
        let reach = 2.0 * tol + 1e-9;
        let near = entities.handles_in([
            cp[0] - reach,
            cp[1] - reach,
            cp[0] + reach,
            cp[1] + reach,
        ]);
        for h in near {
            if h.is_null() || h == target {
                continue;
            }
            let Some(e) = entities.get(all, h) else {
                continue;
            };
            if dist_to_drawn(e, *cp) < tol {
                continue 'cuts;
            }
        }
        // Find the boundary whose extrapolation passes through the cut.
        for e in all {
            let h = e.common().handle;
            if h.is_null() || h == target {
                continue;
            }
            match e {
                EntityType::Line(l) => {
                    let (ax, ay) = (l.start.x, l.start.y);
                    let (dx, dy) = (l.end.x - ax, l.end.y - ay);
                    let len = dx.hypot(dy);
                    if len < 1e-9 {
                        continue;
                    }
                    // Perpendicular distance to the infinite line.
                    let d = ((cp[0] - ax) * dy - (cp[1] - ay) * dx).abs() / len;
                    if d < tol {
                        let d_start = (cp[0] - ax).hypot(cp[1] - ay);
                        let d_end = (cp[0] - l.end.x).hypot(cp[1] - l.end.y);
                        let from = if d_start < d_end {
                            [ax, ay, 0.0]
                        } else {
                            [l.end.x, l.end.y, 0.0]
                        };
                        let mut w = WireModel::solid_f64(
                            format!("edge_guide_{ci}"),
                            vec![from, [cp[0], cp[1], 0.0]],
                            OPT_YELLOW,
                            false,
                        );
                        w.pattern_length = 0.8;
                        w.pattern = [0.5, -0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                        out.push(w);
                        continue 'cuts;
                    }
                }
                EntityType::Arc(a) => {
                    let r = (cp[0] - a.center.x).hypot(cp[1] - a.center.y);
                    if (r - a.radius).abs() < tol {
                        // Follow the circle from the nearer drawn end to the
                        // cut, going the short way outside the drawn span.
                        let theta = (cp[1] - a.center.y).atan2(cp[0] - a.center.x);
                        let a0 = norm(a.start_angle);
                        let a1 = norm(a.end_angle);
                        let ccw_from_end = (theta - a1).rem_euclid(TAU);
                        let cw_from_start = (a0 - theta).rem_euclid(TAU);
                        let (base, sweep) = if ccw_from_end <= cw_from_start {
                            (a1, ccw_from_end)
                        } else {
                            (a0, -cw_from_start)
                        };
                        let steps = ((sweep.abs() * 16.0).ceil() as usize).max(2);
                        let pts: Vec<[f64; 3]> = (0..=steps)
                            .map(|i| {
                                let ang = base + sweep * (i as f64 / steps as f64);
                                [
                                    a.center.x + a.radius * ang.cos(),
                                    a.center.y + a.radius * ang.sin(),
                                    0.0,
                                ]
                            })
                            .collect();
                        let mut w = WireModel::solid_f64(
                            format!("edge_guide_{ci}"),
                            pts,
                            OPT_YELLOW,
                            false,
                        );
                        w.pattern_length = 0.8;
                        w.pattern = [0.5, -0.3, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
                        out.push(w);
                        continue 'cuts;
                    }
                }
                _ => {}
            }
        }
    }
    out
}

/// Extend hover preview: the whole result in cyan, the added tail dashed and
/// — with Edge: Extend on — a guide along the implied boundary that the new
/// endpoint lands on.
fn extend_hover_wires(
    orig: &EntityType,
    ext: &EntityType,
    all: &[EntityType],
    entities: &ModifyEntityIndex,
    target: Handle,
    implied_edges: bool,
) -> Vec<WireModel> {
    let mut out = vec![WireModel::solid_f64(
        "extend_prev".into(),
        entity_pts(ext),
        WireModel::PREVIEW,
        false,
    )];
    if let Some(t) = extend_tail_preview(orig, ext, "extend_tail") {
        out.push(t);
    }
    if implied_edges {
        // The moved endpoint is the cut against the (implied) boundary.
        let cuts = piece_cut_points(orig, std::slice::from_ref(ext));
        out.extend(implied_cut_guides(all, entities, target, &cuts));
    }
    out
}

/// Takes the object `handle` out of a TRIM or EXTEND working set: its entity,
/// its index entry and its boundary geometry. Only that object's entries
/// change, so a pick costs its own size rather than the drawing's.
/// Takes `handles` out of the working set: their entities leave the list and the
/// index, and their boundary geometry and picked-edge membership go too. Each
/// entity is found through the index, so the cost follows the number of handles
/// rather than the size of the drawing; the boundary list is filtered once.
fn take_out_of_set(
    all_entities: &mut Vec<EntityType>,
    entity_index: &mut ModifyEntityIndex,
    geos: &mut Vec<Geo>,
    edge_set: &mut Vec<Handle>,
    handles: &[Handle],
) {
    for &handle in handles {
        // The index's position is checked against the list before use; a stale
        // entry falls back to the scan, so no entity is missed.
        let position = entity_index
            .position_of(handle)
            .filter(|&p| all_entities.get(p).is_some_and(|e| e.common().handle == handle))
            .or_else(|| all_entities.iter().position(|e| e.common().handle == handle));
        let Some(position) = position else {
            continue;
        };
        all_entities.swap_remove(position);
        entity_index.remove(handle);
        if let Some(moved) = all_entities.get(position) {
            entity_index.relocate(moved.common().handle, position);
        }
    }
    let gone: FxHashSet<Handle> = handles.iter().copied().collect();
    geos.retain(|geo| !gone.contains(&geo_handle(geo)));
    edge_set.retain(|edge| !gone.contains(edge));
}

/// Positions of the first `count` entities that have no handle yet: the pieces
/// a replacement staged and the host has not yet given handles.
fn placeholder_positions(all_entities: &[EntityType], count: usize) -> Vec<usize> {
    all_entities
        .iter()
        .enumerate()
        .filter(|(_, entity)| entity.common().handle.is_null())
        .map(|(position, _)| position)
        .take(count)
        .collect()
}

/// The same positions as `placeholder_positions`, found in the last `pending`
/// entries where a TRIM session stages its pieces, so a batch of replacements
/// costs the pieces rather than the drawing. Falls back to the full scan if the
/// staged tail does not hold them.
fn pending_placeholder_positions(all_entities: &[EntityType], pending: usize, count: usize) -> Vec<usize> {
    let start = all_entities.len().saturating_sub(pending);
    let tail: Vec<usize> = (start..all_entities.len())
        .filter(|&position| all_entities[position].common().handle.is_null())
        .take(count)
        .collect();
    if tail.len() == count.min(pending) {
        tail
    } else {
        placeholder_positions(all_entities, count)
    }
}

/// Boundary geometry positions by handle, so a hover or pick reads only the
/// boundaries that can reach its target instead of walking every boundary.
#[derive(Default)]
struct GeoSlots {
    by_handle: FxHashMap<Handle, Vec<usize>>,
    /// Geometry that reaches past its object's box (rays, implied lines and arcs)
    /// always counts; see [`Geo::reaches_past_its_box`].
    unbounded: Vec<usize>,
}

impl GeoSlots {
    fn build(geos: &[Geo]) -> Self {
        let mut slots = Self::default();
        for (index, geo) in geos.iter().enumerate() {
            slots.push(geo, index);
        }
        slots
    }

    fn push(&mut self, geo: &Geo, index: usize) {
        self.by_handle.entry(geo.handle()).or_default().push(index);
        if geo.reaches_past_its_box() {
            self.unbounded.push(index);
        }
    }

    /// The positions of the boundaries that belong to `handles`, plus the
    /// unbounded ones, in list order so the candidates keep their usual order.
    fn candidates(&self, handles: &FxHashSet<Handle>) -> Vec<usize> {
        let mut positions: Vec<usize> = self.unbounded.clone();
        for handle in handles {
            if let Some(slots) = self.by_handle.get(handle) {
                positions.extend_from_slice(slots);
            }
        }
        positions.sort_unstable();
        positions.dedup();
        positions
    }
}

#[cfg(test)]
thread_local! {
    /// How many times this thread rebuilt the boundary geometry of a TRIM session.
    /// The tests read it to prove an edit step does not rebuild it.
    static GEO_REBUILDS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Adds the pieces at `positions`, now that the host has given them handles, to
/// the index and to the boundary geometry. With a boundary edge selection, the
/// geometry comes only from the picked edges, so pieces add none.
/// The broad phase of one fence pass, borrowed from the command that owns the
/// objects and boundaries. A trim cuts a target only inside its own box, so a
/// boundary whose box misses the target cannot touch it; the index finds the
/// rest. Extend is not bounded this way (an extension reaches past its target's
/// box), so an extend pass keeps every boundary.
#[derive(Clone, Copy)]
struct BoundaryReach<'a> {
    entities: &'a ModifyEntityIndex,
    slots: &'a GeoSlots,
}

#[cfg(test)]
thread_local! {
    /// How many boundary lookups fence passes and previews made on this thread.
    /// The tests read it to prove a target the fence does not cross costs none.
    static BROAD_LOOKUPS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The boundary lookups made on this thread so far (tests only).
#[cfg(test)]
pub(crate) fn boundary_lookups_made() -> usize {
    BROAD_LOOKUPS.with(|count| count.get())
}

impl<'a> BoundaryReach<'a> {
    /// The boundaries that can cut `target`, in list order. A target without a
    /// box has no broad phase to read, so every boundary is kept.
    fn of<'g>(
        &self,
        all: &[EntityType],
        geos: &'g [Geo],
        target: Handle,
    ) -> std::borrow::Cow<'g, [Geo]> {
        #[cfg(test)]
        BROAD_LOOKUPS.with(|count| count.set(count.get() + 1));
        match self.entities.nearby_handles(all, target) {
            Some(handles) => std::borrow::Cow::Owned(
                self.slots
                    .candidates(&handles)
                    .into_iter()
                    .filter_map(|position| geos.get(position).cloned())
                    .collect(),
            ),
            None => std::borrow::Cow::Borrowed(geos),
        }
    }

    /// The boundaries an extension of `target` can meet, in list order. A line
    /// extends from either end along its own line, and the point where it stops
    /// lies on a finite boundary, which lies inside `extents` (the box of every
    /// object). So only boundaries whose boxes reach the part of each end's ray
    /// inside `extents` can stop it; infinite and implied boundaries always count.
    /// Any other kind of target keeps every boundary.
    fn of_extension<'g>(
        &self,
        all: &[EntityType],
        geos: &'g [Geo],
        target: Handle,
        extents: [f64; 4],
    ) -> std::borrow::Cow<'g, [Geo]> {
        #[cfg(test)]
        BROAD_LOOKUPS.with(|count| count.set(count.get() + 1));
        let Some(EntityType::Line(line)) = self.entities.get(all, target) else {
            return std::borrow::Cow::Borrowed(geos);
        };
        let a = [line.start.x, line.start.y];
        let b = [line.end.x, line.end.y];
        let direction = [b[0] - a[0], b[1] - a[1]];
        if direction[0].hypot(direction[1]) < 1e-9 {
            return std::borrow::Cow::Borrowed(geos);
        }
        let span = (extents[2] - extents[0]).max(extents[3] - extents[1]).max(1.0);
        let pad = span * 1.0e-10 + 1.0e-7;
        let mut handles = FxHashSet::default();
        for (from, dir) in [(b, direction), (a, [-direction[0], -direction[1]])] {
            let Some((p0, p1)) = ray_reach_segment(from, dir, extents) else {
                continue;
            };
            let query = [
                p0[0].min(p1[0]) - pad,
                p0[1].min(p1[1]) - pad,
                p0[0].max(p1[0]) + pad,
                p0[1].max(p1[1]) + pad,
            ];
            for handle in self.entities.handles_in(query) {
                // Keep a boundary only when its own box meets the segment: the
                // query box alone is wider than the segment for a shallow ray.
                let meets = match self.entities.get(all, handle).and_then(entity_world_aabb_f64) {
                    Some(aabb) => segment_meets_box(
                        p0,
                        p1,
                        [aabb[0] - pad, aabb[1] - pad, aabb[2] + pad, aabb[3] + pad],
                    ),
                    None => true,
                };
                if meets {
                    handles.insert(handle);
                }
            }
        }
        std::borrow::Cow::Owned(
            self.slots
                .candidates(&handles)
                .into_iter()
                .filter_map(|position| geos.get(position).cloned())
                .collect(),
        )
    }
}

/// The box of every object in the drawing, the region an extension can stop in.
/// Rays and xlines are infinite and always checked, so they do not count.
fn drawing_extents(all: &[EntityType]) -> [f64; 4] {
    let mut extents = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
    for entity in all {
        if matches!(entity, EntityType::Ray(_) | EntityType::XLine(_)) {
            continue;
        }
        if let Some(aabb) = entity_world_aabb_f64(entity) {
            extents[0] = extents[0].min(aabb[0]);
            extents[1] = extents[1].min(aabb[1]);
            extents[2] = extents[2].max(aabb[2]);
            extents[3] = extents[3].max(aabb[3]);
        }
    }
    // With no bounded object there is no finite boundary, so any box will do.
    if extents[0] > extents[2] || extents[1] > extents[3] {
        [0.0; 4]
    } else {
        extents
    }
}

/// The part of the ray `from + s * dir` (s >= 0) that lies inside `extents`, as
/// its two ends, or None when the ray misses them. `dir` must not be zero.
fn ray_reach_segment(
    from: [f64; 2],
    dir: [f64; 2],
    extents: [f64; 4],
) -> Option<([f64; 2], [f64; 2])> {
    let (mut lo, mut hi) = (0.0_f64, f64::INFINITY);
    for axis in 0..2 {
        let (p, d) = (from[axis], dir[axis]);
        let (min, max) = (extents[axis], extents[axis + 2]);
        if d == 0.0 {
            if p < min || p > max {
                return None;
            }
        } else {
            let (s1, s2) = ((min - p) / d, (max - p) / d);
            lo = lo.max(s1.min(s2));
            hi = hi.min(s1.max(s2));
            if lo > hi {
                return None;
            }
        }
    }
    let p0 = [from[0] + lo * dir[0], from[1] + lo * dir[1]];
    let p1 = [from[0] + hi * dir[0], from[1] + hi * dir[1]];
    Some((p0, p1))
}

fn adopt_into_set(
    all_entities: &[EntityType],
    entity_index: &mut ModifyEntityIndex,
    geos: &mut Vec<Geo>,
    edge_set: &[Handle],
    implied_edges: bool,
    positions: &[usize],
) {
    let pieces: Vec<EntityType> = positions
        .iter()
        .filter_map(|&position| all_entities.get(position).cloned())
        .collect();
    for (position, piece) in positions.iter().zip(&pieces) {
        entity_index.insert(piece, *position);
    }
    if edge_set.is_empty() {
        let mut added = build_geos(&pieces);
        if implied_edges {
            imply_edge_geos(&mut added);
        }
        geos.extend(added);
    }
}

pub struct TrimCommand {
    all_entities: Vec<EntityType>,
    entity_index: ModifyEntityIndex,
    geos: Vec<Geo>,
    /// Where each boundary's geometry sits in `geos`, by handle.
    geo_slots: GeoSlots,
    /// Pieces staged at the end of `all_entities` that the host has not yet given
    /// handles; each replacement callback takes the next ones.
    staged: usize,
    mode: TrimMode,
    /// Cutting-edge selection; empty = every object cuts (quick mode).
    edge_set: Vec<Handle>,
    /// Edge option: boundaries extrapolate past their drawn extent.
    implied_edges: bool,
    /// Live Shift state — Shift+click extends instead of trims (#336).
    shift: bool,
    /// Whether the view being trimmed in is plan (for Project View); None when the
    /// host has not said.
    view_plan: Option<bool>,
    /// Document steps this command has made; U takes one back. The host keeps
    /// the drawing itself and hands it back through `on_document_undone`.
    made: usize,
    /// The objects the command started with, in order. An undo or a refused
    /// replacement takes exactly these back from the drawing as it now is.
    scope: Vec<Handle>,
}

impl TrimCommand {
    /// Tell the command whether the view it started in is plan, for Project View.
    pub fn set_view_plan(&mut self, plan: Option<bool>) {
        self.view_plan = plan;
    }

    /// The line printed when TRIM starts.
    pub fn settings_line(&self) -> String {
        settings_text(self.implied_edges)
    }

    pub fn new(all_entities: Vec<EntityType>) -> Self {
        Self::with_cutting_edges(all_entities, Vec::new())
    }

    pub fn with_cutting_edges(
        all_entities: Vec<EntityType>,
        initial_edges: Vec<Handle>,
    ) -> Self {
        let scope: Vec<Handle> = all_entities.iter().map(|e| e.common().handle).collect();
        let all_entities: Vec<EntityType> = all_entities
            .iter()
            .map(entity_with_lwpolyline_world_xy)
            .collect();

        let entity_index = ModifyEntityIndex::build(&all_entities);

        let mode = starting_mode(!initial_edges.is_empty());
        let mut cmd = Self {
            all_entities,
            entity_index,
            geos: Vec::new(),
            geo_slots: GeoSlots::default(),
            staged: 0,
            mode,
            edge_set: initial_edges,
            implied_edges: defaults::get_implied_edges(),
            shift: false,
            view_plan: None,
            made: 0,
            scope,
        };

        cmd.rebuild_geos();

        cmd
    }

    /// Counts a document step this command is about to make, so U can take it
    /// back. The entity list itself is resynced from the document on undo.
    fn record_before_operation(&mut self) {
        self.made += 1;
    }

    /// Takes back the objects the command started with, as the drawing holds
    /// them now, keeping only the picked edges that still exist.
    fn resync(&mut self, document: &codec::CadDocument) {
        self.all_entities = self
            .scope
            .iter()
            .filter_map(|handle| document.get_entity(*handle))
            .map(entity_with_lwpolyline_world_xy)
            .collect();
        self.staged = 0;
        let known: FxHashSet<Handle> = self.all_entities.iter().map(|e| e.common().handle).collect();
        self.edge_set.retain(|handle| known.contains(handle));
        self.rebuild_geos();
    }

    /// Boundary geometry from the edge selection (or everything when none),
    /// with the Edge option's implied extrapolation applied on top.
    fn rebuild_geos(&mut self) {
        #[cfg(test)]
        GEO_REBUILDS.with(|count| count.set(count.get() + 1));
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.geos = if self.edge_set.is_empty() {
            build_geos(&self.all_entities)
        } else {
            let edges: FxHashSet<Handle> = self.edge_set.iter().copied().collect();
            let picked: Vec<EntityType> = self
                .all_entities
                .iter()
                .filter(|e| edges.contains(&e.common().handle))
                .cloned()
                .collect();
            build_geos(&picked)
        };
        if self.implied_edges {
            imply_edge_geos(&mut self.geos);
        }
        self.geo_slots = GeoSlots::build(&self.geos);
    }

    /// Exact analytic boundaries whose boxes overlap the picked entity. The
    /// host already narrowed the cursor pick; this second broad phase keeps
    /// TRIM preview/intersection work local on dense drawings. Only the
    /// boundaries of the nearby candidates are read, so the cost follows them
    /// and not the number of boundaries.
    fn nearby_geos(&self, handle: Handle) -> std::borrow::Cow<'_, [Geo]> {
        let Some(handles) = self.entity_index.nearby_handles(&self.all_entities, handle) else {
            return std::borrow::Cow::Borrowed(self.geos.as_slice());
        };
        // Infinite boundaries (implied edges, rays) reach the whole drawing, so
        // they are always checked; the rest must meet the target's box.
        std::borrow::Cow::Owned(
            self.geo_slots
                .candidates(&handles)
                .into_iter()
                .filter_map(|position| self.geos.get(position).cloned())
                .collect(),
        )
    }

    /// The boundaries for picking `handle` under the PROJMODE setting: the
    /// nearby ones, or all of them when `nearby` is false.
    fn projected_geos_for(&self, handle: Handle, nearby: bool) -> Result<std::borrow::Cow<'_, [Geo]>, String> {
        let geos = if nearby {
            self.nearby_geos(handle)
        } else {
            std::borrow::Cow::Borrowed(self.geos.as_slice())
        };
        projected_geos(&self.all_entities, handle, geos, defaults::get_project_mode(), self.view_plan)
    }

    /// The command's own broad phase for a fence pass. A Shift fence extends, and
    /// the pass bounds an extension by the drawing's extents, so both read it.
    fn boundary_reach(&self) -> Option<BoundaryReach<'_>> {
        Some(BoundaryReach {
            entities: &self.entity_index,
            slots: &self.geo_slots,
        })
    }

    fn fence_run(
        &mut self,
        fence: &[[f64; 2]],
        window: Option<CrossingWindow>,
    ) -> CmdResult {
        let repl = fence_pass_with(
            &self.all_entities,
            &self.geos,
            self.boundary_reach(),
            fence,
            window,
            self.shift,
        );
        if repl.is_empty() {
            return CmdResult::ReportError(fence_nothing_message(self.shift));
        }
        // The command stays active after a fence or crossing pass, and the host
        // hands the new handles back, so the model follows the drawing.
        self.record_before_operation();
        self.stage_replacements(&repl);
        CmdResult::ReplaceManyContinue(repl)
    }

    /// Takes the replaced entities out of the working set in one pass and stages
    /// their pieces at its end, to be given handles by `on_entity_replaced`.
    fn stage_replacements(&mut self, replacements: &[(Handle, Vec<EntityType>)]) {
        let handles: Vec<Handle> = replacements.iter().map(|(handle, _)| *handle).collect();
        take_out_of_set(
            &mut self.all_entities,
            &mut self.entity_index,
            &mut self.geos,
            &mut self.edge_set,
            &handles,
        );
        self.geo_slots = GeoSlots::build(&self.geos);
        for (_, entities) in replacements {
            self.stage_pieces(entities);
        }
    }

    /// Appends pieces that the host will give handles to, and counts them as staged.
    fn stage_pieces(&mut self, pieces: &[EntityType]) {
        self.all_entities.extend(pieces.iter().cloned());
        self.staged += pieces.len();
    }
}

impl CadCommand for TrimCommand {
    fn name(&self) -> &'static str {
        "TRIM"
    }

    fn prompt(&self) -> String {
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        let undoable = self.made > 0;
        match &self.mode {
            TrimMode::Pick => pick_prompt("TRIM", true, quick, undoable),
            TrimMode::SelectEdges => {
                if self.edge_set.is_empty() {
                    "TRIM  Select objects or [mOde] <select all>:".to_string()
                } else {
                    "TRIM  Select objects:".to_string()
                }
            }
            TrimMode::Fence(pick) => {
                if pick.is_empty() {
                    "TRIM  Specify first fence point or pick/drag cursor:".to_string()
                } else {
                    "TRIM  Specify next fence point or [Undo]:".to_string()
                }
            }
            TrimMode::CrossFirst => "TRIM  Specify first corner:".to_string(),
            TrimMode::CrossSecond(_) => "TRIM  Specify opposite corner:".to_string(),
            TrimMode::Erase { picked } => {
                if *picked {
                    "TRIM  Select objects to erase:".to_string()
                } else {
                    "TRIM  Select objects to erase or <exit>:".to_string()
                }
            }
            TrimMode::Project => project_prompt("TRIM"),
            TrimMode::ChooseMode { .. } => mode_prompt("TRIM", "trim"),
            TrimMode::ChooseEdge => edge_prompt("TRIM", self.implied_edges),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        match self.mode {
            TrimMode::Pick => {
                let mut options = vec![CmdOption::new("Cutting edges", "T")];
                if !quick {
                    options.push(CmdOption::new("Fence", "F"));
                }
                options.push(CmdOption::new("Crossing", "C"));
                options.push(CmdOption::new("Mode", "O"));
                options.push(CmdOption::new("Project", "P"));
                if !quick {
                    options.push(CmdOption::new(
                        if self.implied_edges { "Edge: Extend" } else { "Edge: No extend" },
                        "E",
                    ));
                }
                options.push(CmdOption::new("Erase", "R"));
                if self.made > 0 {
                    options.push(CmdOption::new("Undo", "U"));
                }
                options.push(CmdOption::enter("Done"));
                options
            }
            _ => vec![CmdOption::enter("Done")],
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        // Consumed inputs return Some(NeedPoint) — None would be offered to
        // the command a second time by the driver.
        match self.mode {
            TrimMode::Project => {
                return Some(match apply_project_answer(text) {
                    Ok(()) => {
                        self.mode = TrimMode::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            TrimMode::ChooseMode { return_to_edges } => {
                return Some(match apply_mode_answer(text) {
                    Ok(()) => {
                        self.mode = if return_to_edges { TrimMode::SelectEdges } else { TrimMode::Pick };
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            TrimMode::ChooseEdge => {
                return Some(match apply_edge_answer(text, self.implied_edges) {
                    Ok(value) => {
                        self.implied_edges = value;
                        defaults::set_implied_edges(value);
                        self.rebuild_geos();
                        self.mode = TrimMode::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            _ => {}
        }
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        let answer = text.trim().to_uppercase();
        let keyword = matches!(answer.as_str(), "F" | "FENCE" | "E" | "EDGE");
        if quick && keyword && matches!(self.mode, TrimMode::Pick | TrimMode::SelectEdges) {
            return Some(CmdResult::ReportError(invalid_keyword_message(true, true)));
        }
        if matches!(answer.as_str(), "F" | "FENCE" | "C" | "CROSSING") {
            if let Some(message) = area_pick_projection_refusal(self.view_plan) {
                return Some(CmdResult::ReportError(message));
            }
        }
        match answer.as_str() {
            "P" | "PROJECT" => {
                self.mode = TrimMode::Project;
                Some(CmdResult::NeedPoint)
            }
            "O" | "MODE" => {
                let return_to_edges = matches!(self.mode, TrimMode::SelectEdges);
                self.mode = TrimMode::ChooseMode { return_to_edges };
                Some(CmdResult::NeedPoint)
            }
            "T" | "CUTTING" | "CUTTINGEDGES" => {
                self.edge_set.clear();
                self.mode = TrimMode::SelectEdges;
                Some(CmdResult::NeedPoint)
            }
            "F" | "FENCE" => {
                self.mode = TrimMode::Fence(FencePick::fence());
                Some(CmdResult::NeedPoint)
            }
            "C" | "CROSSING" => {
                self.mode = TrimMode::CrossFirst;
                Some(CmdResult::NeedPoint)
            }
            "E" | "EDGE" => {
                self.mode = TrimMode::ChooseEdge;
                Some(CmdResult::NeedPoint)
            }
            "R" | "ERASE" => {
                self.mode = TrimMode::Erase { picked: false };
                Some(CmdResult::NeedPoint)
            }
            "U" | "UNDO" if matches!(self.mode, TrimMode::Pick) && self.made > 0 => {
                Some(CmdResult::UndoDocument)
            }
            _ => None,
        }
    }

    fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(
            self.mode,
            TrimMode::Pick | TrimMode::SelectEdges | TrimMode::Erase { .. }
        )
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match self.mode {
            TrimMode::SelectEdges => {
                // Toggle membership; the boundary rebuilds on Enter.
                if let Some(pos) = self.edge_set.iter().position(|h| *h == handle) {
                    self.edge_set.remove(pos);
                } else {
                    self.edge_set.push(handle);
                }
                CmdResult::NeedPoint
            }
            TrimMode::Project => return CmdResult::NeedPoint,
            TrimMode::Erase { .. } => {
                // Erase option: delete without needing an intersection.
                if self.entity_index.get(&self.all_entities, handle).is_none() {
                    return CmdResult::NeedPoint;
                }
                self.record_before_operation();
                take_out_of_set(
                    &mut self.all_entities,
                    &mut self.entity_index,
                    &mut self.geos,
                    &mut self.edge_set,
                    &[handle],
                );
                self.geo_slots = GeoSlots::build(&self.geos);
                self.mode = TrimMode::Erase { picked: true };
                CmdResult::ReplaceEntity(handle, vec![])
            }
            _ => {
                let (px, py) = (pt.x, pt.y);
                if let Some(entity) = self.entity_index.get(&self.all_entities, handle) {
                    if lies_on_tilted_plane(entity) {
                        return CmdResult::ReportError(if self.shift {
                            t!("EXTEND: a polyline on a tilted plane cannot be extended in plan view.").into_owned()
                        } else {
                            t!("TRIM: a polyline on a tilted plane cannot be trimmed in plan view.").into_owned()
                        });
                    }
                }
                let geos = match self.projected_geos_for(handle, !self.shift) {
                    Ok(geos) => geos,
                    Err(message) => return CmdResult::ReportError(message),
                };
                let new_entities = if self.shift {
                    // Shift+click swaps to Extend for this pick (#336).
                    pick_extend_at(&self.all_entities, &geos, handle, px, py)
                        .map(|e| vec![e])
                } else {
                    pick_trim_at(&self.all_entities, &geos, handle, px, py)
                };
                if let Some(new_entities) = new_entities {
                    // Pre-stage: the old entry leaves the working set now, and the
                    // pieces join with NULL handles until on_entity_replaced gives
                    // them handles and adds them to the index and the geometry.
                    if self.entity_index.get(&self.all_entities, handle).is_some() {
                        self.record_before_operation();
                        take_out_of_set(
                            &mut self.all_entities,
                            &mut self.entity_index,
                            &mut self.geos,
                            &mut self.edge_set,
                            &[handle],
                        );
                        self.geo_slots = GeoSlots::build(&self.geos);
                        self.stage_pieces(&new_entities);
                    }
                    CmdResult::ReplaceEntity(handle, new_entities)
                } else {
                    let entity = self.entity_index.get(&self.all_entities, handle);
                    if self.shift {
                        CmdResult::ReportError(extend_refusal(entity))
                    } else {
                        CmdResult::ReportError(trim_refusal(entity))
                    }
                }
            }
        }
    }

    fn on_entity_replaced(&mut self, _old: Handle, new_handles: &[codec::Handle]) {
        // Each callback gives the next staged pieces their handles, in order;
        // the index and the boundary geometry take on just those pieces.
        let count = new_handles.len().min(self.staged);
        let positions = pending_placeholder_positions(&self.all_entities, self.staged, count);
        for (&position, &handle) in positions.iter().zip(new_handles) {
            self.all_entities[position].as_entity_mut().set_handle(handle);
        }
        self.staged -= positions.len();
        let first_new_geo = self.geos.len();
        adopt_into_set(
            &self.all_entities,
            &mut self.entity_index,
            &mut self.geos,
            &self.edge_set,
            self.implied_edges,
            &positions,
        );
        for index in first_new_geo..self.geos.len() {
            self.geo_slots.push(&self.geos[index], index);
        }
    }

    fn on_drag_selection(
        &mut self,
        fence: &[[f64; 2]],
        window: Option<([f64; 2], [f64; 2])>,
    ) -> Option<CmdResult> {
        if !matches!(self.mode, TrimMode::Pick) || fence.len() < 2 {
            return None;
        }
        let window = window.map(|(min, max)| CrossingWindow { min, max });
        let replacements = fence_pass_with(
            &self.all_entities,
            &self.geos,
            self.boundary_reach(),
            fence,
            window,
            self.shift,
        );
        if replacements.is_empty() {
            return Some(CmdResult::ReportError(fence_nothing_message(self.shift)));
        }
        self.record_before_operation();
        self.stage_replacements(&replacements);
        Some(CmdResult::ReplaceManyContinue(replacements))
    }

    fn accepts_drag_selection(&self) -> bool {
        matches!(self.mode, TrimMode::Pick)
    }

    fn on_hover_entity(&mut self, handle: Handle, pt: DVec3) -> Vec<WireModel> {
        match self.mode {
            TrimMode::SelectEdges => {
                // Picked cutting edges stay highlighted; the hovered candidate
                // joins them at half strength.
                let mut out: Vec<WireModel> = self
                    .edge_set
                    .iter()
                    .filter_map(|h| self.entity_index.get(&self.all_entities, *h))
                    .map(|e| {
                        WireModel::solid_f64("edge_sel".into(), entity_pts(e), OPT_YELLOW, false)
                    })
                    .collect();
                if !handle.is_null() && !self.edge_set.contains(&handle) {
                    if let Some(e) = self.entity_index.get(&self.all_entities, handle) {
                        let mut c = OPT_YELLOW;
                        c[3] = 0.45;
                        out.push(WireModel::solid_f64(
                            "edge_cand".into(),
                            entity_pts(e),
                            c,
                            false,
                        ));
                    }
                }
                return out;
            }
            TrimMode::Erase { .. } => {
                // Erase mode: the hovered object previews fully red.
                if let Some(e) = self.entity_index.get(&self.all_entities, handle) {
                    return vec![WireModel::solid_f64(
                        "erase_prev".into(),
                        entity_pts(e),
                        DIM_RED,
                        false,
                    )];
                }
                return vec![];
            }
            TrimMode::Pick => {}
            _ => return vec![],
        }
        if self.shift {
            // Shift held: preview the extend result instead.
            let Ok(geos) = self.projected_geos_for(handle, false) else {
                return vec![];
            };
            if let Some(ext) = pick_extend_at(&self.all_entities, &geos, handle, pt.x, pt.y) {
                if let Some(orig) = self.entity_index.get(&self.all_entities, handle) {
                    return extend_hover_wires(
                        orig,
                        &ext,
                        &self.all_entities,
                        &self.entity_index,
                        handle,
                        self.implied_edges,
                    );
                }
                return vec![WireModel::solid_f64(
                    "extend_prev".into(),
                    entity_pts(&ext),
                    WireModel::PREVIEW,
                    false,
                )];
            }
            return vec![];
        }
        if handle.is_null() {
            return vec![];
        }

        let Ok(geos) = self.projected_geos_for(handle, true) else {
            return vec![];
        };
        let geos: &[Geo] = &geos;
        let entity = self
            .entity_index.get(&self.all_entities, handle);

        let mut hover_wires = match entity {
            Some(EntityType::Line(l)) => {
                let ax = l.start.x;
                let ay = l.start.y;
                let bx = l.end.x;
                let by = l.end.y;
                let ts = line_seg_ts(ax, ay, bx, by, handle, geos);
                if ts.is_empty() {
                    return vec![];
                }
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                let t_click = if len2 > 1e-12 {
                    ((pt.x as f64 - ax) * dx + (pt.y as f64 - ay) * dy) / len2
                } else {
                    0.5
                };
                let survivors = trim_line(l, &ts, t_click);
                let removed = WireModel::solid_f64("trim_rm".into(), line_pts(l), DIM_RED, false);
                let mut out = vec![removed];
                for (i, e) in survivors.iter().enumerate() {
                    let pts = entity_pts(e);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::Arc(a)) => {
                let cx = a.center.x;
                let cy = a.center.y;
                let a0 = a.start_angle;
                let a1 = a.end_angle;
                let ts = arc_seg_ts(cx, cy, a.radius, a0, a1, handle, geos);
                if ts.is_empty() {
                    return vec![];
                }
                let click_angle = (pt.y as f64 - cy).atan2(pt.x as f64 - cx);
                let t_click = arc_t(click_angle, a0, a1);
                let survivors = trim_arc(a, &ts, t_click);
                let orig_pts = arc_pts(cx, cy, a.radius, a0, a1, a.center.z);
                let removed = WireModel::solid_f64("trim_rm".into(), orig_pts, DIM_RED, false);
                let mut out = vec![removed];
                for (i, e) in survivors.iter().enumerate() {
                    let pts = entity_pts(e);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::Circle(c)) => {
                let cx = c.center.x;
                let cy = c.center.y;
                let ts = arc_seg_ts(cx, cy, c.radius, 0.0, TAU, handle, geos);
                if ts.len() < 2 {
                    return vec![];
                }
                let click_angle = (pt.y as f64 - cy).atan2(pt.x as f64 - cx);
                let t_click = arc_t(click_angle, 0.0, TAU);
                let survivors = trim_circle(c, &ts, t_click);
                if survivors.is_empty() {
                    return vec![];
                }
                let orig_pts = arc_pts(cx, cy, c.radius, 0.0, TAU, c.center.z);
                let removed = WireModel::solid_f64("trim_rm".into(), orig_pts, DIM_RED, false);
                let mut out = vec![removed];
                for (i, e) in survivors.iter().enumerate() {
                    let pts = entity_pts(e);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::Ray(r)) => {
                let bx = r.base_point.x;
                let by = r.base_point.y;
                let curve = ray_curve(r);
                let ts = cut_params(&curve, handle, geos);
                if ts.is_empty() {
                    return vec![];
                }
                let t_click = curve.parameter_at([pt.x as f64, pt.y as f64]);
                let survivors = trim_ray(r, &ts, t_click);
                // Show a finite preview section (20 units) for the original ray
                let far = [
                    bx + r.direction.x * 20.0,
                    by + r.direction.y * 20.0,
                    r.base_point.z,
                ];
                let base = [bx, by, r.base_point.z];
                let removed = WireModel::solid_f64("trim_rm".into(), vec![base, far], DIM_RED, false);
                let mut out = vec![removed];
                for (i, e) in survivors.iter().enumerate() {
                    let pts = entity_pts(e);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::XLine(x)) => {
                let bx = x.base_point.x;
                let by = x.base_point.y;
                let curve = xline_curve(x);
                let ts = cut_params(&curve, handle, geos);
                if ts.is_empty() {
                    return vec![];
                }
                let t_click = curve.parameter_at([pt.x as f64, pt.y as f64]);
                let survivors = trim_xline(x, &ts, t_click);
                let neg = [
                    bx - x.direction.x * 20.0,
                    by - x.direction.y * 20.0,
                    x.base_point.z,
                ];
                let pos_pt = [
                    bx + x.direction.x * 20.0,
                    by + x.direction.y * 20.0,
                    x.base_point.z,
                ];
                let removed = WireModel::solid_f64("trim_rm".into(), vec![neg, pos_pt], DIM_RED, false);
                let mut out = vec![removed];
                for (i, e) in survivors.iter().enumerate() {
                    let pts = entity_pts(e);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::Ellipse(e)) => {
                let a = (e.major_axis.x.powi(2) + e.major_axis.y.powi(2)).sqrt();
                if a < 1e-9 {
                    return vec![];
                }
                let b = a * e.minor_axis_ratio;
                if b < 1e-9 {
                    return vec![];
                }
                let (nx, ny) = (e.major_axis.x / a, e.major_axis.y / a);
                let t0 = e.start_parameter;
                let mut t1 = e.end_parameter;
                if t1 <= t0 {
                    t1 += TAU;
                }
                let ts = ellipse_seg_ts(
                    e.center.x, e.center.y, a, b, nx, ny, t0, t1, handle, geos,
                );
                if ts.is_empty() {
                    return vec![];
                }
                let rx = pt.x as f64 - e.center.x;
                let ry = pt.y as f64 - e.center.y;
                let xl = rx * nx + ry * ny;
                let yl = -rx * ny + ry * nx;
                let t_ell = ellipse_closest_parameter(a, b, xl, yl);
                let t_click = arc_t(t_ell, t0, t1);
                let survivors = trim_ellipse(e, &ts, t_click);
                let orig_pts =
                    ellipse_pts(e.center.x, e.center.y, a, b, nx, ny, t0, t1, e.center.z);
                let removed = WireModel::solid_f64("trim_rm".into(), orig_pts, DIM_RED, false);
                let mut out = vec![removed];
                for (i, ent) in survivors.iter().enumerate() {
                    let pts = entity_pts(ent);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::Spline(s)) => {
                let Some(curve) = spline_to_nurbs(s) else {
                    return vec![];
                };
                let ts = spline_seg_ts_on(s, &curve, handle, geos);
                if ts.is_empty() {
                    return vec![];
                }
                let t_click = spline_pick_rel(&curve, pt.x as f64, pt.y as f64);
                let orig_pts = spline_pts_wire(s);
                let removed = WireModel::solid_f64("trim_rm".into(), orig_pts, DIM_RED, false);
                let survivors = trim_spline(s, &ts, t_click);
                let mut out = vec![removed];
                for (i, ent) in survivors.iter().enumerate() {
                    let pts = entity_pts(ent);
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        pts,
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            Some(EntityType::LwPolyline(p)) => {
                let Some(survivors) = trim_lwpolyline(p, pt.x as f64, pt.y as f64, geos)
                else {
                    return vec![];
                };
                let orig = WireModel::solid_f64("trim_rm".into(), entity_pts(entity.unwrap()), DIM_RED, false);
                let mut out = vec![orig];
                for (i, ent) in survivors.iter().enumerate() {
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        entity_pts(ent),
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                out
            }
            _ => vec![],
        };
        // Edge: Extend — explain cuts landing on an IMPLIED boundary with a
        // dashed guide from that boundary's drawn end to the cut point (#336).
        if self.implied_edges && !hover_wires.is_empty() {
            if let (Some(orig), Some(pieces)) = (
                entity,
                pick_trim_at(&self.all_entities, geos, handle, pt.x, pt.y),
            ) {
                let cuts = piece_cut_points(orig, &pieces);
                hover_wires.extend(implied_cut_guides(
                    &self.all_entities,
                    &self.entity_index,
                    handle,
                    &cuts,
                ));
            }
        }
        hover_wires
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &mut self.mode {
            TrimMode::Fence(pick) => {
                pick.push([pt.x, pt.y]);
                CmdResult::NeedPoint
            }
            TrimMode::CrossFirst => {
                self.mode = TrimMode::CrossSecond([pt.x, pt.y]);
                CmdResult::NeedPoint
            }
            TrimMode::CrossSecond(p1) => {
                // The rectangle's edges act as a 4-segment fence, and objects
                // wholly inside the window are picked too (crossing-selection
                // semantics).
                let p1 = *p1;
                let p2 = [pt.x, pt.y];
                self.mode = TrimMode::Pick;
                let rect = [p1, [p1[0], p2[1]], p2, [p2[0], p1[1]], p1];
                let window = CrossingWindow {
                    min: [p1[0].min(p2[0]), p1[1].min(p2[1])],
                    max: [p1[0].max(p2[0]), p1[1].max(p2[1])],
                };
                self.fence_run(&rect, Some(window))
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        match &self.mode {
            TrimMode::Fence(pick) if !pick.is_empty() => {
                let mut out = vec![pick.preview([pt.x, pt.y], "trim_fence")];
                let mut fpts = pick.path();
                fpts.push([pt.x, pt.y]);
                out.extend(fence_result_preview_with(
                    &self.all_entities,
                    &self.geos,
                    self.boundary_reach(),
                    &self.entity_index,
                    &fpts,
                    None,
                    self.shift,
                    self.implied_edges,
                ));
                out
            }
            TrimMode::CrossSecond(p1) => {
                let p1 = *p1;
                let p2 = [pt.x, pt.y];
                let mut out = vec![crossing_box_preview(p1, p2, "trim_cross")];
                let rect = [p1, [p1[0], p2[1]], p2, [p2[0], p1[1]], p1];
                let window = CrossingWindow {
                    min: [p1[0].min(p2[0]), p1[1].min(p2[1])],
                    max: [p1[0].max(p2[0]), p1[1].max(p2[1])],
                };
                out.extend(fence_result_preview_with(
                    &self.all_entities,
                    &self.geos,
                    self.boundary_reach(),
                    &self.entity_index,
                    &rect,
                    Some(window),
                    self.shift,
                    self.implied_edges,
                ));
                out
            }
            _ => Vec::new(),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match std::mem::replace(&mut self.mode, TrimMode::Pick) {
            TrimMode::SelectEdges => {
                self.rebuild_geos();
                CmdResult::NeedPoint
            }
            TrimMode::Fence(pick) if pick.is_usable() => self.fence_run(&pick.path(), None),
            TrimMode::ChooseMode { return_to_edges: true } => {
                self.mode = TrimMode::SelectEdges;
                CmdResult::NeedPoint
            }
            TrimMode::Fence(_)
            | TrimMode::CrossFirst
            | TrimMode::CrossSecond(_)
            | TrimMode::Erase { .. }
            | TrimMode::Project
            | TrimMode::ChooseMode { .. }
            | TrimMode::ChooseEdge => CmdResult::NeedPoint,
            TrimMode::Pick => CmdResult::Cancel,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        // Esc leaves a sub-mode first; a second Esc ends the command.
        if !matches!(self.mode, TrimMode::Pick) {
            self.mode = TrimMode::Pick;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }

    fn on_document_undone(&mut self, document: &codec::CadDocument) {
        // The host undid the last document step this command made; the
        // document holds the drawing from before it.
        self.made = self.made.saturating_sub(1);
        self.resync(document);
        self.mode = TrimMode::Pick;
    }

    fn on_replace_refused(&mut self, document: &codec::CadDocument) {
        // The refused pick never reached the document, so drop its count.
        self.made = self.made.saturating_sub(1);
        self.resync(document);
    }
}

// ══════════════════════════════════════════════════════════════════════════
// ExtendCommand
// ══════════════════════════════════════════════════════════════════════════

pub struct ExtendCommand {
    all_entities: Vec<EntityType>,
    entity_index: ModifyEntityIndex,
    geos: Vec<Geo>,
    /// Where each boundary's geometry sits in `geos`, by handle.
    geo_slots: GeoSlots,
    mode: TrimMode,
    /// Boundary-edge selection; empty = every object is a boundary.
    edge_set: Vec<Handle>,
    /// Edge option: boundaries extrapolate past their drawn extent.
    implied_edges: bool,
    /// Live Shift state — Shift+click trims instead of extends (#336).
    shift: bool,
    /// Whether the view being extended in is plan (for Project View); None when the
    /// host has not said.
    view_plan: Option<bool>,
    /// Document steps this command has made; U takes one back. The host keeps
    /// the drawing itself and hands it back through `on_document_undone`.
    made: usize,
    /// The objects the command started with, in order. An undo or a refused
    /// replacement takes exactly these back from the drawing as it now is.
    scope: Vec<Handle>,
}

impl ExtendCommand {
    /// Tell the command whether the view it started in is plan, for Project View.
    pub fn set_view_plan(&mut self, plan: Option<bool>) {
        self.view_plan = plan;
    }

    /// The line printed when EXTEND starts.
    pub fn settings_line(&self) -> String {
        settings_text(self.implied_edges)
    }

    pub fn new(all_entities: Vec<EntityType>) -> Self {
        let scope: Vec<Handle> = all_entities.iter().map(|e| e.common().handle).collect();
        let all_entities: Vec<EntityType> = all_entities
            .iter()
            .map(entity_with_lwpolyline_world_xy)
            .collect();
        let entity_index = ModifyEntityIndex::build(&all_entities);
        let geos = build_geos(&all_entities);
        let geo_slots = GeoSlots::build(&geos);
        Self {
            all_entities,
            entity_index,
            geos,
            geo_slots,
            mode: starting_mode(false),
            edge_set: Vec::new(),
            implied_edges: defaults::get_implied_edges(),
            shift: false,
            view_plan: None,
            made: 0,
            scope,
        }
    }

    /// Counts a document step this command is about to make, so U can take it
    /// back. The entity list itself is resynced from the document on undo.
    fn record_before_operation(&mut self) {
        self.made += 1;
    }

    /// Takes back the objects the command started with, as the drawing holds
    /// them now, keeping only the picked edges that still exist.
    fn resync(&mut self, document: &codec::CadDocument) {
        self.all_entities = self
            .scope
            .iter()
            .filter_map(|handle| document.get_entity(*handle))
            .map(entity_with_lwpolyline_world_xy)
            .collect();
        let known: Vec<Handle> = self.all_entities.iter().map(|e| e.common().handle).collect();
        self.edge_set.retain(|handle| known.contains(handle));
        self.rebuild_geos();
    }

    /// The pieces of a fence or crossing pass in the model, so the next pick
    /// sees the drawing as it now is.
    fn stage_replacements(&mut self, replacements: &[(Handle, Vec<EntityType>)]) {
        let handles: Vec<Handle> = replacements.iter().map(|(handle, _)| *handle).collect();
        take_out_of_set(
            &mut self.all_entities,
            &mut self.entity_index,
            &mut self.geos,
            &mut self.edge_set,
            &handles,
        );
        self.geo_slots = GeoSlots::build(&self.geos);
        for (_, entities) in replacements {
            self.all_entities.extend(entities.iter().cloned());
        }
    }

    fn rebuild_geos(&mut self) {
        self.entity_index = ModifyEntityIndex::build(&self.all_entities);
        self.geos = if self.edge_set.is_empty() {
            build_geos(&self.all_entities)
        } else {
            let picked: Vec<EntityType> = self
                .all_entities
                .iter()
                .filter(|e| self.edge_set.contains(&e.common().handle))
                .cloned()
                .collect();
            build_geos(&picked)
        };
        if self.implied_edges {
            imply_edge_geos(&mut self.geos);
        }
        self.geo_slots = GeoSlots::build(&self.geos);
    }

    fn fence_run(
        &mut self,
        fence: &[[f64; 2]],
        window: Option<CrossingWindow>,
    ) -> CmdResult {
        // EXTEND's fence extends; Shift held at Enter swaps it to trim.
        let reach = BoundaryReach {
            entities: &self.entity_index,
            slots: &self.geo_slots,
        };
        let repl = fence_pass_with(
            &self.all_entities,
            &self.geos,
            Some(reach),
            fence,
            window,
            !self.shift,
        );
        if repl.is_empty() {
            return CmdResult::ReportError(fence_nothing_message(!self.shift));
        }
        self.record_before_operation();
        self.stage_replacements(&repl);
        CmdResult::ReplaceManyContinue(repl)
    }
}

impl ExtendCommand {
    /// The live preview of a fence or crossing pass, over the same boundaries
    /// the pass itself reads.
    fn fence_preview(&self, fence: &[[f64; 2]], window: Option<CrossingWindow>) -> Vec<WireModel> {
        let reach = BoundaryReach {
            entities: &self.entity_index,
            slots: &self.geo_slots,
        };
        fence_result_preview_with(
            &self.all_entities,
            &self.geos,
            Some(reach),
            &self.entity_index,
            fence,
            window,
            !self.shift,
            self.implied_edges,
        )
    }

    /// The boundaries for picking `handle` under the PROJMODE setting.
    fn projected_geos_for(&self, handle: Handle) -> Result<std::borrow::Cow<'_, [Geo]>, String> {
        projected_geos(
            &self.all_entities,
            handle,
            std::borrow::Cow::Borrowed(self.geos.as_slice()),
            defaults::get_project_mode(),
            self.view_plan,
        )
    }
}

impl CadCommand for ExtendCommand {
    fn name(&self) -> &'static str {
        "EXTEND"
    }

    fn prompt(&self) -> String {
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        let undoable = self.made > 0;
        match &self.mode {
            TrimMode::Pick => pick_prompt("EXTEND", false, quick, undoable),
            TrimMode::SelectEdges => {
                if self.edge_set.is_empty() {
                    "EXTEND  Select objects or [mOde] <select all>:".to_string()
                } else {
                    "EXTEND  Select objects:".to_string()
                }
            }
            TrimMode::Fence(pick) => {
                if pick.is_empty() {
                    "EXTEND  Specify first fence point or pick/drag cursor:".to_string()
                } else {
                    "EXTEND  Specify next fence point or [Undo]:".to_string()
                }
            }
            TrimMode::CrossFirst => "EXTEND  Specify first corner:".to_string(),
            TrimMode::CrossSecond(_) => "EXTEND  Specify opposite corner:".to_string(),
            // EXTEND has no erase option; these states are only reached by keywords
            // that EXTEND does not offer, and they are refused in on_text_input.
            TrimMode::Erase { .. } => "EXTEND  Select objects:".to_string(),
            TrimMode::Project => project_prompt("EXTEND"),
            TrimMode::ChooseMode { .. } => mode_prompt("EXTEND", "extend"),
            TrimMode::ChooseEdge => edge_prompt("EXTEND", self.implied_edges),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        match self.mode {
            TrimMode::Pick => {
                let mut options = vec![CmdOption::new("Boundary edges", "B")];
                if !quick {
                    options.push(CmdOption::new("Fence", "F"));
                }
                options.push(CmdOption::new("Crossing", "C"));
                options.push(CmdOption::new("Mode", "O"));
                options.push(CmdOption::new("Project", "P"));
                if !quick {
                    options.push(CmdOption::new(
                        if self.implied_edges { "Edge: Extend" } else { "Edge: No extend" },
                        "E",
                    ));
                }
                if self.made > 0 {
                    options.push(CmdOption::new("Undo", "U"));
                }
                options.push(CmdOption::enter("Done"));
                options
            }
            _ => vec![CmdOption::enter("Done")],
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.mode {
            TrimMode::Project => {
                return Some(match apply_project_answer(text) {
                    Ok(()) => {
                        self.mode = TrimMode::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            TrimMode::ChooseMode { return_to_edges } => {
                return Some(match apply_mode_answer(text) {
                    Ok(()) => {
                        self.mode = if return_to_edges { TrimMode::SelectEdges } else { TrimMode::Pick };
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            TrimMode::ChooseEdge => {
                return Some(match apply_edge_answer(text, self.implied_edges) {
                    Ok(value) => {
                        self.implied_edges = value;
                        defaults::set_implied_edges(value);
                        self.rebuild_geos();
                        self.mode = TrimMode::Pick;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                });
            }
            _ => {}
        }
        let quick = defaults::get_trim_extend_mode() == defaults::EditMode::Quick;
        let answer = text.trim().to_uppercase();
        let standard_only = matches!(answer.as_str(), "F" | "FENCE" | "E" | "EDGE");
        if standard_only && quick && matches!(self.mode, TrimMode::Pick | TrimMode::SelectEdges) {
            return Some(CmdResult::ReportError(invalid_keyword_message(false, true)));
        }
        if matches!(answer.as_str(), "F" | "FENCE" | "C" | "CROSSING") {
            if let Some(message) = area_pick_projection_refusal(self.view_plan) {
                return Some(CmdResult::ReportError(message));
            }
        }
        match answer.as_str() {
            "P" | "PROJECT" => {
                self.mode = TrimMode::Project;
                Some(CmdResult::NeedPoint)
            }
            "O" | "MODE" => {
                let return_to_edges = matches!(self.mode, TrimMode::SelectEdges);
                self.mode = TrimMode::ChooseMode { return_to_edges };
                Some(CmdResult::NeedPoint)
            }
            "B" | "BOUNDARY" | "BOUNDARY EDGES" => {
                self.edge_set.clear();
                self.mode = TrimMode::SelectEdges;
                Some(CmdResult::NeedPoint)
            }
            "F" | "FENCE" => {
                self.mode = TrimMode::Fence(FencePick::fence());
                Some(CmdResult::NeedPoint)
            }
            "C" | "CROSSING" => {
                self.mode = TrimMode::CrossFirst;
                Some(CmdResult::NeedPoint)
            }
            "E" | "EDGE" => {
                self.mode = TrimMode::ChooseEdge;
                Some(CmdResult::NeedPoint)
            }
            "U" | "UNDO" if matches!(self.mode, TrimMode::Pick) && self.made > 0 => {
                Some(CmdResult::UndoDocument)
            }
            _ => None,
        }
    }

    fn set_shift(&mut self, shift: bool) {
        self.shift = shift;
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.mode, TrimMode::Pick | TrimMode::SelectEdges)
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match self.mode {
            TrimMode::SelectEdges => {
                if let Some(pos) = self.edge_set.iter().position(|h| *h == handle) {
                    self.edge_set.remove(pos);
                } else {
                    self.edge_set.push(handle);
                }
                CmdResult::NeedPoint
            }
            TrimMode::Project => CmdResult::NeedPoint,
            _ => {
                let (px, py) = (pt.x, pt.y);
                if let Some(entity) = self.all_entities.iter().find(|e| e.common().handle == handle) {
                    if lies_on_tilted_plane(entity) {
                        return CmdResult::ReportError(if self.shift {
                            t!("TRIM: a polyline on a tilted plane cannot be trimmed in plan view.").into_owned()
                        } else {
                            t!("EXTEND: a polyline on a tilted plane cannot be extended in plan view.").into_owned()
                        });
                    }
                }
                let geos = match self.projected_geos_for(handle) {
                    Ok(geos) => geos,
                    Err(message) => return CmdResult::ReportError(message),
                };
                let new_entities = if self.shift {
                    // Shift+click swaps to Trim for this pick (#336).
                    pick_trim_at(&self.all_entities, &geos, handle, px, py)
                } else {
                    pick_extend_at(&self.all_entities, &geos, handle, px, py)
                        .map(|e| vec![e])
                };
                if let Some(new_entities) = new_entities {
                    // Same snapshot bookkeeping as TRIM: drop the old entry,
                    // append the pieces as NULL-handle placeholders, and let
                    // on_entity_replaced assign the real handles.
                    if self.all_entities.iter().any(|e| e.common().handle == handle) {
                        self.record_before_operation();
                        take_out_of_set(
                            &mut self.all_entities,
                            &mut self.entity_index,
                            &mut self.geos,
                            &mut self.edge_set,
                            &[handle],
                        );
                        self.geo_slots = GeoSlots::build(&self.geos);
                        self.all_entities.extend(new_entities.clone());
                    }
                    CmdResult::ReplaceEntity(handle, new_entities)
                } else {
                    let entity = self.all_entities.iter().find(|e| e.common().handle == handle);
                    if self.shift {
                        CmdResult::ReportError(trim_refusal(entity))
                    } else {
                        CmdResult::ReportError(extend_refusal(entity))
                    }
                }
            }
        }
    }

    fn on_entity_replaced(&mut self, _old: Handle, new_handles: &[codec::Handle]) {
        let positions = placeholder_positions(&self.all_entities, new_handles.len());
        fill_placeholder_handles(&mut self.all_entities, new_handles);
        adopt_into_set(
            &self.all_entities,
            &mut self.entity_index,
            &mut self.geos,
            &self.edge_set,
            self.implied_edges,
            &positions,
        );
        self.geo_slots = GeoSlots::build(&self.geos);
    }

    fn on_hover_entity(&mut self, handle: Handle, pt: DVec3) -> Vec<WireModel> {
        match self.mode {
            TrimMode::SelectEdges => {
                let mut out: Vec<WireModel> = self
                    .edge_set
                    .iter()
                    .filter_map(|h| self.entity_index.get(&self.all_entities, *h))
                    .map(|e| {
                        WireModel::solid_f64("edge_sel".into(), entity_pts(e), OPT_YELLOW, false)
                    })
                    .collect();
                if !handle.is_null() && !self.edge_set.contains(&handle) {
                    if let Some(e) = self
                        .entity_index.get(&self.all_entities, handle)
                    {
                        let mut c = OPT_YELLOW;
                        c[3] = 0.45;
                        out.push(WireModel::solid_f64(
                            "edge_cand".into(),
                            entity_pts(e),
                            c,
                            false,
                        ));
                    }
                }
                return out;
            }
            TrimMode::Pick => {}
            _ => return vec![],
        }
        if self.shift {
            // Shift held: preview the trim result instead.
            let Ok(geos) = self.projected_geos_for(handle) else {
                return vec![];
            };
            if let Some(pieces) = pick_trim_at(&self.all_entities, &geos, handle, pt.x, pt.y) {
                let mut out = Vec::new();
                for (i, e) in pieces.iter().enumerate() {
                    out.push(WireModel::solid_f64(
                        format!("trim_keep_{i}"),
                        entity_pts(e),
                        WireModel::PREVIEW,
                        false,
                    ));
                }
                return out;
            }
            return vec![];
        }
        if handle.is_null() {
            return vec![];
        }

        // The boundary set the pick uses under PROJMODE, so the preview shows
        // the extension the commit would make.
        let Ok(geos) = self.projected_geos_for(handle) else {
            return vec![];
        };
        let entity = self
            .entity_index.get(&self.all_entities, handle);
        match entity {
            Some(EntityType::Line(l)) => {
                let ax = l.start.x;
                let ay = l.start.y;
                let bx = l.end.x;
                let by = l.end.y;
                let dx = bx - ax;
                let dy = by - ay;
                let len2 = dx * dx + dy * dy;
                let t_click = if len2 > 1e-12 {
                    ((pt.x as f64 - ax) * dx + (pt.y as f64 - ay) * dy) / len2
                } else {
                    0.5
                };
                if let Some(ext) = extend_line(l, t_click, &geos) {
                    return extend_hover_wires(
                        &EntityType::Line(l.clone()),
                        &ext,
                        &self.all_entities,
                        &self.entity_index,
                        handle,
                        self.implied_edges,
                    );
                }
            }
            Some(EntityType::Arc(a)) => {
                let ang = (pt.y as f64 - a.center.y).atan2(pt.x as f64 - a.center.x);
                let t_click = arc_t(ang, a.start_angle, a.end_angle);
                if let Some(ext) = extend_arc(a, t_click, &geos) {
                    return extend_hover_wires(
                        &EntityType::Arc(a.clone()),
                        &ext,
                        &self.all_entities,
                        &self.entity_index,
                        handle,
                        self.implied_edges,
                    );
                }
            }
            Some(EntityType::Ellipse(e)) => {
                let a = (e.major_axis.x.powi(2) + e.major_axis.y.powi(2)).sqrt();
                if a >= 1e-9 {
                    let b = a * e.minor_axis_ratio;
                    if b >= 1e-9 {
                        let (nx, ny) = (e.major_axis.x / a, e.major_axis.y / a);
                        let t0 = e.start_parameter;
                        let mut t1 = e.end_parameter;
                        if t1 <= t0 {
                            t1 += TAU;
                        }
                        let rx = pt.x as f64 - e.center.x;
                        let ry = pt.y as f64 - e.center.y;
                        let xl = rx * nx + ry * ny;
                        let yl = -rx * ny + ry * nx;
                        let t_ell = ellipse_closest_parameter(a, b, xl, yl);
                        let t_click = arc_t(t_ell, t0, t1);
                        if let Some(ext) = extend_ellipse(e, t_click, &geos) {
                            return extend_hover_wires(
                                &EntityType::Ellipse(e.clone()),
                                &ext,
                                &self.all_entities,
                                &self.entity_index,
                                handle,
                                self.implied_edges,
                            );
                        }
                    }
                }
            }
            Some(EntityType::LwPolyline(p)) => {
                if let Some(ext) = extend_lwpoly(p, pt.x as f64, pt.y as f64, &geos) {
                    return extend_hover_wires(
                        &EntityType::LwPolyline(p.clone()),
                        &ext,
                        &self.all_entities,
                        &self.entity_index,
                        handle,
                        self.implied_edges,
                    );
                }
            }
            Some(EntityType::Spline(s)) => {
                let t_click = spline_to_nurbs(s)
                    .map_or(0.5, |curve| spline_pick_rel(&curve, pt.x as f64, pt.y as f64));
                if let Some(ext) = extend_spline(s, t_click, &geos) {
                    return extend_hover_wires(
                        &EntityType::Spline(s.clone()),
                        &ext,
                        &self.all_entities,
                        &self.entity_index,
                        handle,
                        self.implied_edges,
                    );
                }
            }
            _ => {}
        }
        vec![]
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &mut self.mode {
            TrimMode::Fence(pick) => {
                pick.push([pt.x, pt.y]);
                CmdResult::NeedPoint
            }
            TrimMode::CrossFirst => {
                self.mode = TrimMode::CrossSecond([pt.x, pt.y]);
                CmdResult::NeedPoint
            }
            TrimMode::CrossSecond(p1) => {
                let p1 = *p1;
                let p2 = [pt.x, pt.y];
                self.mode = TrimMode::Pick;
                let rect = [p1, [p1[0], p2[1]], p2, [p2[0], p1[1]], p1];
                let window = CrossingWindow {
                    min: [p1[0].min(p2[0]), p1[1].min(p2[1])],
                    max: [p1[0].max(p2[0]), p1[1].max(p2[1])],
                };
                self.fence_run(&rect, Some(window))
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        match &self.mode {
            TrimMode::Fence(pick) if !pick.is_empty() => {
                let mut out = vec![pick.preview([pt.x, pt.y], "extend_fence")];
                let mut fpts = pick.path();
                fpts.push([pt.x, pt.y]);
                out.extend(self.fence_preview(&fpts, None));
                out
            }
            TrimMode::CrossSecond(p1) => {
                let p1 = *p1;
                let p2 = [pt.x, pt.y];
                let mut out = vec![crossing_box_preview(p1, p2, "extend_cross")];
                let rect = [p1, [p1[0], p2[1]], p2, [p2[0], p1[1]], p1];
                let window = CrossingWindow {
                    min: [p1[0].min(p2[0]), p1[1].min(p2[1])],
                    max: [p1[0].max(p2[0]), p1[1].max(p2[1])],
                };
                out.extend(self.fence_preview(&rect, Some(window)));
                out
            }
            _ => Vec::new(),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match std::mem::replace(&mut self.mode, TrimMode::Pick) {
            TrimMode::SelectEdges => {
                self.rebuild_geos();
                CmdResult::NeedPoint
            }
            TrimMode::Fence(pick) if pick.is_usable() => self.fence_run(&pick.path(), None),
            TrimMode::ChooseMode { return_to_edges: true } => {
                self.mode = TrimMode::SelectEdges;
                CmdResult::NeedPoint
            }
            TrimMode::Fence(_)
            | TrimMode::CrossFirst
            | TrimMode::CrossSecond(_)
            | TrimMode::Erase { .. }
            | TrimMode::Project
            | TrimMode::ChooseMode { .. }
            | TrimMode::ChooseEdge => CmdResult::NeedPoint,
            TrimMode::Pick => CmdResult::Cancel,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        if !matches!(self.mode, TrimMode::Pick) {
            self.mode = TrimMode::Pick;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }

    fn on_document_undone(&mut self, document: &codec::CadDocument) {
        // The host undid the last document step this command made; the
        // document holds the drawing from before it.
        self.made = self.made.saturating_sub(1);
        self.resync(document);
        self.mode = TrimMode::Pick;
    }

    fn on_replace_refused(&mut self, document: &codec::CadDocument) {
        // The refused pick never reached the document, so drop its count.
        self.made = self.made.saturating_sub(1);
        self.resync(document);
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["EXTEND"] });  // ExtendCommand
inventory::submit!(crate::command::CommandRegistration { names: &["TRIM"] });  // TrimCommand

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::PI;

    fn line3(x1: f64, y1: f64, z1: f64, x2: f64, y2: f64, z2: f64, h: u64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x1, y1, z1);
        l.end = Vector3::new(x2, y2, z2);
        l.common.handle = Handle::new(h);
        EntityType::Line(l)
    }

    /// PROJMODE None: a flat edge at another height never meets the object in
    /// 3D, so it cannot trim it. The plan crossing alone does not count.
    #[test]
    fn project_none_ignores_a_flat_edge_at_another_height() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1), line3(5.0, -5.0, 3.0, 5.0, 5.0, 3.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("TRIM")),
            "nothing is cut at a crossing that is not in 3D"
        );
    }

    /// PROJMODE UCS (the default) projects a sloped edge onto the drawing plane
    /// and cuts with its plan crossing, as before it was ignored.
    #[test]
    fn project_ucs_projects_a_sloped_edge_and_cuts_with_it() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1), line3(5.0, -5.0, -2.0, 5.0, 5.0, 2.0, 2)];
        set_project_mode(ProjectMode::Ucs);
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReplaceEntity(handle, pieces) if *handle == Handle::new(1) && pieces.len() == 1),
            "the sloped edge projects to (5,0) and trims the object"
        );
    }

    /// PROJMODE None cuts where the edge is at the object's own height.
    #[test]
    fn project_none_cuts_a_crossing_at_the_same_height() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1), line3(5.0, -5.0, 0.0, 5.0, 5.0, 0.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        match result {
            CmdResult::ReplaceEntity(handle, pieces) => {
                assert_eq!(handle, Handle::new(1));
                assert_eq!(pieces.len(), 1, "the part beyond x = 5 is kept");
            }
            _ => panic!("the crossing at the same height trims the object"),
        }
    }

    /// PROJMODE None refuses, by name, a sloped edge that meets the object in
    /// plan: its 3D crossing cannot be checked, so the pick is not guessed.
    #[test]
    fn project_none_refuses_a_sloped_edge_that_meets_the_object() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1), line3(5.0, -5.0, -2.0, 5.0, 5.0, 2.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        match result {
            CmdResult::ReportError(message) => {
                assert!(message.contains("Project None"), "a sloped edge is refused by name: {message}");
            }
            _ => panic!("a sloped edge that meets the object is refused, not cut"),
        }
    }

    /// PROJMODE View is exact in a plan view (as UCS) and refused by name in an
    /// oblique view, where edges would project as ellipses.
    #[test]
    fn project_view_is_exact_in_plan_and_refused_when_oblique() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1), line3(5.0, -5.0, 0.0, 5.0, 5.0, 0.0, 2)];
        set_project_mode(ProjectMode::View);
        let mut oblique = TrimCommand::new(all.clone());
        oblique.set_view_plan(Some(false));
        let refused = oblique.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        let mut plan = TrimCommand::new(all);
        plan.set_view_plan(Some(true));
        let cut = plan.on_entity_pick(Handle::new(1), DVec3::new(2.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        assert!(
            matches!(&refused, CmdResult::ReportError(message) if message.contains("View")),
            "an oblique view is refused by name"
        );
        assert!(matches!(&cut, CmdResult::ReplaceEntity(_, pieces) if pieces.len() == 1));
    }

    /// The Project option asks None, Ucs or View, names a wrong answer, and
    /// remembers the choice for the next command.
    #[test]
    fn project_option_asks_for_the_mode_and_remembers_it() {
        use crate::modules::draw::defaults::{get_project_mode, set_project_mode, ProjectMode};
        set_project_mode(ProjectMode::Ucs);
        let mut cmd = TrimCommand::new(vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1)]);
        assert!(matches!(cmd.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().contains("None/Ucs/View"), "{}", cmd.prompt());
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("sideways") else {
            panic!("an unknown projection is refused by name");
        };
        assert!(message.contains("sideways"), "{message}");
        assert!(matches!(cmd.on_text_input("N"), Some(CmdResult::NeedPoint)));
        assert_eq!(get_project_mode(), ProjectMode::None);
        set_project_mode(ProjectMode::Ucs);
    }

    /// Fence and Crossing pick by area, so PROJMODE None refuses them by name
    /// and the command stays at its prompt.
    #[test]
    fn project_none_refuses_fence_and_crossing_by_name() {
        use crate::modules::draw::defaults::{
            set_project_mode, set_trim_extend_mode, EditMode, ProjectMode,
        };
        // Fence is offered in Standard mode only (Quick is the default).
        set_trim_extend_mode(EditMode::Standard);
        set_project_mode(ProjectMode::None);
        let mut cmd = TrimCommand::new(vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1)]);
        // Standard starts at the cutting-edges step; Enter takes every object.
        let _ = cmd.on_enter();
        let fence = cmd.on_text_input("F");
        let crossing = cmd.on_text_input("C");
        set_project_mode(ProjectMode::Ucs);
        set_trim_extend_mode(EditMode::Quick);
        assert!(
            matches!(&fence, Some(CmdResult::ReportError(m)) if m.contains("Fence")),
            "Fence is refused by name"
        );
        assert!(
            matches!(&crossing, Some(CmdResult::ReportError(m)) if m.contains("Fence and Crossing")),
            "Crossing is refused by name"
        );
        assert!(matches!(cmd.mode, TrimMode::Pick), "the command stays at its prompt");
    }

    /// EXTEND under PROJMODE None does not reach a boundary at another height.
    #[test]
    fn project_none_extend_ignores_a_boundary_at_another_height() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 1), line3(10.0, -5.0, 3.0, 10.0, 5.0, 3.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = ExtendCommand::new(all.clone());
        let none = cmd.on_entity_pick(Handle::new(1), DVec3::new(4.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        let mut ucs = ExtendCommand::new(all);
        let ucs_result = ucs.on_entity_pick(Handle::new(1), DVec3::new(4.0, 0.0, 0.0));
        assert!(
            matches!(&none, CmdResult::ReportError(message) if message.contains("EXTEND")),
            "no extension to a boundary at another height"
        );
        assert!(matches!(&ucs_result, CmdResult::ReplaceEntity(_, _)), "UCS extends to it");
    }

    fn xline_at(x1: f64, y1: f64, x2: f64, y2: f64, h: u64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x1, y1, 0.0);
        l.end = Vector3::new(x2, y2, 0.0);
        l.common.handle = Handle::new(h);
        EntityType::Line(l)
    }

    /// Edge: Extend — the target must lengthen to the BOUNDARY'S extrapolation
    /// when the boundary doesn't physically cross the target's path (#336).
    #[test]
    fn edge_extend_reaches_implied_boundary() {
        let target = xline_at(0.0, 0.0, 2.0, 0.0, 1);
        let boundary = xline_at(5.0, 2.0, 5.0, 8.0, 2);
        let all = vec![target.clone(), boundary];
        // Edge off: the boundary's drawn extent never meets y=0 — no extend.
        let geos = build_geos(&all);
        assert!(pick_extend_at(&all, &geos, Handle::new(1), 1.9, 0.0).is_none());
        // Edge on: the implied boundary crosses y=0 at x=5 — extend to (5,0).
        let mut implied = build_geos(&all);
        imply_edge_geos(&mut implied);
        match pick_extend_at(&all, &implied, Handle::new(1), 1.9, 0.0) {
            Some(EntityType::Line(l)) => {
                assert!((l.end.x - 5.0).abs() < 1e-6 && l.end.y.abs() < 1e-6,
                    "extends to the implied boundary, got ({}, {})", l.end.x, l.end.y);
            }
            other => panic!("expected an extended Line, got {other:?}"),
        }
    }

    /// A pick whose object no cutting edge crosses is refused with a message;
    /// it used to return to the prompt with nothing said.
    #[test]
    fn trim_without_a_cutting_intersection_reports_a_message() {
        let all = vec![xline_at(0.0, 0.0, 10.0, 0.0, 1), xline_at(0.0, 5.0, 10.0, 5.0, 2)];
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(5.0, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("TRIM")),
            "expected a TRIM message"
        );
    }

    /// An end with no boundary beyond it is refused with a message.
    #[test]
    fn extend_without_a_boundary_reports_a_message() {
        let all = vec![xline_at(0.0, 0.0, 2.0, 0.0, 1), xline_at(5.0, 2.0, 5.0, 8.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(1.9, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("EXTEND")),
            "expected an EXTEND message"
        );
    }

    /// A full ellipse that a single boundary touches has one cut, which cannot
    /// leave a piece. Picking it refuses and keeps it, as a circle does.
    #[test]
    fn trim_full_ellipse_touched_by_one_boundary_is_refused_not_erased() {
        let mut ell = EllipseEnt::new();
        ell.common.handle = Handle::new(1);
        ell.center = Vector3::new(0.0, 0.0, 0.0);
        ell.major_axis = Vector3::new(10.0, 0.0, 0.0);
        ell.minor_axis_ratio = 0.5;
        ell.start_parameter = 0.0;
        ell.end_parameter = TAU;
        let all = vec![EntityType::Ellipse(ell), xline_at(10.0, 0.0, 20.0, 0.0, 2)];
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(0.0, 5.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(_)),
            "a single touch must refuse, not replace the ellipse"
        );
        assert!(
            cmd.all_entities.iter().any(|e| e.common().handle == Handle::new(1)),
            "the ellipse must still be in the drawing"
        );
    }

    /// EXTEND fence groups: the host calls on_entity_replaced once per group,
    /// in order, after every group's pieces were appended. Each piece must
    /// take the handle the host made for it, and picking a piece by that
    /// handle must find the piece.
    #[test]
    fn extend_fence_groups_keep_their_own_piece_handles() {
        let all = vec![
            xline_at(0.0, 0.0, 2.0, 0.0, 1),
            xline_at(0.0, 5.0, 2.0, 5.0, 2),
            xline_at(10.0, -20.0, 10.0, 20.0, 3),
        ];
        let mut cmd = ExtendCommand::new(all);
        let two_pieces = vec![xline_at(3.0, 0.0, 4.0, 0.0, 0), xline_at(5.0, 0.0, 6.0, 0.0, 0)];
        let one_piece = vec![xline_at(3.0, 5.0, 4.0, 5.0, 0)];
        cmd.stage_replacements(&[(Handle::new(1), two_pieces), (Handle::new(2), one_piece)]);
        cmd.on_entity_replaced(Handle::new(1), &[Handle::new(101), Handle::new(102)]);
        cmd.on_entity_replaced(Handle::new(2), &[Handle::new(103)]);
        let piece_handles: Vec<Handle> = cmd
            .all_entities
            .iter()
            .filter(|e| e.common().handle.value() >= 101)
            .map(|e| e.common().handle)
            .collect();
        assert_eq!(
            piece_handles,
            vec![Handle::new(101), Handle::new(102), Handle::new(103)],
            "each piece keeps the handle the host gave its own group"
        );
        let result = cmd.on_entity_pick(Handle::new(102), DVec3::new(5.9, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReplaceEntity(h, _) if *h == Handle::new(102)),
            "picking piece 102 must replace piece 102"
        );
    }

    /// A sloped 3D line trimmed in plan keeps its elevation along the line:
    /// the kept piece from (0,0,0)-(10,0,5) cut at x = 4 ends at z = 2.
    #[test]
    fn trim_of_a_sloped_line_keeps_its_elevation_at_the_cut() {
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 5.0, 1), line3(4.0, -5.0, 0.0, 4.0, 5.0, 0.0, 2)];
        let mut cmd = TrimCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(8.0, 0.0, 0.0)) else {
            panic!("expected a trim");
        };
        assert_eq!(pieces.len(), 1);
        let EntityType::Line(l) = &pieces[0] else {
            panic!("expected a line piece");
        };
        let cut = if l.start.x > l.end.x { l.start } else { l.end };
        assert!((cut.x - 4.0).abs() < 1e-9, "cut at x = {}", cut.x);
        assert!((cut.z - 2.0).abs() < 1e-9, "cut at z = {}, expected 2", cut.z);
    }

    /// EXTEND of a sloped 3D line to a boundary at x = 15 ends at z = 7.5.
    #[test]
    fn extend_of_a_sloped_line_keeps_its_elevation_at_the_new_end() {
        let all = vec![line3(0.0, 0.0, 0.0, 10.0, 0.0, 5.0, 1), line3(15.0, -5.0, 0.0, 15.0, 5.0, 0.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(9.5, 0.0, 0.0)) else {
            panic!("expected an extend");
        };
        let EntityType::Line(l) = &pieces[0] else {
            panic!("expected a line piece");
        };
        let end = if l.start.x > l.end.x { l.start } else { l.end };
        assert!((end.x - 15.0).abs() < 1e-9, "end at x = {}", end.x);
        assert!((end.z - 7.5).abs() < 1e-9, "end at z = {}, expected 7.5", end.z);
    }

    /// EXTEND of a closed square's corner would move the vertex and skew the
    /// loop; a closed polyline has no end, so the pick is refused.
    #[test]
    fn extend_refuses_a_closed_polyline() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        poly.is_closed = true;
        poly.vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(10.0, 0.0),
            LwVertex::from_coords(10.0, 10.0),
            LwVertex::from_coords(0.0, 10.0),
        ];
        let all = vec![EntityType::LwPolyline(poly), xline_at(-5.0, -20.0, -5.0, 20.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(0.0, 9.5, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("EXTEND")),
            "a closed polyline must refuse"
        );
    }

    /// The only segment of this polyline is an arc (bulge 0.5 from (0, 0) to
    /// (10, 0), on the circle centred (5, 3.75) with radius 6.25). EXTEND of its
    /// end runs the new end along that circle to the first crossing past it,
    /// and the bulge is redrawn for the new chord, so the arc stays on its circle.
    #[test]
    fn extend_follows_a_polyline_end_arc_along_its_circle() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 0.5;
        poly.vertices = vec![v0, LwVertex::from_coords(10.0, 0.0)];
        // y = 2 crosses that circle at x = 11, past the end, and at x = -1, before the start.
        let all = vec![EntityType::LwPolyline(poly), xline_at(-20.0, 2.0, 20.0, 2.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) =
            cmd.on_entity_pick(Handle::new(1), DVec3::new(9.5, 0.0, 0.0))
        else {
            panic!("expected the arc end to extend");
        };
        let EntityType::LwPolyline(p) = &pieces[0] else {
            panic!("expected a polyline piece");
        };
        let end = p.vertices[1].location;
        assert!(
            (end.x - 11.0).abs() < 1e-9 && (end.y - 2.0).abs() < 1e-9,
            "the new end is the crossing at (11, 2), got ({}, {})",
            end.x,
            end.y
        );
        let arc = BulgeArc::from_bulge([0.0, 0.0], [end.x, end.y], p.vertices[0].bulge)
            .expect("the extended segment is still an arc");
        assert!(
            (arc.center[0] - 5.0).abs() < 1e-9
                && (arc.center[1] - 3.75).abs() < 1e-9
                && (arc.radius - 6.25).abs() < 1e-9,
            "the extended arc keeps the original circle, centre {:?} radius {}",
            arc.center,
            arc.radius
        );
    }

    /// The same arc, extended from its start: the first crossing before the start
    /// is (-1, 2), and the segment is the arc from there to (10, 0).
    #[test]
    fn extend_follows_a_polyline_start_arc_along_its_circle() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 0.5;
        poly.vertices = vec![v0, LwVertex::from_coords(10.0, 0.0)];
        let all = vec![EntityType::LwPolyline(poly), xline_at(-20.0, 2.0, 20.0, 2.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) =
            cmd.on_entity_pick(Handle::new(1), DVec3::new(0.5, 0.0, 0.0))
        else {
            panic!("expected the arc start to extend");
        };
        let EntityType::LwPolyline(p) = &pieces[0] else {
            panic!("expected a polyline piece");
        };
        let start = p.vertices[0].location;
        assert!(
            (start.x + 1.0).abs() < 1e-9 && (start.y - 2.0).abs() < 1e-9,
            "the new start is the crossing at (-1, 2), got ({}, {})",
            start.x,
            start.y
        );
        assert_eq!(p.vertices[1].location.x, 10.0, "the far end is unchanged");
        let arc = BulgeArc::from_bulge([start.x, start.y], [10.0, 0.0], p.vertices[0].bulge)
            .expect("the extended segment is still an arc");
        assert!(
            (arc.center[0] - 5.0).abs() < 1e-9
                && (arc.center[1] - 3.75).abs() < 1e-9
                && (arc.radius - 6.25).abs() < 1e-9,
            "the extended arc keeps the original circle, centre {:?} radius {}",
            arc.center,
            arc.radius
        );
    }

    /// An arc end whose circle reaches no boundary past the end is refused: the
    /// boundary at x = 15 is beyond the circle (which reaches x = 11.25).
    #[test]
    fn extend_refuses_a_polyline_arc_end_when_no_boundary_is_reached() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 0.5;
        poly.vertices = vec![v0, LwVertex::from_coords(10.0, 0.0)];
        let all = vec![EntityType::LwPolyline(poly), xline_at(15.0, -20.0, 15.0, 20.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(9.5, 0.0, 0.0));
        assert!(
            matches!(&result, CmdResult::ReportError(message) if message.contains("no boundary")),
            "an arc end with no boundary on its circle must refuse"
        );
    }

    /// A bulged segment (bulge 0.5 from (0, 0) to (10, 0): the tip is (5, -2.5))
    /// that clips a tiny crossing window between two of the old 33 samples. The
    /// exact range runs from the arc's crossing with the side x = 5.05 to the one
    /// with x = 5.10, both on the arc inside the window.
    #[test]
    fn crossing_window_finds_a_bulged_segment_clipped_between_samples() {
        let arc = BulgeArc::from_bulge([0.0, 0.0], [10.0, 0.0], 0.5).expect("an arc");
        let window = CrossingWindow {
            min: [5.05, -2.5],
            max: [5.1, -2.49],
        };
        let (lo, hi) = arc_window_range(&arc, window).expect("the arc is inside the window for a stretch");
        let start = arc.sample(lo);
        let end = arc.sample(hi);
        assert!((start[0] - 5.05).abs() < 1e-9, "range starts on x = 5.05, got {}", start[0]);
        assert!((end[0] - 5.1).abs() < 1e-9, "range ends on x = 5.10, got {}", end[0]);
        let far = CrossingWindow {
            min: [20.0, 20.0],
            max: [21.0, 21.0],
        };
        assert!(arc_window_range(&arc, far).is_none(), "an arc outside the window has no range");
    }

    /// Two TRIM picks, each followed by the host giving the pieces handles, add
    /// to the index and the boundary set rather than rebuilding them: the only
    /// full build is the one that starts the command. The results are the trims.
    #[test]
    fn trim_picks_update_the_index_without_rebuilding_it() {
        use crate::modules::draw::modify::entity_index::FULL_BUILDS;
        let all = vec![
            xline_at(0.0, 0.0, 10.0, 0.0, 1),
            xline_at(2.0, -5.0, 2.0, 5.0, 2),
            xline_at(8.0, -5.0, 8.0, 5.0, 3),
        ];
        let mut cmd = TrimCommand::new(all);
        let builds = FULL_BUILDS.with(|count| count.get());

        let CmdResult::ReplaceEntity(_, first) = cmd.on_entity_pick(Handle::new(1), DVec3::new(1.0, 0.0, 0.0))
        else {
            panic!("the first pick trims");
        };
        cmd.on_entity_replaced(Handle::new(1), &[Handle::new(10)]);
        let CmdResult::ReplaceEntity(_, second) = cmd.on_entity_pick(Handle::new(10), DVec3::new(9.0, 0.0, 0.0))
        else {
            panic!("the piece trims again");
        };
        cmd.on_entity_replaced(Handle::new(10), &[Handle::new(11)]);

        let EntityType::Line(l) = &first[0] else {
            panic!("the first trim leaves a line");
        };
        assert!((l.start.x - 2.0).abs() < 1e-9 && (l.end.x - 10.0).abs() < 1e-9, "trimmed to [2, 10]");
        let EntityType::Line(m) = &second[0] else {
            panic!("the second trim leaves a line");
        };
        assert!((m.start.x - 2.0).abs() < 1e-9 && (m.end.x - 8.0).abs() < 1e-9, "trimmed to [2, 8]");
        assert_eq!(
            FULL_BUILDS.with(|count| count.get()),
            builds,
            "picks must not rebuild the index"
        );
    }

    /// EXTEND of an elliptical arc (quarter turn, end at pi/2) to a boundary at
    /// x = -5 moves the end to the first crossing past it, at parameter 2pi/3.
    #[test]
    fn extend_of_an_elliptical_arc_reaches_the_boundary_past_its_end() {
        let mut ell = EllipseEnt::new();
        ell.common.handle = Handle::new(1);
        ell.center = Vector3::new(0.0, 0.0, 0.0);
        ell.major_axis = Vector3::new(10.0, 0.0, 0.0);
        ell.minor_axis_ratio = 0.5;
        ell.start_parameter = 0.0;
        ell.end_parameter = PI / 2.0;
        let all = vec![EntityType::Ellipse(ell), xline_at(-5.0, -20.0, -5.0, 20.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(0.0, 5.0, 0.0)) else {
            panic!("expected the arc to extend");
        };
        let EntityType::Ellipse(e) = &pieces[0] else {
            panic!("expected an ellipse piece");
        };
        assert!(
            (e.end_parameter - 2.0 * PI / 3.0).abs() < 1e-9,
            "end parameter {}, expected 2pi/3",
            e.end_parameter
        );
    }

    /// EXTEND of an arc start clockwise past 0 degrees: the arc from 90 to 120
    /// degrees on a radius-25 circle reaches the line x = 20 at 36.87 degrees,
    /// and its angles are stored in 0..2pi as AutoCAD keeps them, not 396.87.
    #[test]
    fn extend_of_an_arc_start_stores_its_new_angle_in_one_turn() {
        use codec::entities::Arc as ArcEnt;
        let mut a = ArcEnt::new();
        a.common.handle = Handle::new(1);
        a.center = Vector3::new(0.0, 0.0, 0.0);
        a.radius = 25.0;
        a.start_angle = PI / 2.0;
        a.end_angle = 2.0 * PI / 3.0;
        let all = vec![EntityType::Arc(a), xline_at(20.0, -30.0, 20.0, 30.0, 2)];
        let mut cmd = ExtendCommand::new(all);
        let CmdResult::ReplaceEntity(_, pieces) =
            cmd.on_entity_pick(Handle::new(1), DVec3::new(-1.308, 24.966, 0.0))
        else {
            panic!("expected the arc to extend");
        };
        let EntityType::Arc(arc) = &pieces[0] else {
            panic!("expected an arc piece");
        };
        let expected = (15.0_f64).atan2(20.0);
        assert!(
            (arc.start_angle - expected).abs() < 1e-9,
            "start angle {} rad, expected {expected} rad",
            arc.start_angle
        );
        assert!((arc.end_angle - 2.0 * PI / 3.0).abs() < 1e-12, "end unchanged");
    }

    /// TRIM of an arc that runs through 0 degrees (300 to 60), cut at 0 by the
    /// x axis and picked below it: the kept piece runs from 0 to 60 degrees and
    /// both angles lie in 0..2pi (the cut is 0, not 2pi).
    #[test]
    fn trim_of_an_arc_through_zero_stores_its_angles_in_one_turn() {
        use codec::entities::Arc as ArcEnt;
        let mut a = ArcEnt::new();
        a.common.handle = Handle::new(1);
        a.center = Vector3::new(0.0, 0.0, 0.0);
        a.radius = 10.0;
        a.start_angle = 5.0 * PI / 3.0;
        a.end_angle = PI / 3.0;
        let all = vec![EntityType::Arc(a), xline_at(-20.0, 0.0, 20.0, 0.0, 2)];
        let geos = build_geos(&all);
        let pick = -PI / 6.0;
        let pieces = pick_trim_at(&all, &geos, Handle::new(1), 10.0 * pick.cos(), 10.0 * pick.sin())
            .expect("the arc is trimmed");
        assert_eq!(pieces.len(), 1, "one piece is kept");
        let EntityType::Arc(kept) = &pieces[0] else {
            panic!("expected an arc piece");
        };
        for angle in [kept.start_angle, kept.end_angle] {
            assert!((0.0..TAU).contains(&angle), "angle {angle} is outside 0..2pi");
        }
        assert!(kept.start_angle.abs() < 1e-9, "starts at 0, got {}", kept.start_angle);
        assert!((kept.end_angle - PI / 3.0).abs() < 1e-9, "ends at 60 degrees");
    }

    /// A closed spline cut by one chord (x = 5), clicked on the arc that holds
    /// its start point: the kept piece is the other arc, one open spline whose
    /// ends lie on the chord, and it is no longer flagged closed.
    #[test]
    fn trim_closed_spline_across_its_start_keeps_the_arc_between_the_cuts() {
        let ring = closed_ring_spline(1, 10.0);
        let chord = xline_at(5.0, -20.0, 5.0, 20.0, 2);
        let mut cmd = TrimCommand::new(vec![EntityType::Spline(ring), chord]);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(10.0, 0.0, 0.0)) else {
            panic!("expected a trim");
        };
        assert_eq!(pieces.len(), 1, "one open piece");
        let EntityType::Spline(s) = &pieces[0] else {
            panic!("expected a spline piece");
        };
        let first = s.control_points.first().copied().expect("piece has control points");
        let last = s.control_points.last().copied().expect("piece has control points");
        assert!(
            (first.x - 5.0).abs() < 1e-6 && (last.x - 5.0).abs() < 1e-6,
            "both ends on the chord, got x = {} and x = {}",
            first.x,
            last.x
        );
        assert!(!s.flags.closed && !s.flags.periodic, "an open piece is not flagged closed");
    }

    /// A closed spline cut by one chord, with the click on the side away from the
    /// start point: the kept arc crosses the seam and is one open spline, not two
    /// pieces that meet only at the seam.
    #[test]
    fn trim_closed_spline_keeps_one_piece_when_the_kept_arc_crosses_the_seam() {
        let ring = closed_ring_spline(1, 10.0);
        let chord = xline_at(5.0, -20.0, 5.0, 20.0, 2);
        let mut cmd = TrimCommand::new(vec![EntityType::Spline(ring), chord]);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(-10.0, 0.0, 0.0)) else {
            panic!("expected a trim");
        };
        assert_eq!(pieces.len(), 1, "one open piece across the seam: {pieces:?}");
        let EntityType::Spline(s) = &pieces[0] else {
            panic!("expected a spline piece");
        };
        let first = s.control_points.first().copied().expect("piece has control points");
        let last = s.control_points.last().copied().expect("piece has control points");
        assert!(
            (first.x - 5.0).abs() < 1e-6 && (last.x - 5.0).abs() < 1e-6,
            "both ends on the chord, got x = {} and x = {}",
            first.x,
            last.x
        );
        assert!(first.y * last.y < 0.0, "the ends are on opposite sides of the axis");
        assert!(!s.flags.closed && !s.flags.periodic, "an open piece is not flagged closed");
    }

    /// M1-015: a closed spline crossed by two lines, each ending inside the ring so
    /// that each supplies one cut. The click lands on the arc away from the seam,
    /// so the kept arc runs across the start point and must come back as one open
    /// piece whose two ends lie on the cutting lines within 1e-9.
    #[test]
    fn trim_closed_spline_cut_by_two_lines_keeps_one_seam_crossing_piece() {
        let ring = closed_ring_spline(1, 10.0);
        let line_a = line3(5.0, -20.0, 0.0, 5.0, 0.0, 0.0, 2);
        let line_b = line3(-5.0, 20.0, 0.0, -5.0, 0.0, 0.0, 3);
        let mut cmd = TrimCommand::new(vec![EntityType::Spline(ring), line_a, line_b]);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(-10.0, 0.0, 0.0)) else {
            panic!("expected a trim");
        };
        assert_eq!(pieces.len(), 1, "one open piece across the seam: {pieces:?}");
        let EntityType::Spline(s) = &pieces[0] else {
            panic!("expected a spline piece");
        };
        let curve = spline_to_nurbs(s).expect("piece reads as a curve");
        let (t0, t1) = curve.domain();
        let ends = [curve.point_at_knot(t0), curve.point_at_knot(t1)];
        // Line A is x = 5 for y <= 0 and line B is x = -5 for y >= 0.
        for end in ends {
            let on_a = (end[0] - 5.0).abs() < 1e-9 && end[1] <= 1e-9;
            let on_b = (end[0] + 5.0).abs() < 1e-9 && end[1] >= -1e-9;
            assert!(on_a || on_b, "end {end:?} lies on neither cutting line");
        }
        assert!(ends[0][0] * ends[1][0] < 0.0, "the ends are on different lines: {ends:?}");
        assert!(!s.flags.closed && !s.flags.periodic, "an open piece is not flagged closed");
    }

    /// A closed spline on a circle of radius `radius`: its first control point
    /// is repeated at the end so the curve is geometrically closed.
    fn closed_ring_spline(handle: u64, radius: f64) -> SplineEnt {
        let n = 8;
        let mut controls: Vec<Vector3> = (0..n)
            .map(|i| {
                let a = TAU * i as f64 / n as f64;
                Vector3::new(radius * a.cos(), radius * a.sin(), 0.0)
            })
            .collect();
        controls.push(controls[0]);
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(handle);
        spline.degree = 3;
        spline.flags.closed = true;
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        spline.control_points = controls;
        spline
    }

    /// A closed control-point spline on a circle, stored the way a periodic
    /// B-spline is: the first `degree` control points are wrapped at the end and
    /// the knots are uniform, so the curve closes on itself with no repeated point.
    fn periodic_ring_spline(handle: u64, radius: f64) -> SplineEnt {
        let n = 8;
        let degree = 3;
        let base: Vec<Vector3> = (0..n)
            .map(|i| {
                let a = TAU * i as f64 / n as f64;
                Vector3::new(radius * a.cos(), radius * a.sin(), 0.0)
            })
            .collect();
        let mut controls = base.clone();
        controls.extend_from_slice(&base[..degree]);
        let knots: Vec<f64> = (0..controls.len() + degree + 1).map(|i| i as f64).collect();
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(handle);
        spline.degree = 3;
        spline.flags.closed = true;
        spline.knots = knots;
        spline.control_points = controls;
        spline
    }

    /// The same two-line cut on a closed control-point spline with wrapped
    /// control points and periodic knots (no repeated point): one open piece
    /// remains, and both of its ends lie on the cutting lines.
    #[test]
    fn trim_periodic_closed_spline_cut_by_two_lines_keeps_one_seam_crossing_piece() {
        let ring = periodic_ring_spline(1, 10.0);
        let line_a = line3(5.0, -20.0, 0.0, 5.0, 0.0, 0.0, 2);
        let line_b = line3(-5.0, 20.0, 0.0, -5.0, 0.0, 0.0, 3);
        let mut cmd = TrimCommand::new(vec![EntityType::Spline(ring), line_a, line_b]);
        let CmdResult::ReplaceEntity(_, pieces) = cmd.on_entity_pick(Handle::new(1), DVec3::new(-10.0, 0.0, 0.0)) else {
            panic!("expected a trim");
        };
        assert_eq!(pieces.len(), 1, "one open piece across the seam: {pieces:?}");
        let EntityType::Spline(s) = &pieces[0] else {
            panic!("expected a spline piece");
        };
        let curve = spline_to_nurbs(s).expect("piece reads as a curve");
        let (t0, t1) = curve.domain();
        let ends = [curve.point_at_knot(t0), curve.point_at_knot(t1)];
        // Line A is x = 5 for y <= 0 and line B is x = -5 for y >= 0.
        for end in ends {
            let on_a = (end[0] - 5.0).abs() < 1e-9 && end[1] <= 1e-9;
            let on_b = (end[0] + 5.0).abs() < 1e-9 && end[1] >= -1e-9;
            assert!(on_a || on_b, "end {end:?} lies on neither cutting line");
        }
        assert!(ends[0][0] * ends[1][0] < 0.0, "the ends are on different lines: {ends:?}");
        assert!(!s.flags.closed && !s.flags.periodic, "an open piece is not flagged closed");
    }

    /// The removed part of a line in TRIM's hover preview keeps the line's own
    /// elevation (5), not the Y value of its points.
    #[test]
    fn trim_hover_removed_part_keeps_the_line_elevation() {
        let all = vec![line3(0.0, 0.0, 5.0, 10.0, 0.0, 5.0, 1), line3(4.0, -5.0, 0.0, 4.0, 5.0, 0.0, 2)];
        let mut cmd = TrimCommand::new(all);
        let wires = cmd.on_hover_entity(Handle::new(1), DVec3::new(8.0, 0.0, 0.0));
        assert!(!wires.is_empty(), "hover shows the trim preview");
        for wire in &wires {
            for p in &wire.points {
                assert!((p[2] - 5.0).abs() < 1e-4, "preview point at z = {}, expected 5", p[2]);
            }
        }
    }

    /// Ray preview points are in (x, y, z) order: a ray at base (100,50,0)
    /// starts its preview at (100,50,0), not at (100,0,50).
    #[test]
    fn ray_preview_points_are_in_x_y_z_order() {
        let ray = RayEnt::new(Vector3::new(100.0, 50.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        let pts = entity_pts(&EntityType::Ray(ray));
        assert_eq!(pts[0], [100.0, 50.0, 0.0]);
    }

    /// PROJMODE None: a flat ellipse at elevation 4 is cut by a flat boundary at
    /// the same height, not refused as 'not flat'.
    #[test]
    fn project_none_cuts_a_flat_ellipse_at_the_same_height() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let mut ell = EllipseEnt::new();
        ell.common.handle = Handle::new(1);
        ell.center = Vector3::new(0.0, 0.0, 4.0);
        ell.major_axis = Vector3::new(10.0, 0.0, 0.0);
        ell.minor_axis_ratio = 0.5;
        ell.start_parameter = 0.0;
        ell.end_parameter = TAU;
        ell.normal = Vector3::new(0.0, 0.0, 1.0);
        let all = vec![EntityType::Ellipse(ell), line3(-20.0, 0.0, 4.0, 20.0, 0.0, 4.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_entity_pick(Handle::new(1), DVec3::new(0.0, 5.0, 4.0));
        set_project_mode(ProjectMode::Ucs);
        assert!(
            matches!(&result, CmdResult::ReplaceEntity(_, pieces) if !pieces.is_empty()),
            "a flat ellipse at the boundary's height is cut"
        );
    }

    /// PROJMODE None: the EXTEND preview shows no extension to a boundary at
    /// another height, because the pick refuses that extension too.
    #[test]
    fn project_none_extend_preview_shows_no_extension_to_another_height() {
        use crate::modules::draw::defaults::{set_project_mode, ProjectMode};
        let all = vec![line3(0.0, 0.0, 0.0, 5.0, 0.0, 0.0, 1), line3(10.0, -5.0, 3.0, 10.0, 5.0, 3.0, 2)];
        set_project_mode(ProjectMode::None);
        let mut cmd = ExtendCommand::new(all);
        let preview = cmd.on_hover_entity(Handle::new(1), DVec3::new(4.0, 0.0, 0.0));
        set_project_mode(ProjectMode::Ucs);
        assert!(preview.is_empty(), "no preview of an extension the pick refuses");
    }

    /// A fence crossing a zigzag polyline twelve times, with the two boundaries
    /// of each crossing: every crossing is cut, so no piece still crosses the
    /// fence. A fixed eight-round limit used to leave the later crossings.
    #[test]
    fn fence_cuts_every_crossing_of_a_zigzag_polyline() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        poly.vertices = (0..13)
            .map(|i| LwVertex::from_coords(i as f64, if i % 2 == 0 { 1.0 } else { -1.0 }))
            .collect();
        let mut all = vec![EntityType::LwPolyline(poly)];
        for i in 0..12u64 {
            for (j, x) in [i as f64 + 0.25, i as f64 + 0.75].into_iter().enumerate() {
                all.push(line3(x, -5.0, 0.0, x, 5.0, 0.0, 100 + 2 * i + j as u64));
            }
        }
        let fence = [[-1.0, 0.0], [13.0, 0.0]];
        let geos = build_geos(&all);
        let replacements = fence_pass(&all, &geos, &fence, None, false);
        let (_, pieces) = replacements
            .iter()
            .find(|(handle, _)| *handle == Handle::new(1))
            .expect("the zigzag is trimmed");
        let fence_geos = build_fence_geos(&fence);
        for piece in pieces {
            assert!(
                fence_cross_points(piece, &fence_geos).is_empty(),
                "a piece still crosses the fence"
            );
        }
    }

    /// A long polyline with one self-crossing (a bow-tie at its start) and two
    /// thousand far-off segments: the only cuts are the crossing's, at parameter
    /// 0.5 on the first segment and 2.5 on the third.
    #[test]
    fn self_cuts_of_a_long_polyline_are_found_among_far_segments() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        let mut vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(10.0, 10.0),
            LwVertex::from_coords(10.0, 0.0),
            LwVertex::from_coords(0.0, 10.0),
        ];
        vertices.extend((0..2000).map(|k| LwVertex::from_coords(100.0 + k as f64 * 0.5, 1000.0)));
        poly.vertices = vertices;
        let geos = build_geos(&[EntityType::LwPolyline(poly.clone())]);
        let cuts = lwpoly_self_cut_params(&poly, &geos);
        assert_eq!(cuts.len(), 2, "{cuts:?}");
        assert!(
            (cuts[0] - 0.5).abs() < 1e-6 && (cuts[1] - 2.5).abs() < 1e-6,
            "{cuts:?}"
        );
    }

    /// Two thousand lines that a fence crosses, and one cutting edge that all of
    /// them cross. Every line is cut, and the work stays near one boundary per line:
    /// each cut used to read all two thousand boundaries, so the pass cost the square
    /// of the drawing.
    #[test]
    fn a_fence_over_many_lines_reads_only_the_boundaries_near_each_line() {
        const LINES: u64 = 2_000;
        let mut all: Vec<EntityType> = (0..LINES)
            .map(|i| line3(0.0, i as f64, 0.0, 10.0, i as f64, 0.0, i + 1))
            .collect();
        all.push(line3(7.0, -1.0, 0.0, 7.0, LINES as f64 + 1.0, 0.0, LINES + 1));
        let geos = build_geos(&all);
        let fence = [[5.0, -0.5], [5.0, LINES as f64 + 0.5]];
        let before = cut_tests_made();
        let replacements = fence_pass(&all, &geos, &fence, None, false);
        let scanned = cut_tests_made() - before;
        assert_eq!(replacements.len(), LINES as usize, "every crossed line is cut");
        assert!(
            scanned <= 10 * all.len(),
            "{scanned} boundaries scanned for {} objects",
            all.len()
        );
    }

    /// A drag in TRIM (Quick is the default mode, so the drag is accepted) over the
    /// same kind of drawing reads only the boundaries near each line, not every
    /// boundary for every line.
    #[test]
    fn a_quick_drag_over_many_lines_reads_only_the_boundaries_near_each_line() {
        defaults::set_trim_extend_mode(defaults::EditMode::Quick);
        const LINES: u64 = 2_000;
        let mut all: Vec<EntityType> = (0..LINES)
            .map(|i| line3(0.0, i as f64, 0.0, 10.0, i as f64, 0.0, i + 1))
            .collect();
        all.push(line3(7.0, -1.0, 0.0, 7.0, LINES as f64 + 1.0, 0.0, LINES + 1));
        let mut cmd = TrimCommand::new(all.clone());
        let before = cut_tests_made();
        let result = cmd.on_drag_selection(&[[5.0, -0.5], [5.0, LINES as f64 + 0.5]], None);
        let scanned = cut_tests_made() - before;
        assert!(
            matches!(&result, Some(CmdResult::ReplaceManyContinue(r)) if r.len() == LINES as usize),
            "the drag cuts every crossed line"
        );
        assert!(
            scanned <= 10 * all.len(),
            "{scanned} boundaries scanned for {} objects",
            all.len()
        );
    }

    /// A fence that crosses nothing says so, instead of ending or doing nothing
    /// silently.
    #[test]
    fn a_fence_that_cuts_nothing_reports_a_message() {
        let all = vec![xline_at(0.0, 0.0, 10.0, 0.0, 1), xline_at(0.0, 5.0, 10.0, 5.0, 2)];
        let mut cmd = TrimCommand::new(all);
        let result = cmd.on_drag_selection(&[[100.0, 100.0], [110.0, 100.0]], None);
        assert!(
            matches!(&result, Some(CmdResult::ReportError(message)) if message.contains("trim")),
            "a fence far from every object reports that it crosses nothing"
        );
    }

    /// The fence preview for a fence crossing one of a thousand lines (and a
    /// boundary across all of them) previews only that line as removed.
    #[test]
    fn fence_preview_reports_only_the_line_the_fence_crosses() {
        let mut all: Vec<EntityType> = (0..1000u64)
            .map(|i| line3(0.0, i as f64 * 10.0, 0.0, 10.0, i as f64 * 10.0, 0.0, i + 1))
            .collect();
        all.push(line3(7.0, -1.0, 0.0, 7.0, 10001.0, 0.0, 1001));
        let geos = build_geos(&all);
        let fence = [[5.0, 4995.0], [5.0, 5005.0]];
        let wires = fence_result_preview(&all, &geos, &fence, None, false, false);
        let removed = wires.iter().filter(|wire| wire.name == "trim_rm").count();
        assert_eq!(removed, 1, "only the crossed line is previewed as removed");
    }

    /// With implied edges the boundary set is checked without a copy of every
    /// boundary: the infinite (implied) boundaries stay in the set, and the cuts
    /// on the target are the same as with the full list.
    #[test]
    fn implied_edge_nearby_set_keeps_infinite_boundaries_and_gives_the_same_cuts() {
        let all = vec![
            line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1),
            line3(5.0, -5.0, 0.0, 5.0, -4.0, 0.0, 2),
            line3(500.0, -5.0, 0.0, 500.0, -4.0, 0.0, 3),
        ];
        let mut cmd = TrimCommand::new(all);
        cmd.implied_edges = true;
        cmd.rebuild_geos();
        let nearby = cmd.nearby_geos(Handle::new(1));
        assert!(
            nearby.iter().any(|geo| geo.handle() == Handle::new(3)),
            "a distant implied boundary is still checked"
        );
        let full = line_seg_ts(0.0, 0.0, 10.0, 0.0, Handle::new(1), &cmd.geos);
        let local = line_seg_ts(0.0, 0.0, 10.0, 0.0, Handle::new(1), &nearby);
        assert_eq!(full, local, "the cuts on the target are the same");
    }

    /// A fence over lines that EXTEND can reach far away gives the same extensions
    /// (and the same preview) with the bounded boundary set as with every boundary,
    /// over random drawings with and without implied edges.
    #[test]
    fn extend_fence_bounded_by_the_drawing_extents_matches_every_boundary() {
        let mut seed = 99u64;
        let mut rnd = move || {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 11) as f64) / ((1u64 << 53) as f64)
        };
        let mut extended = 0usize;
        for implied in [false, true] {
            let all: Vec<EntityType> = (0..400u64)
                .map(|i| {
                    let (x, y) = (rnd() * 200.0, rnd() * 200.0);
                    let (dx, dy) = (rnd() * 30.0 - 15.0, rnd() * 30.0 - 15.0);
                    line3(x, y, 0.0, x + dx, y + dy, 0.0, i + 1)
                })
                .collect();
            let mut geos = build_geos(&all);
            if implied {
                imply_edge_geos(&mut geos);
            }
            let entities = ModifyEntityIndex::build(&all);
            let slots = GeoSlots::build(&geos);
            let reach = BoundaryReach {
                entities: &entities,
                slots: &slots,
            };
            for _ in 0..40 {
                let fence = [[rnd() * 200.0, rnd() * 200.0], [rnd() * 200.0, rnd() * 200.0]];
                let bounded = fence_pass_with(&all, &geos, Some(reach), &fence, None, true);
                let every = fence_pass_with(&all, &geos, None, &fence, None, true);
                assert_eq!(format!("{bounded:?}"), format!("{every:?}"), "implied {implied}");
                extended += every.len();

                let shown =
                    fence_result_preview_with(
                        &all,
                        &geos,
                        Some(reach),
                        &entities,
                        &fence,
                        None,
                        true,
                        implied,
                    );
                let all_shown =
                    fence_result_preview_with(
                        &all,
                        &geos,
                        None,
                        &entities,
                        &fence,
                        None,
                        true,
                        implied,
                    );
                let names = |wires: &[WireModel]| -> Vec<(String, String)> {
                    wires.iter().map(|w| (w.name.clone(), format!("{:?}", w.points))).collect()
                };
                assert_eq!(names(&shown), names(&all_shown), "the preview, implied {implied}");
            }
        }
        assert!(extended > 0, "the random fences extend something");
    }

    /// An extension fence reads only the boundaries that its fenced line can reach:
    /// the lookups equal the lines the fence crosses, not every line it passes.
    #[test]
    fn extend_fence_reads_boundaries_only_for_the_lines_it_crosses() {
        let all: Vec<EntityType> = (0..2000u64)
            .map(|i| {
                let (x, y) = ((i % 50) as f64 * 10.0, (i / 50) as f64 * 10.0);
                line3(x, y, 0.0, x + 4.0, y + 1.0, 0.0, i + 1)
            })
            .collect();
        let geos = build_geos(&all);
        let entities = ModifyEntityIndex::build(&all);
        let slots = GeoSlots::build(&geos);
        let reach = BoundaryReach {
            entities: &entities,
            slots: &slots,
        };
        let fence = [[-1.0, -1.0], [495.0, 395.0]];
        let crossed = all
            .iter()
            .filter(|e| !fence_cross_points(e, &build_fence_geos(&fence)).is_empty())
            .count();
        let before = boundary_lookups_made();
        let cuts_before = cut_tests_made();
        fence_pass_with(&all, &geos, Some(reach), &fence, None, true);
        assert_eq!(boundary_lookups_made() - before, crossed, "one lookup per crossed line");
        assert!(crossed < all.len() / 10, "the fence crosses {crossed} of {}", all.len());
        // The extension cuts scan the boundaries they are given. The same fence
        // reading every boundary scans far more; the bounded pass must be well below.
        let scanned = cut_tests_made() - cuts_before;
        let every_before = cut_tests_made();
        fence_pass_with(&all, &geos, None, &fence, None, true);
        let every = cut_tests_made() - every_before;
        assert!(
            scanned * 2 < every,
            "the cuts scanned {scanned} boundaries, every boundary {every}"
        );
    }

    /// The far end of a line extends to a boundary that lies far beyond its own
    /// box, along the extension: the bounded set reaches it.
    #[test]
    fn extend_fence_reaches_a_far_boundary_along_the_extension() {
        let all = vec![
            line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1),
            line3(500.0, -1.0, 0.0, 500.0, 1.0, 0.0, 2),
        ];
        let geos = build_geos(&all);
        let fence = [[5.0, -1.0], [5.0, 1.0]];
        let repl = fence_pass(&all, &geos, &fence, None, true);
        let [(handle, pieces)] = repl.as_slice() else {
            panic!("the fenced line is extended once");
        };
        assert_eq!(*handle, Handle::new(1));
        assert_eq!(kept_x_ranges(pieces), vec![(0.0, 500.0)]);
    }

    /// The kept pieces of a trimmed line as x ranges, sorted by their start.
    fn kept_x_ranges(pieces: &[EntityType]) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = pieces
            .iter()
            .filter_map(|e| match e {
                EntityType::Line(l) => Some((l.start.x.min(l.end.x), l.start.x.max(l.end.x))),
                _ => None,
            })
            .collect();
        out.sort_by(|a, b| a.0.total_cmp(&b.0));
        out
    }

    /// Trims the target (handle 1) at x = 800 by a single pick, a Quick drag and
    /// a fence, each through its own command with Edge Extend on. Returns the kept
    /// x ranges of each path, and the kept x range the fence preview shows.
    fn far_implied_trim_by_each_path(
        all: &[EntityType],
        view_plan: Option<bool>,
    ) -> (Vec<Vec<(f64, f64)>>, (f32, f32)) {
        let fence = [[800.0, -5.0], [800.0, 5.0]];
        let command = || {
            let mut cmd = TrimCommand::new(all.to_vec());
            cmd.implied_edges = true;
            cmd.view_plan = view_plan;
            cmd.rebuild_geos();
            cmd
        };
        let mut kept = Vec::new();

        let mut pick = command();
        let CmdResult::ReplaceEntity(_, pieces) =
            pick.on_entity_pick(Handle::new(1), DVec3::new(800.0, 0.0, 0.0))
        else {
            panic!("a single pick should cut the target where the extension meets it");
        };
        kept.push(kept_x_ranges(&pieces));

        let mut drag = command();
        let Some(CmdResult::ReplaceManyContinue(replacements)) =
            drag.on_drag_selection(&fence, None)
        else {
            panic!("a Quick drag should cut the target where the extension meets it");
        };
        kept.push(kept_x_ranges(&replacements[0].1));

        let fenced = command();
        let replacements = fence_pass(all, &fenced.geos, &fence, None, false);
        kept.push(kept_x_ranges(&replacements[0].1));

        let wires = fence_result_preview(all, &fenced.geos, &fence, None, false, true);
        let keep = wires
            .iter()
            .find(|wire| wire.name == "trim_keep_0")
            .expect("the kept piece is previewed");
        let xs = keep.points.iter().map(|p| p[0]);
        let preview = (
            xs.clone().fold(f32::INFINITY, f32::min),
            xs.fold(f32::NEG_INFINITY, f32::max),
        );
        (kept, preview)
    }

    /// Edge Extend, a short boundary whose extension crosses a long target far
    /// from it: the boundary's own box misses the target, but its extension must
    /// still cut it on every path (pick, Quick drag, fence and fence preview),
    /// under UCS and plan View, with the boundary at the target's height and above.
    #[test]
    fn implied_line_far_from_a_long_target_cuts_it_on_every_path() {
        use crate::modules::draw::defaults::{
            set_project_mode, set_trim_extend_mode, EditMode, ProjectMode,
        };
        set_trim_extend_mode(EditMode::Quick);
        for (mode, view_plan) in [(ProjectMode::Ucs, None), (ProjectMode::View, Some(true))] {
            set_project_mode(mode);
            for z in [0.0, 3.0] {
                let all = vec![
                    line3(0.0, 0.0, 0.0, 1000.0, 0.0, 0.0, 1),
                    line3(500.0, 100.0, z, 500.0, 110.0, z, 2),
                ];
                let (kept, preview) = far_implied_trim_by_each_path(&all, view_plan);
                for (path, ranges) in kept.iter().enumerate() {
                    assert_eq!(ranges, &vec![(0.0, 500.0)], "path {path} at z {z} under {mode:?}");
                }
                assert_eq!(preview, (0.0, 500.0), "the fence preview at z {z} under {mode:?}");
            }
        }
        set_project_mode(ProjectMode::Ucs);
    }

    /// The same far cut by an implied ARC: its full circle (center (980, 40),
    /// radius 50) crosses the target at x = 950, while the short arc itself lies
    /// above y = 80. The arc's own box misses the target, so the broad phase must
    /// keep the implied arc on every path.
    #[test]
    fn implied_arc_far_from_a_long_target_cuts_it_on_every_path() {
        use crate::modules::draw::defaults::{
            set_project_mode, set_trim_extend_mode, EditMode, ProjectMode,
        };
        use codec::entities::Arc as ArcEnt;
        set_trim_extend_mode(EditMode::Quick);
        let mut arc = ArcEnt::new();
        arc.common.handle = Handle::new(2);
        arc.center = Vector3::new(980.0, 40.0, 0.0);
        arc.radius = 50.0;
        arc.start_angle = PI / 3.0;
        arc.end_angle = 2.0 * PI / 3.0;
        for (mode, view_plan) in [(ProjectMode::Ucs, None), (ProjectMode::View, Some(true))] {
            set_project_mode(mode);
            let all = vec![line3(0.0, 0.0, 0.0, 1000.0, 0.0, 0.0, 1), EntityType::Arc(arc.clone())];
            let (kept, preview) = far_implied_trim_by_each_path(&all, view_plan);
            for (path, ranges) in kept.iter().enumerate() {
                assert_eq!(ranges, &vec![(950.0, 1000.0)], "path {path} under {mode:?}");
            }
            assert_eq!(preview, (950.0, 1000.0), "the fence preview under {mode:?}");
        }
        set_project_mode(ProjectMode::Ucs);
    }

    /// A boundary at x = 0 and `count` horizontal lines from x = -10 to x = 10,
    /// at y = 0.5, 1.0, ..., so that every line crosses the boundary once.
    fn trim_field(count: u64) -> Vec<EntityType> {
        let mut all = vec![line3(0.0, -1.0e6, 0.0, 0.0, 1.0e6, 0.0, 1)];
        for i in 1..=count {
            let y = i as f64 * 0.5;
            all.push(line3(-10.0, y, 0.0, 10.0, y, 0.0, i + 1));
        }
        all
    }

    fn index_full_builds() -> usize {
        crate::modules::draw::modify::entity_index::FULL_BUILDS.with(|count| count.get())
    }

    fn geo_rebuilds() -> usize {
        GEO_REBUILDS.with(|count| count.get())
    }

    /// TRIM picks on a 20,000-object drawing neither rebuild the boundary index
    /// nor the boundary geometry, and each pick still trims its line to the boundary.
    #[test]
    fn trim_picks_on_a_large_drawing_rebuild_neither_the_index_nor_the_geometry() {
        let mut cmd = TrimCommand::new(trim_field(20_000));
        let (index_before, geo_before) = (index_full_builds(), geo_rebuilds());
        for i in 1..=20u64 {
            let y = i as f64 * 0.5;
            let handle = Handle::new(i + 1);
            let CmdResult::ReplaceEntity(_, pieces) =
                cmd.on_entity_pick(handle, DVec3::new(-5.0, y, 0.0))
            else {
                panic!("a line crossing the boundary trims");
            };
            assert_eq!(pieces.len(), 1, "the picked side goes, one piece stays");
            let EntityType::Line(kept) = &pieces[0] else {
                panic!("a trimmed line stays a line");
            };
            assert!(kept.start.x.abs() < 1e-9 && (kept.end.x - 10.0).abs() < 1e-9);
            cmd.on_entity_replaced(handle, &[Handle::new(100_000 + i)]);
        }
        assert_eq!(index_full_builds(), index_before, "no full index build during the picks");
        assert_eq!(geo_rebuilds(), geo_before, "no boundary geometry rebuild during the picks");
        assert_eq!(cmd.all_entities.len(), 20_001, "each pick replaces one object by one");
    }

    /// A fence that crosses 300 lines replaces them in one batch: every piece
    /// takes its own handle in order, with no index or geometry rebuild per piece.
    #[test]
    fn trim_fence_batch_gives_each_piece_its_handle_without_rebuilding() {
        let mut cmd = TrimCommand::new(trim_field(20_000));
        let fence = [[-5.0, 0.25], [-5.0, 150.0]];
        let Some(CmdResult::ReplaceManyContinue(replacements)) = cmd.on_drag_selection(&fence, None) else {
            panic!("the fence crosses lines");
        };
        assert_eq!(replacements.len(), 300);
        let (index_before, geo_before) = (index_full_builds(), geo_rebuilds());
        for (k, (handle, pieces)) in replacements.iter().enumerate() {
            assert_eq!(pieces.len(), 1);
            cmd.on_entity_replaced(*handle, &[Handle::new(200_000 + k as u64)]);
        }
        assert_eq!(index_full_builds(), index_before, "no full index build per piece");
        assert_eq!(geo_rebuilds(), geo_before, "no boundary geometry rebuild per piece");
        let staged: Vec<u64> = cmd
            .all_entities
            .iter()
            .map(|e| e.common().handle.value())
            .filter(|handle| *handle >= 200_000)
            .collect();
        assert_eq!(staged, (0..300).map(|k| 200_000 + k).collect::<Vec<u64>>());
        assert_eq!(cmd.staged, 0, "every staged piece was given a handle");
    }

    /// The boundary candidates of a pick are the same set of cuts as the whole
    /// boundary list gives, for every sampled target.
    #[test]
    fn trim_nearby_boundaries_give_the_same_picks_as_all_boundaries() {
        let mut all = vec![];
        for k in 0..200u64 {
            let y0 = k as f64 * 2.0;
            let (xa, xb) = if k % 2 == 0 { (0.0, 1.0) } else { (1.0, 0.0) };
            all.push(line3(xa, y0, 0.0, xb, y0 + 2.0, 0.0, k + 1));
        }
        for i in 0..2000u64 {
            let y = i as f64 * 0.2 + 0.1;
            all.push(line3(-20.0, y, 0.0, 20.0, y, 0.0, 1000 + i));
        }
        let cmd = TrimCommand::new(all);
        for handle in (1000..3000u64).step_by(37).map(Handle::new) {
            let nearby = cmd.projected_geos_for(handle, true).expect("plan projection").into_owned();
            let every = cmd.projected_geos_for(handle, false).expect("plan projection").into_owned();
            for (px, py) in [(-10.0, 0.0), (10.0, 0.0)] {
                let a = pick_trim_at(&cmd.all_entities, &nearby, handle, px, py);
                let b = pick_trim_at(&cmd.all_entities, &every, handle, px, py);
                assert_eq!(a, b, "handle {:?} at ({px}, {py})", handle);
            }
        }
    }

    /// EXTRIM's preview tests a sample only against the boundaries its segment
    /// reaches, and gives the same wires as testing every boundary.
    #[test]
    fn extrim_preview_tests_each_sample_against_the_boundaries_its_segment_reaches() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(1);
        poly.vertices = (0..401)
            .map(|k| LwVertex::from_coords(if k % 2 == 0 { 0.0 } else { 1.0 }, k as f64 * 2.0))
            .collect();
        let mut all = vec![(Handle::new(1), EntityType::LwPolyline(poly))];
        for i in 0..2000u64 {
            let y = i as f64 * 0.4 + 0.2;
            all.push((Handle::new(1000 + i), line3(-50.0, y, 0.0, 50.0, y, 0.0, 1000 + i)));
        }
        let mut cmd = ExtrimCommand::new(all);
        assert!(matches!(cmd.on_entity_pick(Handle::new(1), DVec3::ZERO), CmdResult::NeedPoint));
        let cursor = DVec3::new(-40.0, 400.0, 0.0);

        let before = EXTRIM_BOUNDARY_TESTS.with(|count| count.get());
        let fast = cmd.on_preview_wires(cursor);
        let tests = EXTRIM_BOUNDARY_TESTS.with(|count| count.get()) - before;
        let samples = 2000 * 25;
        assert!(tests < samples * 10, "{tests} boundary tests for {samples} samples");

        cmd.boxes = None;
        let every = cmd.on_preview_wires(cursor);
        assert_eq!(fast.len(), every.len());
        // Pen-up breaks are NaN points, which never compare equal, so compare bits.
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        for (a, b) in fast.iter().zip(&every) {
            assert_eq!(bits(&a.points), bits(&b.points), "wire {} matches", a.name);
        }
        assert!(fast.iter().any(|w| w.name == "extrim_keep" && !w.points.is_empty()));
    }

    /// EXTRIM preview: with the boundary at x = 5, the target's part on the
    /// picked side (x > 5) previews as removed and the other part as kept.
    #[test]
    fn extrim_preview_splits_a_line_into_removed_and_kept_runs() {
        let all = vec![
            (Handle::new(1), line3(0.0, 0.0, 0.0, 10.0, 0.0, 0.0, 1)),
            (Handle::new(2), line3(5.0, -5.0, 0.0, 5.0, 5.0, 0.0, 2)),
        ];
        let mut cmd = ExtrimCommand::new(all);
        let _ = cmd.on_entity_pick(Handle::new(2), DVec3::ZERO);
        let wires = cmd.on_preview_wires(DVec3::new(8.0, 0.0, 0.0));
        let names: Vec<&str> = wires.iter().map(|wire| wire.name.as_str()).collect();
        assert!(names.contains(&"extrim_keep"), "{names:?}");
        assert!(names.contains(&"extrim_remove"), "{names:?}");
    }

    /// The undo resync brings back the objects the command started with, not
    /// every object in the drawing: one it was not given stays out.
    #[test]
    fn trim_undo_resync_takes_back_only_the_objects_it_started_with() {
        let doc = drawing_with(vec![
            xline_at(0.0, 0.0, 20.0, 0.0, 0),
            xline_at(10.0, -5.0, 10.0, 5.0, 0),
            xline_at(30.0, 0.0, 40.0, 0.0, 0),
        ]);
        let all: Vec<EntityType> = doc.entities().take(2).cloned().collect();
        let mut cmd = TrimCommand::new(all);
        cmd.on_document_undone(&doc);
        assert_eq!(cmd.all_entities.len(), 2, "the third object was not given to the command");
    }

    fn drawing_with(entities: Vec<EntityType>) -> codec::CadDocument {
        let mut doc = codec::CadDocument::new();
        for entity in entities {
            doc.add_entity(entity).expect("the entity is added");
        }
        doc
    }

    /// A pick the host refuses (locked layer) must leave the command holding the
    /// drawing as the host has it: the picked line is back under its handle and
    /// no placeholder piece remains to act as a cutting edge.
    #[test]
    fn a_refused_trim_pick_resyncs_the_command_with_the_drawing() {
        let doc = drawing_with(vec![xline_at(0.0, 0.0, 20.0, 0.0, 0), xline_at(10.0, -5.0, 10.0, 5.0, 0)]);
        let all: Vec<EntityType> = doc.entities().cloned().collect();
        let (picked, other) = (all[0].common().handle, all[1].common().handle);
        let mut cmd = TrimCommand::new(all);
        assert!(matches!(
            cmd.on_entity_pick(picked, DVec3::new(15.0, 0.0, 0.0)),
            CmdResult::ReplaceEntity(..)
        ));
        cmd.on_replace_refused(&doc);
        let held: Vec<Handle> = cmd.all_entities.iter().map(|e| e.common().handle).collect();
        assert_eq!(held, vec![picked, other], "the command holds the drawing the host kept");
        assert_eq!(cmd.made, 0, "the refused step is not counted");
    }

    /// U takes back a TRIM step by resyncing with the drawing the host restores,
    /// and no longer keeps a copy of the whole list for every pick.
    #[test]
    fn trim_undo_resyncs_the_command_from_the_restored_drawing() {
        let doc = drawing_with(vec![xline_at(0.0, 0.0, 20.0, 0.0, 0), xline_at(10.0, -5.0, 10.0, 5.0, 0)]);
        let all: Vec<EntityType> = doc.entities().cloned().collect();
        let picked = all[0].common().handle;
        let mut cmd = TrimCommand::new(all);
        assert!(matches!(
            cmd.on_entity_pick(picked, DVec3::new(15.0, 0.0, 0.0)),
            CmdResult::ReplaceEntity(..)
        ));
        cmd.on_document_undone(&doc);
        let restored: Vec<Handle> = doc.entities().map(|e| e.common().handle).collect();
        let held: Vec<Handle> = cmd.all_entities.iter().map(|e| e.common().handle).collect();
        assert_eq!(held, restored);
        assert_eq!(cmd.made, 0, "the undone step is no longer counted");
    }

    fn spline_with_controls(
        points: &[(f64, f64)],
        weights: Option<Vec<f64>>,
        handle: u64,
    ) -> SplineEnt {
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(handle);
        spline.degree = 3;
        spline.control_points = points.iter().map(|&(x, y)| Vector3::new(x, y, 0.0)).collect();
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, points.len());
        if let Some(weights) = weights {
            spline.weights = weights;
            spline.flags.rational = true;
        }
        spline
    }

    fn spline_with_fit_points(points: &[(f64, f64)], handle: u64) -> SplineEnt {
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(handle);
        spline.degree = 3;
        spline.fit_points = points.iter().map(|&(x, y)| Vector3::new(x, y, 0.0)).collect();
        spline
    }

    /// The kernel curve a spline describes, for sampling the span it keeps.
    fn curve_of(spline: &SplineEnt) -> NurbsCurve {
        spline_to_nurbs(spline).expect("spline describes a curve")
    }

    /// A clamped cubic in the vertical XZ plane (y = 0) with the given normal.
    fn vertical_spline(handle: u64, normal: Vector3) -> SplineEnt {
        let controls = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 4.0],
            [5.0, 0.0, -3.0],
            [8.0, 0.0, 5.0],
            [10.0, 0.0, 0.0],
        ];
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(handle);
        spline.degree = 3;
        spline.control_points = controls.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect();
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        spline.normal = normal;
        spline
    }

    /// TRIM cuts in plan view, which is exact only for a spline flat on the
    /// drawing plane. A vertical spline is refused and the boundary crossing it
    /// in plan does not cut it.
    #[test]
    fn trim_refuses_a_spline_that_is_not_flat_on_the_drawing_plane() {
        let spline = vertical_spline(1, Vector3::new(0.0, -1.0, 0.0));
        let all = vec![EntityType::Spline(spline), xline_at(5.0, -5.0, 5.0, 5.0, 2)];
        let geos = build_geos(&all);
        assert!(
            pick_trim_at(&all, &geos, Handle::new(1), 1.0, 0.0).is_none(),
            "a vertical spline is refused, not cut at its plan projection"
        );
    }

    /// A spline at elevation 5 is trimmed in plan as before, and its pieces stay
    /// at elevation 5.
    #[test]
    fn trim_keeps_a_spline_at_elevation_five_at_elevation_five() {
        let points = [(0.0, 0.0), (2.0, 3.0), (5.0, -2.0), (8.0, 3.0), (10.0, 0.0)];
        let mut spline = SplineEnt::new();
        spline.common.handle = Handle::new(1);
        spline.degree = 3;
        spline.control_points = points
            .iter()
            .map(|&(x, y)| Vector3::new(x, y, 5.0))
            .collect();
        spline.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, points.len());
        spline.normal = Vector3::new(0.0, 0.0, 1.0);
        let all = vec![EntityType::Spline(spline), xline_at(5.0, -5.0, 5.0, 5.0, 2)];
        let geos = build_geos(&all);
        let pieces = pick_trim_at(&all, &geos, Handle::new(1), 1.0, 1.5)
            .expect("the boundary cuts the spline in plan");
        assert!(!pieces.is_empty());
        for piece in &pieces {
            let EntityType::Spline(piece) = piece else {
                panic!("a trimmed spline stays a spline");
            };
            assert!(
                piece.control_points.iter().all(|p| (p.z - 5.0).abs() <= 1e-12),
                "the pieces stay at elevation 5"
            );
        }
    }

    /// EXTEND through the real command: pick near the spline's end, against
    /// the boundary, and return what the command replaces the spline with.
    fn extend_spline_at(spline: &SplineEnt, boundary: EntityType, pick: DVec3) -> CmdResult {
        let all = vec![EntityType::Spline(spline.clone()), boundary];
        ExtendCommand::new(all).on_entity_pick(spline.common.handle, pick)
    }

    /// The extended spline must keep the original span exactly (50 samples
    /// within 1e-9), end on the boundary, and have one weight per control point.
    fn assert_extension_keeps_span_and_reaches_boundary(
        source: &SplineEnt,
        result: CmdResult,
        boundary_x: f64,
    ) {
        let CmdResult::ReplaceEntity(handle, replacement) = result else {
            panic!("expected the spline to extend");
        };
        assert_eq!(handle, source.common.handle);
        let [EntityType::Spline(extended)] = replacement.as_slice() else {
            panic!("expected one replacement spline");
        };
        assert_eq!(extended.weights.len(), extended.control_points.len());
        let before = curve_of(source);
        let after = curve_of(extended);
        let (t0, t1) = before.domain();
        for i in 0..50 {
            let u = t0 + (t1 - t0) * i as f64 / 49.0;
            let (p, q) = (before.point_at_knot(u), after.point_at_knot(u));
            let gap = (p[0] - q[0]).hypot(p[1] - q[1]);
            assert!(gap <= 1e-9, "span moved by {gap:e} at knot {u}");
        }
        let end = after.point_at_knot(after.domain().1);
        assert!(
            (end[0] - boundary_x).abs() <= 1e-9,
            "new end must lie on x = {boundary_x}, got {end:?}"
        );
        assert!(after.domain().1 > t1, "the spline must grow past its old end");
    }

    /// A cubic control-point spline extended to a vertical boundary keeps its
    /// span and lands its new end on the boundary.
    #[test]
    fn extend_spline_keeps_span_and_ends_on_boundary() {
        let source = spline_with_controls(
            &[(0.0, 0.0), (1.0, 2.0), (2.0, -1.0), (3.0, 1.0), (4.0, 0.0)],
            None,
            1,
        );
        let boundary = xline_at(6.0, -10.0, 6.0, 10.0, 9);
        let result = extend_spline_at(&source, boundary, DVec3::new(3.9, 0.1, 0.0));
        assert_extension_keeps_span_and_reaches_boundary(&source, result, 6.0);
    }

    /// Extending the start runs the same continuation backwards: the original
    /// span stays on the curve point for point, and the new start lands on the
    /// boundary.
    #[test]
    fn extend_spline_from_its_start_keeps_span_and_reaches_boundary() {
        let source = spline_with_controls(
            &[(0.0, 0.0), (1.0, 2.0), (2.0, -1.0), (3.0, 1.0), (4.0, 0.0)],
            None,
            1,
        );
        let boundary = xline_at(-2.0, -10.0, -2.0, 10.0, 9);
        let result = extend_spline_at(&source, boundary, DVec3::new(0.1, 0.0, 0.0));
        let CmdResult::ReplaceEntity(_, replacement) = result else {
            panic!("expected the spline to extend from its start");
        };
        let [EntityType::Spline(extended)] = replacement.as_slice() else {
            panic!("expected one replacement spline");
        };
        assert_eq!(extended.weights.len(), extended.control_points.len());
        let before = curve_of(&source);
        let after = curve_of(extended);
        let (t0, t1) = before.domain();
        for i in 0..50 {
            let u = t0 + (t1 - t0) * i as f64 / 49.0;
            let p = before.point_at_knot(u);
            let on_new = after.point_at(after.parameter_at(p));
            let gap = (p[0] - on_new[0]).hypot(p[1] - on_new[1]);
            assert!(gap <= 1e-9, "original point {p:?} is {gap:e} off the extended curve");
        }
        let start = after.point_at_knot(after.domain().0);
        assert!((start[0] + 2.0).abs() <= 1e-9, "new start must lie on x = -2, got {start:?}");
    }

    /// A rational spline keeps its weights, one per control point, through
    /// the extension, and its span stays put.
    #[test]
    fn extend_rational_spline_keeps_valid_weights() {
        let source = spline_with_controls(
            &[(0.0, 0.0), (1.0, 2.0), (2.0, -1.0), (3.0, 1.0), (4.0, 0.0)],
            Some(vec![1.0, 1.25, 0.8, 1.1, 1.0]),
            1,
        );
        let boundary = xline_at(6.0, -10.0, 6.0, 10.0, 9);
        let result = extend_spline_at(&source, boundary, DVec3::new(3.9, 0.1, 0.0));
        let CmdResult::ReplaceEntity(_, replacement) = &result else {
            panic!("expected the rational spline to extend");
        };
        let [EntityType::Spline(extended)] = replacement.as_slice() else {
            panic!("expected one replacement spline");
        };
        assert!(extended.flags.rational);
        assert!(extended.weights.iter().all(|w| w.is_finite() && *w > 0.0));
        assert_extension_keeps_span_and_reaches_boundary(&source, result, 6.0);
    }

    /// A fit-point spline extends into a control-point spline, not one with a
    /// single control point (which the kernel rejects).
    #[test]
    fn extend_fit_point_spline_keeps_span_and_ends_on_boundary() {
        let source = spline_with_fit_points(
            &[(0.0, 0.0), (1.0, 2.0), (2.0, -1.0), (3.0, 1.0), (4.0, 0.0)],
            1,
        );
        let boundary = xline_at(5.0, -10.0, 5.0, 10.0, 9);
        let result = extend_spline_at(&source, boundary, DVec3::new(3.9, 0.1, 0.0));
        assert_extension_keeps_span_and_reaches_boundary(&source, result, 5.0);
    }

    /// AutoCAD 2027 (KN1-069): a spline EXTENDed at its end to the line x = 15
    /// gets three control points stepping along its end leg from (10, 0), the last
    /// one on the line at (15, -4.5). Its original span does not change.
    #[test]
    fn extend_spline_end_steps_along_its_end_leg_to_the_boundary() {
        let source = spline_with_controls(
            &[(0.0, 0.0), (2.5, 4.0), (5.0, 2.0), (8.333_333_333, 1.5), (10.0, 0.0)],
            None,
            1,
        );
        let boundary = xline_at(15.0, -20.0, 15.0, 20.0, 2);
        let result = extend_spline_at(&source, boundary, DVec3::new(9.9, 0.1, 0.0));
        let CmdResult::ReplaceEntity(_, replacement) = result else {
            panic!("expected the spline to extend to the line");
        };
        let [EntityType::Spline(extended)] = replacement.as_slice() else {
            panic!("expected one replacement spline");
        };
        assert!(extended.fit_points.is_empty(), "the fit data is dropped");
        assert_eq!(extended.control_points.len(), 8, "three new control points");
        let expected = [(11.666_667, -1.5), (13.333_333, -3.0), (15.0, -4.5)];
        for (point, (x, y)) in extended.control_points[5..].iter().zip(expected) {
            assert!((point.x - x).abs() < 1e-5 && (point.y - y).abs() < 1e-5, "{point:?}");
        }
        let before = curve_of(&source);
        let after = curve_of(extended);
        let (t0, t1) = before.domain();
        for i in 0..50 {
            let u = t0 + (t1 - t0) * i as f64 / 49.0;
            let (a, b) = (before.point_at_knot(u), after.point_at_knot(u));
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9, "the original span is unchanged at {u}");
        }
    }

    /// The AutoCAD 2027 sample of KN1-069 as drawn: a fit spline through (0, 0),
    /// (5, 3), (10, 0), EXTENDed at its end to x = 15. The result is a control-vertex
    /// spline that ends at (15, -4.5), and its original span does not change.
    #[test]
    fn extend_fit_spline_sample_ends_at_the_autocad_point() {
        let source = spline_with_fit_points(&[(0.0, 0.0), (5.0, 3.0), (10.0, 0.0)], 3);
        let boundary = xline_at(15.0, -20.0, 15.0, 20.0, 2);
        let result = extend_spline_at(&source, boundary, DVec3::new(9.9, 0.1, 0.0));
        let CmdResult::ReplaceEntity(_, replacement) = result else {
            panic!("expected the spline to extend to the line");
        };
        let [EntityType::Spline(extended)] = replacement.as_slice() else {
            panic!("expected one replacement spline");
        };
        assert!(extended.fit_points.is_empty(), "the fit data is dropped");
        let end = extended.control_points.last().expect("control points");
        assert!((end.x - 15.0).abs() < 1e-5 && (end.y + 4.5).abs() < 1e-5, "{end:?}");
        let before = curve_of(&source);
        let after = curve_of(extended);
        let (t0, t1) = before.domain();
        for i in 0..50 {
            let u = t0 + (t1 - t0) * i as f64 / 49.0;
            let (a, b) = (before.point_at_knot(u), after.point_at_knot(u));
            assert!((a[0] - b[0]).hypot(a[1] - b[1]) < 1e-9, "the original span is unchanged at {u}");
        }
    }

    /// The tangent of the same spline misses a line that lies above it: EXTEND
    /// refuses with its message and nothing is replaced.
    #[test]
    fn extend_spline_refuses_when_the_end_tangent_misses_the_boundary() {
        let source = spline_with_controls(
            &[(0.0, 0.0), (2.5, 4.0), (5.0, 2.0), (8.333_333_333, 1.5), (10.0, 0.0)],
            None,
            1,
        );
        let boundary = xline_at(0.0, 50.0, 20.0, 50.0, 2);
        let result = extend_spline_at(&source, boundary, DVec3::new(9.9, 0.1, 0.0));
        assert!(
            matches!(
                &result,
                CmdResult::ReportError(message)
                    if message.contains("no boundary is reached beyond that end")
            ),
            "a missed tangent is refused with the existing no-boundary message"
        );
    }

    /// #336 repro: two lines forming an X; a fence across one overhanging arm
    /// must trim that arm back to the intersection.
    #[test]
    fn fence_trims_x_arm() {
        let all = vec![
            xline_at(0.0, 0.0, 10.0, 10.0, 1),
            xline_at(0.0, 10.0, 10.0, 0.0, 2),
        ];
        let geos = build_geos(&all);
        let fence = [[8.0, 10.0], [10.0, 8.0]];
        let repl = fence_pass(&all, &geos, &fence, None, false);
        assert_eq!(repl.len(), 1, "exactly the crossed line is trimmed: {repl:?}");
        assert_eq!(repl[0].0, Handle::new(1));
        assert_eq!(repl[0].1.len(), 1);
        match &repl[0].1[0] {
            EntityType::Line(l) => {
                assert!((l.end.x - 5.0).abs() < 1e-6 && (l.end.y - 5.0).abs() < 1e-6,
                    "arm cut back to the intersection, got end ({}, {})", l.end.x, l.end.y);
            }
            other => panic!("expected a Line, got {other:?}"),
        }
    }

    fn circle(r: f64) -> CircleEnt {
        let mut c = CircleEnt::new();
        c.center = Vector3::new(0.0, 0.0, 0.0);
        c.radius = r;
        c
    }

    /// A circle crossed by a horizontal cutter (cuts at angle 0 and π, i.e.
    /// t = 0.0 and 0.5) becomes a single Arc; clicking the top half removes it
    /// and leaves the bottom half (π → 0 CCW), clicking the bottom does the
    /// reverse.
    #[test]
    fn trims_circle_into_arc_on_clicked_half() {
        let c = circle(10.0);
        let ts = [0.0, 0.5];

        // Click top (t = 0.25) → removes top, keeps bottom half (start π, end 0).
        let top = trim_circle(&c, &ts, 0.25);
        assert_eq!(top.len(), 1, "circle should trim to exactly one arc");
        match &top[0] {
            EntityType::Arc(a) => {
                assert!((norm(a.start_angle) - PI).abs() < 1e-9);
                assert!(norm(a.end_angle).abs() < 1e-9);
                assert_eq!(a.radius, 10.0);
                assert!(a.common.handle.is_null());
            }
            _ => panic!("expected an Arc"),
        }

        // Click bottom (t = 0.75) → keeps top half (start 0, end π).
        let bottom = trim_circle(&c, &ts, 0.75);
        match &bottom[0] {
            EntityType::Arc(a) => {
                assert!(norm(a.start_angle).abs() < 1e-9);
                assert!((norm(a.end_angle) - PI).abs() < 1e-9);
            }
            _ => panic!("expected an Arc"),
        }
    }

    /// Fewer than two crossings can't cut a closed circle, so it is left as-is.
    #[test]
    fn circle_with_one_or_zero_cuts_is_left_unchanged() {
        let c = circle(5.0);
        assert!(trim_circle(&c, &[], 0.3).is_empty());
        assert!(trim_circle(&c, &[0.4], 0.3).is_empty());
    }

    #[test]
    fn trim_polyline_arc_segment_preserves_bulge() {
        use std::f64::consts::FRAC_PI_8;
        // Arc from (0, 0) to (2, 0) with bulge 1.0 (semicircle sweeping CCW under the chord)
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(10);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 1.0;
        let v1 = LwVertex::from_coords(2.0, 0.0);
        poly.vertices = vec![v0, v1];

        // Vertical cutter line at x = 1.0 crossing the arc at (1.0, -1.0)
        let mut cutter = LineEnt::new();
        cutter.start = Vector3::new(1.0, -2.0, 0.0);
        cutter.end = Vector3::new(1.0, 2.0, 0.0);
        cutter.common.handle = Handle::new(20);

        let all = vec![EntityType::LwPolyline(poly), EntityType::Line(cutter)];
        let geos = build_geos(&all);

        // Click first half near (0.5, -0.8) -> first half removed, second half kept from (1.0, -1.0) to (2.0, 0.0)
        let res = pick_trim_at(&all, &geos, Handle::new(10), 0.5, -0.8).expect("should trim polyline arc");
        assert_eq!(res.len(), 1);
        match &res[0] {
            EntityType::LwPolyline(p) => {
                assert_eq!(p.vertices.len(), 2);
                let p0 = &p.vertices[0];
                let p1 = &p.vertices[1];
                assert!((p0.location.x - 1.0).abs() < 1e-5, "expected x=1.0, got {}", p0.location.x);
                assert!((p0.location.y + 1.0).abs() < 1e-5, "expected y=-1.0, got {}", p0.location.y);
                assert!((p1.location.x - 2.0).abs() < 1e-5, "expected x=2.0, got {}", p1.location.x);
                assert!(p1.location.y.abs() < 1e-5, "expected y=0.0, got {}", p1.location.y);
                // The surviving quarter circle should have bulge = tan(pi / 8)
                let expected_bulge = FRAC_PI_8.tan();
                assert!(
                    (p0.bulge - expected_bulge).abs() < 1e-4,
                    "surviving arc should retain quarter-circle bulge {}, got {}",
                    expected_bulge,
                    p0.bulge
                );
                assert_eq!(p1.bulge, 0.0);
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }

        // Click second half near (1.5, -0.8) -> second half removed, first half kept from (0.0, 0.0) to (1.0, -1.0)
        let res2 = pick_trim_at(&all, &geos, Handle::new(10), 1.5, -0.8).expect("should trim polyline arc");
        assert_eq!(res2.len(), 1);
        match &res2[0] {
            EntityType::LwPolyline(p) => {
                assert_eq!(p.vertices.len(), 2);
                let p0 = &p.vertices[0];
                let p1 = &p.vertices[1];
                assert!(p0.location.x.abs() < 1e-5, "expected x=0.0, got {}", p0.location.x);
                assert!(p0.location.y.abs() < 1e-5, "expected y=0.0, got {}", p0.location.y);
                assert!((p1.location.x - 1.0).abs() < 1e-5, "expected x=1.0, got {}", p1.location.x);
                assert!((p1.location.y + 1.0).abs() < 1e-5, "expected y=-1.0, got {}", p1.location.y);
                let expected_bulge = FRAC_PI_8.tan();
                assert!(
                    (p0.bulge - expected_bulge).abs() < 1e-4,
                    "surviving arc should retain quarter-circle bulge {}, got {}",
                    expected_bulge,
                    p0.bulge
                );
                assert_eq!(p1.bulge, 0.0);
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }
    }

    #[test]
    fn trim_multi_segment_polyline_with_arc() {
        use std::f64::consts::FRAC_PI_8;
        // Segment 0: straight line from (-2, 0) to (0, 0)
        // Segment 1: arc from (0, 0) to (2, 0) with bulge 1.0
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(30);
        let v0 = LwVertex::from_coords(-2.0, 0.0);
        let mut v1 = LwVertex::from_coords(0.0, 0.0);
        v1.bulge = 1.0;
        let v2 = LwVertex::from_coords(2.0, 0.0);
        poly.vertices = vec![v0, v1, v2];

        // Vertical cutter at x = 1.0
        let mut cutter = LineEnt::new();
        cutter.start = Vector3::new(1.0, -2.0, 0.0);
        cutter.end = Vector3::new(1.0, 2.0, 0.0);
        cutter.common.handle = Handle::new(40);

        let all = vec![EntityType::LwPolyline(poly), EntityType::Line(cutter)];
        let geos = build_geos(&all);

        // Click the far end of the arc near (1.5, -0.8) -> removes end, keeps straight seg + first half of arc
        let res = pick_trim_at(&all, &geos, Handle::new(30), 1.5, -0.8).expect("should trim");
        assert_eq!(res.len(), 1);
        match &res[0] {
            EntityType::LwPolyline(p) => {
                assert_eq!(p.vertices.len(), 3);
                // Vertex 0: (-2, 0), straight
                assert!((p.vertices[0].location.x + 2.0).abs() < 1e-5);
                assert!(p.vertices[0].bulge.abs() < 1e-5);
                // Vertex 1: (0, 0), arc with quarter-turn bulge
                assert!(p.vertices[1].location.x.abs() < 1e-5);
                let expected_bulge = FRAC_PI_8.tan();
                assert!((p.vertices[1].bulge - expected_bulge).abs() < 1e-4);
                // Vertex 2: (1, -1), end
                assert!((p.vertices[2].location.x - 1.0).abs() < 1e-5);
                assert!((p.vertices[2].location.y + 1.0).abs() < 1e-5);
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }
    }

    #[test]
    fn trim_negative_bulge_polyline_arc() {
        use std::f64::consts::FRAC_PI_8;
        // Negative bulge means CW arc: from (0, 0) to (2, 0) arches above the chord (y > 0)
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(50);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = -1.0;
        let v1 = LwVertex::from_coords(2.0, 0.0);
        poly.vertices = vec![v0, v1];

        // Vertical cutter at x = 1.0 crossing at (1.0, 1.0)
        let mut cutter = LineEnt::new();
        cutter.start = Vector3::new(1.0, -2.0, 0.0);
        cutter.end = Vector3::new(1.0, 2.0, 0.0);
        cutter.common.handle = Handle::new(60);

        let all = vec![EntityType::LwPolyline(poly), EntityType::Line(cutter)];
        let geos = build_geos(&all);

        // Click first half near (0.5, 0.8) -> removes first half, keeps second half from (1.0, 1.0) to (2.0, 0.0)
        let res = pick_trim_at(&all, &geos, Handle::new(50), 0.5, 0.8).expect("should trim CW arc");
        assert_eq!(res.len(), 1);
        match &res[0] {
            EntityType::LwPolyline(p) => {
                assert_eq!(p.vertices.len(), 2);
                let p0 = &p.vertices[0];
                let p1 = &p.vertices[1];
                assert!((p0.location.x - 1.0).abs() < 1e-5);
                assert!((p0.location.y - 1.0).abs() < 1e-5);
                assert!((p1.location.x - 2.0).abs() < 1e-5);
                assert!(p1.location.y.abs() < 1e-5);
                let expected_bulge = -FRAC_PI_8.tan();
                assert!(
                    (p0.bulge - expected_bulge).abs() < 1e-4,
                    "expected negative bulge {}, got {}",
                    expected_bulge,
                    p0.bulge
                );
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }
    }

    #[test]
    fn trim_closed_polyline_with_arc() {
        use std::f64::consts::FRAC_PI_8;
        // Closed polyline:
        // Vertex 0: (0, 0), bulge 1.0 (arc to (2, 0) below chord, peak at y=-1)
        // Vertex 1: (2, 0), bulge 0.0 (straight to (2, 2))
        // Vertex 2: (2, 2), bulge 0.0 (straight to (0, 2))
        // Vertex 3: (0, 2), bulge 0.0 (straight back to (0, 0))
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(70);
        poly.is_closed = true;
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 1.0;
        let v1 = LwVertex::from_coords(2.0, 0.0);
        let v2 = LwVertex::from_coords(2.0, 2.0);
        let v3 = LwVertex::from_coords(0.0, 2.0);
        poly.vertices = vec![v0, v1, v2, v3];

        // Cutter 1: x = 1.0 cuts the arc at (1.0, -1.0)
        let mut c1 = LineEnt::new();
        c1.start = Vector3::new(1.0, -3.0, 0.0);
        c1.end = Vector3::new(1.0, -0.5, 0.0);
        c1.common.handle = Handle::new(80);

        // Cutter 2: y = 1.0 cuts vertical edges at x=0 and x=2
        let mut c2 = LineEnt::new();
        c2.start = Vector3::new(-1.0, 1.0, 0.0);
        c2.end = Vector3::new(3.0, 1.0, 0.0);
        c2.common.handle = Handle::new(81);

        let all = vec![
            EntityType::LwPolyline(poly),
            EntityType::Line(c1),
            EntityType::Line(c2),
        ];
        let geos = build_geos(&all);

        // Click first half of arc near (0.5, -0.8):
        // Nearest cuts are at (1.0, -1.0) on seg 0 and at (0.0, 1.0) on seg 3.
        // Trim removes that corner/arc portion and leaves an open polyline
        let res = pick_trim_at(&all, &geos, Handle::new(70), 0.5, -0.8).expect("should trim closed polyline");
        assert_eq!(res.len(), 1);
        match &res[0] {
            EntityType::LwPolyline(p) => {
                assert!(!p.is_closed);
                // Starts at (1.0, -1.0) with remaining quarter-circle arc
                let start_v = &p.vertices[0];
                assert!((start_v.location.x - 1.0).abs() < 1e-5);
                assert!((start_v.location.y + 1.0).abs() < 1e-5);
                let expected_bulge = FRAC_PI_8.tan();
                assert!((start_v.bulge - expected_bulge).abs() < 1e-4);
            }
            other => panic!("expected LwPolyline, got {other:?}"),
        }
    }

    /// #1318 repro: a 3D polyline whose first segment is not horizontal has no
    /// plan-view shape, so it samples to nothing. The seam test then compared
    /// two empty ends as equal and sliced the empty sample from index 1.
    #[test]
    fn sampling_skips_segments_with_no_plan_shape() {
        use codec::entities::{Polyline3D, Vertex3DPolyline};

        let mut pl = Polyline3D::new();
        pl.vertices = vec![
            // Vertical: an upright curve plane, dropped by `entity_curve_xy`.
            Vertex3DPolyline::from_xyz(0.0, 0.0, 0.0),
            Vertex3DPolyline::from_xyz(0.0, 0.0, 10.0),
            // Horizontal, so this one does sample.
            Vertex3DPolyline::from_xyz(10.0, 0.0, 10.0),
        ];

        let pts = sample_entity_xy(&EntityType::Polyline3D(pl));
        assert!(
            !pts.is_empty(),
            "the horizontal segment still has to be sampled"
        );
        assert!(
            pts.iter().all(|p| p.iter().all(|c| c.is_finite())),
            "sampled points stay finite: {pts:?}"
        );
    }

    /// The same skip must not swallow a leading segment that does sample, and
    /// must keep dropping the duplicated seam vertex between two of them.
    #[test]
    fn sampling_still_joins_segments_at_their_seam() {
        use codec::entities::{Polyline3D, Vertex3DPolyline};

        let mut pl = Polyline3D::new();
        pl.vertices = vec![
            Vertex3DPolyline::from_xyz(0.0, 0.0, 0.0),
            Vertex3DPolyline::from_xyz(10.0, 0.0, 0.0),
            Vertex3DPolyline::from_xyz(10.0, 10.0, 0.0),
        ];

        let pts = sample_entity_xy(&EntityType::Polyline3D(pl));
        let seam = [10.0, 0.0];
        assert_eq!(
            pts.iter().filter(|p| **p == seam).count(),
            1,
            "the shared vertex appears once, not twice: {pts:?}"
        );
    }

    #[test]
    fn preview_sampling_skips_edge_on_polyline2d_arc_segments() {
        use codec::entities::{Polyline2D, Vertex2D};

        let mut pl = Polyline2D::new();
        let mut start = Vertex2D::new(Vector3::new(0.0, 0.0, 0.0));
        start.bulge = 1.0;
        pl.vertices = vec![start, Vertex2D::new(Vector3::new(2.0, 0.0, 0.0))];
        pl.normal = Vector3::new(1.0, 0.0, 0.0);

        let pts = preview_sample_xy(&EntityType::Polyline2D(pl));
        assert!(
            pts.is_empty(),
            "edge-on arc segments are skipped instead of panicking: {pts:?}"
        );
    }

    #[test]
    fn trim_circle_with_tangent_arcs_touching_at_endpoints() {
        use codec::entities::{Arc as ArcEnt, Circle as CircleEnt};
        let mut c = CircleEnt::new();
        c.common.handle = Handle::new(1);
        c.center = Vector3::new(0.0, 0.0, 0.0);
        c.radius = 10.0;

        // Arc 1: center (20, 0), r = 10, from PI/2 to PI (endpoint at (10, 0))
        let mut a1 = ArcEnt::new();
        a1.common.handle = Handle::new(2);
        a1.center = Vector3::new(20.0, 0.0, 0.0);
        a1.radius = 10.0;
        a1.start_angle = std::f64::consts::FRAC_PI_2;
        a1.end_angle = std::f64::consts::PI;

        // Arc 2: center (-20, 0), r = 10, from 0 to PI/2 (endpoint at (-10, 0))
        let mut a2 = ArcEnt::new();
        a2.common.handle = Handle::new(3);
        a2.center = Vector3::new(-20.0, 0.0, 0.0);
        a2.radius = 10.0;
        a2.start_angle = 0.0;
        a2.end_angle = std::f64::consts::FRAC_PI_2;

        let all = vec![
            EntityType::Circle(c),
            EntityType::Arc(a1),
            EntityType::Arc(a2),
        ];
        let geos = build_geos(&all);

        // Click on top of the circle at (0, 10)
        let survivors = pick_trim_at(&all, &geos, Handle::new(1), 0.0, 10.0);
        assert!(survivors.is_some(), "trimming circle between two tangent arc endpoints must succeed");
        let pieces = survivors.unwrap();
        assert_eq!(pieces.len(), 1, "expected 1 surviving arc piece");
        if let EntityType::Arc(arc) = &pieces[0] {
            assert!((arc.radius - 10.0).abs() < 1e-6);
            let span = {
                let s = (arc.end_angle - arc.start_angle).rem_euclid(TAU);
                if s == 0.0 { TAU } else { s }
            };
            let mid_ang = arc.start_angle + span * 0.5;
            let mid_y = mid_ang.sin();
            assert!(mid_y < 0.0, "bottom half should survive when clicking top half");
        } else {
            panic!("expected Arc survivor");
        }
    }

    #[test]
    fn test_trim_circle_between_two_tangent_lines() {
        use codec::entities::{Circle as CircleEnt, Line as LineEnt};
        let mut c = CircleEnt::new();
        c.common.handle = Handle::new(1);
        c.center = Vector3::new(0.0, 0.0, 0.0);
        c.radius = 10.0;

        // Line 1: tangent at top (0, 10), from (-20, 10) to (20, 10)
        let mut l1 = LineEnt::new();
        l1.common.handle = Handle::new(2);
        l1.start = Vector3::new(-20.0, 10.0, 0.0);
        l1.end = Vector3::new(20.0, 10.0, 0.0);

        // Line 2: tangent at bottom (0, -10), from (-20, -10) to (20, -10)
        let mut l2 = LineEnt::new();
        l2.common.handle = Handle::new(3);
        l2.start = Vector3::new(-20.0, -10.0, 0.0);
        l2.end = Vector3::new(20.0, -10.0, 0.0);

        let all = vec![
            EntityType::Circle(c),
            EntityType::Line(l1),
            EntityType::Line(l2),
        ];
        let geos = build_geos(&all);

        // Trim circle by clicking right side at (10, 0)
        let survivors = pick_trim_at(&all, &geos, Handle::new(1), 10.0, 0.0);
        assert!(survivors.is_some(), "trimming circle between two tangent lines must succeed");
        let pieces = survivors.unwrap();
        assert_eq!(pieces.len(), 1, "expected 1 surviving arc piece");
        let EntityType::Arc(arc) = &pieces[0] else { panic!("expected Arc") };

        let arc_start = glam::DVec3::new(
            arc.radius * arc.start_angle.cos(),
            arc.radius * arc.start_angle.sin(),
            0.0,
        );
        let arc_end = glam::DVec3::new(
            arc.radius * arc.end_angle.cos(),
            arc.radius * arc.end_angle.sin(),
            0.0,
        );

        println!("arc start: {:?}, end: {:?}", arc_start, arc_end);

        // Now trim line 1 by clicking at (10, 10)
        let l1_survivors = pick_trim_at(&all, &geos, Handle::new(2), 10.0, 10.0);
        assert!(l1_survivors.is_some(), "trimming line 1 must succeed");
        let l1_pieces = l1_survivors.unwrap();
        assert_eq!(l1_pieces.len(), 1);
        let EntityType::Line(trimmed_l1) = &l1_pieces[0] else { panic!("expected Line") };
        println!("trimmed line 1 start: {:?}, end: {:?}", trimmed_l1.start, trimmed_l1.end);

        // Check distance between trimmed line 1 end and arc start
        let line_end = glam::DVec3::new(trimmed_l1.end.x, trimmed_l1.end.y, trimmed_l1.end.z);
        let diff = (line_end - arc_start).length();
        println!("Distance between line endpoint and arc endpoint: {:e}", diff);

        // Now test an angled / non-axis-aligned case from external point
        let c_center = glam::DVec3::new(123.45, 67.89, 0.0);
        let c_radius = 25.0;
        let p_ext1 = glam::DVec3::new(200.0, 150.0, 0.0);
        let p_ext2 = glam::DVec3::new(50.0, -20.0, 0.0);

        let get_tangents = |p: glam::DVec3| {
            let k_curve = kernel::geom2d::Curve::Circle(kernel::geom2d::Circle {
                centre: [c_center.x, c_center.y],
                radius: c_radius,
            });
            let pts = kernel::geom2d::tangent_from(&k_curve, [p.x, p.y]);
            (glam::DVec3::new(pts[0].point[0], pts[0].point[1], 0.0), glam::DVec3::new(pts[1].point[0], pts[1].point[1], 0.0))
        };
        let t1 = get_tangents(p_ext1).0;
        let t2 = get_tangents(p_ext2).1;

        let mut c_rot = CircleEnt::new();
        c_rot.common.handle = Handle::new(10);
        c_rot.center = Vector3::new(c_center.x, c_center.y, c_center.z);
        c_rot.radius = c_radius;

        // Line 1 from p_ext1 extending PAST t1 to make it a boundary line crossing tangent
        let dir1 = (t1 - p_ext1).normalize();
        let mut l_rot1 = LineEnt::new();
        l_rot1.common.handle = Handle::new(11);
        l_rot1.start = Vector3::new(p_ext1.x, p_ext1.y, 0.0);
        l_rot1.end = Vector3::new((t1 + dir1 * 20.0).x, (t1 + dir1 * 20.0).y, 0.0);

        let dir2 = (t2 - p_ext2).normalize();
        let mut l_rot2 = LineEnt::new();
        l_rot2.common.handle = Handle::new(12);
        l_rot2.start = Vector3::new(p_ext2.x, p_ext2.y, 0.0);
        l_rot2.end = Vector3::new((t2 + dir2 * 20.0).x, (t2 + dir2 * 20.0).y, 0.0);

        let all_rot = vec![
            EntityType::Circle(c_rot.clone()),
            EntityType::Line(l_rot1.clone()),
            EntityType::Line(l_rot2.clone()),
        ];
        let geos_rot = build_geos(&all_rot);

        // Click circle between them
        let mid_click = c_center + (t1 + t2 - 2.0 * c_center).normalize() * c_radius;
        let rot_survivors = pick_trim_at(&all_rot, &geos_rot, Handle::new(10), mid_click.x, mid_click.y);
        assert!(rot_survivors.is_some(), "trimming circle between angled tangent lines must succeed");
        let pieces = rot_survivors.unwrap();
        assert_eq!(pieces.len(), 1, "expected 1 surviving arc piece");
        let EntityType::Arc(a) = &pieces[0] else { panic!("expected Arc") };
        let a_start = c_center + glam::DVec3::new(a.radius * a.start_angle.cos(), a.radius * a.start_angle.sin(), 0.0);
        let a_end = c_center + glam::DVec3::new(a.radius * a.end_angle.cos(), a.radius * a.end_angle.sin(), 0.0);
        let err_t1 = (a_start - t1).length().min((a_end - t1).length());
        let err_t2 = (a_start - t2).length().min((a_end - t2).length());
        assert!(err_t1 < 1e-9, "cut point must land within grip tolerance of t1: got {err_t1:e}");
        assert!(err_t2 < 1e-9, "cut point must land within grip tolerance of t2: got {err_t2:e}");
    }

    #[test]
    fn trim_ellipse_with_tangent_arcs_touching_at_endpoints() {
        use codec::entities::{Arc as ArcEnt, Ellipse as EllipseEnt};
        let mut e = EllipseEnt::new();
        e.common.handle = Handle::new(10);
        e.center = Vector3::new(0.0, 0.0, 0.0);
        e.major_axis = Vector3::new(20.0, 0.0, 0.0);
        e.minor_axis_ratio = 0.5; // b = 10
        e.start_parameter = 0.0;
        e.end_parameter = std::f64::consts::TAU;

        // Arc 1 touches right vertex at (20, 0): center (30, 0), r = 10, from PI/2 to PI
        let mut a1 = ArcEnt::new();
        a1.common.handle = Handle::new(11);
        a1.center = Vector3::new(30.0, 0.0, 0.0);
        a1.radius = 10.0;
        a1.start_angle = std::f64::consts::FRAC_PI_2;
        a1.end_angle = std::f64::consts::PI;

        // Arc 2 touches left vertex at (-20, 0): center (-30, 0), r = 10, from 0 to PI/2
        let mut a2 = ArcEnt::new();
        a2.common.handle = Handle::new(12);
        a2.center = Vector3::new(-30.0, 0.0, 0.0);
        a2.radius = 10.0;
        a2.start_angle = 0.0;
        a2.end_angle = std::f64::consts::FRAC_PI_2;

        let all = vec![
            EntityType::Ellipse(e),
            EntityType::Arc(a1),
            EntityType::Arc(a2),
        ];
        let geos = build_geos(&all);

        // Click top of ellipse at (0, 10)
        let survivors = pick_trim_at(&all, &geos, Handle::new(10), 0.0, 10.0);
        assert!(survivors.is_some(), "trimming ellipse between two tangent arc endpoints must succeed");
        let pieces = survivors.unwrap();
        assert_eq!(pieces.len(), 1, "expected 1 surviving ellipse piece");
        if let EntityType::Ellipse(ell) = &pieces[0] {
            assert!((ell.major_axis.x - 20.0).abs() < 1e-6);
        } else {
            panic!("expected Ellipse survivor");
        }
    }

    #[test]
    fn trim_ellipse_selection_tracking_near_breakpoint() {
        use codec::entities::{Ellipse as EllipseEnt, Line as LineEnt};
        use std::f64::consts::TAU;

        let mut e = EllipseEnt::new();
        e.common.handle = Handle::new(10);
        e.center = Vector3::new(0.0, 0.0, 0.0);
        e.major_axis = Vector3::new(20.0, 0.0, 0.0);
        e.minor_axis_ratio = 0.5; // a = 20, b = 10
        e.start_parameter = 0.0;
        e.end_parameter = TAU;

        // Cutting line 1 crossing at t = PI/4 (45 degrees parametric):
        // At t = PI/4: x = 20 * cos(PI/4) = 14.142, y = 10 * sin(PI/4) = 7.071
        // (Polar angle is atan2(7.071, 14.142) = 26.56 degrees!)
        let mut l1 = LineEnt::new();
        l1.common.handle = Handle::new(11);
        l1.start = Vector3::new(0.0, 0.0, 0.0);
        l1.end = Vector3::new(30.0, 15.0, 0.0); // passes through (14.142, 7.071)

        // Cutting line 2 crossing at t = 3*PI/4:
        let mut l2 = LineEnt::new();
        l2.common.handle = Handle::new(12);
        l2.start = Vector3::new(0.0, 0.0, 0.0);
        l2.end = Vector3::new(-30.0, 15.0, 0.0);

        let all = vec![EntityType::Ellipse(e), EntityType::Line(l1), EntityType::Line(l2)];
        let geos = build_geos(&all);

        // Click 1: Click at t = 40 deg parametric (x = 20*cos(40°), y = 10*sin(40°))
        // Polar angle is atan(0.5 * tan(40°)) ≈ 22.7°.
        // This is before PI/4. Surviving piece should run between the cuts.
        let t_before = 40.0_f64.to_radians();
        let px_before = 20.0 * t_before.cos();
        let py_before = 10.0 * t_before.sin();
        let res_before = pick_trim_at(&all, &geos, Handle::new(10), px_before, py_before);
        assert!(res_before.is_some(), "trimming at 40 deg must succeed");
        let pieces_before = res_before.unwrap();
        assert_eq!(pieces_before.len(), 1);

        // Click 2: Click at t = 50 deg parametric (x = 20*cos(50°), y = 10*sin(50°))
        // Polar angle is atan(0.5 * tan(50°)) ≈ 30.77°.
        // Visually and parametrically, 50° is in the top segment (between PI/4 and 3*PI/4).
        // Without the fix, 30.77° polar angle would be < 45° parametric, selecting the WRONG segment!
        let t_after = 50.0_f64.to_radians();
        let px_after = 20.0 * t_after.cos();
        let py_after = 10.0 * t_after.sin();
        let res_after = pick_trim_at(&all, &geos, Handle::new(10), px_after, py_after);
        assert!(res_after.is_some(), "trimming at 50 deg must succeed");
        let pieces_after = res_after.unwrap();
        assert_eq!(pieces_after.len(), 1);

        // Click 3 & 4: Click slightly INSIDE and OUTSIDE the ellipse near 50 deg.
        // Even when displaced by 3 units (pick-box offset when zoomed out),
        // orthogonal projection must still correctly identify the top segment!
        let nx = 10.0 * t_after.cos();
        let ny = 20.0 * t_after.sin();
        let nlen = nx.hypot(ny);
        let (unx, uny) = (nx / nlen, ny / nlen);

        // Displaced outside:
        let res_out = pick_trim_at(&all, &geos, Handle::new(10), px_after + 3.0 * unx, py_after + 3.0 * uny);
        assert!(res_out.is_some(), "trimming at displaced outside point must succeed");

        // Displaced inside:
        let res_in = pick_trim_at(&all, &geos, Handle::new(10), px_after - 3.0 * unx, py_after - 3.0 * uny);
        assert!(res_in.is_some(), "trimming at displaced inside point must succeed");

        if let (EntityType::Ellipse(surv_after), EntityType::Ellipse(surv_out), EntityType::Ellipse(surv_in)) =
            (&pieces_after[0], &res_out.unwrap()[0], &res_in.unwrap()[0])
        {
            assert!(
                (surv_out.start_parameter - surv_after.start_parameter).abs() < 1e-4,
                "displaced outside point should select the same segment as point on curve"
            );
            assert!(
                (surv_in.start_parameter - surv_after.start_parameter).abs() < 1e-4,
                "displaced inside point should select the same segment as point on curve"
            );
        }
    }

    #[test]
    fn trim_arc_selection_tracking_near_start_endpoint() {
        use codec::entities::{Arc as ArcEnt, Line as LineEnt};
        // Arc from 0.5 to 2.0 rad (~28.6° to 114.6°), radius 10.0
        let mut a = ArcEnt::new();
        a.common.handle = Handle::new(20);
        a.center = Vector3::new(0.0, 0.0, 0.0);
        a.radius = 10.0;
        a.start_angle = 0.5;
        a.end_angle = 2.0;

        // Boundary line crossing arc at midpoint ~ 1.25 rad
        let mid = 1.25_f64;
        let mut l = LineEnt::new();
        l.common.handle = Handle::new(21);
        l.start = Vector3::new(0.0, 0.0, 0.0);
        l.end = Vector3::new(20.0 * mid.cos(), 20.0 * mid.sin(), 0.0);

        let all = vec![EntityType::Arc(a), EntityType::Line(l)];
        let geos = build_geos(&all);

        // Hover slightly CW of start endpoint (e.g. angle = 0.49 rad, outside the arc by ~0.5 degree)
        let click_ang = 0.49_f64;
        let px = 10.0 * click_ang.cos();
        let py = 10.0 * click_ang.sin();
        let res = pick_trim_at(&all, &geos, Handle::new(20), px, py);
        assert!(res.is_some(), "trim near start endpoint must succeed");
        let pieces = res.unwrap();
        assert_eq!(pieces.len(), 1, "expected 1 surviving arc piece");
        if let EntityType::Arc(surv) = &pieces[0] {
            // It must remove the start-half [0.5, 1.25] and keep the end-half [1.25, 2.0].
            // If the bug were present, it would snap to 1.0 (end-half removed, start-half kept).
            assert!(
                (surv.end_angle - 2.0).abs() < 0.05,
                "survivor should be the end-half [1.25, 2.0], got start={} end={}",
                surv.start_angle,
                surv.end_angle
            );
        } else {
            panic!("expected Arc survivor");
        }
    }

    #[test]
    fn test_tangent_circles_or_arcs_trim() {
        use codec::entities::{Arc as ArcEnt, Circle as CircleEnt};
        let mut c1 = CircleEnt::new();
        c1.common.handle = Handle::new(1);
        c1.center = Vector3::new(0.0, 0.0, 0.0);
        c1.radius = 10.0;

        let mut c2 = CircleEnt::new();
        c2.common.handle = Handle::new(2);
        c2.center = Vector3::new(20.0, 0.0, 0.0);
        c2.radius = 10.0;

        let all = vec![EntityType::Circle(c1.clone()), EntityType::Circle(c2.clone())];
        let geos = build_geos(&all);
        let curve1 = entity_curve_xy(&EntityType::Circle(c1.clone())).unwrap();
        let ts = cut_params(&curve1, Handle::new(1), &geos);
        assert_eq!(ts, vec![0.0], "circle1 tangent to circle2 must have cut at t=0");

        // Arc1 touching circle2 tangently
        let mut a1 = ArcEnt::new();
        a1.common.handle = Handle::new(3);
        a1.center = Vector3::new(0.0, 0.0, 0.0);
        a1.radius = 10.0;
        a1.start_angle = -1.0;
        a1.end_angle = 1.0;

        let all_arc = vec![EntityType::Arc(a1.clone()), EntityType::Circle(c2.clone())];
        let geos_arc = build_geos(&all_arc);
        let curve_arc = entity_curve_xy(&EntityType::Arc(a1.clone())).unwrap();
        let ts_arc = cut_params(&curve_arc, Handle::new(3), &geos_arc);
        assert_eq!(ts_arc, vec![0.5], "arc1 tangent to circle2 at midpoint must have cut at t=0.5");

        let trim_res = pick_trim_at(&all_arc, &geos_arc, Handle::new(3), 10.0, 5.0);
        assert!(trim_res.is_some(), "trimming arc1 at tangent circle2 must succeed");
        let pieces = trim_res.unwrap();
        assert_eq!(pieces.len(), 1, "trimming half of arc should leave 1 survivor piece");

        // 1. External tangency: Test across multiple angles and slight epsilons
        for angle in [0.0f64, 0.5, 1.0, 1.57, 2.5, 3.14, 4.0, 5.0] {
            for eps in [-1e-8, 0.0, 1e-8] {
                let dist = 20.0 + eps;
                let dx = dist * angle.cos();
                let dy = dist * angle.sin();
                let mut c_off = CircleEnt::new();
                c_off.common.handle = Handle::new(4);
                c_off.center = Vector3::new(dx, dy, 0.0);
                c_off.radius = 10.0;
                let all_off = vec![EntityType::Circle(c1.clone()), EntityType::Circle(c_off)];
                let geos_off = build_geos(&all_off);
                let ts_off = cut_params(&curve1, Handle::new(1), &geos_off);
                let expected_t = (angle / TAU).rem_euclid(1.0);
                if eps < 0.0 {
                    // Overlapping by 1e-8 the circles really cross twice, at a
                    // half-chord of sqrt(2·10·5e-9) ≈ 3.2e-4 either side of the
                    // centre line. That is far beyond the tolerance, so two cuts.
                    let a = dist / 2.0;
                    let offset = (100.0 - a * a).sqrt().atan2(a) / TAU;
                    assert_eq!(ts_off.len(), 2, "two real crossings at angle {angle}, eps {eps}: {ts_off:?}");
                    for t in ts_off {
                        let diff = (t - expected_t).abs();
                        let cyclic_diff = diff.min(1.0 - diff);
                        assert!(
                            (cyclic_diff - offset).abs() < 1e-9,
                            "crossing at {t} must sit {offset} either side of {expected_t}"
                        );
                    }
                    continue;
                }
                assert_eq!(ts_off.len(), 1, "must find exactly 1 tangency cut at angle {angle}, eps {eps}");
                let actual_t = ts_off[0];
                let diff = (actual_t - expected_t).abs();
                let cyclic_diff = diff.min(1.0 - diff);
                assert!(cyclic_diff < 1e-5, "tangency t must match angle: got {actual_t}, expected {expected_t}");
            }
        }

        // 2. Internal tangency: c1 (r=10) and c_inner (r=4) at (6, 0)
        let mut c_inner = CircleEnt::new();
        c_inner.common.handle = Handle::new(5);
        c_inner.center = Vector3::new(6.0, 0.0, 0.0);
        c_inner.radius = 4.0;
        let all_int = vec![EntityType::Circle(c1.clone()), EntityType::Circle(c_inner.clone())];
        let geos_int = build_geos(&all_int);
        let ts_int = cut_params(&curve1, Handle::new(1), &geos_int);
        assert_eq!(ts_int, vec![0.0], "internal tangency on c1 must have cut at t=0");

        // And from c_inner's perspective (r=4 inside r=10):
        let curve_inner = entity_curve_xy(&EntityType::Circle(c_inner.clone())).unwrap();
        let ts_inner = cut_params(&curve_inner, Handle::new(5), &geos_int);
        assert_eq!(ts_inner, vec![0.0], "internal tangency on c_inner must have cut at t=0");

        // 3. Two arcs touching tangently at (10, 0)
        // a_left: center (0, 0), radius 10, start=0, end=PI (passes through (10,0) at start t=0)
        let mut a_left = ArcEnt::new();
        a_left.common.handle = Handle::new(6);
        a_left.center = Vector3::new(0.0, 0.0, 0.0);
        a_left.radius = 10.0;
        a_left.start_angle = 0.0;
        a_left.end_angle = std::f64::consts::PI;

        // a_right: center (20, 0), radius 10, start=PI/2, end=3*PI/2 (passes through (10,0) at angle PI, midpoint t=0.5)
        let mut a_right = ArcEnt::new();
        a_right.common.handle = Handle::new(7);
        a_right.center = Vector3::new(20.0, 0.0, 0.0);
        a_right.radius = 10.0;
        a_right.start_angle = std::f64::consts::FRAC_PI_2;
        a_right.end_angle = 3.0 * std::f64::consts::FRAC_PI_2;

        let all_arcs = vec![EntityType::Arc(a_left.clone()), EntityType::Arc(a_right.clone())];
        let geos_arcs = build_geos(&all_arcs);
        let curve_right = entity_curve_xy(&EntityType::Arc(a_right.clone())).unwrap();
        let ts_right = cut_params(&curve_right, Handle::new(7), &geos_arcs);
        assert_eq!(ts_right, vec![0.5], "a_right must be cut at midpoint t=0.5 by tangent a_left");

        let trim_right = pick_trim_at(&all_arcs, &geos_arcs, Handle::new(7), 15.0, 8.0);
        assert!(trim_right.is_some(), "trimming a_right at tangent a_left must succeed");

        // 4. Circle trimmed by 2 tangent circles
        // c1 at (0, 0) r=10. c_right at (20, 0) r=10. c_left at (-20, 0) r=10.
        let mut c_left = CircleEnt::new();
        c_left.common.handle = Handle::new(8);
        c_left.center = Vector3::new(-20.0, 0.0, 0.0);
        c_left.radius = 10.0;
        let all_3c = vec![EntityType::Circle(c1.clone()), EntityType::Circle(c2.clone()), EntityType::Circle(c_left.clone())];
        let geos_3c = build_geos(&all_3c);
        let ts_3c = cut_params(&curve1, Handle::new(1), &geos_3c);
        assert_eq!(ts_3c.len(), 2, "c1 touched by 2 tangent circles must have 2 cut points");
        assert_eq!(ts_3c, vec![0.0, 0.5]);

        let trim_3c = pick_trim_at(&all_3c, &geos_3c, Handle::new(1), 0.0, 10.0);
        assert!(trim_3c.is_some(), "c1 with 2 tangent circles must be trimmable");
        if let Some(surv) = trim_3c {
            assert_eq!(surv.len(), 1, "trimming c1 should leave 1 arc survivor");
        }

        // 5. Extending an arc to meet a tangent circle
        // a_short: center (0, 0), radius 10, start=0.5, end=1.5 (span ~ 1.0 rad)
        // Tangent circle c2 is at (20, 0), tangent point is at (10, 0) which is angle 0.
        // Clicking near start extends start CW towards 0.0.
        let mut a_short = ArcEnt::new();
        a_short.common.handle = Handle::new(9);
        a_short.center = Vector3::new(0.0, 0.0, 0.0);
        a_short.radius = 10.0;
        a_short.start_angle = 0.5;
        a_short.end_angle = 1.5;
        let all_ext = vec![EntityType::Arc(a_short.clone()), EntityType::Circle(c2.clone())];
        let geos_ext = build_geos(&all_ext);
        let ext_res = pick_extend_at(&all_ext, &geos_ext, Handle::new(9), 10.0 * 0.6_f64.cos(), 10.0 * 0.6_f64.sin());
        assert!(ext_res.is_some(), "extending arc towards tangent circle must succeed");
        if let Some(EntityType::Arc(ext_arc)) = ext_res {
            let start_norm = norm(ext_arc.start_angle);
            assert!(start_norm < 1e-5 || (TAU - start_norm) < 1e-5, "extended arc start must reach 0.0 (tangent point)");
        }
    }

    #[test]
    fn test_skinny_ellipse_crossing_arc() {
        use codec::entities::{Arc as ArcEnt, Ellipse as EllipseEnt};
        let mut e = EllipseEnt::new();
        e.common.handle = Handle::new(100);
        e.center = Vector3::new(0.0, 0.0, 0.0);
        e.major_axis = Vector3::new(100.0, 0.0, 0.0);
        e.minor_axis_ratio = 0.05; // b = 5, very skinny!
        e.start_parameter = 0.0;
        e.end_parameter = std::f64::consts::TAU;

        // Test arcs that physically cross the ellipse near its ends (x = 80, 90, 95, 98, 99)
        for &r in &[80.0, 90.0, 95.0, 98.0, 99.0] {
            let mut a = ArcEnt::new();
            a.common.handle = Handle::new(101);
            a.center = Vector3::new(0.0, 0.0, 0.0);
            a.radius = r;
            a.start_angle = -0.3;
            a.end_angle = 0.3;

            let all = vec![EntityType::Ellipse(e.clone()), EntityType::Arc(a)];
            let geos = build_geos(&all);

            // Trim the ellipse tip beyond the arc (near x = 99.5, y = 0)
            let ell_res = pick_trim_at(&all, &geos, Handle::new(100), 99.9, 0.0);
            // Trim the arc near y = 0 (x = r, y = 0)
            let arc_res = pick_trim_at(&all, &geos, Handle::new(101), r, 0.0);
            assert!(ell_res.is_some(), "ellipse trim should succeed for crossing arc at r={r}");
            assert!(arc_res.is_some(), "arc trim should succeed for crossing arc at r={r}");
        }

        // Test off-axis arc crossing near the tip (center at (96, 20), radius 20, passing near (96, 0))
        {
            let mut a = ArcEnt::new();
            a.common.handle = Handle::new(102);
            a.center = Vector3::new(96.0, 20.0, 0.0);
            a.radius = 20.0;
            // Angle around -PI/2 (bottom point is (96, 0))
            a.start_angle = -std::f64::consts::FRAC_PI_2 - 0.4;
            a.end_angle = -std::f64::consts::FRAC_PI_2 + 0.4;

            let all = vec![EntityType::Ellipse(e.clone()), EntityType::Arc(a)];
            let geos = build_geos(&all);

            // This arc meets the closed ellipse once. One contact cannot cut a
            // closed loop, so the ellipse is refused and kept (M1-001); the old
            // assertion accepted the empty replacement that erased it.
            let ell_res = pick_trim_at(&all, &geos, Handle::new(100), 99.0, 0.0);
            let arc_res = pick_trim_at(&all, &geos, Handle::new(102), 96.0, 0.0);
            assert!(ell_res.is_none(), "one contact must not trim a closed ellipse");
            assert!(arc_res.is_some(), "arc trim should succeed with off-axis crossing arc");
        }
    }
}

// ══════════════════════════════════════════════════════════════════════════
// ExtrimCommand — EXTRIM (Express-Tools cookie-cutter trim). #253
//
// Pick one boundary, then a side: every object crossing the boundary is trimmed
// on the picked side, and objects lying wholly on that side are erased. The side
// test is a parity count — a segment from a candidate point to the pick point
// that crosses the boundary an even number of times lands on the pick side.
// ══════════════════════════════════════════════════════════════════════════

/// Extend `Geo::Line` boundary edges so a line boundary cuts across the whole
/// drawing (EXTRIM treats a line boundary as infinite).
fn extend_line_geos(geos: &mut [Geo]) {
    for g in geos.iter_mut() {
        if let Geo::Line { handle, p1, p2 } = g {
            let (dx, dy) = (p2[0] - p1[0], p2[1] - p1[1]);
            if dx.hypot(dy) > 1e-9 {
                // Same as `imply_edge_geos`: the boundary reaches as far as its
                // line does, so say so rather than picking a length.
                *g = Geo::InfLine {
                    handle: *handle,
                    bx: p1[0],
                    by: p1[1],
                    dx,
                    dy,
                };
            }
        }
    }
}

/// Kept parametric intervals — those whose midpoint is NOT on the pick side.
fn extrim_keep(
    ts: &[f64],
    point_at: &dyn Fn(f64) -> [f64; 2],
    on_pick_side: &dyn Fn([f64; 2]) -> bool,
) -> Vec<(f64, f64)> {
    let mut bounds = vec![0.0f64];
    bounds.extend_from_slice(ts);
    bounds.push(1.0);
    bounds.dedup_by(|a, b| (*a - *b).abs() < 1e-6);
    bounds
        .windows(2)
        .filter_map(|w| {
            if w[1] - w[0] <= 1e-6 {
                return None;
            }
            let mid = point_at((w[0] + w[1]) * 0.5);
            if on_pick_side(mid) {
                None
            } else {
                Some((w[0], w[1]))
            }
        })
        .collect()
}

fn extrim_line(orig: &LineEnt, ts: &[f64], side: &dyn Fn([f64; 2]) -> bool) -> Vec<EntityType> {
    let p1 = [orig.start.x, orig.start.y];
    let p2 = [orig.end.x, orig.end.y];
    let pa = |t: f64| lerp2(p1, p2, t);
    extrim_keep(ts, &pa, side)
        .into_iter()
        .filter_map(|(ta, tb)| {
            let a = lerp2(p1, p2, ta);
            let b = lerp2(p1, p2, tb);
            if (b[0] - a[0]).hypot(b[1] - a[1]) < 1e-6 {
                return None;
            }
            let mut l = orig.clone();
            l.common.handle = Handle::NULL;
            l.start = Vector3::new(a[0], a[1], line_z_at(orig, ta));
            l.end = Vector3::new(b[0], b[1], line_z_at(orig, tb));
            Some(EntityType::Line(l))
        })
        .collect()
}

fn extrim_arc(orig: &ArcEnt, ts: &[f64], side: &dyn Fn([f64; 2]) -> bool) -> Vec<EntityType> {
    let a0 = orig.start_angle;
    let a1 = orig.end_angle;
    let span = {
        let s = norm(a1) - norm(a0);
        if s <= 0.0 {
            s + TAU
        } else {
            s
        }
    };
    // Stored in one turn, as AutoCAD keeps arc angles.
    let angle_at = |t: f64| norm(norm(a0) + span * t);
    let (cx, cy, r) = (orig.center.x, orig.center.y, orig.radius);
    let pt = |t: f64| {
        let a = angle_at(t);
        [cx + r * a.cos(), cy + r * a.sin()]
    };
    extrim_keep(ts, &pt, side)
        .into_iter()
        .filter_map(|(ta, tb)| {
            if (tb - ta).abs() < 1e-6 {
                return None;
            }
            let mut a = orig.clone();
            a.common.handle = Handle::NULL;
            a.start_angle = angle_at(ta);
            a.end_angle = angle_at(tb);
            Some(EntityType::Arc(a))
        })
        .collect()
}

fn extrim_circle(orig: &CircleEnt, ts: &[f64], side: &dyn Fn([f64; 2]) -> bool) -> Vec<EntityType> {
    if ts.len() < 2 {
        return vec![];
    }
    let (cx, cy, r) = (orig.center.x, orig.center.y, orig.radius);
    let mut s = ts.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
    let n = s.len();
    let mut out = Vec::new();
    for i in 0..n {
        let ta = s[i];
        let tb = if i + 1 < n { s[i + 1] } else { s[0] + 1.0 };
        let mt = ((ta + tb) * 0.5).rem_euclid(1.0) * TAU;
        let mid = [cx + r * mt.cos(), cy + r * mt.sin()];
        if side(mid) {
            continue; // removed side
        }
        let mut arc = ArcEnt::new();
        arc.common = orig.common.clone();
        arc.common.handle = Handle::NULL;
        arc.center = orig.center;
        arc.radius = orig.radius;
        arc.thickness = orig.thickness;
        arc.normal = orig.normal;
        arc.start_angle = ta.rem_euclid(1.0) * TAU;
        arc.end_angle = tb.rem_euclid(1.0) * TAU;
        out.push(EntityType::Arc(arc));
    }
    out
}

/// Sample any entity to a dense XY polyline for the sampled trim path.
/// Plan-view sampling of any entity, at the density the editing previews
/// have always used.
///
/// One tessellation rather than a case per type. The per-type version this
/// replaced had drifted from the drawing's own: it sampled an arc at 16
/// segments per radian against the renderer's 20, sampled a spline at a
/// fixed 96 points however long it was, and read an arc's centre as world
/// coordinates when the entity stores it in its OCS.
///
/// Unbounded curves come back empty — a ray has no finite point list, and
/// how far to run it is the caller's decision. [`fence_sample_xy`] makes it.
fn sample_entity_xy(e: &EntityType) -> Vec<[f64; 2]> {
    // A polyline is sampled through its exploded segments so that a caller
    // walking the result sees the same seams the rest of TRIM does.
    if matches!(
        e,
        EntityType::LwPolyline(_)
            | EntityType::Polyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Polyline3D(_)
    ) {
        let mut pts: Vec<[f64; 2]> = Vec::new();
        for seg in crate::modules::draw::modify::explode::explode_polyline_segments(e) {
            let sp = sample_entity_xy(&seg);
            // A segment with no plan-view shape samples to nothing — an
            // edge-on plane has no XY curve, so `entity_curve_xy` declines it.
            // Skipping it here also keeps the seam test below from comparing
            // two `None`s and then slicing an empty sample (#1318).
            if sp.is_empty() {
                continue;
            }
            if pts.last() == sp.first() {
                pts.extend_from_slice(&sp[1..]);
            } else {
                pts.extend(sp);
            }
        }
        return pts;
    }
    let Some(curve) = plan_curve(e) else {
        return vec![];
    };
    if curve.extent() != KernelExtent::Bounded {
        return vec![];
    }
    curve.tessellate(SAMPLE_SEGMENTS_PER_RADIAN)
}

/// Dense XY sampling of any entity for the removal preview (lines are
/// subdivided and circles closed so the preview cut follows the boundary).
fn preview_sample_xy(e: &EntityType) -> Vec<[f64; 2]> {
    match e {
        EntityType::Line(l) => {
            let p1 = [l.start.x, l.start.y];
            let p2 = [l.end.x, l.end.y];
            (0..=24).map(|i| lerp2(p1, p2, i as f64 / 24.0)).collect()
        }
        EntityType::Circle(c) => {
            let steps = 64usize;
            (0..=steps)
                .map(|i| {
                    let a = TAU * (i as f64 / steps as f64);
                    [c.center.x + c.radius * a.cos(), c.center.y + c.radius * a.sin()]
                })
                .collect()
        }
        // Polylines sample only their vertices — subdivide the straight
        // segments so the preview cut follows the boundary instead of
        // jumping at the nearest vertex (#340).
        EntityType::LwPolyline(_)
        | EntityType::Polyline(_)
        | EntityType::Polyline2D(_)
        | EntityType::Polyline3D(_) => {
            let mut pts: Vec<[f64; 2]> = Vec::new();
            for seg in crate::modules::draw::modify::explode::explode_polyline_segments(e) {
                let sp: Vec<[f64; 2]> = match &seg {
                    EntityType::Line(l) => {
                        let p1 = [l.start.x, l.start.y];
                        let p2 = [l.end.x, l.end.y];
                        (0..=24).map(|i| lerp2(p1, p2, i as f64 / 24.0)).collect()
                    }
                    _ => sample_entity_xy(&seg),
                };
                if sp.is_empty() {
                    continue;
                }
                if pts.last() == sp.first() {
                    pts.extend_from_slice(&sp[1..]);
                } else {
                    pts.extend(sp);
                }
            }
            pts
        }
        _ => sample_entity_xy(e),
    }
}

/// Append the sub-runs of `pts` for which `take` holds to `out` as one wire's
/// point list, separated from earlier content by a NaN pen-up.
/// The runs of samples whose `flags` equal `want`, as separated polylines.
/// Flags are computed once per sample, so both sides come from one classification.
fn collect_runs(pts: &[[f64; 2]], flags: &[bool], want: bool, out: &mut Vec<[f64; 3]>) {
    collect_runs_by(pts, |index| flags[index] == want, out);
}

/// The runs of the samples `take` accepts, by position, as separated polylines. A run
/// of fewer than two samples is dropped.
fn collect_runs_by(pts: &[[f64; 2]], take: impl Fn(usize) -> bool, out: &mut Vec<[f64; 3]>) {
    let mut run: Vec<[f64; 2]> = Vec::new();
    let flush = |run: &mut Vec<[f64; 2]>, out: &mut Vec<[f64; 3]>| {
        if run.len() >= 2 {
            if !out.is_empty() {
                out.push([f64::NAN; 3]);
            }
            out.extend(run.iter().map(|p| [p[0], p[1], 0.0]));
        }
        run.clear();
    };
    for (index, &p) in pts.iter().enumerate() {
        if take(index) {
            run.push(p);
        } else {
            flush(&mut run, out);
        }
    }
    flush(&mut run, out);
}

/// Build a preview wire from a NaN-break point list, split into high/low pairs
/// so it stays exact at large coordinates. A pen-up keeps a zero residual.
fn preview_wire(points: Vec<[f64; 3]>, color: [f32; 4], name: &str) -> WireModel {
    let mut wire = WireModel::solid_f64(name.into(), points, color, false);
    for (high, low) in wire.points.iter().zip(wire.points_low.iter_mut()) {
        if !high.iter().all(|v| v.is_finite()) {
            *low = [0.0; 3];
        }
    }
    wire
}

/// Stretches shorter than this, as a fraction of the entity's own parameter,
/// are not cut out as pieces of their own.
const EXTRIM_STRETCH_EPS: f64 = 1e-12;

/// Splits a curve-like entity at its exact crossings with the cutting edges and
/// classifies every stretch between them against the pick side.
///
/// `cuts` are the crossings as fractions `0..=1` of the entity's own parameter,
/// `point_at` evaluates the entity at such a fraction, and `piece` builds the
/// entity between two fractions. On a closed entity the second fraction of the
/// piece that wraps the seam may pass 1, and `piece` must handle that. Pieces
/// are returned in order along the entity as `(removed, (from, to), piece)`,
/// where `removed` means the stretch lies on the pick side and `(from, to)` is
/// its interval as fractions of the entity's parameter, which is what the
/// preview caches a piece's points by. Neighbouring stretches on the same side
/// join, so a boundary that only touches the entity does not split it.
fn extrim_split(
    cuts: &[f64],
    closed: bool,
    point_at: &dyn Fn(f64) -> [f64; 2],
    side: &dyn Fn([f64; 2]) -> bool,
    piece: &dyn Fn(f64, f64) -> Option<EntityType>,
) -> Vec<(bool, (f64, f64), EntityType)> {
    let mut inner: Vec<f64> = cuts
        .iter()
        .copied()
        .filter(|t| *t > EXTRIM_STRETCH_EPS && *t < 1.0 - EXTRIM_STRETCH_EPS)
        .collect();
    inner.sort_by(f64::total_cmp);
    let mut bounds = vec![0.0];
    bounds.extend(inner);
    bounds.push(1.0);
    bounds.dedup_by(|a, b| (*a - *b).abs() <= EXTRIM_STRETCH_EPS);

    // (from, to, removed), joined where neighbours share a side.
    let mut stretches: Vec<(f64, f64, bool)> = Vec::new();
    for w in bounds.windows(2) {
        let (a, b) = (w[0], w[1]);
        if b - a <= EXTRIM_STRETCH_EPS {
            continue;
        }
        let removed = side(point_at((a + b) * 0.5));
        match stretches.last_mut() {
            Some(last) if last.2 == removed && (last.1 - a).abs() <= EXTRIM_STRETCH_EPS => {
                last.1 = b;
            }
            _ => stretches.push((a, b, removed)),
        }
    }
    // A closed entity has no end to stop at: the stretch that leaves the
    // parameter at 1 and the one that enters at 0 are one piece across the seam.
    if closed && stretches.len() >= 2 {
        let first = stretches[0];
        let last = stretches[stretches.len() - 1];
        if first.0 == 0.0 && last.1 == 1.0 && first.2 == last.2 {
            stretches.pop();
            stretches[0] = (last.0, first.1 + 1.0, first.2);
        }
    }
    stretches
        .into_iter()
        .filter_map(|(a, b, removed)| piece(a, b).map(|entity| (removed, (a, b), entity)))
        .collect()
}

/// The result of an EXTRIM split for one entity: `None` when every piece
/// survives (the entity is left as it is), otherwise the surviving pieces,
/// which is empty when the whole entity is on the pick side.
fn extrim_survivors(pieces: Vec<(bool, (f64, f64), EntityType)>) -> Option<Vec<EntityType>> {
    if pieces.iter().all(|(removed, _, _)| !removed) {
        return None;
    }
    Some(
        pieces
            .into_iter()
            .filter(|(removed, _, _)| !removed)
            .map(|(_, _, entity)| entity)
            .collect(),
    )
}

/// The semi-axes, unit major axis and parameter range `[t0, t1]` of an ellipse,
/// as `(a, b, nx, ny, t0, t1)`. `None` when the ellipse is degenerate.
fn ellipse_frame(orig: &EllipseEnt) -> Option<(f64, f64, f64, f64, f64, f64)> {
    let a = orig.major_axis.x.hypot(orig.major_axis.y);
    if a < 1e-9 {
        return None;
    }
    let b = a * orig.minor_axis_ratio;
    let (nx, ny) = (orig.major_axis.x / a, orig.major_axis.y / a);
    let t0 = orig.start_parameter;
    let mut t1 = orig.end_parameter;
    if t1 <= t0 {
        t1 += TAU;
    }
    Some((a, b, nx, ny, t0, t1))
}

/// The crossings of an ellipse with the cutting edges, as fractions of its
/// parameter range. `None` when the ellipse is degenerate.
fn ellipse_cuts(orig: &EllipseEnt, geos: &[Geo]) -> Option<Vec<f64>> {
    let (a, b, nx, ny, t0, t1) = ellipse_frame(orig)?;
    Some(ellipse_seg_ts(
        orig.center.x,
        orig.center.y,
        a,
        b,
        nx,
        ny,
        t0,
        t1,
        orig.common.handle,
        geos,
    ))
}

/// The exact EXTRIM split of an ellipse, arc or whole, keeping its ellipse
/// parameter so each piece lies on the same ellipse. `cuts` are its crossings
/// from [`ellipse_cuts`]. `None` when the ellipse is degenerate.
fn extrim_ellipse_pieces(
    orig: &EllipseEnt,
    cuts: &[f64],
    side: &dyn Fn([f64; 2]) -> bool,
) -> Option<Vec<(bool, (f64, f64), EntityType)>> {
    let (a, b, nx, ny, t0, t1) = ellipse_frame(orig)?;
    let span = t1 - t0;
    let curve = Curve::Ellipse(KernelEllipseArc {
        ellipse: KernelEllipse {
            centre: [orig.center.x, orig.center.y],
            major_radius: a,
            minor_radius: b,
            major_axis: [nx, ny],
        },
        start_parameter: t0,
        end_parameter: t1,
    });
    let closed = curve.is_closed();
    Some(extrim_split(
        &cuts,
        closed,
        &|f| curve.point_at(f),
        side,
        &|fa, fb| {
            let mut e = orig.clone();
            e.common.handle = Handle::NULL;
            e.start_parameter = t0 + span * fa;
            e.end_parameter = e.start_parameter + span * (fb - fa);
            Some(EntityType::Ellipse(e))
        },
    ))
}

/// The exact EXTRIM split of a spline lying flat on the drawing plane, cut at
/// `cuts`, its crossings with the cutting edges. `None` when it cannot be read as
/// a curve.
fn extrim_spline_pieces(
    orig: &SplineEnt,
    cuts: &[f64],
    side: &dyn Fn([f64; 2]) -> bool,
) -> Option<Vec<(bool, (f64, f64), EntityType)>> {
    let curve = spline_to_nurbs(orig)?;
    let (t0, t1) = curve.domain();
    let target = Curve::Nurbs(curve);
    Some(extrim_split(
        &cuts,
        false,
        &|f| target.point_at(f),
        side,
        &|fa, fb| {
            let t_lo = t0 + fa * (t1 - t0);
            let t_hi = t0 + fb * (t1 - t0);
            (t_hi - t_lo >= 1e-9).then(|| EntityType::Spline(spline_span(orig, t_lo, t_hi)))
        },
    ))
}

/// The plan-view polyline EXTRIM cuts, as an LwPolyline with the world XY and
/// bulges the entity has in plan. `None` for a polyline that is not flat on
/// the drawing plane, since its plan shape is then not its drawn shape.
fn extrim_plan_polyline(entity: &EntityType) -> Option<LwPolyline> {
    fn flat_polyline(
        common: &codec::entities::EntityCommon,
        closed: bool,
        points: impl Iterator<Item = [f64; 2]>,
    ) -> LwPolyline {
        let mut pl = LwPolyline::new();
        pl.common = common.clone();
        pl.common.handle = Handle::NULL;
        pl.is_closed = closed;
        pl.vertices = points.map(|p| LwVertex::from_coords(p[0], p[1])).collect();
        pl
    }
    match entity {
        EntityType::LwPolyline(pl) => Some(pl.clone()),
        EntityType::Polyline3D(pl) => Some(flat_polyline(
            &pl.common,
            pl.is_closed(),
            pl.vertices.iter().map(|v| [v.position.x, v.position.y]),
        )),
        EntityType::Polyline(pl) => Some(flat_polyline(
            &pl.common,
            pl.flags.is_closed(),
            pl.vertices.iter().map(|v| [v.location.x, v.location.y]),
        )),
        EntityType::Polyline2D(pl) => {
            // Only a polyline whose plane is the drawing's own (normal ±Z) has
            // a plan shape that is its drawn shape: the bulges are then exact
            // in plan, mirrored when the plane is.
            let n = pl.normal;
            if n.x.abs() > 1e-12 || n.y.abs() > 1e-12 || n.z.abs() < 1e-12 {
                return None;
            }
            let plane = crate::entities::curve::ocs_plane(n.clone(), pl.elevation);
            let origin = plane.point_at([0.0, 0.0]);
            let ax = plane.point_at([1.0, 0.0]);
            let ay = plane.point_at([0.0, 1.0]);
            let mirrored = (ax[0] - origin[0]) * (ay[1] - origin[1])
                - (ax[1] - origin[1]) * (ay[0] - origin[0])
                < 0.0;
            let mut out = flat_polyline(
                &pl.common,
                pl.is_closed(),
                pl.vertices.iter().map(|v| {
                    let w = plane.point_at([v.location.x, v.location.y]);
                    [w[0], w[1]]
                }),
            );
            for (vertex, source) in out.vertices.iter_mut().zip(pl.vertices.iter()) {
                vertex.bulge = if mirrored { -source.bulge } else { source.bulge };
            }
            Some(out)
        }
        _ => None,
    }
}

/// The crossings of a plan polyline with the cutting edges, as fractions of its
/// whole length in segments. `None` for a polyline with fewer than two vertices.
fn polyline_cuts(poly: &LwPolyline, geos: &[Geo]) -> Option<Vec<f64>> {
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }
    let closed = poly.is_closed;
    let seg_count = if closed { n } else { n - 1 };
    let total = seg_count as f64;
    let vx = |i: usize| -> [f64; 2] {
        let v = &poly.vertices[i % n];
        [v.location.x, v.location.y]
    };

    // Crossings as global parameters: segment index plus the local parameter.
    let mut cuts: Vec<f64> = Vec::new();
    for i in 0..seg_count {
        let (p0, p1) = (vx(i), vx(i + 1));
        if (p1[0] - p0[0]).hypot(p1[1] - p0[1]) < 1e-12 {
            continue;
        }
        for u in polyline_seg_ts(p0, p1, poly.vertices[i].bulge, poly.common.handle, geos) {
            let param = i as f64 + u.clamp(0.0, 1.0);
            let param = if closed {
                param.rem_euclid(total)
            } else {
                param
            };
            cuts.push(param / total);
        }
    }
    Some(cuts)
}

/// The exact EXTRIM split of a plan polyline, segment by segment, as pieces
/// that keep the polyline's own bulges. `cuts` are its crossings from
/// [`polyline_cuts`].
fn extrim_polyline_pieces(
    poly: &LwPolyline,
    cuts: &[f64],
    side: &dyn Fn([f64; 2]) -> bool,
) -> Option<Vec<(bool, (f64, f64), EntityType)>> {
    let n = poly.vertices.len();
    if n < 2 {
        return None;
    }
    let closed = poly.is_closed;
    let seg_count = if closed { n } else { n - 1 };
    let total = seg_count as f64;
    let vx = |i: usize| -> [f64; 2] {
        let v = &poly.vertices[i % n];
        [v.location.x, v.location.y]
    };

    let point_at = |f: f64| -> [f64; 2] {
        let p = f * total;
        let seg = (p.floor().max(0.0) as usize).min(seg_count - 1);
        let u = (p - seg as f64).clamp(0.0, 1.0);
        let (p0, p1) = (vx(seg), vx(seg + 1));
        match BulgeArc::from_bulge(p0, p1, poly.vertices[seg].bulge) {
            Some(arc) => arc.sample(u),
            None => lerp2(p0, p1, u),
        }
    };
    Some(extrim_split(&cuts, closed, &point_at, side, &|fa, fb| {
        extract_sub_polyline(poly, fa * total, fb * total).map(EntityType::LwPolyline)
    }))
}

/// The crossings with the cutting edges of one entity of the kinds EXTRIM cuts
/// through their curves (ellipses, splines and polylines), as fractions of the
/// entity's own parameter. They depend on the entity and the boundary, not on the
/// cursor, so the preview takes them once per pick. `None` when the entity is not
/// one of those kinds or cannot be cut exactly.
fn extrim_exact_cuts(entity: &EntityType, geos: &[Geo]) -> Option<Vec<f64>> {
    #[cfg(test)]
    EXTRIM_CURVE_CUTS.with(|count| count.set(count.get() + 1));
    match entity {
        EntityType::Ellipse(el) => ellipse_cuts(el, geos),
        EntityType::Spline(spl) if spline_is_horizontal(spl) => {
            Some(spline_seg_ts(spl, spl.common.handle, geos))
        }
        EntityType::LwPolyline(_)
        | EntityType::Polyline(_)
        | EntityType::Polyline2D(_)
        | EntityType::Polyline3D(_) => polyline_cuts(&extrim_plan_polyline(entity)?, geos),
        _ => None,
    }
}

/// The pieces of one curve-like entity cut at `cuts` (from [`extrim_exact_cuts`]),
/// each classified against the pick side. `None` when it cannot be cut exactly.
fn extrim_pieces_from_cuts(
    entity: &EntityType,
    cuts: &[f64],
    side: &dyn Fn([f64; 2]) -> bool,
) -> Option<Vec<(bool, (f64, f64), EntityType)>> {
    match entity {
        EntityType::Ellipse(el) => extrim_ellipse_pieces(el, cuts, side),
        EntityType::Spline(spl) if spline_is_horizontal(spl) => {
            extrim_spline_pieces(spl, cuts, side)
        }
        EntityType::LwPolyline(_)
        | EntityType::Polyline(_)
        | EntityType::Polyline2D(_)
        | EntityType::Polyline3D(_) => {
            extrim_polyline_pieces(&extrim_plan_polyline(entity)?, cuts, side)
        }
        _ => None,
    }
}

/// The exact EXTRIM split of one entity of the kinds EXTRIM cuts through
/// their curves (ellipses, splines and polylines). `None` when the entity is
/// not one of them or cannot be cut exactly; the caller reports the latter.
fn extrim_exact_pieces(
    entity: &EntityType,
    geos: &[Geo],
    side: &dyn Fn([f64; 2]) -> bool,
) -> Option<Vec<(bool, (f64, f64), EntityType)>> {
    let cuts = extrim_exact_cuts(entity, geos)?;
    extrim_pieces_from_cuts(entity, &cuts, side)
}

/// Appends one piece's sampled points as a run of the preview, separated from
/// earlier runs by a NaN pen-up.
fn push_preview_run(pts: &[[f64; 2]], out: &mut Vec<[f64; 3]>) {
    if pts.len() < 2 {
        return;
    }
    if !out.is_empty() {
        out.push([f64::NAN; 3]);
    }
    out.extend(pts.iter().map(|p| [p[0], p[1], 0.0]));
}

/// The tessellated preview points of one EXTRIM piece of the entity `handle`, for
/// the parameter interval `interval` as [`extrim_split`] reports it. The points
/// depend on the entity and the interval, not on the cursor, so each piece is
/// tessellated once per pick and every later cursor move reuses them. `piece` is
/// the entity that interval makes, and is read only on a miss.
fn extrim_piece_points<'a>(
    cache: &'a mut FxHashMap<(Handle, u64, u64), Vec<[f64; 2]>>,
    handle: Handle,
    interval: (f64, f64),
    piece: &EntityType,
) -> &'a [[f64; 2]] {
    cache
        .entry((handle, interval.0.to_bits(), interval.1.to_bits()))
        .or_insert_with(|| tessellate_piece(piece))
}

/// How the sides of points against one picked boundary are decided. A boundary that
/// separates the plane (see [`boundary_separates`]) decides by label: a point's label
/// is the parity of the crossings of its segment to the reference point, and the
/// cursor picks the side whose label it has. Any other boundary decides a point's
/// side by the parity of the straight segment from the point to the cursor, which
/// depends on the cursor.
struct SideRule<'a> {
    geos: &'a [Geo],
    boxes: Option<&'a BoundaryBoxes>,
    separating: bool,
    reference: [f64; 2],
}

impl SideRule<'_> {
    /// The number of crossings of the straight segment `a`-`b` with the boundary.
    fn crossings(&self, a: [f64; 2], b: [f64; 2]) -> usize {
        match self.boxes {
            Some(boxes) => boxes.crossings(self.geos, a, b),
            None => line_seg_ts(a[0], a[1], b[0], b[1], Handle::NULL, self.geos).len(),
        }
    }

    /// The label of a point of a separating boundary: the parity of its segment to
    /// the reference point. Two points are on the same side when their labels agree.
    fn label(&self, p: [f64; 2]) -> bool {
        self.crossings(p, self.reference) % 2 == 1
    }

    /// Whether a point lies on the side the cursor `q` picks, the side EXTRIM
    /// removes. Each call classifies one point.
    fn pick_side(&self, q: [f64; 2]) -> impl Fn([f64; 2]) -> bool + '_ {
        let cursor_label = self.separating.then(|| self.label(q));
        move |p| {
            note_classification(1);
            match cursor_label {
                Some(label) => self.label(p) == label,
                None => self.crossings(p, q) % 2 == 0,
            }
        }
    }
}

/// Whether the picked boundary separates the plane: a circle, an infinite line (a
/// picked line is extended, an xline is infinite) or a closed polyline, whose closing
/// edge is among its geometry. An arc, an open polyline or a ray does not, so a
/// point's side there follows the cursor.
fn boundary_separates(entity: &EntityType, geos: &[Geo]) -> bool {
    if geos.is_empty() {
        return false;
    }
    match entity {
        EntityType::Circle(_) => geos.iter().all(|geo| matches!(geo, Geo::Circle { .. })),
        EntityType::Line(_) | EntityType::XLine(_) => {
            geos.iter().all(|geo| matches!(geo, Geo::InfLine { .. }))
        }
        EntityType::LwPolyline(_)
        | EntityType::Polyline(_)
        | EntityType::Polyline2D(_)
        | EntityType::Polyline3D(_) => {
            geos.iter()
                .all(|geo| matches!(geo, Geo::Line { .. } | Geo::Arc { .. }))
                && extrim_plan_polyline(entity).is_some_and(|plan| plan.is_closed)
        }
        _ => false,
    }
}

/// The point every label is measured to. It lies far from the boundary, in a
/// direction no drawn coordinate lines up with, so a sample segment to it does not
/// pass through a boundary vertex. The distance is a multiple of the boundary's
/// size, so the segments to it run past the boundary at a narrow angle.
fn reference_point(geos: &[Geo]) -> [f64; 2] {
    let mut bounds = [
        f64::INFINITY,
        f64::INFINITY,
        f64::NEG_INFINITY,
        f64::NEG_INFINITY,
    ];
    let mut include = |p: [f64; 2]| {
        bounds[0] = bounds[0].min(p[0]);
        bounds[1] = bounds[1].min(p[1]);
        bounds[2] = bounds[2].max(p[0]);
        bounds[3] = bounds[3].max(p[1]);
    };
    for geo in geos {
        match geo {
            Geo::InfLine { bx, by, .. } | Geo::Ray { bx, by, .. } => include([*bx, *by]),
            _ => {
                if let Some(aabb) = geo_box(geo) {
                    include([aabb[0], aabb[1]]);
                    include([aabb[2], aabb[3]]);
                }
            }
        }
    }
    if bounds[0] > bounds[2] {
        bounds = [0.0, 0.0, 0.0, 0.0];
    }
    let span = (bounds[2] - bounds[0]).max(bounds[3] - bounds[1]).max(1.0);
    let centre = [(bounds[0] + bounds[2]) * 0.5, (bounds[1] + bounds[3]) * 0.5];
    // (0.9, 0.4358899) is a unit direction with no simple ratio to the axes.
    [
        centre[0] + 20.0 * span * 0.9,
        centre[1] + 20.0 * span * 0.4358899,
    ]
}

/// A side label of the samples of a plain entity against a separating boundary.
enum SideLabels {
    /// Every sample has this label: the entity lies on one side of the boundary.
    Uniform(bool),
    /// The label of each sample, in order.
    Each(Vec<bool>),
}

/// One piece of a separating boundary's preview, with its side fixed once per pick.
enum PlanPiece {
    /// The samples of a plain entity, at this position in the entity list.
    Plain { index: usize, labels: SideLabels },
    /// A piece of a cut curve entity, with the label of its side and its points.
    Cut { label: bool, points: Vec<[f64; 2]> },
    /// A curve entity that cannot be cut exactly: it is kept whatever the cursor.
    Whole { points: Vec<[f64; 2]> },
}

/// The preview of a separating boundary, taken once per pick. A cursor move only
/// picks the label of the side it is on and collects the runs.
struct SidePlan {
    pieces: Vec<PlanPiece>,
}

/// The removed and kept runs of the preview from a plan, for the cursor whose label
/// is `picked`. Nothing is classified here.
fn assemble_plan(
    plan: &SidePlan,
    samples: &[Option<Vec<[f64; 2]>>],
    picked: bool,
) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for piece in &plan.pieces {
        match piece {
            PlanPiece::Plain { index, labels } => {
                let Some(Some(points)) = samples.get(*index) else {
                    continue;
                };
                match labels {
                    SideLabels::Uniform(label) => {
                        let out = if *label == picked {
                            &mut removed
                        } else {
                            &mut kept
                        };
                        push_preview_run(points, out);
                    }
                    SideLabels::Each(labels) => {
                        collect_runs_by(points, |i| labels[i] == picked, &mut removed);
                        collect_runs_by(points, |i| labels[i] != picked, &mut kept);
                    }
                }
            }
            PlanPiece::Cut { label, points } => {
                let out = if *label == picked {
                    &mut removed
                } else {
                    &mut kept
                };
                push_preview_run(points, out);
            }
            PlanPiece::Whole { points } => push_preview_run(points, &mut kept),
        }
    }
    (removed, kept)
}

/// The removed and kept runs of the preview for one cursor, with every sample
/// classified against the boundary afresh. This is the path for a boundary that does
/// not separate the plane, where a point's side depends on the cursor.
fn classify_each_move(
    entities: &[EntityType],
    samples: &[Option<Vec<[f64; 2]>>],
    cuts: &[Option<Vec<f64>>],
    bh: Handle,
    side: &dyn Fn([f64; 2]) -> bool,
    pieces: &mut FxHashMap<(Handle, u64, u64), Vec<[f64; 2]>>,
) -> (Vec<[f64; 3]>, Vec<[f64; 3]>) {
    let mut removed = Vec::new();
    let mut kept = Vec::new();
    for (index, entity) in entities.iter().enumerate() {
        let handle = entity.common().handle;
        if handle == bh {
            continue;
        }
        if extrim_is_curve_kind(entity) {
            let cut = cuts
                .get(index)
                .and_then(Option::as_ref)
                .and_then(|entity_cuts| extrim_pieces_from_cuts(entity, entity_cuts, side));
            match cut {
                Some(cut) => {
                    for (is_removed, interval, piece) in cut {
                        let points = extrim_piece_points(pieces, handle, interval, &piece);
                        let out = if is_removed { &mut removed } else { &mut kept };
                        push_preview_run(points, out);
                    }
                }
                None => {
                    let points = extrim_piece_points(pieces, handle, (0.0, 1.0), entity);
                    push_preview_run(points, &mut kept);
                }
            }
            continue;
        }
        let Some(Some(points)) = samples.get(index) else {
            continue;
        };
        if points.len() < 2 {
            continue;
        }
        let on_pick_side: Vec<bool> = points.iter().map(|&p| side(p)).collect();
        collect_runs(points, &on_pick_side, true, &mut removed);
        collect_runs(points, &on_pick_side, false, &mut kept);
    }
    (removed, kept)
}

/// The preview points of one curve piece, tessellated. Counted under test.
fn tessellate_piece(entity: &EntityType) -> Vec<[f64; 2]> {
    #[cfg(test)]
    EXTRIM_PIECE_TESSELLATIONS.with(|count| count.set(count.get() + 1));
    sample_entity_xy(entity)
}

/// Counts `count` sample classifications, for the tests that check how often a sample
/// is classified. Nothing outside the tests reads the count.
#[inline]
fn note_classification(count: usize) {
    #[cfg(test)]
    EXTRIM_SAMPLE_CLASSIFICATIONS.with(|total| total.set(total.get() + count));
    #[cfg(not(test))]
    let _ = count;
}

pub struct ExtrimCommand {
    /// The objects EXTRIM works on, in order. Each entity carries its own handle.
    entities: Vec<EntityType>,
    /// The broad phase TRIM uses over `entities`, so a far entity is found without
    /// looking at its samples.
    entity_index: ModifyEntityIndex,
    boundary: Option<Handle>,
    geos: Vec<Geo>,
    /// The boundary geometry by box, for the crossing tests of the preview.
    boxes: Option<BoundaryBoxes>,
    /// Whether the boundary separates the plane. Then sides are labels and the preview
    /// is taken as a plan once per pick.
    separating: bool,
    /// The point every label is measured to, see [`reference_point`].
    reference: [f64; 2],
    /// The preview samples of each plain (non-curve) entity, by its position in
    /// `entities`, taken once per boundary pick. `None` until the first preview.
    samples: Option<Vec<Option<Vec<[f64; 2]>>>>,
    /// The crossings of each curve-kind entity with the boundary, by its position
    /// in `entities`, taken once per boundary pick. `None` until the first preview.
    cuts: Option<Vec<Option<Vec<f64>>>>,
    /// The plan of a separating boundary, taken once per pick. `None` until the first
    /// preview.
    plan: Option<SidePlan>,
    /// The tessellated points of each curve piece for a boundary that does not
    /// separate the plane, keyed by entity and cut interval. A piece does not depend on
    /// the cursor, so each is tessellated once per pick (M1-013).
    pieces: FxHashMap<(Handle, u64, u64), Vec<[f64; 2]>>,
    /// Test-only: classify every sample afresh on every move, as an uncached run does.
    #[cfg(test)]
    per_move_for_test: bool,
}

/// The bounding box of one boundary geometry, or `None` when it is unbounded
/// (rays and infinite lines reach everywhere, so every test must include them).
fn geo_box(geo: &Geo) -> Option<[f64; 4]> {
    let around = |x: f64, y: f64, r: f64| [x - r, y - r, x + r, y + r];
    match geo {
        Geo::Line { p1, p2, .. } => Some([
            p1[0].min(p2[0]),
            p1[1].min(p2[1]),
            p1[0].max(p2[0]),
            p1[1].max(p2[1]),
        ]),
        Geo::Arc { cx, cy, r, .. } | Geo::Circle { cx, cy, r, .. } => Some(around(*cx, *cy, *r)),
        Geo::Ellipse { cx, cy, a, b, .. } => Some(around(*cx, *cy, a.max(*b))),
        // A NURBS curve with positive weights lies in the hull of its control points.
        Geo::Spline { curve, .. } => {
            let mut points = curve.control_points().iter();
            let first = points.next()?;
            let mut bounds = [first[0], first[1], first[0], first[1]];
            for point in points {
                bounds[0] = bounds[0].min(point[0]);
                bounds[1] = bounds[1].min(point[1]);
                bounds[2] = bounds[2].max(point[0]);
                bounds[3] = bounds[3].max(point[1]);
            }
            Some(bounds)
        }
        Geo::Ray { .. } | Geo::InfLine { .. } => None,
    }
}

#[cfg(test)]
thread_local! {
    /// How many boundary geometries EXTRIM's preview tested this thread. The
    /// tests read it to prove a sample is tested against nearby boundaries only.
    static EXTRIM_BOUNDARY_TESTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many entities EXTRIM's preview sampled this thread. The sample of an
    /// entity does not depend on the cursor, so it is sampled once per pick.
    static EXTRIM_PREVIEW_SAMPLINGS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many curve-kind entities EXTRIM cut against the boundary this thread.
    /// The crossings do not depend on the cursor, so they are cut once per pick.
    static EXTRIM_CURVE_CUTS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many curve pieces EXTRIM's preview tessellated this thread. A piece is
    /// tessellated once per pick, however many cursor moves show it.
    static EXTRIM_PIECE_TESSELLATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
    /// How many samples EXTRIM classified against the boundary this thread. A sample
    /// of a separating boundary is classified once per pick, not once per move.
    static EXTRIM_SAMPLE_CLASSIFICATIONS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// The plan samples of one entity for the EXTRIM preview. They do not depend on
/// the cursor, so the preview takes them once per boundary pick.
fn extrim_preview_samples(e: &EntityType) -> Vec<[f64; 2]> {
    #[cfg(test)]
    EXTRIM_PREVIEW_SAMPLINGS.with(|count| count.set(count.get() + 1));
    preview_sample_xy(e)
}

/// The kinds EXTRIM cuts through their own curves, so their preview depends on
/// the cursor through the pieces it keeps.
fn extrim_is_curve_kind(e: &EntityType) -> bool {
    matches!(
        e,
        EntityType::LwPolyline(_)
            | EntityType::Polyline(_)
            | EntityType::Polyline2D(_)
            | EntityType::Polyline3D(_)
            | EntityType::Ellipse(_)
            | EntityType::Spline(_)
    )
}

/// The boundary geometry of an EXTRIM pick, indexed by box. A preview crossing
/// test reads only the boundaries whose boxes meet its segment, plus the
/// unbounded ones; a boundary whose box misses the segment cannot cross it.
struct BoundaryBoxes {
    tree: QuadTree,
    /// The padded box of each boundary geometry, by its position; `None` for
    /// the unbounded ones.
    boxes: Vec<Option<[f64; 4]>>,
    /// The rays and infinite lines in the boundary list, by position, each with
    /// the line it lies on as `[base x, base y, direction x, direction y]`.
    unbounded: Vec<(usize, [f64; 4])>,
}

/// The line an unbounded boundary lies on, as `[base x, base y, direction x,
/// direction y]`. `None` for a bounded boundary.
fn supporting_line(geo: &Geo) -> Option<[f64; 4]> {
    match geo {
        Geo::Ray { bx, by, dx, dy, .. } | Geo::InfLine { bx, by, dx, dy, .. } => {
            Some([*bx, *by, *dx, *dy])
        }
        _ => None,
    }
}

/// Whether the segment `a`-`b` cannot meet the infinite line `line` (given as in
/// [`supporting_line`]): every corner of the segment's box lies on one side of the
/// line, farther than the cut tolerance. The box holds the whole segment, so this
/// is exact; a `false` only means the line has to be tested.
fn segment_clear_of_line(a: [f64; 2], b: [f64; 2], line: [f64; 4]) -> bool {
    let [bx, by, dx, dy] = line;
    let length = dx.hypot(dy);
    if !(length > 0.0) || !length.is_finite() {
        return false;
    }
    let corners = [
        [a[0].min(b[0]), a[1].min(b[1])],
        [a[0].max(b[0]), a[1].min(b[1])],
        [a[0].max(b[0]), a[1].max(b[1])],
        [a[0].min(b[0]), a[1].max(b[1])],
    ];
    let distance = |c: [f64; 2]| (dx * (c[1] - by) - dy * (c[0] - bx)) / length;
    let distances = corners.map(distance);
    distances.iter().all(|d| *d > CUT_TOLERANCE) || distances.iter().all(|d| *d < -CUT_TOLERANCE)
}

/// Whether the segment `a`-`b` meets the box (Liang-Barsky clip). A crossing with
/// a boundary lies on the segment, so a `false` here is exact. The infinite line
/// through the segment is not enough: a line through a far sample and a cursor
/// near the boundary meets the box although the segment never reaches it.
fn segment_meets_box(a: [f64; 2], b: [f64; 2], aabb: [f64; 4]) -> bool {
    let (mut enter, mut leave) = (0.0_f64, 1.0_f64);
    for axis in 0..2 {
        let (low, high) = (aabb[axis], aabb[axis + 2]);
        let delta = b[axis] - a[axis];
        if delta == 0.0 {
            if a[axis] < low || a[axis] > high {
                return false;
            }
            continue;
        }
        let (mut t_low, mut t_high) = ((low - a[axis]) / delta, (high - a[axis]) / delta);
        if t_low > t_high {
            std::mem::swap(&mut t_low, &mut t_high);
        }
        enter = enter.max(t_low);
        leave = leave.min(t_high);
        if enter > leave {
            return false;
        }
    }
    true
}

impl BoundaryBoxes {
    fn build(geos: &[Geo]) -> Self {
        let mut boxes: Vec<Option<[f64; 4]>> = vec![None; geos.len()];
        let mut unbounded = Vec::new();
        let mut world = [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY];
        for (index, geo) in geos.iter().enumerate() {
            match geo_box(geo) {
                Some(aabb) => {
                    world[0] = world[0].min(aabb[0]);
                    world[1] = world[1].min(aabb[1]);
                    world[2] = world[2].max(aabb[2]);
                    world[3] = world[3].max(aabb[3]);
                    boxes[index] = Some(aabb);
                }
                None => {
                    if let Some(line) = supporting_line(geo) {
                        unbounded.push((index, line));
                    }
                }
            }
        }
        if world[0] > world[2] {
            world = [0.0, 0.0, 1.0, 1.0];
        }
        let span = (world[2] - world[0]).max(world[3] - world[1]).max(1.0);
        let pad = span * 1.0e-9 + 1.0e-6;
        let mut tree = QuadTree::new([world[0] - pad, world[1] - pad, world[2] + pad, world[3] + pad]);
        for (index, aabb) in boxes.iter_mut().enumerate() {
            if let Some(aabb) = aabb {
                *aabb = [aabb[0] - pad, aabb[1] - pad, aabb[2] + pad, aabb[3] + pad];
                // Handles are 1-based so that the index never meets the null handle.
                tree.insert(Handle::new(index as u64 + 1), *aabb);
            }
        }
        Self { tree, boxes, unbounded }
    }

    /// The crossings of the segment `a`-`b` with the boundary geometry `geos`,
    /// the same as `line_seg_ts` over every boundary, tested only on the boxes
    /// that the segment itself meets (and the unbounded ones).
    fn crossings(&self, geos: &[Geo], a: [f64; 2], b: [f64; 2]) -> usize {
        let span = [a[0].min(b[0]), a[1].min(b[1]), a[0].max(b[0]), a[1].max(b[1])];
        let extent = (span[2] - span[0]).max(span[3] - span[1]).max(1.0);
        let pad = extent * 1.0e-9 + 1.0e-6;
        let query = [span[0] - pad, span[1] - pad, span[2] + pad, span[3] + pad];
        let mut picked: Vec<usize> = self
            .tree
            .query_rect(query)
            .into_iter()
            .map(|handle| (handle.value() - 1) as usize)
            .filter(|&index| self.boxes[index].is_some_and(|aabb| segment_meets_box(a, b, aabb)))
            .collect();
        // A ray or an infinite line joins only when the segment's box can reach its line.
        picked.extend(
            self.unbounded
                .iter()
                .filter(|(_, line)| !segment_clear_of_line(a, b, *line))
                .map(|(index, _)| *index),
        );
        if picked.is_empty() {
            return 0;
        }
        picked.sort_unstable();
        let local: Vec<Geo> = picked.iter().filter_map(|&index| geos.get(index).cloned()).collect();
        #[cfg(test)]
        EXTRIM_BOUNDARY_TESTS.with(|count| count.set(count.get() + local.len()));
        line_seg_ts(a[0], a[1], b[0], b[1], Handle::NULL, &local).len()
    }
}

impl ExtrimCommand {
    pub fn new(all: Vec<(Handle, EntityType)>) -> Self {
        let entities: Vec<EntityType> = all
            .into_iter()
            .map(|(handle, entity)| {
                let mut entity = entity_with_lwpolyline_world_xy(&entity);
                if entity.common().handle != handle {
                    entity.as_entity_mut().set_handle(handle);
                }
                entity
            })
            .collect();
        let entity_index = ModifyEntityIndex::build(&entities);
        Self {
            entities,
            entity_index,
            boundary: None,
            geos: Vec::new(),
            boxes: None,
            separating: false,
            reference: [0.0, 0.0],
            samples: None,
            cuts: None,
            plan: None,
            pieces: FxHashMap::default(),
            #[cfg(test)]
            per_move_for_test: false,
        }
    }

    /// Drops every cached sample, cut, plan and piece, so the next preview takes them
    /// again from the entities.
    fn clear_preview_cache(&mut self) {
        self.samples = None;
        self.cuts = None;
        self.plan = None;
        self.pieces.clear();
    }

    /// Whether the preview reads the plan: a separating boundary, unless a test asks
    /// for the per-move path.
    fn uses_plan(&self) -> bool {
        #[cfg(test)]
        {
            if self.per_move_for_test {
                return false;
            }
        }
        self.separating
    }

    /// Takes the preview samples and the curve cuts of the picked boundary, once per
    /// boundary pick.
    fn ensure_samples_and_cuts(&mut self, bh: Handle) {
        if self.samples.is_none() {
            self.samples = Some(
                self.entities
                    .iter()
                    .map(|e| {
                        (e.common().handle == bh || !extrim_is_curve_kind(e))
                            .then(|| extrim_preview_samples(e))
                    })
                    .collect(),
            );
        }
        // The crossings of the curve kinds with the boundary are cut once per pick too.
        if self.cuts.is_none() {
            let geos = &self.geos;
            self.cuts = Some(
                self.entities
                    .iter()
                    .map(|e| {
                        (e.common().handle != bh && extrim_is_curve_kind(e))
                            .then(|| extrim_exact_cuts(e, geos))
                            .flatten()
                    })
                    .collect(),
            );
        }
    }

    /// Whether an entity lies wholly on one side of the boundary, so one label decides
    /// all its samples. That holds when its box misses the boundary's box (checked
    /// through the broad phase, for a bounded boundary) and lies off every infinite
    /// line of the boundary. Such an entity cannot cross the boundary, so its samples
    /// are one connected run that stays on one side.
    fn is_far(
        &self,
        near: Option<&FxHashSet<Handle>>,
        handle: Handle,
        entity: &EntityType,
        bounded: bool,
    ) -> bool {
        let Some(aabb) = entity_world_aabb_f64(entity) else {
            return false;
        };
        if bounded && !near.is_some_and(|set| !set.contains(&handle)) {
            return false;
        }
        let (a, b) = ([aabb[0], aabb[1]], [aabb[2], aabb[3]]);
        self.geos
            .iter()
            .filter_map(supporting_line)
            .all(|line| segment_clear_of_line(a, b, line))
    }

    /// The plan of a separating boundary. Every plain entity's samples are labelled
    /// once: a far entity by one label, a near one sample by sample. Every curve piece
    /// is cut and tessellated once. A cursor move then only picks the label it is on.
    fn build_side_plan(&self, bh: Handle) -> SidePlan {
        let rule = SideRule {
            geos: &self.geos,
            boxes: self.boxes.as_ref(),
            separating: self.separating,
            reference: self.reference,
        };
        let samples = self.samples.as_deref().unwrap_or(&[]);
        let cuts = self.cuts.as_deref().unwrap_or(&[]);
        // An infinite boundary has no box to query, so every entity is checked against
        // its lines instead.
        let bounded = self.geos.iter().any(|geo| geo_box(geo).is_some());
        let near = if bounded {
            self.entity_index.nearby_handles(&self.entities, bh)
        } else {
            None
        };
        let mut pieces = Vec::new();
        for (index, entity) in self.entities.iter().enumerate() {
            let handle = entity.common().handle;
            if handle == bh {
                continue;
            }
            if extrim_is_curve_kind(entity) {
                let cut = cuts
                    .get(index)
                    .and_then(Option::as_ref)
                    .and_then(|entity_cuts| {
                        extrim_pieces_from_cuts(entity, entity_cuts, &|p| {
                            note_classification(1);
                            rule.label(p)
                        })
                    });
                match cut {
                    Some(cut) => {
                        for (label, _, piece) in cut {
                            pieces.push(PlanPiece::Cut {
                                label,
                                points: tessellate_piece(&piece),
                            });
                        }
                    }
                    None => pieces.push(PlanPiece::Whole {
                        points: tessellate_piece(entity),
                    }),
                }
                continue;
            }
            let Some(Some(points)) = samples.get(index) else {
                continue;
            };
            if points.len() < 2 {
                continue;
            }
            let labels = if self.is_far(near.as_ref(), handle, entity, bounded) {
                note_classification(1);
                SideLabels::Uniform(rule.label(points[0]))
            } else {
                note_classification(points.len());
                SideLabels::Each(points.iter().map(|&p| rule.label(p)).collect())
            };
            pieces.push(PlanPiece::Plain { index, labels });
        }
        SidePlan { pieces }
    }
}

impl CadCommand for ExtrimCommand {
    fn name(&self) -> &'static str {
        "EXTRIM"
    }

    fn prompt(&self) -> String {
        if self.boundary.is_none() {
            crate::t!("EXTRIM  Select cutting boundary:").into_owned()
        } else {
            crate::t!("EXTRIM  Click the side to trim away:").into_owned()
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.boundary.is_none()
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let Some(e) = self.entities.iter().find(|e| e.common().handle == handle) else {
            return CmdResult::NeedPoint;
        };
        let mut geos = build_geos(std::slice::from_ref(e));
        // Only a picked LINE boundary is treated as infinite. A polyline
        // explodes into per-segment Line geos — extending those turns a
        // closed boundary into a grid of infinite lines and the parity
        // side-test breaks (#340).
        if matches!(e, EntityType::Line(_)) {
            extend_line_geos(&mut geos);
        }
        if geos.is_empty() {
            return CmdResult::NeedPoint; // not a usable boundary; keep asking
        }
        let separating = boundary_separates(e, &geos);
        self.boundary = Some(handle);
        self.boxes = Some(BoundaryBoxes::build(&geos));
        self.reference = reference_point(&geos);
        self.separating = separating;
        self.geos = geos;
        self.clear_preview_cache();
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let Some(bh) = self.boundary else {
            return CmdResult::NeedPoint;
        };
        let q = [pt.x, pt.y];
        let rule = SideRule {
            geos: &self.geos,
            boxes: self.boxes.as_ref(),
            separating: self.separating,
            reference: self.reference,
        };
        let side = rule.pick_side(q);
        let geos = &self.geos;
        let mut repl: Vec<(Handle, Vec<EntityType>)> = Vec::new();
        let mut unsupported = 0usize;
        for e in &self.entities {
            let h = &e.common().handle;
            if *h == bh {
                continue;
            }
            match e {
                EntityType::Line(l) => {
                    let ts = line_seg_ts(l.start.x, l.start.y, l.end.x, l.end.y, *h, geos);
                    if ts.is_empty() {
                        let mid = [(l.start.x + l.end.x) * 0.5, (l.start.y + l.end.y) * 0.5];
                        if side(mid) {
                            repl.push((*h, vec![]));
                        }
                    } else {
                        repl.push((*h, extrim_line(l, &ts, &side)));
                    }
                }
                EntityType::Arc(a) => {
                    let ts = arc_seg_ts(
                        a.center.x,
                        a.center.y,
                        a.radius,
                        a.start_angle,
                        a.end_angle,
                        *h,
                        geos,
                    );
                    if ts.is_empty() {
                        let am = norm(a.start_angle);
                        let mid =
                            [a.center.x + a.radius * am.cos(), a.center.y + a.radius * am.sin()];
                        if side(mid) {
                            repl.push((*h, vec![]));
                        }
                    } else {
                        repl.push((*h, extrim_arc(a, &ts, &side)));
                    }
                }
                EntityType::Circle(c) => {
                    let ts = arc_seg_ts(c.center.x, c.center.y, c.radius, 0.0, TAU, *h, geos);
                    if ts.len() < 2 {
                        if side([c.center.x, c.center.y]) {
                            repl.push((*h, vec![]));
                        }
                    } else {
                        repl.push((*h, extrim_circle(c, &ts, &side)));
                    }
                }
                EntityType::LwPolyline(_)
                | EntityType::Polyline(_)
                | EntityType::Polyline2D(_)
                | EntityType::Polyline3D(_)
                | EntityType::Ellipse(_)
                | EntityType::Spline(_) => match extrim_exact_pieces(e, geos, &side) {
                    Some(pieces) => {
                        if let Some(keep) = extrim_survivors(pieces) {
                            repl.push((*h, keep));
                        }
                    }
                    None => unsupported += 1,
                },
                _ => {}
            }
        }
        // An object that cannot be cut exactly is left as it is and named,
        // rather than cut on its display chords.
        let note = crate::t!(
            "EXTRIM: an object that is not flat on the drawing plane, or has no usable curve, was left unchanged."
        )
        .into_owned();
        if repl.is_empty() {
            // Nothing lies on this side: say so and keep asking for a point.
            return CmdResult::ReportError(if unsupported > 0 {
                note
            } else {
                crate::t!("EXTRIM: no object lies on the picked side of the boundary.").into_owned()
            });
        }
        let result = CmdResult::ReplaceMany(repl, Vec::new());
        if unsupported > 0 {
            CmdResult::Noted {
                result: Box::new(result),
                note,
            }
        } else {
            result
        }
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        let Some(bh) = self.boundary else {
            return Vec::new();
        };
        if self.geos.is_empty() {
            return Vec::new();
        }
        self.ensure_samples_and_cuts(bh);
        let by_plan = self.uses_plan();
        if by_plan && self.plan.is_none() {
            self.plan = Some(self.build_side_plan(bh));
        }
        let q = [pt.x, pt.y];
        let rule = SideRule {
            geos: &self.geos,
            boxes: self.boxes.as_ref(),
            separating: self.separating,
            reference: self.reference,
        };
        let samples = self.samples.as_deref().unwrap_or(&[]);
        let cuts = self.cuts.as_deref().unwrap_or(&[]);
        let (removed, kept) = match self.plan.as_ref() {
            Some(plan) if by_plan => assemble_plan(plan, samples, rule.label(q)),
            _ => classify_each_move(
                &self.entities,
                samples,
                cuts,
                bh,
                &rule.pick_side(q),
                &mut self.pieces,
            ),
        };

        let boundary_pts: Vec<[f64; 3]> = self
            .entities
            .iter()
            .position(|e| e.common().handle == bh)
            .and_then(|index| samples.get(index))
            .and_then(Option::as_ref)
            .map(|pts| pts.iter().map(|p| [p[0], p[1], 0.0]).collect())
            .unwrap_or_default();

        const YELLOW: [f32; 4] = [1.0, 0.90, 0.15, 1.0];
        const REMOVE_RED: [f32; 4] = [0.95, 0.30, 0.30, 1.0];
        let mut out = Vec::new();
        if boundary_pts.len() >= 2 {
            out.push(preview_wire(boundary_pts, YELLOW, "extrim_boundary"));
        }
        if kept.len() >= 2 {
            out.push(preview_wire(kept, WireModel::SELECTED, "extrim_keep"));
        }
        if removed.len() >= 2 {
            out.push(preview_wire(removed, REMOVE_RED, "extrim_remove"));
        }
        out
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_document_undone(&mut self, _document: &codec::CadDocument) {
        // The drawing changed under the preview, so nothing cached from it is kept.
        self.clear_preview_cache();
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["EXTRIM"]
}); // ExtrimCommand

#[cfg(test)]
mod extrim_preview_cache_tests {
    use super::*;

    fn line(x1: f64, y1: f64, x2: f64, y2: f64, h: u64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x1, y1, 0.0);
        l.end = Vector3::new(x2, y2, 0.0);
        l.common.handle = Handle::new(h);
        EntityType::Line(l)
    }

    /// A circle of radius `r` at the origin, the cutting edge of the fixture.
    fn circle(r: f64, h: u64) -> EntityType {
        let mut c = CircleEnt::new();
        c.radius = r;
        c.common.handle = Handle::new(h);
        EntityType::Circle(c)
    }

    /// Boundary tests and preview samplings so far on this thread.
    fn counts() -> (usize, usize) {
        (
            EXTRIM_BOUNDARY_TESTS.with(|count| count.get()),
            EXTRIM_PREVIEW_SAMPLINGS.with(|count| count.get()),
        )
    }

    fn wire_points(wires: &[WireModel], name: &str) -> Option<Vec<[f32; 3]>> {
        wires.iter().find(|w| w.name == name).map(|w| w.points.clone())
    }

    /// Twenty lines crossing the circle of radius 10 and 1,980 lines far above it.
    fn fixture() -> Vec<(Handle, EntityType)> {
        let mut all = vec![(Handle::new(1), circle(10.0, 1))];
        for k in 0..20u64 {
            let x = -9.5 + k as f64 * 0.95;
            all.push((Handle::new(2 + k), line(x, -12.0, x + 0.31, 12.0, 2 + k)));
        }
        for k in 0..1980u64 {
            let y = 1000.0 + k as f64 * 0.5;
            all.push((Handle::new(100 + k), line(-3000.0, y, 3000.0 - k as f64 * 0.7, y, 100 + k)));
        }
        all
    }

    #[test]
    fn extrim_preview_samples_once_tests_only_near_boundaries_and_matches_brute_force() {
        let all = fixture();
        let mut cmd = ExtrimCommand::new(all.clone());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);

        let (tests0, samples0) = counts();
        let q = DVec3::new(0.0, 15.0, 0.0);
        let wires = cmd.on_preview_wires(q);
        let (tests1, samples1) = counts();
        assert_eq!(samples1 - samples0, all.len(), "every entity is sampled once per pick");

        cmd.on_preview_wires(DVec3::new(3.0, 14.0, 0.0));
        let (tests2, samples2) = counts();
        assert_eq!(
            samples2 - samples1,
            0,
            "a second cursor move samples nothing"
        );
        assert_eq!(
            tests2, tests1,
            "a second cursor move classifies nothing: the sides were taken at the pick"
        );

        // The far lines reach no boundary box from this cursor, so they cost no test.
        let mut near = ExtrimCommand::new(all[..21].to_vec());
        near.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let (near0, _) = counts();
        near.on_preview_wires(q);
        let (near1, _) = counts();
        assert_eq!(tests1 - tests0, near1 - near0, "far entities cost no boundary test");

        // The preview is what classifying every sample against the whole boundary gives.
        let geos = build_geos(std::slice::from_ref(&all[0].1));
        let (mut removed, mut kept) = (Vec::new(), Vec::new());
        for (_, entity) in &all[1..] {
            let pts = preview_sample_xy(entity);
            let flags: Vec<bool> = pts
                .iter()
                .map(|p| line_seg_ts(p[0], p[1], q.x, q.y, Handle::NULL, &geos).len() % 2 == 0)
                .collect();
            collect_runs(&pts, &flags, true, &mut removed);
            collect_runs(&pts, &flags, false, &mut kept);
        }
        assert!(removed.len() >= 2 && kept.len() >= 2, "the fixture has both sides");
        // NaN pen-up points never compare equal, so compare the bit patterns.
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        // The wire's high parts are the f64 runs rounded to f32.
        let high = |points: &[[f64; 3]]| -> Vec<[f32; 3]> {
            points.iter().map(|p| p.map(|v| v as f32)).collect()
        };
        let got_removed = wire_points(&wires, "extrim_remove").unwrap_or_default();
        let got_kept = wire_points(&wires, "extrim_keep").unwrap_or_default();
        assert!(
            bits(&got_removed) == bits(&high(&removed)),
            "removed runs differ: {} vs {} points",
            got_removed.len(),
            removed.len()
        );
        assert!(
            bits(&got_kept) == bits(&high(&kept)),
            "kept runs differ: {} vs {} points",
            got_kept.len(),
            kept.len()
        );
    }

    /// The picked boundary is an infinite line, the usual EXTRIM edge. Its line is
    /// tested only for a segment whose box reaches it: 2,000 lines far above it cost
    /// no test of it, and the wires equal those of a test against every boundary.
    #[test]
    fn extrim_preview_tests_an_infinite_boundary_only_for_segments_it_can_reach() {
        let mut all = vec![(Handle::new(1), line(-50.0, 0.0, 50.0, 0.0, 1))];
        for k in 0..2000u64 {
            let y = 1000.0 + k as f64 * 0.5;
            all.push((
                Handle::new(100 + k),
                line(-3000.0, y, 3000.0 - k as f64 * 0.7, y, 100 + k),
            ));
        }
        // Two lines that cross the boundary, one on each side of it.
        all.push((Handle::new(5000), line(-10.0, -8.0, 12.0, 9.0, 5000)));
        all.push((Handle::new(5001), line(20.0, 4.0, 30.0, -6.0, 5001)));
        let segments: usize = all[1..]
            .iter()
            .map(|(_, entity)| preview_sample_xy(entity).len().saturating_sub(1))
            .sum();
        let mut cmd = ExtrimCommand::new(all);
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let q = DVec3::new(0.0, 5.0, 0.0);

        let (tests0, _) = counts();
        let fast = cmd.on_preview_wires(q);
        let tests = counts().0 - tests0;
        assert!(
            tests * 10 < segments,
            "{tests} boundary tests for {segments} segments"
        );

        cmd.boxes = None;
        cmd.clear_preview_cache();
        let every = cmd.on_preview_wires(q);
        assert_eq!(fast.len(), every.len());
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        for (a, b) in fast.iter().zip(&every) {
            assert_eq!(bits(&a.points), bits(&b.points), "wire {} matches", a.name);
        }
        assert!(fast
            .iter()
            .any(|w| w.name == "extrim_keep" && !w.points.is_empty()));
        assert!(fast
            .iter()
            .any(|w| w.name == "extrim_remove" && !w.points.is_empty()));
    }

    /// A curve kind (a polyline crossing the circle) is cut against the boundary
    /// once per pick: a second cursor move cuts nothing, and its wires equal those
    /// of a command that cuts the curve fresh at that cursor.
    #[test]
    fn extrim_preview_cuts_a_curve_once_per_pick_and_matches_a_fresh_cut() {
        let mut poly = LwPolyline::new();
        poly.common.handle = Handle::new(2);
        // Through the centre: it crosses the circle at about (-10, 0) and (9.9, 2.1).
        poly.vertices = vec![
            LwVertex::from_coords(-15.0, 0.0),
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(15.0, 3.0),
        ];
        let mut all = vec![
            (Handle::new(1), circle(10.0, 1)),
            (Handle::new(2), EntityType::LwPolyline(poly)),
        ];
        for k in 0..200u64 {
            let y = 30.0 + k as f64 * 0.5;
            all.push((Handle::new(100 + k), line(-40.0, y, 40.0, y, 100 + k)));
        }
        let cuts = || EXTRIM_CURVE_CUTS.with(|count| count.get());

        let mut cmd = ExtrimCommand::new(all.clone());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let before = cuts();
        cmd.on_preview_wires(DVec3::new(0.0, 5.0, 0.0));
        assert_eq!(cuts() - before, 1, "the one curve is cut once for the pick");

        let again_at = DVec3::new(0.0, 14.0, 0.0);
        let before = cuts();
        let second = cmd.on_preview_wires(again_at);
        assert_eq!(cuts() - before, 0, "a second cursor move cuts no curve");

        let mut fresh = ExtrimCommand::new(all);
        fresh.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let expected = fresh.on_preview_wires(again_at);
        assert!(wire_points(&second, "extrim_keep").is_some_and(|p| !p.is_empty()));
        assert!(wire_points(&second, "extrim_remove").is_some_and(|p| !p.is_empty()));
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        assert_eq!(second.len(), expected.len());
        for (a, b) in second.iter().zip(&expected) {
            assert_eq!(bits(&a.points), bits(&b.points), "wire {} matches", a.name);
        }
    }

    /// M1-013: a curve piece is tessellated once per pick, not once per cursor
    /// move. An ellipse crossing the circle is cut into pieces; fifty cursor moves
    /// over them tessellate exactly as many pieces as one move does, and the last
    /// preview equals the one a fresh command gives, which tessellates every piece.
    #[test]
    fn extrim_preview_tessellates_each_curve_piece_once_per_pick() {
        let mut ellipse = EllipseEnt::new();
        ellipse.center = Vector3::new(0.0, 0.0, 0.0);
        ellipse.major_axis = Vector3::new(20.0, 0.0, 0.0);
        ellipse.minor_axis_ratio = 0.3;
        ellipse.start_parameter = 0.0;
        ellipse.end_parameter = TAU;
        ellipse.common.handle = Handle::new(2);
        let all = vec![
            (Handle::new(1), circle(10.0, 1)),
            (Handle::new(2), EntityType::Ellipse(ellipse)),
        ];
        let tessellated = || EXTRIM_PIECE_TESSELLATIONS.with(|count| count.get());
        // The cursor stays outside the circle, so every piece keeps its side.
        let at = |k: usize| DVec3::new(-0.5 + k as f64 * 0.02, 15.0 + k as f64 * 0.01, 0.0);

        let mut one = ExtrimCommand::new(all.clone());
        one.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let start = tessellated();
        one.on_preview_wires(at(0));
        let per_move = tessellated() - start;
        assert!(
            per_move >= 2,
            "the ellipse is cut into pieces, got {per_move}"
        );

        let mut cmd = ExtrimCommand::new(all.clone());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let start = tessellated();
        let mut last = Vec::new();
        for k in 0..50 {
            last = cmd.on_preview_wires(at(k));
        }
        assert_eq!(
            tessellated() - start,
            per_move,
            "fifty moves tessellate each piece once"
        );

        let mut fresh = ExtrimCommand::new(all);
        fresh.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let expected = fresh.on_preview_wires(at(49));
        assert!(wire_points(&last, "extrim_keep").is_some_and(|p| !p.is_empty()));
        assert!(wire_points(&last, "extrim_remove").is_some_and(|p| !p.is_empty()));
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        assert_eq!(last.len(), expected.len());
        for (a, b) in last.iter().zip(&expected) {
            assert_eq!(bits(&a.points), bits(&b.points), "wire {} matches", a.name);
        }

        // A new boundary pick, or an undo step, takes the pieces again.
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let start = tessellated();
        cmd.on_preview_wires(at(0));
        assert_eq!(
            tessellated() - start,
            per_move,
            "a new pick tessellates again"
        );
        cmd.on_document_undone(&codec::CadDocument::new());
        let start = tessellated();
        cmd.on_preview_wires(at(0));
        assert_eq!(
            tessellated() - start,
            per_move,
            "an undo step tessellates again"
        );
    }

    /// Sample classifications so far on this thread.
    fn classifications() -> usize {
        EXTRIM_SAMPLE_CLASSIFICATIONS.with(|count| count.get())
    }

    /// The circle of `fixture()` with `count` lines far above it and none near it.
    fn far_only(count: u64) -> Vec<(Handle, EntityType)> {
        let mut all = vec![(Handle::new(1), circle(10.0, 1))];
        for k in 0..count {
            let y = 1000.0 + k as f64 * 0.5;
            all.push((
                Handle::new(100 + k),
                line(-3000.0, y, 3000.0 - k as f64 * 0.7, y, 100 + k),
            ));
        }
        all
    }

    /// M1-013 (side labels): on a separating boundary each sample is classified once
    /// per pick. The 20 lines that cross the circle's box have 25 samples each; each
    /// of the 1,980 far lines costs one classification through its box. Fifty more
    /// cursor moves classify nothing.
    #[test]
    fn extrim_preview_classifies_each_sample_once_per_pick() {
        let mut cmd = ExtrimCommand::new(fixture());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let before = classifications();
        cmd.on_preview_wires(DVec3::new(0.0, 15.0, 0.0));
        assert_eq!(
            classifications() - before,
            20 * 25 + 1980,
            "one classification per near sample and one per far entity"
        );

        let before = classifications();
        for k in 1..=50 {
            cmd.on_preview_wires(DVec3::new(0.05 * k as f64, 15.0 + 0.02 * k as f64, 0.0));
        }
        assert_eq!(
            classifications() - before,
            0,
            "fifty cursor moves classify nothing"
        );
    }

    /// A far entity costs one classification rather than one per sample, and it is
    /// still drawn: each of its 25 samples is in the wires.
    #[test]
    fn extrim_preview_classifies_a_far_entity_once_and_still_draws_it() {
        let mut cmd = ExtrimCommand::new(far_only(1980));
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let before = classifications();
        let wires = cmd.on_preview_wires(DVec3::new(0.0, 15.0, 0.0));
        assert_eq!(
            classifications() - before,
            1980,
            "one classification per far entity"
        );
        let drawn: usize = wires
            .iter()
            .filter(|w| w.name == "extrim_keep" || w.name == "extrim_remove")
            .map(|w| w.points.iter().filter(|p| !p[0].is_nan()).count())
            .sum();
        assert_eq!(
            drawn,
            1980 * 25,
            "every sample of every far entity is drawn"
        );
    }

    /// The plan's preview after fifty cursor moves is bit-identical to a run that
    /// classifies every sample afresh at the same cursor.
    #[test]
    fn extrim_preview_plan_matches_an_uncached_run_after_fifty_moves() {
        let mut cached = ExtrimCommand::new(fixture());
        cached.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let mut uncached = ExtrimCommand::new(fixture());
        uncached.on_entity_pick(Handle::new(1), DVec3::ZERO);
        uncached.per_move_for_test = true;

        let at = |k: usize| DVec3::new(-12.0 + 0.5 * k as f64, 15.0 + 0.04 * k as f64, 0.0);
        let mut last = Vec::new();
        for k in 0..50 {
            last = cached.on_preview_wires(at(k));
        }
        let expected = uncached.on_preview_wires(at(49));
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        assert_eq!(last.len(), expected.len());
        assert!(wire_points(&last, "extrim_keep").is_some_and(|p| !p.is_empty()));
        assert!(wire_points(&last, "extrim_remove").is_some_and(|p| !p.is_empty()));
        for (a, b) in last.iter().zip(&expected) {
            assert_eq!(bits(&a.points), bits(&b.points), "wire {} matches", a.name);
        }
    }

    /// A new boundary pick, or an undo step, classifies every sample again.
    #[test]
    fn extrim_preview_classifies_again_after_a_new_pick_and_after_undo() {
        let mut cmd = ExtrimCommand::new(fixture());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let at = DVec3::new(0.0, 15.0, 0.0);
        let before = classifications();
        cmd.on_preview_wires(at);
        let per_pick = classifications() - before;
        assert!(per_pick > 0, "the first move classifies the samples");

        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let before = classifications();
        cmd.on_preview_wires(at);
        assert_eq!(
            classifications() - before,
            per_pick,
            "a new pick classifies again"
        );

        cmd.on_document_undone(&codec::CadDocument::new());
        let before = classifications();
        cmd.on_preview_wires(at);
        assert_eq!(
            classifications() - before,
            per_pick,
            "an undo step classifies again"
        );
    }

    /// For a boundary that separates the plane, a label decides a point's side the
    /// same way the parity of its segment to the cursor does, for a circle and for a
    /// closed polyline with its closing edge.
    #[test]
    fn a_separating_boundary_labels_agree_with_the_cursor_segment_parity() {
        let mut hexagon = LwPolyline::new();
        hexagon.common.handle = Handle::new(1);
        hexagon.is_closed = true;
        hexagon.vertices = [
            (-7.0, -4.0),
            (6.5, -5.0),
            (9.0, 2.5),
            (3.0, 8.0),
            (-6.0, 6.5),
            (-9.5, 1.0),
        ]
        .iter()
        .map(|&(x, y)| LwVertex::from_coords(x, y))
        .collect();
        for boundary in [circle(10.0, 1), EntityType::LwPolyline(hexagon)] {
            let mut cmd = ExtrimCommand::new(vec![(Handle::new(1), boundary)]);
            cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
            assert!(cmd.separating, "the boundary separates the plane");
            let rule = SideRule {
                geos: &cmd.geos,
                boxes: cmd.boxes.as_ref(),
                separating: true,
                reference: cmd.reference,
            };
            let mut seed = 0x9E37_79B9_7F4A_7C15u64;
            let mut unit = move || {
                seed ^= seed << 13;
                seed ^= seed >> 7;
                seed ^= seed << 17;
                (seed >> 11) as f64 / (1u64 << 53) as f64
            };
            for _ in 0..4000 {
                let p = [unit() * 40.0 - 20.0, unit() * 40.0 - 20.0];
                let q = [unit() * 40.0 - 20.0, unit() * 40.0 - 20.0];
                let by_label = rule.pick_side(q)(p);
                let by_segment =
                    line_seg_ts(p[0], p[1], q[0], q[1], Handle::NULL, &cmd.geos).len() % 2 == 0;
                assert_eq!(by_label, by_segment, "point {p:?} against cursor {q:?}");
            }
        }
    }

    /// A boundary that does not separate the plane (an arc) keeps the cursor-side
    /// path: its wires equal those of classifying each sample against the cursor's
    /// segment.
    #[test]
    fn extrim_preview_of_an_arc_boundary_matches_brute_force() {
        let mut arc = ArcEnt::new();
        arc.center = Vector3::new(0.0, 0.0, 0.0);
        arc.radius = 10.0;
        arc.start_angle = -1.0;
        arc.end_angle = 1.0;
        arc.common.handle = Handle::new(1);
        let mut all = vec![(Handle::new(1), EntityType::Arc(arc))];
        for k in 0..60u64 {
            let x = -9.0 + k as f64 * 0.3;
            all.push((Handle::new(100 + k), line(x, -12.0, x + 0.2, 12.0, 100 + k)));
        }
        for k in 0..60u64 {
            let y = 20.0 + k as f64 * 0.7;
            all.push((Handle::new(200 + k), line(-30.0, y, 30.0, y + 0.1, 200 + k)));
        }
        let mut cmd = ExtrimCommand::new(all.clone());
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        assert!(!cmd.separating, "an arc does not separate the plane");
        let cursor = DVec3::new(3.0, 14.0, 0.0);
        let wires = cmd.on_preview_wires(cursor);

        let geos = build_geos(std::slice::from_ref(&all[0].1));
        let (mut removed, mut kept) = (Vec::new(), Vec::new());
        for (_, entity) in &all[1..] {
            let pts = preview_sample_xy(entity);
            let flags: Vec<bool> = pts
                .iter()
                .map(|p| {
                    line_seg_ts(p[0], p[1], cursor.x, cursor.y, Handle::NULL, &geos).len() % 2 == 0
                })
                .collect();
            collect_runs(&pts, &flags, true, &mut removed);
            collect_runs(&pts, &flags, false, &mut kept);
        }
        assert!(
            removed.len() >= 2 && kept.len() >= 2,
            "the fixture has both sides"
        );
        let bits = |points: &[[f32; 3]]| -> Vec<[u32; 3]> {
            points.iter().map(|p| p.map(f32::to_bits)).collect()
        };
        // The wire's high parts are the f64 runs rounded to f32.
        let high = |points: &[[f64; 3]]| -> Vec<[f32; 3]> {
            points.iter().map(|p| p.map(|v| v as f32)).collect()
        };
        assert!(bits(&wire_points(&wires, "extrim_remove").unwrap_or_default()) == bits(&high(&removed)));
        assert!(bits(&wire_points(&wires, "extrim_keep").unwrap_or_default()) == bits(&high(&kept)));
    }

    /// Timing for the 50,000-entity case in the register: a small circle is the
    /// boundary, the cursor sits just outside it, and the drawing is spread over
    /// 10,000 by 10,000 units, mostly lines with a circle in every 25th entity.
    /// Prints the pick time, the first move (which includes the per-pick work) and
    /// the average of 50 later moves. Run with
    /// `cargo test --release --lib extrim_preview_timing -- --ignored --nocapture`.
    #[test]
    #[ignore = "timing harness: run in release with --ignored --nocapture"]
    fn extrim_preview_timing_on_a_50k_drawing() {
        use std::time::Instant;
        let mut seed = 0x2545_F491_4F6C_DD1Du64;
        let mut unit = move || {
            seed ^= seed << 13;
            seed ^= seed >> 7;
            seed ^= seed << 17;
            (seed >> 11) as f64 / (1u64 << 53) as f64
        };
        let mut boundary = CircleEnt::new();
        boundary.center = Vector3::new(5000.0, 5000.0, 0.0);
        boundary.radius = 15.0;
        boundary.common.handle = Handle::new(1);
        let mut all = vec![(Handle::new(1), EntityType::Circle(boundary))];
        for k in 0..50_000u64 {
            let (x, y) = (unit() * 10_000.0, unit() * 10_000.0);
            let h = Handle::new(2 + k);
            if k % 25 == 0 {
                let mut c = CircleEnt::new();
                c.center = Vector3::new(x, y, 0.0);
                c.radius = 5.0 + unit() * 30.0;
                c.common.handle = h;
                all.push((h, EntityType::Circle(c)));
            } else {
                let (dx, dy) = (unit() * 60.0 - 30.0, unit() * 60.0 - 30.0);
                all.push((h, line(x, y, x + dx, y + dy, 2 + k)));
            }
        }

        let mut cmd = ExtrimCommand::new(all);
        let t = Instant::now();
        cmd.on_entity_pick(Handle::new(1), DVec3::ZERO);
        let pick = t.elapsed();
        let cursor = |k: usize| DVec3::new(5040.0 + k as f64 * 0.01, 5000.0 + k as f64 * 0.02, 0.0);
        let t = Instant::now();
        std::hint::black_box(cmd.on_preview_wires(cursor(0)));
        let first = t.elapsed();
        let t = Instant::now();
        for k in 1..=50 {
            std::hint::black_box(cmd.on_preview_wires(cursor(k)));
        }
        let later = t.elapsed() / 50;
        eprintln!(
            "EXTRIM timing on 50,000 entities: pick {pick:?}, first move {first:?}, later move {later:?} (average of 50)"
        );
    }
}

#[cfg(test)]
mod extrim_exact_tests {
    use super::*;
    use std::f64::consts::{PI, TAU};

    fn line(x1: f64, y1: f64, x2: f64, y2: f64, h: u64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x1, y1, 0.0);
        l.end = Vector3::new(x2, y2, 0.0);
        l.common.handle = Handle::new(h);
        EntityType::Line(l)
    }

    /// Runs EXTRIM through the command's own entry points: `boundary` is the
    /// cutting edge and `pick` the side to remove.
    fn extrim(all: Vec<EntityType>, boundary: u64, pick: [f64; 2]) -> Vec<(Handle, Vec<EntityType>)> {
        let all: Vec<(Handle, EntityType)> =
            all.into_iter().map(|e| (e.common().handle, e)).collect();
        let mut cmd = ExtrimCommand::new(all);
        cmd.on_entity_pick(Handle::new(boundary), DVec3::ZERO);
        match cmd.on_point(DVec3::new(pick[0], pick[1], 0.0)) {
            CmdResult::ReplaceMany(repl, _) => repl,
            _ => panic!("EXTRIM did not produce a replacement"),
        }
    }

    fn assert_near(got: [f64; 2], want: [f64; 2], what: &str) {
        let d = (got[0] - want[0]).hypot(got[1] - want[1]);
        assert!(
            d < 1e-9,
            "{what}: got ({}, {}), expected ({}, {}), off by {d:e}",
            got[0],
            got[1],
            want[0],
            want[1]
        );
    }

    /// An axis-aligned ellipse centred on the origin: semi-major `a` along X,
    /// minor ratio `ratio`, whole turn.
    fn ellipse(a: f64, ratio: f64, handle: u64) -> EllipseEnt {
        let mut e = EllipseEnt::new();
        e.common.handle = Handle::new(handle);
        e.center = Vector3::new(0.0, 0.0, 0.0);
        e.major_axis = Vector3::new(a, 0.0, 0.0);
        e.minor_axis_ratio = ratio;
        e.start_parameter = 0.0;
        e.end_parameter = TAU;
        e
    }

    /// The point an axis-aligned ellipse entity has at its own parameter `t`:
    /// `(a cos t, b sin t)`.
    fn ellipse_point(e: &EllipseEnt, t: f64) -> [f64; 2] {
        let a = e.major_axis.x;
        [a * t.cos(), a * e.minor_axis_ratio * t.sin()]
    }

    /// The ends of an ellipse piece and a point half way along its sweep.
    fn ellipse_ends_and_middle(e: &EllipseEnt) -> ([f64; 2], [f64; 2], [f64; 2]) {
        let sweep = (e.end_parameter - e.start_parameter).rem_euclid(TAU);
        (
            ellipse_point(e, e.start_parameter),
            ellipse_point(e, e.end_parameter),
            ellipse_point(e, e.start_parameter + sweep * 0.5),
        )
    }

    /// EXTRIM on an ellipse keeps an elliptical arc, not a polyline, and its
    /// ends sit exactly on the boundary (x = 600 on x²/1000² + y²/500² = 1
    /// gives y = ±400), not on a 20-per-radian chord of the ellipse.
    #[test]
    fn extrim_ellipse_keeps_an_exact_elliptical_arc() {
        let all = vec![
            EntityType::Ellipse(ellipse(1000.0, 0.5, 100)),
            line(600.0, -1000.0, 600.0, 1000.0, 1),
        ];
        // Remove the part right of x = 600; the kept arc runs round through (-1000, 0).
        let repl = extrim(all, 1, [900.0, 0.0]);
        assert_eq!(repl.len(), 1, "the ellipse is the only object cut");
        assert_eq!(repl[0].0, Handle::new(100));
        let pieces = &repl[0].1;
        assert_eq!(pieces.len(), 1, "one surviving arc: {pieces:?}");
        let EntityType::Ellipse(arc) = &pieces[0] else {
            panic!("EXTRIM must keep the ellipse as an ellipse, got {:?}", pieces[0]);
        };
        let (start, end, middle) = ellipse_ends_and_middle(arc);
        assert_near(middle, [-1000.0, 0.0], "the kept arc runs through the far side");
        let (a, b) = ([600.0, 400.0], [600.0, -400.0]);
        let ends_ok = (start[0] - a[0]).hypot(start[1] - a[1]) < 1e-9
            && (end[0] - b[0]).hypot(end[1] - b[1]) < 1e-9
            || (start[0] - b[0]).hypot(start[1] - b[1]) < 1e-9
                && (end[0] - a[0]).hypot(end[1] - a[1]) < 1e-9;
        assert!(
            ends_ok,
            "ends must be exactly the boundary crossings (600, ±400): start {start:?}, end {end:?}"
        );
    }

    /// A closed ellipse cut into one arc that crosses the parameter seam comes
    /// back as one elliptical arc, joined across the seam.
    #[test]
    fn extrim_closed_ellipse_keeps_one_arc_across_the_seam() {
        let all = vec![
            EntityType::Ellipse(ellipse(1000.0, 0.5, 100)),
            line(600.0, -1000.0, 600.0, 1000.0, 1),
        ];
        // Remove the left of x = 600; the kept arc runs through (1000, 0), across t = 0.
        let repl = extrim(all, 1, [100.0, 0.0]);
        let pieces = &repl[0].1;
        assert_eq!(pieces.len(), 1, "one joined arc: {pieces:?}");
        let EntityType::Ellipse(arc) = &pieces[0] else {
            panic!("EXTRIM must keep the ellipse as an ellipse, got {:?}", pieces[0]);
        };
        let (start, end, middle) = ellipse_ends_and_middle(arc);
        assert_near(middle, [1000.0, 0.0], "the joined arc runs through (1000, 0)");
        let sweep = (arc.end_parameter - arc.start_parameter).rem_euclid(TAU);
        assert!(
            (sweep - 2.0 * 0.6f64.acos()).abs() < 1e-9,
            "sweep {sweep} must be 2·acos(0.6) between the two crossings"
        );
        assert!(
            (start[0] - 600.0).abs() < 1e-9 && (end[0] - 600.0).abs() < 1e-9,
            "both ends on x = 600: {start:?} {end:?}"
        );
    }

    /// A control-point spline cut by a line comes back as a spline piece whose
    /// end is the exact crossing. The curve is x = 1000t, y = 2000t(1-t), so
    /// x = 300 is t = 0.3 and the crossing is (300, 420).
    #[test]
    fn extrim_spline_keeps_a_spline_piece_ending_exactly_on_the_boundary() {
        let mut spl = SplineEnt::new();
        spl.common.handle = Handle::new(200);
        spl.degree = 2;
        spl.control_points = [(0.0, 0.0), (500.0, 1000.0), (1000.0, 0.0)]
            .iter()
            .map(|&(x, y)| Vector3::new(x, y, 0.0))
            .collect();
        spl.knots = kernel::geom2d::nurbs::clamped_uniform_knots(2, 3);
        let all = vec![EntityType::Spline(spl), line(300.0, -1000.0, 300.0, 1000.0, 1)];
        // Remove the part right of x = 300.
        let repl = extrim(all, 1, [900.0, 0.0]);
        let pieces = &repl[0].1;
        assert_eq!(pieces.len(), 1, "one surviving piece: {pieces:?}");
        let EntityType::Spline(kept) = &pieces[0] else {
            panic!("EXTRIM must keep the spline as a spline, got {:?}", pieces[0]);
        };
        let curve = spline_to_nurbs(kept).expect("the kept piece is a curve");
        let ends = [curve.point_at(0.0), curve.point_at(1.0)];
        let near = |p: [f64; 2], q: [f64; 2]| (p[0] - q[0]).hypot(p[1] - q[1]) < 1e-9;
        assert!(
            (near(ends[0], [0.0, 0.0]) && near(ends[1], [300.0, 420.0]))
                || (near(ends[1], [0.0, 0.0]) && near(ends[0], [300.0, 420.0])),
            "piece ends must be (0, 0) and the exact crossing (300, 420): {ends:?}"
        );
    }

    /// A bulged polyline cut inside its arc keeps the arc as an arc: the kept
    /// vertex carries the exact bulge of the shorter sub-arc, and its end is the
    /// exact crossing with x = 300 on the semicircle centred (500, 0), radius 500.
    #[test]
    fn extrim_bulged_polyline_keeps_exact_bulge_and_end_on_boundary() {
        let mut pl = LwPolyline::new();
        pl.common.handle = Handle::new(300);
        let mut v0 = LwVertex::from_coords(0.0, 0.0);
        v0.bulge = 1.0; // semicircle, counter-clockwise: below the chord
        pl.vertices = vec![v0, LwVertex::from_coords(1000.0, 0.0)];
        let all = vec![EntityType::LwPolyline(pl), line(300.0, -1000.0, 300.0, 1000.0, 1)];
        // Remove the part right of x = 300.
        let repl = extrim(all, 1, [900.0, 0.0]);
        let pieces = &repl[0].1;
        assert_eq!(pieces.len(), 1, "one surviving piece: {pieces:?}");
        let EntityType::LwPolyline(kept) = &pieces[0] else {
            panic!("EXTRIM must keep the polyline as a polyline, got {:?}", pieces[0]);
        };
        assert_eq!(kept.vertices.len(), 2, "start vertex and the exact crossing: {kept:?}");
        let cut_y = -(500.0f64 * 500.0 - 200.0 * 200.0).sqrt();
        assert_near(
            [kept.vertices[1].location.x, kept.vertices[1].location.y],
            [300.0, cut_y],
            "crossing vertex",
        );
        let start_angle = PI;
        let cut_angle = {
            let a = cut_y.atan2(-200.0);
            if a < 0.0 { a + TAU } else { a }
        };
        let expected_bulge = ((cut_angle - start_angle) / 4.0).tan();
        assert!(
            (kept.vertices[0].bulge - expected_bulge).abs() < 1e-9,
            "bulge {} must be tan(sweep/4) = {expected_bulge}",
            kept.vertices[0].bulge
        );
    }

    /// EXTRIM on a closed polyline that keeps the run through the first
    /// vertex: the surviving run spans the closing seam and comes back as one
    /// open polyline between the two crossings.
    #[test]
    fn extrim_closed_polyline_keeps_one_run_across_the_seam() {
        let mut pl = LwPolyline::new();
        pl.common.handle = Handle::new(400);
        pl.is_closed = true;
        pl.vertices = vec![
            LwVertex::from_coords(0.0, 0.0),
            LwVertex::from_coords(1000.0, 0.0),
            LwVertex::from_coords(1000.0, 1000.0),
            LwVertex::from_coords(0.0, 1000.0),
        ];
        let all = vec![EntityType::LwPolyline(pl), line(300.0, -1000.0, 300.0, 2000.0, 1)];
        let repl = extrim(all, 1, [900.0, 500.0]);
        let pieces = &repl[0].1;
        assert_eq!(pieces.len(), 1, "one run: {pieces:?}");
        let EntityType::LwPolyline(kept) = &pieces[0] else {
            panic!("EXTRIM must keep a polyline, got {:?}", pieces[0]);
        };
        assert!(!kept.is_closed, "the cut run is open");
        let first = &kept.vertices[0].location;
        let last = &kept.vertices[kept.vertices.len() - 1].location;
        assert_near([first.x, first.y], [300.0, 1000.0], "first crossing");
        assert_near([last.x, last.y], [300.0, 0.0], "second crossing");
    }
}
