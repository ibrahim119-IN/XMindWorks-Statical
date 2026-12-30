// Polyline tool — ribbon definition + interactive command.
//
// Command:  PLINE (PL)
//   Each click adds a vertex. Keywords match commercial solutions:
//   Line mode:  Arc / Close / Halfwidth / Length / Undo / Width
//   Arc mode:   Angle / CEnter / CLose / Direction / Halfwidth / Line /
//               Radius / Second pt / Undo / Width
//   Enter = finish, Escape = finish as-is (a keyword sub-prompt is left
//   first), C / CL = close and finish.
//
// Arc mode: arcs are tangent-continuous with the preceding segment unless a
// keyword (Angle / CEnter / Direction / Radius / Second pt) defines them.
// Bulge is stored per vertex (segment i→i+1); positive = CCW, negative = CW.
// Widths are stored per segment as (start, end).

use codec::entities::LwVertex;
use kernel::geom2d::{self, polyline_edit::bulge_through_point, Arc as KernelArc};
use codec::types::Vector2;
use codec::{EntityType, Handle, LwPolyline};
use glam::{DVec2, DVec3, Vec2};
use crate::t;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::{TangentGeom, WireModel};

// ── Ribbon definition ──────────────────────────────────────────────────────

pub fn tool() -> ToolDef {
    ToolDef {
        id: "PLINE",
        label: "Polyline",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/polyline.svg")),
        event: ModuleEvent::Command("PLINE".to_string()),
    }
}

// ── Segment mode ───────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq)]
enum SegMode {
    Line,
    Arc,
}

/// A keyword sub-step inside PLINE (the option prompts of commercial solutions). `None` is the
/// regular "specify next point" step for the current segment mode. Every
/// sub-step returns to `None` once it has produced a vertex, or when Undo /
/// Enter / Escape backs out of it.
#[derive(Clone, Copy, PartialEq, Debug)]
pub(crate) enum Sub {
    None,
    /// Width / Halfwidth: starting width, then ending width. `half` scales the
    /// prompt and the typed value by two.
    WidthStart { half: bool },
    WidthEnd { half: bool, start: f64 },
    /// Length: a line segment of the typed length along the last tangent.
    Length,
    /// Arc → Angle: typed included angle, then an endpoint [CEnter/Radius].
    ArcAngle,
    ArcAngleEnd { angle: f64 },
    ArcAngleCenter { angle: f64 },
    ArcAngleRadius { angle: f64 },
    ArcAngleRadiusDir { angle: f64, r: f64 },
    /// Arc → CEnter: centre pick, then an endpoint [Angle/Length].
    ArcCenter,
    ArcCenterEnd { c: DVec2 },
    ArcCenterAngle { c: DVec2 },
    ArcCenterLength { c: DVec2 },
    /// Arc → Direction: a tangent-direction pick, then the endpoint.
    ArcDirection,
    ArcDirectionEnd { dir: DVec2 },
    /// Arc → Radius: typed radius, then an endpoint [Angle].
    ArcRadius,
    ArcRadiusEnd { r: f64 },
    ArcRadiusAngle { r: f64 },
    ArcRadiusAngleDir { r: f64, angle: f64 },
    /// Arc → Second pt: a point on the arc, then the endpoint (3-point arc).
    ArcSecond,
    ArcSecondEnd { s: DVec2 },
}

impl Sub {
    /// The step reads a single typed value (width, length, angle, radius).
    pub(crate) fn is_scalar(self) -> bool {
        matches!(
            self,
            Sub::WidthStart { .. }
                | Sub::WidthEnd { .. }
                | Sub::Length
                | Sub::ArcAngle
                | Sub::ArcAngleRadius { .. }
                | Sub::ArcCenterAngle { .. }
                | Sub::ArcCenterLength { .. }
                | Sub::ArcRadius
                | Sub::ArcRadiusAngle { .. }
        )
    }

    /// The typed value is an angle (degrees) rather than a length.
    pub(crate) fn is_angle(self) -> bool {
        matches!(
            self,
            Sub::ArcAngle | Sub::ArcCenterAngle { .. } | Sub::ArcRadiusAngle { .. }
        )
    }
}

// ── Command implementation ─────────────────────────────────────────────────

pub struct PlineCommand {
    vertices: Vec<DVec3>,
    /// Bulge for segment i → i+1 (one entry per vertex; last entry unused on commit).
    bulges: Vec<f64>,
    /// `(start, end)` width for segment i → i+1, parallel to `bulges`.
    widths: Vec<(f64, f64)>,
    /// Width pair applied to the next segment. After a segment lands its end
    /// width becomes the next start width, as in commercial solutions.
    cur_width: (f64, f64),
    mode: SegMode,
    sub: Sub,
    /// Unit direction of the last committed segment (for arc tangent continuity).
    /// Full precision: Length and tangent-continued arcs extend from it, so an
    /// f32 direction would drift from the stored vertices.
    last_tangent: Option<DVec2>,
    /// Handle of the live polyline entity once it exists (created at the 2nd
    /// vertex). `None` while only the start point is placed. Having it in the
    /// document makes the partial polyline snappable while later vertices are
    /// being placed. (#119)
    live_handle: Option<Handle>,
    plane: WorkingPlane,
}

impl PlineCommand {
    pub fn new() -> Self {
        let w = super::super::defaults::get_pline_width();
        Self {
            vertices: Vec::new(),
            bulges: Vec::new(),
            widths: Vec::new(),
            cur_width: (w, w),
            mode: SegMode::Line,
            sub: Sub::None,
            last_tangent: None,
            live_handle: None,
            plane: WorkingPlane::default(),
        }
    }

    /// Drop the last placed vertex but keep drawing (#352): the U option and
    /// mid-command Ctrl+Z both land here. Repeatable down to (and including)
    /// the start point.
    fn undo_last_vertex(&mut self) -> CmdResult {
        if self.vertices.is_empty() {
            return CmdResult::NeedPoint;
        }
        self.vertices.pop();
        self.bulges.pop();
        if let Some((start, _)) = self.widths.pop() {
            // The undone segment's start width is the current one again.
            self.cur_width = (start, self.cur_width.1);
        }
        // Restore the exit tangent of the segment that is now last so a
        // following Arc segment stays tangent-continuous.
        let n = self.vertices.len();
        self.last_tangent = if n >= 2 {
            exit_tangent(
                self.plane.to_local(self.vertices[n - 2]),
                self.plane.to_local(self.vertices[n - 1]),
                self.bulges[n - 2],
            )
        } else {
            None
        };
        match n {
            // Start point undone too — back to "Specify start point".
            0 => CmdResult::NeedPoint,
            // One vertex left: the live entity needs two, so it leaves the
            // document until the next point re-creates it.
            1 => match self.live_handle.take() {
                Some(h) => CmdResult::RemoveLiveEntity(h),
                None => CmdResult::NeedPoint,
            },
            _ => self.sync_live(false, false),
        }
    }

    /// Build the result that publishes the current vertices to the document:
    /// create the live entity at the 2nd vertex, then replace it in place as
    /// more vertices land. `finish` ends the command (used for close/done).
    fn sync_live(&self, closed: bool, finish: bool) -> CmdResult {
        let entity = self.build_entity(closed);
        match (entity, self.live_handle) {
            (Some(e), Some(handle)) => CmdResult::UpdateLiveEntity {
                handle,
                entity: e,
                finish,
            },
            (Some(e), None) => CmdResult::CommitLiveEntity(e),
            // Fewer than 2 vertices: nothing to publish.
            (None, _) => CmdResult::Cancel,
        }
    }

    fn build_entity(&self, closed: bool) -> Option<EntityType> {
        if self.vertices.len() < 2 {
            return None;
        }
        let local: Vec<DVec3> = self
            .vertices
            .iter()
            .map(|vertex| self.plane.to_local(*vertex))
            .collect();
        let lw_verts: Vec<LwVertex> = local
            .iter()
            .enumerate()
            .map(|(i, v)| {
                let mut lv = LwVertex::new(Vector2::new(v.x, v.y));
                lv.bulge = self.bulges.get(i).copied().unwrap_or(0.0);
                let (sw, ew) = self.widths.get(i).copied().unwrap_or((0.0, 0.0));
                lv.start_width = sw;
                lv.end_width = ew;
                lv
            })
            .collect();
        let pline = LwPolyline {
            vertices: lw_verts,
            elevation: local.first().map_or(0.0, |point| point.z),
            is_closed: closed,
            ..Default::default()
        };
        Some(self.plane.place_entity(EntityType::LwPolyline(pline)))
    }

