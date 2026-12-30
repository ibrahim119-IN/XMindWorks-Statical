// Circle creation commands.

use codec::types::Vector3;
use codec::{Circle, EntityType};
use kernel::geom2d::{
    fillets_between, Circle as KernelCircle, Curve as KernelCurve, Line as KernelLine,
    Tolerance,
};
use crate::t;

use crate::command::{CadCommand, CmdResult, DynField, TangentObject, WorkingPlane};
use crate::modules::draw::defaults;
use crate::modules::IconKind;
use crate::scene::model::wire_model::{TangentGeom, WireModel};
use super::arc::Ellipse2D;
use glam::{DVec2, DVec3};

const TAU: f64 = std::f64::consts::TAU;

// ── Per-method SVG icons ───────────────────────────────────────────────────

const ICON_CR: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_cr.svg"
));
const ICON_CD: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_cd.svg"
));
const ICON_2P: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_2p.svg"
));
const ICON_3P: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_3p.svg"
));
const ICON_TTR: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_ttr.svg"
));
const ICON_TTT: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/circle/circle_ttt.svg"
));

// ── Dropdown metadata (used by ribbon.rs) ─────────────────────────────────

pub const DROPDOWN_ID: &str = "CIRCLE";

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    ("CIRCLE", "Center, Radius", ICON_CR),
    ("CIRCLE_CD", "Center, Diameter", ICON_CD),
    ("CIRCLE_2P", "2-Point", ICON_2P),
    ("CIRCLE_3P", "3-Point", ICON_3P),
    ("CIRCLE_TTR", "Tan, Tan, Radius", ICON_TTR),
    ("CIRCLE_TTT", "Tan, Tan, Tan", ICON_TTT),
];

/// Default icon — shown until first use (falls back to Center, Radius).
pub const ICON: IconKind = ICON_CR;

// ── Shared geometry ────────────────────────────────────────────────────────

fn circle_wire(center: DVec3, radius: f64, plane: WorkingPlane) -> WireModel {
    let center_local = plane.to_local(center);
    let points = KernelCurve::Circle(KernelCircle {
        centre: [center_local.x, center_local.y],
        radius,
    })
        .tessellate_angle(TAU / 64.0)
        .into_iter()
        .map(|point| plane.to_world(DVec3::new(point[0], point[1], center_local.z)).to_array())
        .collect();
    let mut wire = WireModel::solid_f64("rubber_band".into(), points, WireModel::PREVIEW, false);
    wire.tangent_geoms.push(TangentGeom::PlanarCircle {
        center: [center.x, center.y, center.z],
        axis_x: plane.x.to_array(),
        axis_y: plane.y.to_array(),
        radius,
    });
    wire
}

fn make_circle(center: DVec3, radius: f64, plane: WorkingPlane) -> EntityType {
    let center = plane.to_local(center);
    plane.place_entity(EntityType::Circle(Circle {
        center: Vector3::new(center.x, center.y, center.z),
        radius,
        ..Default::default()
    }))
}

fn circumcircle(
    a: DVec3,
    b: DVec3,
    c: DVec3,
    plane: WorkingPlane,
) -> Option<(DVec3, f64)> {
    let (a, b, c) = (plane.to_local(a), plane.to_local(b), plane.to_local(c));
    let circle = kernel::geom2d::arc_through_points(
        [a.x, a.y],
        [b.x, b.y],
        [c.x, c.y],
    )?;
    let center = plane.to_world(DVec3::new(circle.centre[0], circle.centre[1], a.z));
    Some((center, circle.radius))
}

fn plane_distance(a: DVec3, b: DVec3, plane: WorkingPlane) -> f64 {
    let d = plane.vector_to_local(b - a);
    d.x.hypot(d.y)
}

pub(crate) fn tangent_object_local(object: TangentObject, plane: WorkingPlane) -> TangentObject {
    match object {
        TangentObject::Line { p1, p2 } => TangentObject::Line {
            p1: plane.to_local(p1),
            p2: plane.to_local(p2),
        },
        TangentObject::Circle { center, radius } => TangentObject::Circle {
            center: plane.to_local(center),
            radius,
        },
        TangentObject::Ellipse {
            center,
            major_axis,
            normal,
            minor_axis_ratio,
        } => TangentObject::Ellipse {
            center: plane.to_local(center),
            major_axis: plane.vector_to_local(major_axis),
            normal: plane.vector_to_local(normal),
            minor_axis_ratio,
        },
    }
}

// ── Command: Center, Radius ────────────────────────────────────────────────

pub struct CircleCommand {
    step: StepCR,
    default_r: f64,
    plane: WorkingPlane,
}
enum StepCR {
    Center,
    Radius(DVec3),
    Diameter(DVec3),
}