    // ── Sub-step geometry (all in working-plane local 2-D) ─────────────────

    /// Last vertex in local 2-D plus its Z (every vertex shares the plane).
    fn last_local(&self) -> Option<(DVec2, f64)> {
        let last = self.plane.to_local(*self.vertices.last()?);
        Some((DVec2::new(last.x, last.y), last.z))
    }

    fn local2(&self, pt: DVec3) -> DVec2 {
        let p = self.plane.to_local(pt);
        DVec2::new(p.x, p.y)
    }

    fn tangent2(&self) -> DVec2 {
        self.last_tangent
            .filter(|t| t.length_squared() > 1e-12)
            .unwrap_or(DVec2::X)
    }

    fn arc_for(&self, sub: Sub, a: DVec2, p: DVec2) -> Option<(DVec2, f64)> {
        arc_for_dir(sub, a, p, self.last_tangent)
    }

    /// Land a segment ending at local `e` with `bulge`, publish it, and
    /// return to the regular next-point step.
    fn push_segment(&mut self, e: DVec2, z: f64, bulge: f64) -> CmdResult {
        let last_idx = self.vertices.len() - 1;
        let a = self.local2(self.vertices[last_idx]);
        self.bulges[last_idx] = bulge;
        self.last_tangent = exit_tangent(DVec3::new(a.x, a.y, z), DVec3::new(e.x, e.y, z), bulge);
        self.sub = Sub::None;
        self.push_vertex(self.plane.to_world(DVec3::new(e.x, e.y, z)))
    }

    /// Append a vertex (bulge/width of the segment *into* it are already set
    /// on the previous entry) and publish.
    fn push_vertex(&mut self, pt: DVec3) -> CmdResult {
        if !self.vertices.is_empty() {
            let last = self.widths.len() - 1;
            self.widths[last] = self.cur_width;
            // The end width flows into the next segment's start width.
            self.cur_width.0 = self.cur_width.1;
        }
        self.vertices.push(pt);
        self.bulges.push(0.0);
        self.widths.push(self.cur_width);
        // Publish to the document as soon as the polyline has a segment so it
        // becomes snappable while the rest is drawn. (#119)
        if self.vertices.len() >= 2 {
            self.sync_live(false, false)
        } else {
            CmdResult::NeedPoint
        }
    }

    /// The value a typed scalar sub-step reads: degrees for an angle step, a
    /// length otherwise.
    fn typed_scalar(&self, text: &str) -> Option<f64> {
        if self.sub.is_angle() {
            crate::entities::common::parse_typed_angle(text.trim()).map(f64::to_degrees)
        } else {
            crate::entities::common::parse_typed_length(text.trim())
        }
    }

    /// The end and bulge of the segment a typed value completes: a length along
    /// the tangent, or an arc about a centre by angle or chord length. The commit
    /// and the typed preview both build the segment from here.
    fn scalar_segment(&self, value: f64) -> Option<(DVec2, f64)> {
        let (a, _) = self.last_local()?;
        match self.sub {
            Sub::Length => Some((a + self.tangent2() * value, 0.0)),
            Sub::ArcCenterAngle { c } => {
                let sweep = DVec2::new(value.to_radians(), 0.0);
                self.arc_for(Sub::ArcCenterAngle { c }, a, sweep)
            }
            Sub::ArcCenterLength { c } => {
                self.arc_for(Sub::ArcCenterLength { c }, a, DVec2::new(value, 0.0))
            }
            _ => None,
        }
    }

    /// A typed value for a scalar sub-step. Widths are lengths ≥ 0; the angle
    /// steps read degrees (positive = counter-clockwise); Length is a positive
    /// distance along the tangent.
    fn on_scalar(&mut self, value: f64) -> Option<CmdResult> {
        if !value.is_finite() {
            return None;
        }
        let (_, z) = self.last_local()?;
        match self.sub {
            Sub::WidthStart { half } => {
                if value < 0.0 {
                    return None;
                }
                let start = if half { value * 2.0 } else { value };
                self.sub = Sub::WidthEnd { half, start };
                Some(CmdResult::NeedPoint)
            }
            Sub::WidthEnd { half, start } => {
                if value < 0.0 {
                    return None;
                }
                let end = if half { value * 2.0 } else { value };
                self.cur_width = (start, end);
                super::super::defaults::set_pline_width(end);
                self.sub = Sub::None;
                Some(CmdResult::NeedPoint)
            }
            Sub::Length => {
                // Only a positive length: the preview (which sees the DYN
                // point, not the typed sign) shows the same segment as this
                // commit, so a backward length cannot be previewed honestly.
                if value <= 1e-9 {
                    return Some(CmdResult::ReportError(
                        "Length must be greater than zero.".into(),
                    ));
                }
                let (e, bulge) = self.scalar_segment(value)?;
                Some(self.push_segment(e, z, bulge))
            }
            Sub::ArcAngle => {
                let angle = value.to_radians();
                if angle.abs() < 1e-9 || angle.abs() >= std::f64::consts::TAU {
                    return None;
                }
                self.sub = Sub::ArcAngleEnd { angle };
                Some(CmdResult::NeedPoint)
            }
            Sub::ArcAngleRadius { angle } => {
                if value <= 0.0 {
                    return None;
                }
                self.sub = Sub::ArcAngleRadiusDir { angle, r: value };
                Some(CmdResult::NeedPoint)
            }
            Sub::ArcCenterAngle { .. } | Sub::ArcCenterLength { .. } => {
                let (e, bulge) = self.scalar_segment(value)?;
                Some(self.push_segment(e, z, bulge))
            }
            Sub::ArcRadius => {
                if value <= 0.0 {
                    return None;
                }
                self.sub = Sub::ArcRadiusEnd { r: value };
                Some(CmdResult::NeedPoint)
            }
            Sub::ArcRadiusAngle { r } => {
                let angle = value.to_radians();
                if angle.abs() < 1e-9 || angle.abs() >= std::f64::consts::TAU {
                    return None;
                }
                self.sub = Sub::ArcRadiusAngleDir { r, angle };
                Some(CmdResult::NeedPoint)
            }
            _ => None,
        }
    }

    /// Leave the current sub-step without placing anything.
    fn leave_sub(&mut self) -> CmdResult {
        self.sub = Sub::None;
        CmdResult::NeedPoint
    }

    /// Rubber-band wire for the arc a → e with `bulge` (falls back to a line
    /// for a degenerate bulge).
    fn arc_wire(&self, a: DVec2, e: DVec2, z: f64, bulge: f64) -> WireModel {
        let last = DVec3::new(a.x, a.y, z);
        let pt = DVec3::new(e.x, e.y, z);
        let mut pts: Vec<[f64; 3]> = Vec::new();
        let mut tangent_geom = None;
        if bulge.abs() >= 1e-9 && (e - a).length_squared() >= 1e-12 {
            if let Some(arc) =
                crate::entities::common::BulgeArc::from_bulge([a.x, a.y], [e.x, e.y], bulge)
            {
                for s in arc.tessellate_angle(std::f64::consts::TAU / 64.0) {
                    pts.push([s[0], s[1], last.z]);
                }
                let (sa, ea) = if arc.sweep >= 0.0 {
                    (arc.start_angle, arc.end_angle)
                } else {
                    (arc.end_angle, arc.start_angle)
                };
                let world_center = self
                    .plane
                    .to_world(DVec3::new(arc.center[0], arc.center[1], z));
                if arc.radius > 0.0
                    && arc.radius.is_finite()
                    && arc.radius <= 1e6
                    && sa.is_finite()
                    && ea.is_finite()
                {
                    tangent_geom = Some(TangentGeom::Arc {
                        center: world_center.to_array(),
                        axis_x: self.plane.x.to_array(),
                        axis_y: self.plane.y.to_array(),
                        radius: arc.radius,
                        start_angle: sa,
                        end_angle: ea,
                    });
                }
            } else {
                pts.extend_from_slice(&arc_sample_points(last, bulge, pt, 64));
            }
        } else {
            pts.push([last.x, last.y, last.z]);
            pts.push([pt.x, pt.y, pt.z]);
        }
        let world_points = pts
            .into_iter()
            .map(|point| self.plane.to_world(DVec3::from_array(point)).to_array())
            .collect();
        let mut wire = WireModel::solid_f64(
            "rubber_band".into(),
            world_points,
            WireModel::PREVIEW,
            false,
        );
        if let Some(tg) = tangent_geom {
            wire.tangent_geoms.push(tg);
        }
        wire
    }

    fn line_wire(&self, a: DVec2, e: DVec2, z: f64) -> WireModel {
        let a = self.plane.to_world(DVec3::new(a.x, a.y, z));
        let e = self.plane.to_world(DVec3::new(e.x, e.y, z));
        WireModel::solid_f64(
            "rubber_band".into(),
            vec![a.to_array(), e.to_array()],
            WireModel::PREVIEW,
            false,
        )
    }
}

// ── Arc geometry helpers ───────────────────────────────────────────────────

/// Sign for an arc whose direction is not fixed by its definition
/// (CEnter / Radius endpoints, chord length): bend the way the previous
/// segment was heading so the polyline flows on, else counter-clockwise.
fn free_arc_sign(last_tangent: Option<DVec2>, a: DVec2, e: DVec2) -> f64 {
    let chord = e - a;
    let cross = match last_tangent {
        Some(t) => t.perp_dot(chord),
        None => 1.0,
    };
    if cross < 0.0 {
        -1.0
    } else {
        1.0
    }
}

/// Whether two PLINE points are the same point. The test is against the
/// rounding of their own coordinates, not a fixed length, so a micrometre arc
/// is not mistaken for a point.
fn same_point(a: DVec2, b: DVec2) -> bool {
    (b - a).length() <= 4.0 * f64::EPSILON * a.abs().max(b.abs()).max_element()
}

/// The bulge for travel along `arc` that starts at `from`, one of its ends. The
/// arc's angles give the sweep; whichever end `from` sits at decides the
/// direction.
fn bulge_of_arc(arc: &KernelArc, from: DVec2) -> f64 {
    let centre = DVec2::from(arc.centre);
    let sweep = (arc.end_angle - arc.start_angle).rem_euclid(std::f64::consts::TAU);
    let from_angle = (from - centre).to_angle();
    let gap = |angle: f64| {
        let turn = (angle - from_angle).rem_euclid(std::f64::consts::TAU);
        turn.min(std::f64::consts::TAU - turn)
    };
    let direction = if gap(arc.start_angle) <= gap(arc.end_angle) {
        1.0
    } else {
        -1.0
    };
    (direction * sweep / 4.0).tan()
}

/// Endpoint of the arc about `c` starting at `a` with signed `sweep`.
fn rotate_about(c: DVec2, a: DVec2, sweep: f64) -> DVec2 {
    let (sn, cs) = sweep.sin_cos();
    let v = a - c;
    c + DVec2::new(v.x * cs - v.y * sn, v.x * sn + v.y * cs)
}

/// Resolve the arc an arc sub-step describes (PLINE, VPCLIP) from `a` for a
/// candidate `cursor`/point `p`, after a segment leaving along
/// `last_tangent`: `(endpoint, bulge)`. `None` when the geometry is
/// degenerate for that input (e.g. a chord longer than the diameter).
pub(crate) fn arc_for(
    sub: Sub,
    a: DVec2,
    p: DVec2,
    last_tangent: Option<Vec2>,
) -> Option<(DVec2, f64)> {
    arc_for_dir(sub, a, p, last_tangent.map(|t| t.as_dvec2()))
}

/// [`arc_for`] with the continuation direction in full precision (PLINE).
fn arc_for_dir(sub: Sub, a: DVec2, p: DVec2, last_tangent: Option<DVec2>) -> Option<(DVec2, f64)> {
    let sweep_ok = |s: f64| s.abs() > 1e-9 && s.abs() < std::f64::consts::TAU;
    match sub {
        Sub::ArcAngleEnd { angle } if sweep_ok(angle) => {
            if same_point(a, p) {
                return None;
            }
            Some((p, (angle / 4.0).tan()))
        }
        Sub::ArcAngleCenter { angle } if sweep_ok(angle) => {
            if same_point(a, p) {
                return None;
            }
            Some((rotate_about(p, a, angle), (angle / 4.0).tan()))
        }
        Sub::ArcAngleRadiusDir { angle, r } if sweep_ok(angle) && r > 0.0 => {
            let dir = (p - a).try_normalize()?;
            let chord = 2.0 * r * (angle.abs() * 0.5).sin();
            Some((a + dir * chord, (angle / 4.0).tan()))
        }
        Sub::ArcCenterEnd { c } => {
            if same_point(a, c) {
                return None;
            }
            let r = (a - c).length();
            let dir = (p - c).try_normalize()?;
            let e = c + dir * r;
            // Angles about the centre, from vectors that start there.
            let start = (a - c).y.atan2((a - c).x);
            let end = dir.y.atan2(dir.x);
            let sign = free_arc_sign(last_tangent, a, e);
            let mut sweep = (end - start).rem_euclid(std::f64::consts::TAU);
            if sign < 0.0 {
                sweep -= std::f64::consts::TAU;
            }
            if !sweep_ok(sweep) {
                return None;
            }
            Some((e, (sweep / 4.0).tan()))
        }
        Sub::ArcCenterAngle { c } => {
            // `p` carries the typed angle in `x`.
            let angle = p.x;
            if same_point(a, c) || !sweep_ok(angle) {
                return None;
            }
            Some((rotate_about(c, a, angle), (angle / 4.0).tan()))
        }
        Sub::ArcCenterLength { c } => {
            // `p` carries the typed chord length in `x`.
            let len = p.x;
            if same_point(a, c) {
                return None;
            }
            let r = (a - c).length();
            if len <= 0.0 || len > 2.0 * r {
                return None;
            }
            let sweep = 2.0 * (len / (2.0 * r)).asin();
            // Minor arc; bend on the side the previous segment favours.
            let e_ccw = rotate_about(c, a, sweep);
            let sign = free_arc_sign(last_tangent, a, e_ccw);
            let sweep = sweep * sign;
            Some((rotate_about(c, a, sweep), (sweep / 4.0).tan()))
        }
        Sub::ArcDirectionEnd { dir } => {
            if same_point(a, p) {
                return None;
            }
            Some((p, compute_bulge(a, dir, p)))
        }
        Sub::ArcRadiusEnd { r } if r > 0.0 => {
            if same_point(a, p) {
                return None;
            }
            // The minor arc on the chord (None when the chord exceeds the diameter).
            let minor = geom2d::arc_sweep_from_chord(r, (p - a).length())?;
            let sweep = minor * free_arc_sign(last_tangent, a, p);
            Some((p, (sweep / 4.0).tan()))
        }
        Sub::ArcRadiusAngleDir { r, angle } if r > 0.0 && sweep_ok(angle) => {
            let dir = (p - a).try_normalize()?;
            let chord = 2.0 * r * (angle.abs() * 0.5).sin();
            Some((a + dir * chord, (angle / 4.0).tan()))
        }
        // The single arc through the picked point; a point on the chord is a
        // straight segment (bulge 0).
        Sub::ArcSecondEnd { s } => Some((
            p,
            bulge_through_point(a.to_array(), s.to_array(), p.to_array())?,
        )),
        _ => None,
    }
}

/// Compute the bulge for the arc from `a` to `b` that is tangent to `tangent` at `a`.
/// Returns 0.0 if the points are coincident or the tangent is parallel to the chord.
pub(crate) fn compute_bulge(a: DVec2, tangent: DVec2, b: DVec2) -> f64 {
    if same_point(a, b) {
        return 0.0;
    }
    // Solved with `a` at the origin, so the arc keeps its precision far from it.
    match geom2d::arc_from_start_tangent(
        [0.0, 0.0],
        tangent.to_array(),
        (b - a).to_array(),
        false,
    ) {
        Some(arc) => bulge_of_arc(&arc, DVec2::ZERO),
        None => 0.0,
    }
}

/// Exit tangent of the segment `a` → `b` with `bulge` (0 = straight line):
/// the chord direction rotated by half the arc sweep (the chord bisects the
/// entry/exit tangents of a bulge arc). Used to restore tangent continuity
/// after Undo pops a segment.
pub(crate) fn seg_exit_tangent(a: DVec3, b: DVec3, bulge: f64) -> Option<Vec2> {
    exit_tangent(a, b, bulge).map(|t| t.as_vec2())
}

/// [`seg_exit_tangent`] in full precision (PLINE).
fn exit_tangent(a: DVec3, b: DVec3, bulge: f64) -> Option<DVec2> {
    // Only a chord of no length has no direction, judged against the rounding
    // of its own coordinates. A short chord still has one (DU1-003).
    let (start, end) = (DVec2::new(a.x, a.y), DVec2::new(b.x, b.y));
    if same_point(start, end) {
        return None;
    }
    let d = end - start;
    // Full sweep is 4·atan(bulge); the exit tangent sits half that past the chord.
    let ang = d.y.atan2(d.x) + 2.0 * bulge.atan();
    Some(DVec2::new(ang.cos(), ang.sin()))
}