impl CircleCommand {
    pub fn new() -> Self {
        Self {
            step: StepCR::Center,
            default_r: defaults::get_circle_radius(),
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for CircleCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE"
    }
    fn prompt(&self) -> String {
        match &self.step {
            StepCR::Center => t!("CIRCLE  Specify center point:").into_owned(),
            StepCR::Radius(c) => {
                let r = format!("{:.4}", self.default_r);
                let cx = format!("{:.3}", c.x);
                let cy = format!("{:.3}", c.y);
                t!(
                    "CIRCLE  Specify radius or type value  <%{r}>  [center (%{cx},%{cy})]:",
                    r = r,
                    cx = cx,
                    cy = cy
                )
                .into_owned()
            }
            StepCR::Diameter(_) => crate::tf!(
                "CIRCLE  Specify diameter  <{:.4}>:",
                self.default_r * 2.0
            )
            .into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.step {
            StepCR::Center => vec![
                CmdOption::new("3P", "3P"),
                CmdOption::new("2P", "2P"),
                CmdOption::new("Ttr", "TTR"),
                CmdOption::new("Ttt", "TTT"),
            ],
            StepCR::Radius(_) => vec![
                CmdOption::new(t!("Diameter").as_ref(), "D"),
            ],
            StepCR::Diameter(_) => vec![],
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        !matches!(self.step, StepCR::Diameter(_))
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            StepCR::Center => {
                self.step = StepCR::Radius(pt);
                CmdResult::NeedPoint
            }
            StepCR::Radius(c) => {
                let r = plane_distance(*c, pt, self.plane);
                if r <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                defaults::set_circle_radius(r);
                CmdResult::CommitAndExit(make_circle(*c, r, self.plane))
            }
            StepCR::Diameter(c) => {
                let radius = plane_distance(*c, pt, self.plane);
                if radius <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                defaults::set_circle_radius(radius);
                CmdResult::CommitAndExit(make_circle(*c, radius, self.plane))
            }
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            StepCR::Radius(center) => {
                CmdResult::CommitAndExit(make_circle(center, self.default_r, self.plane))
            }
            StepCR::Diameter(center) => {
                CmdResult::CommitAndExit(make_circle(center, self.default_r, self.plane))
            }
            StepCR::Center => CmdResult::Cancel,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        match self.step {
            StepCR::Radius(center) => Some(circle_wire(
                center,
                plane_distance(center, pt, self.plane),
                self.plane,
            )),
            StepCR::Diameter(center) => Some(circle_wire(
                center,
                plane_distance(center, pt, self.plane),
                self.plane,
            )),
            StepCR::Center => None,
        }
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        // At the centre step, keyword options switch construction method by
        // handing off to the dedicated variant command. (#304)
        if matches!(self.step, StepCR::Center) {
            return match text.trim().to_uppercase().as_str() {
                "3P" => Some(CmdResult::Dispatch("CIRCLE_3P".into())),
                "2P" => Some(CmdResult::Dispatch("CIRCLE_2P".into())),
                "T" | "TTR" => Some(CmdResult::Dispatch("CIRCLE_TTR".into())),
                "TTT" => Some(CmdResult::Dispatch("CIRCLE_TTT".into())),
                _ => None,
            };
        }
        if let StepCR::Radius(center) = &self.step {
            if matches!(text.trim().to_uppercase().as_str(), "D" | "DIAMETER") {
                self.step = StepCR::Diameter(*center);
                return Some(CmdResult::NeedPoint);
            }
        }
        if let StepCR::Radius(c) = &self.step {
            let r = crate::entities::common::parse_typed_length(text)?;
            if r > 0.0 {
                defaults::set_circle_radius(r);
                return Some(CmdResult::CommitAndExit(make_circle(*c, r, self.plane)));
            }
        }
        if let StepCR::Diameter(c) = &self.step {
            let diameter = crate::entities::common::parse_typed_length(text)?;
            if diameter > 0.0 {
                defaults::set_circle_diam(diameter);
                return Some(CmdResult::CommitAndExit(make_circle(
                    *c,
                    diameter * 0.5,
                    self.plane,
                )));
            }
        }
        None
    }
    fn dyn_field(&self) -> DynField {
        match self.step {
            StepCR::Center => DynField::Point,
            StepCR::Radius(_) | StepCR::Diameter(_) => DynField::Distance,
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        match self.step {
            StepCR::Center => None,
            StepCR::Radius(c) => Some(DynSpec {
                anchor: DynAnchor::Point(c),
                fields: vec![DynFieldSpec::new(DynRole::Radius)],
                guide: DynGuide::Radius,
                ref_point: None,
            }),
            StepCR::Diameter(c) => Some(DynSpec {
                anchor: DynAnchor::Point(c),
                fields: vec![DynFieldSpec::new(DynRole::Diameter)],
                guide: DynGuide::Radius,
                ref_point: None,
            }),
        }
    }
    /// A typed radius or diameter is the circle's value: it commits as typed
    /// (not rebuilt from a point, which rounds 3 to 3.0000000000000004).
    fn dyn_commit_as_text(&self) -> bool {
        matches!(self.step, StepCR::Radius(_) | StepCR::Diameter(_))
    }
    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        let (center, radius) = match self.step {
            StepCR::Radius(c) => (c, crate::entities::common::parse_typed_length(text)?),
            StepCR::Diameter(c) => (c, crate::entities::common::parse_typed_length(text)? * 0.5),
            StepCR::Center => return None,
        };
        Some(if radius > 0.0 {
            vec![circle_wire(center, radius, self.plane)]
        } else {
            Vec::new()
        })
    }
}

// ── Command: Center, Diameter ──────────────────────────────────────────────

/// CIRCLE CD steps: centre, then diameter. Kept apart from [`StepCR`], which
/// also has a radius step that this command never reaches.
#[derive(Clone, Copy)]
enum CdStep {
    Center,
    Diameter(DVec3),
}

pub struct CircleCDCommand {
    step: CdStep,
    default_d: f64,
    plane: WorkingPlane,
}

impl CircleCDCommand {
    pub fn new() -> Self {
        Self {
            step: CdStep::Center,
            default_d: defaults::get_circle_diam(),
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for CircleCDCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE_CD"
    }
    fn prompt(&self) -> String {
        match &self.step {
            CdStep::Center => t!("CIRCLE CD  Specify center point:").into_owned(),
            CdStep::Diameter(c) => crate::tf!(
                "CIRCLE CD  Specify diameter or type value  <{:.4}>  [center ({:.3},{:.3})]:",
                self.default_d, c.x, c.y
            )
            .into_owned(),
        }
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match &self.step {
            CdStep::Center => {
                self.step = CdStep::Diameter(pt);
                CmdResult::NeedPoint
            }
            CdStep::Diameter(c) => {
                let radius = plane_distance(*c, pt, self.plane);
                if radius <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                defaults::set_circle_radius(radius);
                CmdResult::CommitAndExit(make_circle(*c, radius, self.plane))
            }
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        if let CdStep::Diameter(c) = &self.step {
            let c = *c;
            let d = self.default_d;
            return CmdResult::CommitAndExit(make_circle(c, d / 2.0, self.plane));
        }
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        if let CdStep::Diameter(c) = &self.step {
            Some(circle_wire(
                *c,
                plane_distance(*c, pt, self.plane),
                self.plane,
            ))
        } else {
            None
        }
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if let CdStep::Diameter(c) = &self.step {
            let d = crate::entities::common::parse_typed_length(text)?;
            if d > 0.0 {
                defaults::set_circle_diam(d);
                return Some(CmdResult::CommitAndExit(make_circle(*c, d / 2.0, self.plane)));
            }
        }
        None
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        match self.step {
            CdStep::Center => None,
            CdStep::Diameter(c) => Some(DynSpec {
                anchor: DynAnchor::Point(c),
                fields: vec![DynFieldSpec::new(DynRole::Diameter)],
                guide: DynGuide::Radius,
                ref_point: None,
            }),
        }
    }
    fn dyn_commit_as_text(&self) -> bool {
        matches!(self.step, CdStep::Diameter(_))
    }
    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        let CdStep::Diameter(c) = self.step else {
            return None;
        };
        let diameter = crate::entities::common::parse_typed_length(text)?;
        Some(if diameter > 0.0 {
            vec![circle_wire(c, diameter * 0.5, self.plane)]
        } else {
            Vec::new()
        })
    }
}

// ── Command: 2-Point ──────────────────────────────────────────────────────

pub struct Circle2PCommand {
    p1: Option<DVec3>,
    plane: WorkingPlane,
}

impl Circle2PCommand {
    pub fn new() -> Self {
        Self {
            p1: None,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for Circle2PCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE_2P"
    }
    fn prompt(&self) -> String {
        if self.p1.is_none() {
            crate::t!("CIRCLE 2P  Specify first end of diameter:").into_owned()
        } else {
            crate::t!("CIRCLE 2P  Specify second end of diameter:").into_owned()
        }
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.p1 {
            None => {
                self.p1 = Some(pt);
                CmdResult::NeedPoint
            }
            Some(p1) => {
                let center = (p1 + pt) * 0.5;
                let radius = plane_distance(p1, pt, self.plane) / 2.0;
                if radius <= 1.0e-9 {
                    return CmdResult::ReportError(
                        crate::t!("CIRCLE 2P: the two ends of the diameter must be different points.")
                            .into_owned(),
                    );
                }
                defaults::set_circle_radius(radius);
                CmdResult::CommitAndExit(make_circle(center, radius, self.plane))
            }
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let p1 = self.p1?;
        let center = (p1 + pt) * 0.5;
        let radius = plane_distance(p1, pt, self.plane) / 2.0;
        if radius <= 1.0e-9 {
            return None;
        }
        Some(circle_wire(center, radius, self.plane))
    }
}

// ── Command: 3-Point ──────────────────────────────────────────────────────

pub struct Circle3PCommand {
    pts: Vec<DVec3>,
    plane: WorkingPlane,
}

impl Circle3PCommand {
    pub fn new() -> Self {
        Self {
            pts: Vec::new(),
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for Circle3PCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE_3P"
    }
    fn prompt(&self) -> String {
        match self.pts.len() {
            0 => crate::t!("CIRCLE 3P  Specify first point:").into_owned(),
            1 => crate::t!("CIRCLE 3P  Specify second point:").into_owned(),
            _ => crate::t!("CIRCLE 3P  Specify third point:").into_owned(),
        }
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        self.pts.push(pt);
        if self.pts.len() < 3 {
            return CmdResult::NeedPoint;
        }
        let (a, b, c) = (self.pts[0], self.pts[1], self.pts[2]);
        match circumcircle(a, b, c, self.plane) {
            Some((center, radius)) => {
                defaults::set_circle_radius(radius);
                CmdResult::CommitAndExit(make_circle(center, radius, self.plane))
            }
            None => {
                self.pts.pop();
                CmdResult::ReportError(
                    crate::t!(
                        "These three points are collinear or repeated, so no circle passes through them."
                    )
                    .into_owned(),
                )
            } // collinear — refused, the third point is asked again
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        match self.pts.len() {
            0 => None,
            1 => {
                // Show circle preview with p1→cursor as diameter (same as 2P).
                let p1 = self.pts[0];
                let center = (p1 + pt) * 0.5;
                let radius = plane_distance(p1, pt, self.plane) / 2.0;
                Some(circle_wire(center, radius, self.plane))
            }
            _ => {
                // Preview the circumcircle; collinear points have none, so nothing
                // is shown, as the commit refuses them.
                let (a, b) = (self.pts[0], self.pts[1]);
                circumcircle(a, b, pt, self.plane)
                    .map(|(center, radius)| circle_wire(center, radius, self.plane))
            }
        }
    }
}

// ── 2-D geometry for TTR/TTT ────────────────────────────────────

#[derive(Clone, Copy)]
struct Line2D {
    a: f64,
    b: f64,
    c: f64,
} // ax + by + c = 0, a²+b²=1

impl Line2D {
    fn from_obj(p1: DVec3, p2: DVec3) -> Self {
        let dx = p2.x - p1.x;
        let dy = p2.y - p1.y;
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-9 {
            return Self {
                a: 1.0,
                b: 0.0,
                c: -p1.x,
            };
        }
        let a = -dy / len;
        let b = dx / len;
        Self {
            a,
            b,
            c: -(a * p1.x + b * p1.y),
        }
    }
}

fn solve_quadratic(a: f64, b: f64, c: f64) -> Vec<f64> {
    if a.abs() < 1e-9 {
        if b.abs() < 1e-9 {
            return vec![];
        }
        return vec![-c / b];
    }
    let disc = b * b - 4.0 * a * c;
    if disc < 0.0 {
        return vec![];
    }
    let sq = disc.sqrt();
    vec![(-b - sq) / (2.0 * a), (-b + sq) / (2.0 * a)]
}

fn closest_point_on_obj(obj: &TangentObject, pt: DVec3, radius: f64) -> DVec3 {
    match obj {
        TangentObject::Line { p1, p2 } => {
            let d = *p2 - *p1;
            let len2 = d.x * d.x + d.y * d.y;
            if len2 < 1e-12 {
                *p1
            } else {
                let t = ((pt.x - p1.x) * d.x + (pt.y - p1.y) * d.y) / len2;
                DVec3::new(p1.x + d.x * t, p1.y + d.y * t, 0.0)
            }
        }
        TangentObject::Circle { center, radius: r_obj } => {
            let dx = pt.x - center.x;
            let dy = pt.y - center.y;
            let len = dx.hypot(dy);
            if len < 1e-9 {
                DVec3::new(center.x + r_obj, center.y, 0.0)
            } else {
                let p_plus = DVec3::new(center.x + dx * (r_obj / len), center.y + dy * (r_obj / len), 0.0);
                let p_minus = DVec3::new(center.x - dx * (r_obj / len), center.y - dy * (r_obj / len), 0.0);
                if (p_plus.distance(pt) - radius).abs() < (p_minus.distance(pt) - radius).abs() {
                    p_plus
                } else {
                    p_minus
                }
            }
        }
        TangentObject::Ellipse { center, major_axis, normal, minor_axis_ratio } => {
            let ell = Ellipse2D::new(
                DVec2::new(center.x, center.y),
                DVec2::new(major_axis.x, major_axis.y),
                normal.z,
                *minor_axis_ratio,
            );
            let p_2d = DVec2::new(pt.x, pt.y);
            let norm_pts = ell.normal_points_for_center(p_2d);
            let closest_2d = norm_pts
                .into_iter()
                .min_by(|a, b| {
                    let da = ((*a - p_2d).length() - radius).abs();
                    let db = ((*b - p_2d).length() - radius).abs();
                    da.total_cmp(&db)
                })
                .unwrap_or_else(|| ell.project_point(p_2d));
            DVec3::new(closest_2d.x, closest_2d.y, 0.0)
        }
    }
}

fn object_side_alignment(obj: &TangentObject, c: DVec3, target: DVec3) -> f64 {
    match obj {
        TangentObject::Line { p1, p2 } => {
            let dx = p2.x - p1.x;
            let dy = p2.y - p1.y;
            let len = dx.hypot(dy);
            if len < 1e-12 {
                return 1.0;
            }
            let nx = -dy / len;
            let ny = dx / len;
            let h_c = (c.x - p1.x) * nx + (c.y - p1.y) * ny;
            let h_t = (target.x - p1.x) * nx + (target.y - p1.y) * ny;
            if h_t.abs() < 1e-9 {
                1.0
            } else {
                (h_c * h_t).signum()
            }
        }
        TangentObject::Circle { center, radius: r_obj } => {
            let dc = DVec2::new(c.x - center.x, c.y - center.y);
            let dt = DVec2::new(target.x - center.x, target.y - center.y);
            let lc = dc.length();
            let lt = dt.length();
            if lc < 1e-9 || lt < 1e-9 {
                return 1.0;
            }
            let dir_dot = dc.dot(dt) / (lc * lt);
            let c_is_external = lc > *r_obj;
            let t_is_external = lt > *r_obj;
            if c_is_external == t_is_external {
                dir_dot
            } else {
                -1.0
            }
        }
        TangentObject::Ellipse { center, major_axis, normal, minor_axis_ratio } => {
            let ell = Ellipse2D::new(
                DVec2::new(center.x, center.y),
                DVec2::new(major_axis.x, major_axis.y),
                normal.z,
                *minor_axis_ratio,
            );
            let c_2d = DVec2::new(c.x, c.y);
            let t_2d = DVec2::new(target.x, target.y);
            let p_c = ell.project_point(c_2d);
            let n_c = (c_2d - p_c).normalize_or_zero();
            let p_t = ell.project_point(t_2d);
            let n_t = (t_2d - p_t).normalize_or_zero();
            n_c.dot(n_t)
        }
    }
}

fn score_ttr_candidate(
    c: DVec3,
    obj1: &TangentObject,
    obj2: &TangentObject,
    radius: f64,
    r_inv: f64,
    hit1: DVec3,
    hit2: DVec3,
    cursor: Option<DVec3>,
) -> f64 {
    let t1 = closest_point_on_obj(obj1, c, radius);
    let t2 = closest_point_on_obj(obj2, c, radius);

    let (s1, s2, d_cur) = if let Some(cur) = cursor {
        let s1 = object_side_alignment(obj1, c, cur);
        let s2 = object_side_alignment(obj2, c, cur);
        let d_cur = ((cur - c).length() - radius).abs();
        (s1, s2, d_cur)
    } else {
        // Without cursor, obj1's desired side is towards hit2, obj2's desired side is towards hit1
        let s1 = object_side_alignment(obj1, c, hit2);
        let s2 = object_side_alignment(obj2, c, hit1);
        (s1, s2, 0.0)
    };

    let mismatch = (if s1 < 0.0 { 1.0 } else { 0.0 }) + (if s2 < 0.0 { 1.0 } else { 0.0 });
    let d_pick = (t1 - hit1).length() + (t2 - hit2).length();

    mismatch * 1000.0 - (s1 + s2) * 20.0 + (d_cur + d_pick) * r_inv
}

pub(crate) fn pick_best_ttr_candidate(
    obj1: TangentObject,
    obj2: TangentObject,
    radius: f64,
    hit1: DVec3,
    hit2: DVec3,
    cursor: Option<DVec3>,
) -> Option<DVec3> {
    let candidates = ttr_candidates(obj1, obj2, radius);
    if candidates.is_empty() {
        return None;
    }
    if candidates.len() == 1 {
        return Some(candidates[0]);
    }

    let r_inv = 1.0 / radius.max(1e-6);

    candidates
        .into_iter()
        .min_by(|&c_a, &c_b| {
            let score_a = score_ttr_candidate(c_a, &obj1, &obj2, radius, r_inv, hit1, hit2, cursor);
            let score_b = score_ttr_candidate(c_b, &obj1, &obj2, radius, r_inv, hit1, hit2, cursor);
            score_a.total_cmp(&score_b)
        })
}


fn best_circle_of(candidates: &[(DVec3, f64)], hint: DVec3) -> Option<(DVec3, f64)> {
    candidates
        .iter()
        .copied()
        .filter(|&(_, r)| r > 1e-4)
        .min_by(|(a, _), (b, _)| {
            a.distance(hint)
                .partial_cmp(&b.distance(hint))
                .unwrap_or(std::cmp::Ordering::Equal)
        })
}

fn tangent_curve(object: TangentObject) -> KernelCurve {
    match object {
        TangentObject::Line { p1, p2 } => KernelCurve::Line(KernelLine {
            start: [p1.x, p1.y],
            end: [p2.x, p2.y],
        }),
        TangentObject::Circle { center, radius } => KernelCurve::Circle(KernelCircle {
            centre: [center.x, center.y],
            radius,
        }),
        TangentObject::Ellipse {
            center,
            major_axis,
            minor_axis_ratio,
            ..
        } => {
            let a = major_axis.length();
            let major_axis_2d = if a > 1e-9 {
                [major_axis.x / a, major_axis.y / a]
            } else {
                [1.0, 0.0]
            };
            KernelCurve::Ellipse(kernel::geom2d::EllipseArc {
                ellipse: kernel::geom2d::Ellipse {
                    centre: [center.x, center.y],
                    major_radius: a,
                    minor_radius: a * minor_axis_ratio,
                    major_axis: major_axis_2d,
                },
                start_parameter: 0.0,
                end_parameter: std::f64::consts::TAU,
            })
        }
    }
}

fn to_ellipse2d(obj: TangentObject) -> Option<Ellipse2D> {
    match obj {
        TangentObject::Ellipse {
            center,
            major_axis,
            normal,
            minor_axis_ratio,
        } => Some(Ellipse2D::new(
            DVec2::new(center.x, center.y),
            DVec2::new(major_axis.x, major_axis.y),
            normal.z,
            minor_axis_ratio,
        )),
        _ => None,
    }
}

/// Bisection and golden-section steps for a tangency root. Each step halves
/// (or shrinks by 0.618) the bracket, so 100 steps reach the parameter's
/// floating-point resolution long before the cap.
const ROOT_BISECTIONS: usize = 100;
/// A bracket narrower than this (in the ellipse parameter) is converged.
const ROOT_T_TOLERANCE: f64 = 1e-15;
/// A candidate whose tangency residual (distance minus radius) is above this
/// fraction of the geometry's size is not a root. A fixed length is wrong at
/// georeferenced offsets, where the rounding of a residual is far above it.
const ROOT_RESIDUAL_RELATIVE: f64 = 1e-12;

fn solve_1d_roots(
    n_steps: usize,
    residual_tolerance: f64,
    mut eval: impl FnMut(f64) -> Option<f64>,
) -> Vec<f64> {
    let dt = TAU / (n_steps as f64);
    let mut samples: Vec<(f64, Option<f64>)> = Vec::with_capacity(n_steps);
    for i in 0..n_steps {
        let t = i as f64 * dt;
        let val = eval(t);
        samples.push((t, val));
    }

    let mut roots = Vec::new();

    for i in 0..n_steps {
        let next_i = (i + 1) % n_steps;
        let (ta, fa_opt) = samples[i];
        let (tb_raw, fb_opt) = samples[next_i];
        let tb = if next_i == 0 { TAU } else { tb_raw };

        let (Some(fa), Some(fb)) = (fa_opt, fb_opt) else { continue };

        // 1. Sign crossing
        if fa.signum() != fb.signum() {
            let mut lo = ta;
            let mut hi = tb;
            let mut best_t = 0.5 * (lo + hi);
            for _ in 0..ROOT_BISECTIONS {
                let mid = 0.5 * (lo + hi);
                let Some(fm) = eval(mid) else { break };
                best_t = mid;
                if fm == 0.0 || hi - lo <= ROOT_T_TOLERANCE {
                    break;
                }
                if fm.signum() == fa.signum() {
                    lo = mid;
                } else {
                    hi = mid;
                }
            }
            if let Some(f_val) = eval(best_t) {
                if f_val.abs() < residual_tolerance {
                    roots.push(best_t.rem_euclid(TAU));
                }
            }
        } else {
            // 2. Local extremum touching zero (minimum or maximum)
            let prev_i = if i == 0 { n_steps - 1 } else { i - 1 };
            if let Some(f_prev) = samples[prev_i].1 {
                if fa.abs() <= f_prev.abs() && fa.abs() <= fb.abs() && fa.abs() < 0.2 {
                    let mut a = ta - dt;
                    let mut b = tb;
                    let phi = (5.0f64.sqrt() - 1.0) * 0.5;
                    let mut c = b - phi * (b - a);
                    let mut d = a + phi * (b - a);
                    for _ in 0..ROOT_BISECTIONS {
                        let fc = eval(c).map(|v| v.abs()).unwrap_or(f64::MAX);
                        let fd = eval(d).map(|v| v.abs()).unwrap_or(f64::MAX);
                        if fc < fd {
                            b = d;
                        } else {
                            a = c;
                        }
                        c = b - phi * (b - a);
                        d = a + phi * (b - a);
                    }
                    let best_t = 0.5 * (a + b);
                    if let Some(f_val) = eval(best_t) {
                        if f_val.abs() < residual_tolerance {
                            roots.push(best_t.rem_euclid(TAU));
                        }
                    }
                }
            }
        }
    }

    roots
}

fn ttr_ellipse_candidates(
    ell: &Ellipse2D,
    other: TangentObject,
    radius: f64,
) -> Vec<DVec3> {
    let mut candidates = Vec::new();
    let n_steps = 180;

    let other_ell = to_ellipse2d(other);
    // The residual tolerance follows the size of the geometry, not a fixed length.
    let other_extent = match other {
        TangentObject::Line { p1, p2 } => p1.truncate().length().max(p2.truncate().length()),
        TangentObject::Circle { center, radius: r2 } => center.truncate().length() + r2,
        TangentObject::Ellipse { center, major_axis, .. } => {
            center.truncate().length() + major_axis.length()
        }
    };
    let scale = (ell.center.length() + ell.a).max(other_extent).max(radius);
    let residual_tolerance = ROOT_RESIDUAL_RELATIVE * scale;

    // s = +1 (outer offset) and s = -1 (inner offset)
    for &s in &[1.0, -1.0] {
        let center_at = |t: f64| -> DVec2 {
            let pt = ell.point_at(t);
            let n = ell.normal_at(t);
            pt + n * (s * radius)
        };

        match other {
            TangentObject::Line { p1, p2 } => {
                let dx = p2.x - p1.x;
                let dy = p2.y - p1.y;
                let len = (dx * dx + dy * dy).sqrt();
                if len < 1e-9 {
                    continue;
                }
                let n_line = DVec2::new(-dy / len, dx / len);
                let p1_2d = DVec2::new(p1.x, p1.y);

                for &line_side in &[1.0, -1.0] {
                    let eval = |t: f64| -> Option<f64> {
                        let c = center_at(t);
                        let h = n_line.dot(c - p1_2d);
                        Some(h - line_side * radius)
                    };

                    for t_root in solve_1d_roots(n_steps, residual_tolerance, eval) {
                        let c = center_at(t_root);
                        candidates.push(DVec3::new(c.x, c.y, 0.0));
                    }
                }
            }
            TangentObject::Circle { center, radius: r2 } => {
                let c2_2d = DVec2::new(center.x, center.y);

                for &is_int in &[false, true] {
                    let target_dist = if is_int {
                        (radius - r2).abs()
                    } else {
                        radius + r2
                    };
                    if target_dist < 1e-6 {
                        continue;
                    }
                    let eval = |t: f64| -> Option<f64> {
                        let c = center_at(t);
                        Some((c - c2_2d).length() - target_dist)
                    };

                    for t_root in solve_1d_roots(n_steps, residual_tolerance, eval) {
                        let c = center_at(t_root);
                        candidates.push(DVec3::new(c.x, c.y, 0.0));
                    }
                }
            }
            TangentObject::Ellipse { .. } => {
                if let Some(ell2) = &other_ell {
                    for &is_enclosing in &[false, true] {
                        let eval = |t: f64| -> Option<f64> {
                            let c = center_at(t);
                            let norm_pts = ell2.normal_points_for_center(c);
                            let pt2 = if is_enclosing {
                                norm_pts
                                    .into_iter()
                                    .max_by(|a, b| (*a - c).length_squared().total_cmp(&(*b - c).length_squared()))?
                            } else {
                                norm_pts
                                    .into_iter()
                                    .min_by(|a, b| (*a - c).length_squared().total_cmp(&(*b - c).length_squared()))?
                            };
                            let d2 = (c - pt2).length();
                            Some(d2 - radius)
                        };

                        for t_root in solve_1d_roots(n_steps, residual_tolerance, eval) {
                            let c = center_at(t_root);
                            candidates.push(DVec3::new(c.x, c.y, 0.0));
                        }
                    }
                }
            }
        }
    }

    let mut unique = Vec::new();
    for c in candidates {
        if !unique.iter().any(|u: &DVec3| (*u - c).length_squared() < 1e-4) {
            unique.push(c);
        }
    }
    unique
}

pub(crate) fn ttr_candidates(first: TangentObject, second: TangentObject, radius: f64) -> Vec<DVec3> {
    if radius <= 1e-9 {
        return Vec::new();
    }
    if let Some(ell1) = to_ellipse2d(first) {
        return ttr_ellipse_candidates(&ell1, second, radius);
    }
    if let Some(ell2) = to_ellipse2d(second) {
        return ttr_ellipse_candidates(&ell2, first, radius);
    }
    let first = tangent_curve(first);
    let second = tangent_curve(second);
    fillets_between(&first, &second, radius, Tolerance::default())
        .into_iter()
        .map(|fillet| DVec3::new(fillet.centre[0], fillet.centre[1], 0.0))
        .collect()
}

/// Unified TTT solver: circle tangent to three objects. Returns all (center, radius) candidates.
fn ttt_candidates(
    obj1: TangentObject,
    obj2: TangentObject,
    obj3: TangentObject,
) -> Vec<(DVec3, f64)> {
    let objs = [obj1, obj2, obj3];
    let mut results = Vec::new();
    let sign_combos: [[f64; 3]; 8] = [
        [-1., -1., -1.],
        [-1., -1., 1.],
        [-1., 1., -1.],
        [-1., 1., 1.],
        [1., -1., -1.],
        [1., -1., 1.],
        [1., 1., -1.],
        [1., 1., 1.],
    ];
    for eps in &sign_combos {
        for (center, r) in ttt_solve_sign(&objs, eps) {
            if r > 1e-4 {
                results.push((center, r));
            }
        }
    }
    results
}

// LinEq: lx*cx + ly*cy + lr*r = k
struct LinEq {
    lx: f64,
    ly: f64,
    lr: f64,
    k: f64,
}

fn ttt_solve_sign(objs: &[TangentObject; 3], eps: &[f64; 3]) -> Vec<(DVec3, f64)> {
    let mut lin_eqs: Vec<LinEq> = Vec::new();
    let mut circle_idx: Vec<usize> = Vec::new();

    for (i, &obj) in objs.iter().enumerate() {
        match obj {
            TangentObject::Line { p1, p2 } => {
                let l = Line2D::from_obj(p1, p2);
                lin_eqs.push(LinEq {
                    lx: l.a,
                    ly: l.b,
                    lr: -eps[i],
                    k: -l.c,
                });
            }
            TangentObject::Circle { .. } => {
                circle_idx.push(i);
            }
            _ => {}
        }
    }

    // Circle-pair differences → additional linear equations
    for j in 1..circle_idx.len() {
        let i0 = circle_idx[0];
        let i1 = circle_idx[j];
        if let (
            TangentObject::Circle {
                center: p0,
                radius: r0,
            },
            TangentObject::Circle {
                center: p1,
                radius: r1,
            },
        ) = (objs[i0], objs[i1])
        {
            let lx = 2.0 * (p1.x - p0.x);
            let ly = 2.0 * (p1.y - p0.y);
            let lr = -2.0 * (r0 * eps[i0] - r1 * eps[i1]);
            let k = (r0 * r0 - r1 * r1) + p1.x * p1.x + p1.y * p1.y - p0.x * p0.x - p0.y * p0.y;
            lin_eqs.push(LinEq { lx, ly, lr, k });
        }
    }

    if lin_eqs.len() < 2 {
        return vec![];
    }

    let e0 = &lin_eqs[0];
    let e1 = &lin_eqs[1];
    let det = e0.lx * e1.ly - e1.lx * e0.ly;
    if det.abs() < 1e-9 {
        // Both constraints have normals on one line, so the centres lie on one
        // line of the plane (collinear circles, or parallel lines).
        if e0.lx.hypot(e0.ly) >= 1e-9 && e1.lx.hypot(e1.ly) >= 1e-9 {
            let circle = circle_idx.first().and_then(|&ci| match objs[ci] {
                TangentObject::Circle { center, radius } => Some((center, radius, eps[ci])),
                _ => None,
            });
            return ttt_line_centre_candidates(&lin_eqs, circle);
        }
        // Recover the concentric-circle case from its radius constraint.
        let (pin, other) = if e0.lx.hypot(e0.ly) < 1e-9 {
            (e0, e1)
        } else {
            (e1, e0)
        };
        if pin.lr.abs() < 1e-9 || other.lx.hypot(other.ly) < 1e-9 {
            return vec![];
        }
        let r = pin.k / pin.lr;
        if r <= 1e-4 {
            return vec![];
        }
        let Some(&ci) = circle_idx.first() else {
            return vec![];
        };
        let TangentObject::Circle {
            center: cp,
            radius: cr,
        } = objs[ci]
        else {
            return vec![];
        };
        let rho = (r + eps[ci] * cr).abs();
        // The center line: other.lx·cx + other.ly·cy = m.
        let m = other.k - other.lr * r;
        let l2 = other.lx * other.lx + other.ly * other.ly;
        let l = l2.sqrt();
        let bx = other.lx * m / l2;
        let by = other.ly * m / l2;
        let dx = -other.ly / l;
        let dy = other.lx / l;
        let p = bx - cp.x;
        let q = by - cp.y;
        return solve_quadratic(1.0, 2.0 * (p * dx + q * dy), p * p + q * q - rho * rho)
            .into_iter()
            .map(|t| (DVec3::new(bx + dx * t, by + dy * t, 0.0), r))
            .collect();
    }

    // cx = a_cx + b_cx*r,  cy = a_cy + b_cy*r
    let a_cx = (e0.k * e1.ly - e1.k * e0.ly) / det;
    let b_cx = -(e0.lr * e1.ly - e1.lr * e0.ly) / det;
    let a_cy = (e0.lx * e1.k - e1.lx * e0.k) / det;
    let b_cy = -(e0.lx * e1.lr - e1.lx * e0.lr) / det;

    let r_vals: Vec<f64> = if lin_eqs.len() >= 3 {
        let e2 = &lin_eqs[2];
        let r_coeff = b_cx * e2.lx + b_cy * e2.ly + e2.lr;
        let r_const = e2.k - a_cx * e2.lx - a_cy * e2.ly;
        if r_coeff.abs() < 1e-9 {
            vec![]
        } else {
            vec![r_const / r_coeff]
        }
    } else if !circle_idx.is_empty() {
        let ci = circle_idx[0];
        if let TangentObject::Circle {
            center: cp,
            radius: cr,
        } = objs[ci]
        {
            let p = a_cx - cp.x;
            let q = a_cy - cp.y;
            let e = eps[ci];
            let a_q = b_cx * b_cx + b_cy * b_cy - e * e;
            let b_q = 2.0 * (p * b_cx + q * b_cy - cr * e);
            let c_q = p * p + q * q - cr * cr;
            solve_quadratic(a_q, b_q, c_q)
        } else {
            vec![]
        }
    } else {
        vec![]
    };

    r_vals
        .into_iter()
        .filter_map(|r| {
            if r <= 1e-4 {
                return None;
            }
            let cx = a_cx + b_cx * r;
            let cy = a_cy + b_cy * r;
            Some((DVec3::new(cx, cy, 0.0), r))
        })
        .collect()
}

/// Circles tangent to three objects when the first two linear constraints have
/// parallel normals, so the centres lie on one line of the plane (collinear
/// circles, or parallel lines). The two constraints give the position `u`
/// along the normal and the radius `r` as a 2x2 system; the offset `w` along
/// the line comes from the third constraint (three lines) or from the circle
/// quadratic (two lines and a circle). `circle` is the first circle's centre,
/// radius and tangency sign.
fn ttt_line_centre_candidates(
    lin_eqs: &[LinEq],
    circle: Option<(DVec3, f64, f64)>,
) -> Vec<(DVec3, f64)> {
    let (e0, e1) = (&lin_eqs[0], &lin_eqs[1]);
    let n0 = e0.lx.hypot(e0.ly);
    let normal = DVec2::new(e0.lx, e0.ly) / n0;
    let along = DVec2::new(-normal.y, normal.x);
    // Along the normal, constraint i reads s_i·u + lr_i·r = k_i.
    let s1 = e1.lx * normal.x + e1.ly * normal.y;
    let det = n0 * e1.lr - s1 * e0.lr;
    if det.abs() < 1e-9 {
        return vec![];
    }
    let u = (e0.k * e1.lr - e0.lr * e1.k) / det;
    let r = (n0 * e1.k - s1 * e0.k) / det;
    let offsets = if let Some(e2) = lin_eqs.get(2) {
        let slope = e2.lx * along.x + e2.ly * along.y;
        if slope.abs() < 1e-9 {
            return vec![];
        }
        vec![(e2.k - e2.lr * r - (e2.lx * normal.x + e2.ly * normal.y) * u) / slope]
    } else if let Some((cp, cr, eps)) = circle {
        let rho = (r + eps * cr).abs();
        let p_u = cp.x * normal.x + cp.y * normal.y;
        let p_w = cp.x * along.x + cp.y * along.y;
        solve_quadratic(1.0, -2.0 * p_w, p_w * p_w + (u - p_u) * (u - p_u) - rho * rho)
    } else {
        return vec![];
    };
    offsets
        .into_iter()
        .map(|w| {
            let c = normal * u + along * w;
            (DVec3::new(c.x, c.y, 0.0), r)
        })
        .collect()
}

// ── Command: Tan, Tan, Radius ──────────────────────────────────────────────

pub struct CircleTTRCommand {
    step: StepTTR,
    default_r: f64,
    plane: WorkingPlane,
    last_cursor: Option<DVec3>,
}

enum StepTTR {
    First,
    Second {
        obj1: TangentObject,
        hit1: DVec3,
    },
    Radius {
        obj1: TangentObject,
        obj2: TangentObject,
        hit1: DVec3,
        hit2: DVec3,
    },
}

impl CircleTTRCommand {
    pub fn new() -> Self {
        Self {
            step: StepTTR::First,
            default_r: defaults::get_circle_radius(),
            plane: WorkingPlane::default(),
            last_cursor: None,
        }
    }

    fn result_for_radius(&self, radius: f64, cursor: Option<DVec3>) -> CmdResult {
        if radius <= 1.0e-9 {
            return CmdResult::ReportError(
                crate::t!("Radius must be greater than zero.").into_owned(),
            );
        }
        let StepTTR::Radius {
            obj1,
            obj2,
            hit1,
            hit2,
        } = &self.step
        else {
            return CmdResult::NeedPoint;
        };
        let Some(center) = pick_best_ttr_candidate(
            *obj1,
            *obj2,
            radius,
            *hit1,
            *hit2,
            cursor,
        ) else {
            return CmdResult::ReportError(crate::tf!(
                "No circle of radius {} is tangent to both selected objects.",
                crate::entities::common::format_length(radius)
            ).into_owned());
        };
        defaults::set_circle_radius(radius);
        CmdResult::CommitAndExit(make_circle(
            self.plane.to_world(center),
            radius,
            self.plane,
        ))
    }

    fn radius_from_point(&self, point: DVec3) -> Option<f64> {
        let StepTTR::Radius { hit2, .. } = &self.step else {
            return None;
        };
        let point = self.plane.to_local(point);
        Some((point.x - hit2.x).hypot(point.y - hit2.y))
    }
}

impl CadCommand for CircleTTRCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE_TTR"
    }

    fn needs_tangent_pick(&self) -> bool {
        matches!(self.step, StepTTR::First | StepTTR::Second { .. })
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, StepTTR::Radius { .. })
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if matches!(self.step, StepTTR::Radius { .. }) {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn prompt(&self) -> String {
        match &self.step {
            StepTTR::First => crate::t!("CIRCLE TTR  Select first tangent object:").into_owned(),
            StepTTR::Second { .. } => crate::t!("CIRCLE TTR  Select second tangent object:").into_owned(),
            StepTTR::Radius { .. } => format!(
                "{} <{:.4}>",
                crate::t!("CIRCLE TTR  Specify radius:"),
                self.default_r
            ),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let cursor_local = self.plane.to_local(pt);
        self.last_cursor = Some(cursor_local);
        self.radius_from_point(pt)
            .map(|radius| self.result_for_radius(radius, Some(cursor_local)))
            .unwrap_or(CmdResult::NeedPoint)
    }

    fn on_tangent_point(&mut self, obj: TangentObject, hit: DVec3) -> CmdResult {
        let obj = tangent_object_local(obj, self.plane);
        let hit = self.plane.to_local(hit);
        match &self.step {
            StepTTR::First => {
                self.step = StepTTR::Second {
                    obj1: obj,
                    hit1: hit,
                };
                CmdResult::NeedPoint
            }
            StepTTR::Second { obj1, hit1 } => {
                let (o1, h1) = (*obj1, *hit1);
                self.step = StepTTR::Radius {
                    obj1: o1,
                    obj2: obj,
                    hit1: h1,
                    hit2: hit,
                };
                self.last_cursor = None;
                CmdResult::NeedPoint
            }
            StepTTR::Radius { .. } => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let r = crate::entities::common::parse_typed_length(text)?;
        if !matches!(self.step, StepTTR::Radius { .. }) {
            return None;
        }
        if r <= 0.0 {
            return Some(CmdResult::ReportError(
                crate::t!("Radius must be greater than zero.").into_owned(),
            ));
        }
        Some(self.result_for_radius(r, self.last_cursor))
    }

    fn on_enter(&mut self) -> CmdResult {
        if matches!(self.step, StepTTR::Radius { .. }) {
            self.result_for_radius(self.default_r, self.last_cursor)
        } else {
            CmdResult::Cancel
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let radius = self.radius_from_point(pt)?;
        let StepTTR::Radius {
            obj1,
            obj2,
            hit1,
            hit2,
        } = &self.step
        else {
            return None;
        };
        let cursor_local = self.plane.to_local(pt);
        self.last_cursor = Some(cursor_local);
        let center = pick_best_ttr_candidate(
            *obj1,
            *obj2,
            radius,
            *hit1,
            *hit2,
            Some(cursor_local),
        )?;
        Some(circle_wire(
            self.plane.to_world(center),
            radius,
            self.plane,
        ))
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        let StepTTR::Radius { hit2, .. } = &self.step else {
            return None;
        };
        Some(DynSpec {
            anchor: DynAnchor::Point(self.plane.to_world(*hit2)),
            fields: vec![DynFieldSpec::new(DynRole::Radius)],
            guide: DynGuide::Radius,
            ref_point: None,
        })
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        self.radius_from_point(cursor)
    }
}

// ── Command: Tan, Tan, Tan ────────────────────────────────────────────────

pub struct CircleTTTCommand {
    objs: Vec<TangentObject>,
    hits: Vec<DVec3>,
    plane: WorkingPlane,
}

impl CircleTTTCommand {
    pub fn new() -> Self {
        Self {
            objs: Vec::new(),
            hits: Vec::new(),
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for CircleTTTCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "CIRCLE_TTT"
    }

    fn needs_tangent_pick(&self) -> bool {
        self.objs.len() < 3
    }

    fn prompt(&self) -> String {
        match self.objs.len() {
            0 => crate::t!("CIRCLE TTT  Select first tangent object:").into_owned(),
            1 => crate::t!("CIRCLE TTT  Select second tangent object:").into_owned(),
            _ => crate::t!("CIRCLE TTT  Select third tangent object:").into_owned(),
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_tangent_point(&mut self, obj: TangentObject, hit: DVec3) -> CmdResult {
        // The solver has no ellipse case: refuse the pick by name, keep the step.
        if matches!(obj, TangentObject::Ellipse { .. }) {
            return CmdResult::ReportError(
                crate::t!("CIRCLE TTT takes lines and circles; ellipses are not supported.")
                    .into_owned(),
            );
        }
        self.objs.push(tangent_object_local(obj, self.plane));
        self.hits.push(self.plane.to_local(hit));
        if self.objs.len() < 3 {
            return CmdResult::NeedPoint;
        }
        let hint = self.hits.iter().fold(DVec3::ZERO, |a, &b| a + b) / 3.0;
        let candidates = ttt_candidates(self.objs[0], self.objs[1], self.objs[2]);
        match best_circle_of(&candidates, hint) {
            Some((center, r)) => {
                defaults::set_circle_radius(r);
                CmdResult::CommitAndExit(make_circle(
                    self.plane.to_world(center),
                    r,
                    self.plane,
                ))
            }
            None => {
                self.objs.pop();
                self.hits.pop();
                CmdResult::ReportError(
                    crate::t!("No circle is tangent to all three selected objects.").into_owned(),
                )
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, _pt: DVec3) -> Option<WireModel> {
        None
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE_2P"] });
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE_3P"] });
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE_CD"] });
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE"] });
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE_TTR"] });
inventory::submit!(crate::command::CommandRegistration { names: &["CIRCLE_TTT"] });

#[cfg(test)]
mod tests {
    use super::*;

    fn has_candidate(cands: &[DVec3], want: DVec3) -> bool {
        cands.iter().any(|c| c.distance(want) < 1e-6)
    }

    /// #814: include circles that enclose both tangent objects.
    #[test]
    fn ttr_two_circles_offers_the_enclosing_solution() {
        let c1 = TangentObject::Circle {
            center: DVec3::new(-3.0, 0.0, 0.0),
            radius: 1.0,
        };
        let c2 = TangentObject::Circle {
            center: DVec3::new(3.0, 0.0, 0.0),
            radius: 1.0,
        };
        let cands = ttr_candidates(c1, c2, 5.0);
        // |P - Ci| = 5 - 1 = 4 puts both small circles inside the new one.
        let y = 7.0f64.sqrt();
        assert!(
            has_candidate(&cands, DVec3::new(0.0, y, 0.0))
                && has_candidate(&cands, DVec3::new(0.0, -y, 0.0)),
            "no enclosing candidate, got {cands:?}"
        );
        // The externally tangent family is still produced.
        assert!(
            cands.iter().any(|c| {
                (c.distance(DVec3::new(-3.0, 0.0, 0.0)) - 6.0).abs() < 1e-6
                    && (c.distance(DVec3::new(3.0, 0.0, 0.0)) - 6.0).abs() < 1e-6
            }),
            "external tangency lost, got {cands:?}"
        );
    }

    /// Include line-circle solutions that enclose the circle.
    #[test]
    fn ttr_line_and_circle_offers_the_enclosing_solution() {
        let line = TangentObject::Line {
            p1: DVec3::ZERO,
            p2: DVec3::new(10.0, 0.0, 0.0),
        };
        let circle = TangentObject::Circle {
            center: DVec3::new(0.0, 2.0, 0.0),
            radius: 1.0,
        };
        let cands = ttr_candidates(line, circle, 5.0);
        // Tangent to y = 0 at distance 5, and |P - (0,2)| = 5 - 1 = 4.
        let x = 7.0f64.sqrt();
        assert!(
            has_candidate(&cands, DVec3::new(x, 5.0, 0.0))
                && has_candidate(&cands, DVec3::new(-x, 5.0, 0.0)),
            "no enclosing candidate, got {cands:?}"
        );
    }

    /// #318: solve a concentric ring with a line through its center.
    #[test]
    fn ttt_concentric_ring_with_line() {
        let inner = TangentObject::Circle { center: DVec3::ZERO, radius: 3.5 };
        let outer = TangentObject::Circle { center: DVec3::ZERO, radius: 5.0 };
        let dir = DVec3::new(0.35, 1.0, 0.0).normalize();
        let line = TangentObject::Line { p1: DVec3::ZERO, p2: dir * 10.0 };
        for order in [
            [inner, outer, line],
            [line, inner, outer],
            [outer, line, inner],
        ] {
            let cands = ttt_candidates(order[0], order[1], order[2]);
            let ok = cands.iter().any(|&(c, r)| {
                let d = (c.x * c.x + c.y * c.y).sqrt();
                (r - 0.75).abs() < 1e-6
                    && (d - 4.25).abs() < 1e-6
                    && (c.x * dir.y - c.y * dir.x).abs() - 0.75 < 1e-6
            });
            assert!(ok, "no annulus candidate, got {cands:?}");
        }
    }

    #[test]
    fn ttr_ellipse_and_circle_test() {
        let e1 = TangentObject::Ellipse {
            center: DVec3::new(-30.0, 0.0, 0.0),
            major_axis: DVec3::new(20.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.5,
        };
        let c2 = TangentObject::Circle {
            center: DVec3::new(30.0, 0.0, 0.0),
            radius: 10.0,
        };
        let cands = ttr_candidates(e1, c2, 20.0);
        assert!(!cands.is_empty(), "ttr_candidates with ellipse + circle should find solutions");
        for c in &cands {
            let dist_to_circle_center = (c.truncate() - DVec2::new(30.0, 0.0)).length();
            assert!(
                (dist_to_circle_center - (20.0 + 10.0)).abs() < 1e-3
                    || (dist_to_circle_center - 10.0).abs() < 1e-3,
                "candidate center {c:?} must be tangent to circle"
            );
        }

        // Test reverse order: circle first, ellipse second
        let cands_rev = ttr_candidates(c2, e1, 20.0);
        assert_eq!(cands.len(), cands_rev.len());
    }

    #[test]
    fn ttr_ellipse_and_line_test() {
        let e = TangentObject::Ellipse {
            center: DVec3::ZERO,
            major_axis: DVec3::new(20.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.5, // b = 10.0, bottom vertex is (0, -10, 0)
        };
        let line = TangentObject::Line {
            p1: DVec3::new(-50.0, -20.0, 0.0),
            p2: DVec3::new(50.0, -20.0, 0.0),
        };
        // Gap at bottom vertex (0, -10) to y = -20 is 10. Radius = 5 fits with center (0, -15, 0).
        let cands = ttr_candidates(e, line, 5.0);
        assert!(!cands.is_empty(), "ttr_candidates with ellipse + line should find solutions");
        assert!(
            cands.iter().any(|c| (c.x.abs() < 1e-3) && ((c.y - (-15.0)).abs() < 1e-3)),
            "should contain bottom vertex solution (0, -15, 0), got: {cands:?}"
        );

        // Reverse order
        let cands_rev = ttr_candidates(line, e, 5.0);
        assert!(!cands_rev.is_empty());
    }

    #[test]
    fn ttr_ellipse_and_ellipse_test() {
        let e1 = TangentObject::Ellipse {
            center: DVec3::new(-25.0, 0.0, 0.0),
            major_axis: DVec3::new(15.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.6,
        };
        let e2 = TangentObject::Ellipse {
            center: DVec3::new(25.0, 0.0, 0.0),
            major_axis: DVec3::new(15.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.6,
        };
        // Gap between right vertex of e1 (-10, 0) and left vertex of e2 (10, 0) is 20.
        // A circle with radius 10 fits at (0, 0, 0).
        let cands_10 = ttr_candidates(e1, e2, 10.0);
        assert!(!cands_10.is_empty(), "ttr_candidates with ellipse + ellipse should find solutions for R=10");
        assert!(
            cands_10.iter().any(|c| c.length() < 1e-2),
            "should contain center solution at approx (0,0,0), got: {cands_10:?}"
        );

        // Radius 15 should yield symmetric solutions above and below x-axis
        let cands_15 = ttr_candidates(e1, e2, 15.0);
        assert!(!cands_15.is_empty(), "ttr_candidates with ellipse + ellipse should find solutions for R=15");
        assert!(cands_15.iter().any(|c| c.y > 1.0));
        assert!(cands_15.iter().any(|c| c.y < -1.0));
    }

    /// The tangency residuals of an ellipse TTR solution, measured on the true
    /// ellipse (the kernel's exact nearest point), not on a polyline of it.
    fn ellipse_tangency_residual(ell: &TangentObject, c: DVec3, radius: f64) -> f64 {
        let TangentObject::Ellipse { center, major_axis, normal, minor_axis_ratio } = ell else {
            panic!("expected an ellipse");
        };
        let e = Ellipse2D::new(
            DVec2::new(center.x, center.y),
            DVec2::new(major_axis.x, major_axis.y),
            normal.z,
            *minor_axis_ratio,
        );
        let nearest = e.project_point(DVec2::new(c.x, c.y));
        (DVec2::new(c.x, c.y) - nearest).length() - radius
    }

    #[test]
    fn ttr_ellipse_and_slanted_line_solutions_are_tangent_to_1e_minus_12() {
        // A rotated ellipse, so the tangency is not on an axis where rounding
        // would be kind to the solver.
        let ellipse = TangentObject::Ellipse {
            center: DVec3::new(3.0, -2.0, 0.0),
            major_axis: DVec3::new(20.0 * 0.866_025_403_784_438_6, 20.0 * 0.5, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.5,
        };
        let line = TangentObject::Line {
            p1: DVec3::new(-40.0, 7.0, 0.0),
            p2: DVec3::new(40.0, -3.0, 0.0),
        };
        let radius = 2.5;
        let cands = ttr_candidates(ellipse, line, radius);
        assert!(!cands.is_empty(), "ellipse + slanted line should have solutions");
        let (lp1, lp2) = (DVec2::new(-40.0, 7.0), DVec2::new(40.0, -3.0));
        let dir = (lp2 - lp1).normalize();
        let normal = DVec2::new(-dir.y, dir.x);
        for c in &cands {
            let line_gap = (DVec2::new(c.x, c.y) - lp1).dot(normal).abs() - radius;
            assert!(line_gap.abs() < 1e-12, "line gap {line_gap:e} at {c:?}");
            let ell_gap = ellipse_tangency_residual(&ellipse, *c, radius);
            assert!(ell_gap.abs() < 1e-12, "ellipse gap {ell_gap:e} at {c:?}");
        }
    }

    #[test]
    fn ttr_ellipse_and_circle_solutions_are_tangent_to_1e_minus_12() {
        let ellipse = TangentObject::Ellipse {
            center: DVec3::new(-30.0, 0.0, 0.0),
            major_axis: DVec3::new(20.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.5,
        };
        let circle = TangentObject::Circle {
            center: DVec3::new(30.0, 0.0, 0.0),
            radius: 10.0,
        };
        let radius = 20.0;
        let cands = ttr_candidates(ellipse, circle, radius);
        assert!(!cands.is_empty(), "ellipse + circle should have solutions");
        for c in &cands {
            let ell_gap = ellipse_tangency_residual(&ellipse, *c, radius);
            assert!(ell_gap.abs() < 1e-12, "ellipse gap {ell_gap:e} at {c:?}");
            let circle_gap = (DVec2::new(c.x, c.y) - DVec2::new(30.0, 0.0)).length();
            let on_outside = (circle_gap - (10.0 + radius)).abs();
            let on_inside = (circle_gap - (10.0 - radius).abs()).abs();
            assert!(
                on_outside.min(on_inside) < 1e-12,
                "circle gap {circle_gap:e} at {c:?}"
            );
        }
    }

    #[test]
    fn ttr_large_radius_stays_on_cursor_side_acute_angle() {
        let l1 = TangentObject::Line {
            p1: DVec3::ZERO,
            p2: DVec3::new(100.0, 0.0, 0.0),
        };
        let ang = 30.0f64.to_radians();
        let l2 = TangentObject::Line {
            p1: DVec3::ZERO,
            p2: DVec3::new(100.0 * ang.cos(), 100.0 * ang.sin(), 0.0),
        };
        let hit1 = DVec3::new(20.0, 0.0, 0.0);
        let hit2 = DVec3::new(20.0 * ang.cos(), 20.0 * ang.sin(), 0.0);

        // Test across a wide range of radii from small to very large
        for &r in &[5.0, 10.0, 30.0, 50.0, 100.0, 500.0, 2000.0] {
            // Cursor in the acute 30-degree wedge (x > 0, y > 0)
            let cursor = DVec3::new(r * 0.8, r * 0.2, 0.0);
            let center = pick_best_ttr_candidate(l1, l2, r, hit1, hit2, Some(cursor))
                .expect("should find candidate");
            assert!(
                center.x > 0.0 && center.y > 0.0,
                "center should stay in acute wedge (x > 0, y > 0) for r={r}, but got {center:?}"
            );

            // Also test when cursor is None (using pick points): should also stay in acute wedge
            let center_no_cur = pick_best_ttr_candidate(l1, l2, r, hit1, hit2, None)
                .expect("should find candidate without cursor");
            assert!(
                center_no_cur.x > 0.0 && center_no_cur.y > 0.0,
                "center without cursor should stay in acute wedge for r={r}, but got {center_no_cur:?}"
            );

            // If cursor intentionally moves into obtuse 150-degree wedge (x < 0, y > 0)
            let cursor_obtuse = DVec3::new(-r * 0.5, r * 0.5, 0.0);
            let center_obtuse = pick_best_ttr_candidate(l1, l2, r, hit1, hit2, Some(cursor_obtuse))
                .expect("should find candidate");
            assert!(
                center_obtuse.x < 0.0 && center_obtuse.y > 0.0,
                "center should follow cursor into obtuse wedge (x < 0, y > 0) for r={r}, got {center_obtuse:?}"
            );
        }
    }

    #[test]
    fn ttr_two_circles_large_radius_stays_on_cursor_side() {
        let c1 = TangentObject::Circle {
            center: DVec3::new(-20.0, 0.0, 0.0),
            radius: 10.0,
        };
        let c2 = TangentObject::Circle {
            center: DVec3::new(20.0, 0.0, 0.0),
            radius: 10.0,
        };
        let hit1 = DVec3::new(-20.0, 10.0, 0.0);
        let hit2 = DVec3::new(20.0, 10.0, 0.0);

        for &r in &[25.0, 35.0, 50.0, 100.0, 500.0, 2000.0] {
            // Cursor above both circles
            let cursor = DVec3::new(0.0, r + 10.0, 0.0);
            let center = pick_best_ttr_candidate(c1, c2, r, hit1, hit2, Some(cursor))
                .expect("should find candidate");
            assert!(
                center.y > 10.0,
                "circle should stay externally tangent above circles for r={r}, but got {center:?}"
            );
        }
    }

    #[test]
    fn center_diameter_runs_its_steps_without_panicking() {
        let mut cmd = CircleCDCommand::new();
        assert!(cmd.dyn_spec().is_none());
        assert!(matches!(cmd.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(cmd.dyn_spec().is_some());
        assert!(!cmd.prompt().is_empty());
        assert!(cmd.on_mouse_move(DVec3::new(3.0, 0.0, 0.0)).is_some());
        assert!(matches!(
            cmd.on_text_input("6"),
            Some(CmdResult::CommitAndExit(_))
        ));
    }

    /// No circle of the typed radius touches two parallel lines 2 apart: the
    /// radius is refused with that reason, nothing is drawn, the step stays.
    #[test]
    fn ttr_radius_without_a_tangent_circle_reports_why() {
        let mut cmd = CircleTTRCommand::new();
        let line = |y: f64| TangentObject::Line {
            p1: DVec3::new(0.0, y, 0.0),
            p2: DVec3::new(10.0, y, 0.0),
        };
        cmd.on_tangent_point(line(0.0), DVec3::new(5.0, 0.0, 0.0));
        cmd.on_tangent_point(line(2.0), DVec3::new(5.0, 2.0, 0.0));
        match cmd.on_text_input("5") {
            Some(CmdResult::ReportError(message)) => {
                assert!(message.contains("radius"), "{message}");
            }
            _ => panic!("no tangent circle of radius 5 must be reported"),
        }
        assert!(matches!(cmd.step, StepTTR::Radius { .. }));
    }

    /// Three parallel lines have no common tangent circle: the third pick is
    /// refused with that reason and the first two picks are kept.
    #[test]
    fn ttt_without_a_tangent_circle_reports_why_and_keeps_two_picks() {
        let mut cmd = CircleTTTCommand::new();
        let line = |y: f64| TangentObject::Line {
            p1: DVec3::new(0.0, y, 0.0),
            p2: DVec3::new(10.0, y, 0.0),
        };
        cmd.on_tangent_point(line(0.0), DVec3::new(5.0, 0.0, 0.0));
        cmd.on_tangent_point(line(2.0), DVec3::new(5.0, 2.0, 0.0));
        match cmd.on_tangent_point(line(4.0), DVec3::new(5.0, 4.0, 0.0)) {
            CmdResult::ReportError(message) => assert!(message.contains("tangent"), "{message}"),
            _ => panic!("no circle tangent to three parallel lines must be reported"),
        }
        assert_eq!(cmd.objs.len(), 2);
    }

    /// Collinear points make no circle: nothing is previewed for them, and the
    /// third point is refused with that reason while the two picks are kept.
    #[test]
    fn circle_3p_collinear_points_show_no_circle_and_refuse_to_commit() {
        let mut cmd = Circle3PCommand::new();
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        cmd.on_point(DVec3::new(5.0, 0.0, 0.0));
        assert!(cmd.on_mouse_move(DVec3::new(10.0, 0.0, 0.0)).is_none());
        match cmd.on_point(DVec3::new(10.0, 0.0, 0.0)) {
            CmdResult::ReportError(message) => {
                assert!(message.contains("collinear"), "{message}");
            }
            _ => panic!("collinear third point must be refused with a message"),
        }
        assert_eq!(cmd.pts.len(), 2);
        assert!(matches!(
            cmd.on_point(DVec3::new(5.0, 5.0, 0.0)),
            CmdResult::CommitAndExit(_)
        ));
    }

    /// Coincident diameter ends make no circle: CIRCLE 2P refuses them with a
    /// message, draws no preview, and keeps the second-end prompt.
    #[test]
    fn circle_2p_coincident_ends_are_refused_and_the_second_end_is_asked_again() {
        let mut cmd = Circle2PCommand::new();
        cmd.on_point(DVec3::new(1.0, 1.0, 0.0));
        assert!(cmd.on_mouse_move(DVec3::new(1.0, 1.0, 0.0)).is_none());
        match cmd.on_point(DVec3::new(1.0, 1.0, 0.0)) {
            CmdResult::ReportError(message) => {
                assert!(message.contains("different"), "{message}");
            }
            _ => panic!("coincident diameter ends must be refused with a message"),
        }
        assert!(cmd.p1.is_some());
        assert!(matches!(
            cmd.on_point(DVec3::new(5.0, 1.0, 0.0)),
            CmdResult::CommitAndExit(_)
        ));
    }

    /// A typed TTR radius of zero or less is refused with the radius message at
    /// the radius step, and the step stays up for another value.
    #[test]
    fn ttr_typed_zero_or_negative_radius_is_refused_by_name() {
        let mut cmd = CircleTTRCommand::new();
        let line = |y: f64| TangentObject::Line {
            p1: DVec3::new(0.0, y, 0.0),
            p2: DVec3::new(10.0, y, 0.0),
        };
        cmd.on_tangent_point(line(0.0), DVec3::new(5.0, 0.0, 0.0));
        cmd.on_tangent_point(line(2.0), DVec3::new(5.0, 2.0, 0.0));
        for text in ["0", "-5"] {
            match cmd.on_text_input(text) {
                Some(CmdResult::ReportError(message)) => {
                    assert!(message.contains("Radius must be greater than zero"), "{message}");
                }
                _ => panic!("typed radius {text} must be refused with a message"),
            }
            assert!(matches!(cmd.step, StepTTR::Radius { .. }));
        }
    }

    /// D1-010: three equal circles with collinear centres have tangent circles
    /// on both sides of their centre line. TTT must offer them and commit one.
    #[test]
    fn ttt_collinear_centres_offer_and_commit_a_tangent_circle() {
        let circle = |x: f64| TangentObject::Circle {
            center: DVec3::new(x, 0.0, 0.0),
            radius: 1.0,
        };
        let cands = ttt_candidates(circle(0.0), circle(4.0), circle(8.0));
        for y in [45f64.sqrt(), -45f64.sqrt()] {
            let want = DVec3::new(2.0, y, 0.0);
            assert!(
                cands.iter().any(|(c, r)| c.distance(want) < 1e-6 && (r - 8.0).abs() < 1e-6),
                "centre {want:?} radius 8 missing from {cands:?}"
            );
        }
        let mut cmd = CircleTTTCommand::new();
        cmd.on_tangent_point(circle(0.0), DVec3::new(1.0, 0.0, 0.0));
        cmd.on_tangent_point(circle(4.0), DVec3::new(5.0, 0.0, 0.0));
        match cmd.on_tangent_point(circle(8.0), DVec3::new(9.0, 0.0, 0.0)) {
            CmdResult::CommitAndExit(_) => {}
            CmdResult::ReportError(message) => panic!("collinear circles refused: {message}"),
            _ => panic!("the third circle should commit a tangent circle"),
        }
    }

    /// D1-011: an ellipse among the TTT objects is refused by name at its pick,
    /// and nothing is stored, so the step stays open.
    #[test]
    fn ttt_ellipse_pick_is_refused_by_name_and_not_stored() {
        let mut cmd = CircleTTTCommand::new();
        let ellipse = TangentObject::Ellipse {
            center: DVec3::ZERO,
            major_axis: DVec3::new(10.0, 0.0, 0.0),
            normal: DVec3::Z,
            minor_axis_ratio: 0.5,
        };
        match cmd.on_tangent_point(ellipse, DVec3::new(10.0, 0.0, 0.0)) {
            CmdResult::ReportError(message) => {
                assert!(message.to_lowercase().contains("ellipse"), "{message}");
            }
            _ => panic!("an ellipse pick must be refused with its name"),
        }
        assert!(cmd.objs.is_empty());
        assert!(cmd.hits.is_empty());
    }

    /// D1-012: the tangent circles of an ellipse and a circle do not depend on
    /// where the drawing sits. At georeferenced coordinates the rounding error of
    /// a root's residual is above the old fixed 1e-9, which dropped every root.
    #[test]
    fn ttr_ellipse_and_circle_solutions_do_not_depend_on_the_origin_offset() {
        let at = |offset: f64| {
            let ellipse = TangentObject::Ellipse {
                center: DVec3::new(offset, 0.0, 0.0),
                major_axis: DVec3::new(20.0, 0.0, 0.0),
                normal: DVec3::Z,
                minor_axis_ratio: 0.5,
            };
            let circle = TangentObject::Circle {
                center: DVec3::new(offset + 30.0, 0.0, 0.0),
                radius: 10.0,
            };
            ttr_candidates(ellipse, circle, 5.0)
        };
        let origin = at(0.0);
        assert!(!origin.is_empty(), "the configuration has tangent circles at the origin");
        for offset in [1.0e7, 3.0e7, 1.0e8] {
            let far = at(offset);
            assert_eq!(
                far.len(),
                origin.len(),
                "offset {offset}: far {far:?} vs origin {origin:?}"
            );
        }
    }

}