/// Update `tangent` after an arc segment described by `bulge` from `a` to `b`.
pub(crate) fn update_tangent_after_arc(tangent: &mut Option<Vec2>, bulge: f64) {
    let mut precise = tangent.map(|t| t.as_dvec2());
    turn_tangent(&mut precise, bulge);
    *tangent = precise.map(|t| t.as_vec2());
}

/// [`update_tangent_after_arc`] in full precision (PLINE).
fn turn_tangent(tangent: &mut Option<DVec2>, bulge: f64) {
    let Some(t) = *tangent else {
        return;
    };
    // The arc sweeps theta = 4*atan(bulge) radians, so the exit tangent is
    // the entry tangent rotated by that angle.
    let theta = 4.0 * bulge.atan();
    let (sin_t, cos_t) = theta.sin_cos();
    *tangent =
        Some(DVec2::new(t.x * cos_t - t.y * sin_t, t.x * sin_t + t.y * cos_t).normalize_or_zero());
}

/// Sample a circular arc defined by bulge into `n` line-segment points.
/// Returns the sampled [x, y, z] points (uses `z` from `a`).
pub(crate) fn arc_sample_points(a: DVec3, bulge: f64, b: DVec3, n: usize) -> Vec<[f64; 3]> {
    // The kernel's bulge arc stays in f64, so a preview is the same curve
    // the commit uses (DU1-007).
    let start = [a.x, a.y];
    let end = [b.x, b.y];
    let Some(arc) = geom2d::BulgeArc::from_bulge(start, end, bulge) else {
        return vec![[a.x, a.y, a.z], [b.x, b.y, b.z]];
    };
    (0..=n)
        .map(|i| {
            let [x, y] = arc.sample(i as f64 / n as f64);
            [x, y, a.z]
        })
        .collect()
}

// ── CadCommand impl ────────────────────────────────────────────────────────

impl PlineCommand {
    /// Whether Close makes a closed shape: a straight loop needs three points (two
    /// points doubled back are not a shape); an arc loop closes from two.
    fn can_close(&self) -> bool {
        self.vertices.len() >= 3 || (self.vertices.len() == 2 && matches!(self.mode, SegMode::Arc))
    }

    /// Close the polyline: in Arc mode the closing segment is an arc tangent
    /// to the last segment (CLose in commercial solutions), in Line mode a straight one.
    fn close(&mut self) -> CmdResult {
        if !self.can_close() {
            let message = match self.mode {
                SegMode::Line => {
                    crate::t!("Close needs at least three points for a straight shape.")
                }
                SegMode::Arc => crate::t!("Close needs at least two points."),
            };
            return CmdResult::ReportError(message.into_owned());
        }
        let last_idx = self.vertices.len() - 1;
        let a = self.local2(self.vertices[last_idx]);
        let first = self.local2(self.vertices[0]);
        self.bulges[last_idx] = match self.mode {
            SegMode::Line => 0.0,
            SegMode::Arc => compute_bulge(a, self.tangent2(), first),
        };
        self.widths[last_idx] = self.cur_width;
        self.sub = Sub::None;
        self.sync_live(true, true)
    }

    fn width_prompt(&self, half: bool, ending: bool, default: f64) -> String {
        let shown = crate::entities::common::format_length(if half { default * 0.5 } else { default });
        match (half, ending) {
            (false, false) => t!("PLINE  Specify starting width <%{w}>:", w = shown),
            (false, true) => t!("PLINE  Specify ending width <%{w}>:", w = shown),
            (true, false) => t!("PLINE  Specify starting half-width <%{w}>:", w = shown),
            (true, true) => t!("PLINE  Specify ending half-width <%{w}>:", w = shown),
        }
        .into_owned()
    }
}

impl CadCommand for PlineCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "PLINE"
    }

    fn prompt(&self) -> String {
        if self.vertices.is_empty() {
            return t!("PLINE  Specify start point:").into_owned();
        }
        match self.sub {
            Sub::None => match self.mode {
                SegMode::Line => t!("PLINE (Line)  Specify next point:").into_owned(),
                SegMode::Arc => t!("PLINE (Arc)  Specify endpoint of arc:").into_owned(),
            },
            Sub::WidthStart { half } => self.width_prompt(half, false, self.cur_width.0),
            Sub::WidthEnd { half, start } => self.width_prompt(half, true, start),
            Sub::Length => t!("PLINE  Specify length of line:").into_owned(),
            Sub::ArcAngle | Sub::ArcCenterAngle { .. } | Sub::ArcRadiusAngle { .. } => {
                t!("PLINE  Specify included angle:").into_owned()
            }
            Sub::ArcAngleEnd { .. }
            | Sub::ArcCenterEnd { .. }
            | Sub::ArcDirectionEnd { .. }
            | Sub::ArcRadiusEnd { .. }
            | Sub::ArcSecondEnd { .. } => t!("PLINE  Specify endpoint of arc:").into_owned(),
            Sub::ArcAngleCenter { .. } | Sub::ArcCenter => {
                t!("PLINE  Specify center point of arc:").into_owned()
            }
            Sub::ArcAngleRadius { .. } | Sub::ArcRadius => {
                t!("PLINE  Specify radius of arc:").into_owned()
            }
            Sub::ArcAngleRadiusDir { .. } | Sub::ArcRadiusAngleDir { .. } => {
                t!("PLINE  Specify direction of chord for arc:").into_owned()
            }
            Sub::ArcCenterLength { .. } => t!("PLINE  Specify length of chord:").into_owned(),
            Sub::ArcDirection => {
                t!("PLINE  Specify tangent direction for the start point of arc:").into_owned()
            }
            Sub::ArcSecond => t!("PLINE  Specify second point on arc:").into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.vertices.is_empty() {
            return Vec::new();
        }
        let can_close = self.can_close();
        match self.sub {
            // The keyword sets of commercial solutions, in their order.
            Sub::None => match self.mode {
                SegMode::Line => {
                    let mut opts = vec![CmdOption::new("Arc", "A")];
                    if can_close {
                        opts.push(CmdOption::new("Close", "C"));
                    }
                    opts.extend([
                        CmdOption::new("Halfwidth", "H"),
                        CmdOption::new("Length", "L"),
                        CmdOption::new("Undo", "U"),
                        CmdOption::new("Width", "W"),
                        CmdOption::enter("Done"),
                    ]);
                    opts
                }
                SegMode::Arc => {
                    let mut opts = vec![
                        CmdOption::new("Angle", "A"),
                        CmdOption::new("CEnter", "CE"),
                    ];
                    if can_close {
                        opts.push(CmdOption::new("CLose", "CL"));
                    }
                    opts.extend([
                        CmdOption::new("Direction", "D"),
                        CmdOption::new("Halfwidth", "H"),
                        CmdOption::new("Line", "L"),
                        CmdOption::new("Radius", "R"),
                        CmdOption::new("Second pt", "S"),
                        CmdOption::new("Undo", "U"),
                        CmdOption::new("Width", "W"),
                        CmdOption::enter("Done"),
                    ]);
                    opts
                }
            },
            Sub::WidthStart { half } => {
                let d = if half { self.cur_width.0 * 0.5 } else { self.cur_width.0 };
                vec![CmdOption::enter(&format!("<{}>", crate::entities::common::format_length(d)))]
            }
            Sub::WidthEnd { half, start } => {
                let d = if half { start * 0.5 } else { start };
                vec![CmdOption::enter(&format!("<{}>", crate::entities::common::format_length(d)))]
            }
            Sub::ArcAngleEnd { .. } => vec![
                CmdOption::new("CEnter", "CE"),
                CmdOption::new("Radius", "R"),
            ],
            Sub::ArcCenterEnd { .. } => vec![
                CmdOption::new("Angle", "A"),
                CmdOption::new("Length", "L"),
            ],
            Sub::ArcRadiusEnd { .. } => vec![CmdOption::new("Angle", "A")],
            _ => Vec::new(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if self.vertices.is_empty() {
            return self.push_vertex(pt);
        }
        let Some((a, z)) = self.last_local() else {
            return CmdResult::NeedPoint;
        };
        let p = self.local2(pt);

        match self.sub {
            Sub::None => {}
            // A picked point at a typed-value prompt reads as the distance
            // (or angle) from the last vertex, as commercial solutions allow.
            sub if sub.is_scalar() => {
                let value = if sub.is_angle() {
                    (p - a).y.atan2((p - a).x).to_degrees()
                } else {
                    (p - a).length()
                };
                return self.on_scalar(value).unwrap_or(CmdResult::NeedPoint);
            }
            Sub::ArcCenter => {
                if (p - a).length_squared() < 1e-12 {
                    return CmdResult::NeedPoint;
                }
                self.sub = Sub::ArcCenterEnd { c: p };
                return CmdResult::NeedPoint;
            }
            Sub::ArcDirection => {
                let Some(dir) = (p - a).try_normalize() else {
                    return CmdResult::NeedPoint;
                };
                self.sub = Sub::ArcDirectionEnd { dir };
                return CmdResult::NeedPoint;
            }
            Sub::ArcSecond => {
                if (p - a).length_squared() < 1e-12 {
                    return CmdResult::NeedPoint;
                }
                self.sub = Sub::ArcSecondEnd { s: p };
                return CmdResult::NeedPoint;
            }
            sub => {
                // Endpoint / centre / chord-direction pick that completes an arc.
                return match self.arc_for(sub, a, p) {
                    Some((e, bulge)) => self.push_segment(e, z, bulge),
                    None => CmdResult::ReportError(
                        crate::t!("Arc cannot be built from these points or values.").into_owned(),
                    ),
                };
            }
        }

        // A repeated point would make a zero-length segment: the prompt repeats.
        if same_point(a, p) {
            return CmdResult::NeedPoint;
        }
        let last_idx = self.vertices.len() - 1;
        let bulge = match self.mode {
            SegMode::Line => {
                let d = p - a;
                if d.length_squared() > 1e-10 {
                    self.last_tangent = Some(d.normalize());
                }
                0.0
            }
            SegMode::Arc => {
                let bulge = compute_bulge(a, self.tangent2(), p);
                self.last_tangent =
                    exit_tangent(DVec3::new(a.x, a.y, z), DVec3::new(p.x, p.y, z), bulge);
                bulge
            }
        };
        self.bulges[last_idx] = bulge;

        // A point landing back on the FIRST vertex (endpoint snap) closes the
        // polyline instead of stacking a duplicate vertex there — the segment
        // bulge just computed above already describes the closing segment
        // (#421). Line mode needs two real segments first so a doubled-back
        // line isn't "closed"; an arc segment closes from two vertices.
        if let Some(first) = self.vertices.first() {
            let d2 = (pt.x - first.x).powi(2) + (pt.y - first.y).powi(2);
            if self.can_close() && d2 < 1e-12 {
                self.widths[last_idx] = self.cur_width;
                return self.sync_live(true, true);
            }
        }

        self.push_vertex(pt)
    }

    fn set_live_handle(&mut self, handle: Handle) {
        self.live_handle = Some(handle);
    }

    /// The last committed segment's direction in world space: its chord for a line,
    /// its end tangent for an arc (`last_tangent` tracks both, and undo restores it).
    fn last_segment_direction(&self) -> Option<DVec3> {
        let t = self.last_tangent.filter(|t| t.length_squared() > 1e-12)?;
        Some(self.plane.to_world(DVec3::new(t.x, t.y, 0.0)) - self.plane.origin)
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.sub {
            // Enter keeps the offered default width.
            Sub::WidthStart { half } => {
                let start = self.cur_width.0;
                self.sub = Sub::WidthEnd { half, start };
                return CmdResult::NeedPoint;
            }
            Sub::WidthEnd { start, .. } => {
                self.cur_width = (start, start);
                super::super::defaults::set_pline_width(start);
                return self.leave_sub();
            }
            // Enter at any other sub-prompt backs out of it.
            Sub::None => {}
            _ => return self.leave_sub(),
        }
        // Every landed vertex is already published into the live document
        // entity. Finishing must only close its history/command state; replacing
        // the identical polyline again would advance geometry_epoch and make
        // large drawings do another cache/GPU patch for no visual change.
        match self.live_handle {
            Some(handle) => CmdResult::FinalizeLiveEntity(handle),
            None => CmdResult::Cancel,
        }
    }

    fn enter_accepts_default_start(&self) -> bool {
        self.vertices.is_empty()
    }

    fn on_escape(&mut self) -> CmdResult {
        // Escape inside a keyword sub-prompt returns to the next-point step;
        // a second Escape ends the command keeping what is drawn.
        if self.sub != Sub::None {
            return self.leave_sub();
        }
        match self.live_handle {
            Some(handle) => CmdResult::FinalizeLiveEntity(handle),
            None => CmdResult::Cancel,
        }
    }

    fn on_space_change(&mut self) -> CmdResult {
        match self.live_handle {
            Some(handle) => CmdResult::FinalizeLiveEntity(handle),
            None => CmdResult::Cancel,
        }
    }

    fn wants_text_input(&self) -> bool {
        // Keywords once the first point is placed; typed values in the
        // scalar sub-steps.
        !self.vertices.is_empty()
    }

    fn point_step_accepts_keywords(&self) -> bool {
        // Each segment is a point pick that also accepts keywords, so the
        // polar dynamic-input distance/angle stays visible. Scalar sub-steps
        // are pure typed-value prompts.
        !self.vertices.is_empty() && !self.sub.is_scalar()
    }

    fn dyn_field(&self) -> crate::command::DynField {
        use crate::command::DynField;
        match self.sub {
            Sub::WidthStart { .. } | Sub::WidthEnd { .. } => DynField::Scalar,
            Sub::Length | Sub::ArcRadius | Sub::ArcAngleRadius { .. } | Sub::ArcCenterLength { .. } => {
                DynField::Distance
            }
            sub if sub.is_angle() => DynField::Angle,
            _ => DynField::Point,
        }
    }

    fn dyn_commit_as_text(&self) -> bool {
        self.sub.is_scalar()
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        let (a, _) = self.last_local()?;
        let p = self.local2(cursor);
        match self.sub {
            // Length: the distance a click commits along the continuation.
            Sub::Length => Some((p - a).length()),
            Sub::ArcRadius | Sub::ArcAngleRadius { .. } | Sub::ArcCenterLength { .. } => {
                Some((p - a).length())
            }
            _ => None,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let upper = text.trim().to_uppercase();
        if self.vertices.is_empty() {
            return None;
        }
        // Keywords valid at any step: Undo backs out of a sub-prompt first,
        // then pops vertices.
        match upper.as_str() {
            "U" | "UNDO" => {
                return Some(if self.sub != Sub::None {
                    self.leave_sub()
                } else {
                    self.undo_last_vertex()
                });
            }
            _ => {}
        }
        match self.sub {
            Sub::None => match (self.mode, upper.as_str()) {
                (_, "W" | "WIDTH") => {
                    self.sub = Sub::WidthStart { half: false };
                    Some(CmdResult::NeedPoint)
                }
                (_, "H" | "HALFWIDTH") => {
                    self.sub = Sub::WidthStart { half: true };
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Line, "A" | "ARC") => {
                    self.mode = SegMode::Arc;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Line, "C" | "CLOSE") => Some(self.close()),
                (SegMode::Line, "L" | "LENGTH") => {
                    self.sub = Sub::Length;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Arc, "L" | "LINE") => {
                    self.mode = SegMode::Line;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Arc, "A" | "ANGLE") => {
                    self.sub = Sub::ArcAngle;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Arc, "CE" | "CENTER" | "CENTRE") => {
                    self.sub = Sub::ArcCenter;
                    Some(CmdResult::NeedPoint)
                }
                // Commercial solutions want CL in arc mode; a bare C is accepted as well.
                (SegMode::Arc, "CL" | "C" | "CLOSE") => Some(self.close()),
                (SegMode::Arc, "D" | "DIRECTION") => {
                    self.sub = Sub::ArcDirection;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Arc, "R" | "RADIUS") => {
                    self.sub = Sub::ArcRadius;
                    Some(CmdResult::NeedPoint)
                }
                (SegMode::Arc, "S" | "SECOND" | "SECONDPT") => {
                    self.sub = Sub::ArcSecond;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Sub::ArcAngleEnd { angle } => match upper.as_str() {
                "CE" | "CENTER" | "CENTRE" => {
                    self.sub = Sub::ArcAngleCenter { angle };
                    Some(CmdResult::NeedPoint)
                }
                "R" | "RADIUS" => {
                    self.sub = Sub::ArcAngleRadius { angle };
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Sub::ArcCenterEnd { c } => match upper.as_str() {
                "A" | "ANGLE" => {
                    self.sub = Sub::ArcCenterAngle { c };
                    Some(CmdResult::NeedPoint)
                }
                "L" | "LENGTH" => {
                    self.sub = Sub::ArcCenterLength { c };
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Sub::ArcRadiusEnd { r } => match upper.as_str() {
                "A" | "ANGLE" => {
                    self.sub = Sub::ArcRadiusAngle { r };
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            sub if sub.is_scalar() => {
                let value = self.typed_scalar(text)?;
                self.on_scalar(value)
            }
            _ => None,
        }
    }

    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        if !self.sub.is_scalar() {
            return None;
        }
        // The segment on_scalar commits for this value. A value that completes no
        // segment, or a non-positive length, previews nothing: its commit reports it.
        let (a, z) = self.last_local()?;
        let wire = match self.typed_scalar(text).filter(|value| value.is_finite()) {
            Some(value) if matches!(self.sub, Sub::Length) && value <= 1e-9 => None,
            Some(value) => self
                .scalar_segment(value)
                .map(|(e, bulge)| self.arc_wire(a, e, z, bulge)),
            None => None,
        };
        Some(wire.into_iter().collect())
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        // Ctrl+Z while drawing steps back one vertex; with nothing placed
        // yet the document undo takes over.
        if self.vertices.is_empty() {
            None
        } else if self.sub != Sub::None {
            Some(self.leave_sub())
        } else {
            Some(self.undo_last_vertex())
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        // The committed vertices already render as a real document entity, so
        // the preview is just the pending segment from the last vertex to the
        // cursor. (#119)
        let (a, z) = self.last_local()?;
        let p = self.local2(pt);
        match self.sub {
            Sub::None => match self.mode {
                SegMode::Line => Some(self.line_wire(a, p, z)),
                SegMode::Arc => {
                    let bulge = compute_bulge(a, self.tangent2(), p);
                    Some(self.arc_wire(a, p, z, bulge))
                }
            },
            // The continuation line: the same segment a click or a typed length
            // commits (the cursor's distance laid along the tangent).
            Sub::Length => {
                let e = a + self.tangent2() * (p - a).length();
                Some(self.line_wire(a, e, z))
            }
            // Picks that only fix a centre / direction / second point show
            // the radius / tangent / chord line to the cursor.
            Sub::ArcCenter | Sub::ArcDirection | Sub::ArcSecond | Sub::ArcAngleCenter { .. } => {
                match self.arc_for(self.sub, a, p) {
                    Some((e, bulge)) => Some(self.arc_wire(a, e, z, bulge)),
                    None => Some(self.line_wire(a, p, z)),
                }
            }
            sub if sub.is_scalar() => None,
            // A completing pick that defines no arc previews nothing, as its commit refuses it.
            sub => self
                .arc_for(sub, a, p)
                .map(|(e, bulge)| self.arc_wire(a, e, z, bulge)),
        }
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["PLINE"] });  // PlineCommand

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_line_and_arc_previews_match_committed_vertices() {
        // Near the specified survey point, .6875 = 11/16 and .125 = 1/8
        // keep the picked ends exactly representable by the double-single pair.
        let start = DVec3::new(512345.6875, 3456789.125, 0.0);
        let end = start + DVec3::X * 4.0;
        for arc_mode in [false, true] {
            let mut command = PlineCommand::new();
            assert!(matches!(command.on_point(start), CmdResult::NeedPoint));
            if arc_mode {
                command.on_text_input("A");
                command.on_text_input("A");
                command.on_text_input("180");
            }
            let preview = command.on_mouse_move(end).expect("pending segment");
            let polyline = entity_of(command.on_point(end));
            let source: Vec<[f64; 3]> = if arc_mode {
                let arc = geom2d::BulgeArc::from_bulge(
                    [start.x, start.y],
                    [end.x, end.y],
                    polyline.vertices[0].bulge,
                )
                .expect("committed semicircle");
                arc.tessellate_angle(std::f64::consts::TAU / 64.0)
                    .into_iter()
                    .map(|[x, y]| [x, y, start.z])
                    .collect()
            } else {
                vec![start.to_array(), end.to_array()]
            };
            assert_eq!(preview.points.len(), source.len());
            assert_eq!(preview.points_low.len(), source.len());
            let shown: Vec<DVec3> = preview
                .points
                .iter()
                .zip(&preview.points_low)
                .map(|(high, low)| {
                    DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from))
                })
                .collect();
            for (point, expected) in shown.iter().zip(source) {
                assert!(point.abs_diff_eq(DVec3::from_array(expected), 1e-6));
            }
            for (point, vertex) in [shown[0], shown[shown.len() - 1]]
                .into_iter()
                .zip(&polyline.vertices)
            {
                let committed =
                    DVec3::new(vertex.location.x, vertex.location.y, polyline.elevation);
                assert!(point.abs_diff_eq(committed, 1e-9));
            }
        }
    }

    /// DU1-003: a short chord still has an exit direction. Only a chord of no
    /// length is refused, so a 1e-6 segment keeps its tangent.
    #[test]
    fn du1_003_a_short_bulge_segment_keeps_its_exit_tangent() {
        let exit = seg_exit_tangent(DVec3::ZERO, DVec3::new(1.0e-6, 0.0, 0.0), 0.5)
            .expect("a short chord has a direction");
        let theta = 2.0 * 0.5_f64.atan();
        assert!((exit.x as f64 - theta.cos()).abs() < 1e-6);
        assert!((exit.y as f64 - theta.sin()).abs() < 1e-6);
        assert!(seg_exit_tangent(DVec3::ZERO, DVec3::ZERO, 0.5).is_none());
    }

    /// DU1-007: the arc a preview samples is the kernel's bulge arc, with its
    /// end points at the kernel's own sample ends.
    #[test]
    fn du1_007_arc_samples_are_the_kernel_bulge_arc() {
        let a = DVec3::new(0.0, 0.0, 3.0);
        let b = DVec3::new(2.0, 0.0, 3.0);
        let points = arc_sample_points(a, 0.5, b, 16);
        assert_eq!(points.len(), 17);
        let arc = geom2d::BulgeArc::from_bulge([0.0, 0.0], [2.0, 0.0], 0.5)
            .expect("the kernel recovers the arc");
        let first = arc.sample(0.0);
        let last = arc.sample(1.0);
        assert!((points[0][0] as f64 - first[0]).abs() < 1e-6);
        assert!((points[0][1] as f64 - first[1]).abs() < 1e-6);
        assert!((points[16][0] as f64 - last[0]).abs() < 1e-6);
        assert!((points[16][1] as f64 - last[1]).abs() < 1e-6);
        assert!(points.iter().all(|p| p[2] == 3.0));
    }

    #[test]
    fn preview_contains_only_the_pending_segment() {
        let mut command = PlineCommand::new();
        command.on_point(DVec3::new(0.0, 0.0, 0.0));
        command.on_point(DVec3::new(10.0, 0.0, 0.0));
        command.on_point(DVec3::new(10.0, 5.0, 0.0));

        let preview = command
            .on_mouse_move(DVec3::new(15.0, 5.0, 0.0))
            .expect("polyline with vertices should have a preview");

        assert_eq!(
            preview.points,
            vec![[10.0, 5.0, 0.0], [15.0, 5.0, 0.0]]
        );
    }

    #[test]
    fn committed_vertices_update_one_live_polyline() {
        let mut command = PlineCommand::new();
        assert!(matches!(
            command.on_point(DVec3::new(0.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));

        match command.on_point(DVec3::new(10.0, 0.0, 0.0)) {
            CmdResult::CommitLiveEntity(EntityType::LwPolyline(polyline)) => {
                assert_eq!(polyline.vertices.len(), 2);
            }
            _ => panic!("the first segment should create a live polyline"),
        }

        let handle = Handle::new(42);
        command.set_live_handle(handle);
        match command.on_point(DVec3::new(10.0, 5.0, 0.0)) {
            CmdResult::UpdateLiveEntity {
                handle: updated,
                entity: EntityType::LwPolyline(polyline),
                finish,
            } => {
                assert_eq!(updated, handle);
                assert_eq!(polyline.vertices.len(), 3);
                assert!(!finish);
            }
            _ => panic!("later segments should update the same live polyline"),
        }
    }

    #[test]
    fn finishing_live_polyline_does_not_publish_duplicate_update() {
        let handle = Handle::new(42);

        let mut enter = PlineCommand::new();
        enter.live_handle = Some(handle);
        assert!(matches!(
            enter.on_enter(),
            CmdResult::FinalizeLiveEntity(h) if h == handle
        ));

        let mut escape = PlineCommand::new();
        escape.live_handle = Some(handle);
        assert!(matches!(
            escape.on_escape(),
            CmdResult::FinalizeLiveEntity(h) if h == handle
        ));
    }

    fn pl(points: &[(f64, f64)]) -> PlineCommand {
        let mut cmd = PlineCommand::new();
        for &(x, y) in points {
            cmd.on_point(DVec3::new(x, y, 0.0));
        }
        cmd.set_live_handle(Handle::new(1));
        cmd
    }

    fn entity_of(res: CmdResult) -> LwPolyline {
        match res {
            CmdResult::UpdateLiveEntity {
                entity: EntityType::LwPolyline(p),
                ..
            }
            | CmdResult::CommitLiveEntity(EntityType::LwPolyline(p)) => p,
            other => panic!("expected a polyline result, got {}", std::any::type_name_of_val(&other)),
        }
    }

    fn keywords(cmd: &PlineCommand) -> Vec<String> {
        cmd.options().into_iter().map(|o| o.keyword).collect()
    }

    #[test]
    fn options_per_mode_match_compatible_keywords() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        assert_eq!(keywords(&cmd), ["A", "H", "L", "U", "W", ""]);
        cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        assert_eq!(keywords(&cmd), ["A", "C", "H", "L", "U", "W", ""]);
        cmd.on_text_input("A");
        assert_eq!(
            keywords(&cmd),
            ["A", "CE", "CL", "D", "H", "L", "R", "S", "U", "W", ""]
        );
        cmd.on_text_input("A");
        assert!(keywords(&cmd).is_empty(), "typed-angle prompt has no keywords");
        cmd.on_text_input("90");
        assert_eq!(keywords(&cmd), ["CE", "R"]);
        cmd.on_text_input("CE");
        assert!(keywords(&cmd).is_empty());
    }

    #[test]
    fn width_option_sets_segment_widths_in_entity() {
        let mut cmd = pl(&[(0.0, 0.0)]);
        assert!(matches!(cmd.on_text_input("W"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.sub, Sub::WidthStart { half: false }));
        assert!(matches!(cmd.on_text_input("1"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.sub, Sub::WidthEnd { half: false, .. }));
        assert!(matches!(cmd.on_text_input("2"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.sub, Sub::None));
        let e = entity_of(cmd.on_point(DVec3::new(10.0, 0.0, 0.0)));
        assert_eq!((e.vertices[0].start_width, e.vertices[0].end_width), (1.0, 2.0));
        // The end width carries over as the next segment's start width.
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 0.0, 0.0)));
        assert_eq!((e.vertices[1].start_width, e.vertices[1].end_width), (2.0, 2.0));
        assert_eq!(super::super::super::defaults::get_pline_width(), 2.0);
        super::super::super::defaults::set_pline_width(0.0);
    }

    #[test]
    fn halfwidth_doubles_value_and_enter_keeps_default() {
        let mut cmd = pl(&[(0.0, 0.0)]);
        cmd.on_text_input("H");
        assert!(matches!(cmd.sub, Sub::WidthStart { half: true }));
        cmd.on_text_input("0.5");
        // Enter at the ending prompt keeps the starting value.
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        assert_eq!(cmd.cur_width, (1.0, 1.0));
        super::super::super::defaults::set_pline_width(0.0);
    }

    #[test]
    fn length_extends_along_last_tangent() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("L");
        assert!(matches!(cmd.sub, Sub::Length));
        let e = entity_of(cmd.on_text_input("5").expect("length consumed"));
        assert_eq!(e.vertices.len(), 3);
        assert!((e.vertices[2].location.x - 15.0).abs() < 1e-9);
        assert!(e.vertices[2].location.y.abs() < 1e-9);
    }

    #[test]
    fn length_after_arc_follows_exit_tangent() {
        // Line east, then a tangent semicircle up to (10,10): exit heads west.
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_point(DVec3::new(10.0, 10.0, 0.0));
        cmd.on_text_input("L"); // back to Line mode
        cmd.on_text_input("L"); // Length
        let e = entity_of(cmd.on_text_input("5").expect("length consumed"));
        assert!((e.vertices[3].location.x - 5.0).abs() < 1e-6, "{:?}", e.vertices[3].location);
        assert!((e.vertices[3].location.y - 10.0).abs() < 1e-6);
    }

    /// Close needs a closed shape: too few points are refused with that reason,
    /// the polyline keeps its points, and a closable one still closes.
    #[test]
    fn close_without_a_closed_shape_is_refused_and_keeps_the_polyline() {
        let mut cmd = pl(&[(0.0, 0.0)]);
        assert!(matches!(cmd.on_text_input("C"), Some(CmdResult::ReportError(_))));
        assert_eq!(cmd.vertices.len(), 1);

        // Two straight points doubled back are not a shape.
        cmd.on_point(DVec3::new(10.0, 0.0, 0.0));
        assert!(matches!(cmd.on_text_input("C"), Some(CmdResult::ReportError(_))));
        assert_eq!(cmd.vertices.len(), 2);

        cmd.on_point(DVec3::new(10.0, 10.0, 0.0));
        let e = entity_of(cmd.on_text_input("C").expect("close consumed"));
        assert!(e.is_closed);

        let mut arc = pl(&[(0.0, 0.0)]);
        arc.on_text_input("A");
        assert!(matches!(arc.on_text_input("CL"), Some(CmdResult::ReportError(_))));
        assert_eq!(arc.vertices.len(), 1);
    }

    #[test]
    fn arc_close_closes_with_bulge() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0), (10.0, 10.0)]);
        cmd.on_text_input("A");
        let res = cmd.on_text_input("CL").expect("CLose consumed");
        match res {
            CmdResult::UpdateLiveEntity { entity: EntityType::LwPolyline(p), finish, .. } => {
                assert!(finish);
                assert!(p.is_closed);
                assert!(p.vertices[2].bulge.abs() > 1e-6, "closing segment should be an arc");
            }
            _ => panic!("expected a finishing update"),
        }
    }

    #[test]
    fn arc_angle_endpoint_bulge_is_tan_quarter() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("A");
        cmd.on_text_input("90");
        let e = entity_of(cmd.on_point(DVec3::new(10.0, 10.0, 0.0)));
        let expect = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        assert!((e.vertices[1].bulge - expect).abs() < 1e-9);
        assert_eq!(e.vertices.len(), 3);
    }

    #[test]
    fn arc_center_endpoint_projects_to_radius() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("CE");
        assert!(matches!(cmd.sub, Sub::ArcCenter));
        cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        assert_eq!(keywords(&cmd), ["A", "L"]);
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 5.0, 0.0)));
        let v = e.vertices[2].location;
        assert!((v.x - 15.0).abs() < 1e-9 && (v.y - 5.0).abs() < 1e-9, "{v:?}");
        let expect = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        assert!((e.vertices[1].bulge - expect).abs() < 1e-9, "quarter turn CCW");
    }

    #[test]
    fn arc_center_length_uses_chord() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("CE");
        cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        cmd.on_text_input("L");
        // Chord 10 on a radius 5 circle: a semicircle ending at (10,10).
        let e = entity_of(cmd.on_text_input("10").expect("chord length"));
        let v = e.vertices[2].location;
        assert!((v.x - 10.0).abs() < 1e-6 && (v.y - 10.0).abs() < 1e-6, "{v:?}");
    }

    #[test]
    fn arc_radius_rejects_long_chord() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("R");
        cmd.on_text_input("3");
        // D1-002: the refused pick says why, keeps the radius step, and previews nothing.
        assert!(matches!(
            cmd.on_point(DVec3::new(20.0, 0.0, 0.0)),
            CmdResult::ReportError(_)
        ));
        assert!(matches!(cmd.sub, Sub::ArcRadiusEnd { .. }));
        assert!(cmd.on_mouse_move(DVec3::new(20.0, 0.0, 0.0)).is_none());
        assert_eq!(cmd.vertices.len(), 2, "chord longer than the diameter is refused");
        let e = entity_of(cmd.on_point(DVec3::new(16.0, 0.0, 0.0)));
        assert_eq!(e.vertices.len(), 3);
        assert!(e.vertices[1].bulge.abs() > 0.0);
    }

    #[test]
    fn arc_second_point_three_point_arc_passes_through_second() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("S");
        cmd.on_point(DVec3::new(15.0, 5.0, 0.0));
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 0.0, 0.0)));
        // Semicircle over the chord, running clockwise (bulge -1).
        assert!((e.vertices[1].bulge + 1.0).abs() < 1e-9, "{}", e.vertices[1].bulge);
    }

    #[test]
    fn arc_direction_uses_picked_tangent() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("D");
        cmd.on_point(DVec3::new(10.0, 10.0, 0.0)); // tangent +Y
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 0.0, 0.0)));
        assert!((e.vertices[1].bulge + 1.0).abs() < 1e-9, "{}", e.vertices[1].bulge);
    }

    /// D1-001: an arc that follows a first arc (no line before it) leaves along
    /// the exit tangent of that first arc, not along the +X fallback.
    #[test]
    fn d1_001_arc_after_a_first_arc_keeps_the_exit_tangent() {
        let mut cmd = pl(&[(0.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        let first = cmd.bulges[0];
        assert!(first.abs() > 1e-6, "the first arc is curved");
        let exit = exit_tangent(
            DVec3::new(0.0, 0.0, 0.0),
            DVec3::new(10.0, 5.0, 0.0),
            first,
        )
        .expect("the first arc has an exit tangent");
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 0.0, 0.0)));
        let expect = compute_bulge(DVec2::new(10.0, 5.0), exit, DVec2::new(20.0, 0.0));
        assert!(
            (e.vertices[1].bulge - expect).abs() < 1e-9,
            "{} vs {expect}",
            e.vertices[1].bulge
        );
    }

    /// D1-003: a repeated point adds no vertex, in line mode or after an arc.
    #[test]
    fn d1_003_a_repeated_point_adds_no_vertex() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0), (10.0, 0.0)]);
        assert_eq!(cmd.vertices.len(), 2, "the repeated point is ignored");
        cmd.on_text_input("A");
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert_eq!(cmd.vertices.len(), 2);
    }

    #[test]
    fn undo_in_substep_only_leaves_substep() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("W");
        assert!(matches!(cmd.on_text_input("U"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.sub, Sub::None));
        assert_eq!(cmd.vertices.len(), 2);
        // Escape likewise backs out of a sub-prompt without finishing.
        cmd.on_text_input("A");
        cmd.on_text_input("R");
        assert!(matches!(cmd.on_escape(), CmdResult::NeedPoint));
        assert!(matches!(cmd.sub, Sub::None));
        // A second Undo pops the vertex.
        cmd.on_text_input("U");
        assert_eq!(cmd.vertices.len(), 1);
    }

    #[test]
    fn test_draw_line_then_arc() {
        let mut cmd = PlineCommand::new();
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        let res = cmd.on_point(DVec3::new(10.0, 0.0, 0.0));
        assert!(matches!(res, CmdResult::CommitLiveEntity(_)));
        cmd.set_live_handle(Handle::new(1));
        cmd.on_text_input("A");
        let wire = cmd.on_mouse_move(DVec3::new(10.0, 5.0, 0.0)).expect("arc wire");
        assert_eq!(wire.tangent_geoms.len(), 1);
        assert!(matches!(wire.tangent_geoms[0], TangentGeom::Arc { .. }));
        assert!(wire.points.len() >= 16);
        let res2 = cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        assert!(matches!(res2, CmdResult::UpdateLiveEntity { .. }));
    }

    /// End of a rubber-band wire, from its (f32) rendered points.
    fn wire_end(wire: &WireModel) -> DVec3 {
        let p = *wire.points.last().expect("preview wire has points");
        DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64)
    }

    fn vertex_xy(e: &LwPolyline, index: usize) -> DVec2 {
        let v = e.vertices[index].location;
        DVec2::new(v.x, v.y)
    }

    #[test]
    fn typed_length_preview_matches_commit_for_off_tangent_cursor() {
        // The DYN box previews a typed length at the point 5 from the last
        // vertex in the cursor's direction, here (13,4), which is off the
        // east tangent. The preview must still show the segment that Enter
        // commits: 5 along the tangent, to (15,0).
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("L");
        let preview = cmd.on_preview_wires(DVec3::new(13.0, 4.0, 0.0));
        let shown = wire_end(&preview[0]);
        let committed = entity_of(cmd.on_text_input("5").expect("length consumed"));
        let end = vertex_xy(&committed, 2);
        assert!((end - DVec2::new(15.0, 0.0)).length() < 1e-9, "{end:?}");
        assert!(
            (shown - DVec3::new(end.x, end.y, 0.0)).length() < 1e-4,
            "preview {shown:?} != commit {end:?}"
        );
    }

    #[test]
    fn length_after_arc_continues_on_exact_f64_exit_tangent() {
        // A 60° arc from (0,0) to (10,0) leaves (10,0) heading 30° above the
        // chord, so Length 5 ends at (10 + 5cos30°, 5sin30°). An f32 tangent
        // (the old storage) misses that by ~5e-8.
        let mut cmd = pl(&[(0.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("A");
        cmd.on_text_input("60");
        entity_of(cmd.on_point(DVec3::new(10.0, 0.0, 0.0)));
        cmd.on_text_input("L");
        cmd.on_text_input("L");
        let e = entity_of(cmd.on_text_input("5").expect("length consumed"));
        let end = vertex_xy(&e, 2);
        let expected = DVec2::new(10.0 + 5.0 * (std::f64::consts::PI / 6.0).cos(), 2.5);
        assert!((end - expected).length() < 1e-9, "{end:?} vs {expected:?}");
    }

    #[test]
    fn negative_typed_length_is_rejected_and_keeps_the_step() {
        // The preview cannot show a backward typed length (it only receives
        // the DYN point), so a negative length is refused with a message.
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("L");
        assert!(matches!(
            cmd.on_text_input("-5"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(cmd.sub, Sub::Length));
        assert_eq!(cmd.vertices.len(), 2);
    }

    #[test]
    fn length_pointer_preview_matches_click_commit() {
        // Clicking off the tangent commits the distance to the cursor along
        // the tangent, so the rubber band must show that same segment.
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("L");
        let preview = cmd.on_preview_wires(DVec3::new(10.0, 5.0, 0.0));
        let shown = wire_end(&preview[0]);
        let committed = entity_of(cmd.on_point(DVec3::new(10.0, 5.0, 0.0)));
        let end = vertex_xy(&committed, 2);
        assert!((end - DVec2::new(15.0, 0.0)).length() < 1e-9, "{end:?}");
        assert!(
            (shown - DVec3::new(15.0, 0.0, 0.0)).length() < 1e-4,
            "{shown:?}"
        );
    }

    #[test]
    fn three_point_arc_far_from_origin_keeps_the_exact_bulge() {
        // Survey coordinates: the same arc as (10,0) -> (14,4) -> (21,1) shifted
        // by (1e6, 1e6). The shift is exact in f64, so only the arc maths decides.
        let mut cmd = pl(&[(1e6, 1e6), (1e6 + 10.0, 1e6)]);
        cmd.on_text_input("A");
        cmd.on_text_input("S");
        cmd.on_point(DVec3::new(1e6 + 14.0, 1e6 + 4.0, 0.0));
        let e = entity_of(cmd.on_point(DVec3::new(1e6 + 21.0, 1e6 + 1.0, 0.0)));
        let expect = kernel::geom2d::polyline_edit::bulge_through_point(
            [10.0, 0.0],
            [14.0, 4.0],
            [21.0, 1.0],
        )
        .expect("a valid three-point arc");
        let bulge = e.vertices[1].bulge;
        assert!(
            ((bulge - expect) / expect).abs() <= 1e-12,
            "bulge {bulge} differs from the kernel's {expect} at survey coordinates"
        );
    }

    #[test]
    fn three_point_arc_through_a_point_on_the_chord_is_straight() {
        let mut cmd = pl(&[(0.0, 0.0), (10.0, 0.0)]);
        cmd.on_text_input("A");
        cmd.on_text_input("S");
        cmd.on_point(DVec3::new(15.0, 0.0, 0.0));
        let e = entity_of(cmd.on_point(DVec3::new(20.0, 0.0, 0.0)));
        assert_eq!(e.vertices.len(), 3, "the straight segment is committed");
        assert_eq!(e.vertices[1].bulge, 0.0);
    }

    #[test]
    fn tangent_arc_on_a_micrometre_chord_is_not_straight() {
        // Tangent +X at the origin, through (2e-6, 2e-6): a quarter circle of
        // radius 2e-6 centred at (0, 2e-6), so the bulge is tan(pi/8).
        let bulge = compute_bulge(DVec2::ZERO, DVec2::X, DVec2::new(2e-6, 2e-6));
        let expect = (std::f64::consts::FRAC_PI_4 / 2.0).tan();
        assert!(((bulge - expect) / expect).abs() <= 1e-12, "{bulge}");
    }

    #[test]
    fn tangent_arc_far_from_origin_matches_the_same_arc_at_the_origin() {
        let shifted =
            compute_bulge(DVec2::new(1e6, 1e6), DVec2::X, DVec2::new(1e6 + 2.0, 1e6 + 2.0));
        let origin = compute_bulge(DVec2::ZERO, DVec2::X, DVec2::new(2.0, 2.0));
        assert!(((shifted - origin) / origin).abs() <= 1e-12, "{shifted} vs {origin}");
    }
}
