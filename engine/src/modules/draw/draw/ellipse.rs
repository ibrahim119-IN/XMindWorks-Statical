// Ellipse tool — ribbon dropdown + all OpenCADStudio ellipse creation methods.
//
// Commands:
//   ELLIPSE      — Axis, End by default (axis endpoints → other half-axis);
//                  Center option (centre → axis endpoint → other half-axis)
//   ELLIPSE_AXIS — Axis, End     (axis endpoint 1 → endpoint 2 → minor distance)
//   ELLIPSE_ARC  — Ellipse Arc   (shape as above, then start/end parametric angles)

use crate::t;
use codec::types::Vector3;
use codec::{Ellipse, EntityType};

use crate::app::IsoPlane;
use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::entities::common::{format_angle, format_length};
use crate::modules::IconKind;
use crate::scene::model::wire_model::{TangentGeom, WireModel};
use glam::DVec3;

const TAU: f64 = std::f64::consts::TAU;

/// Lengths and angles below this are treated as zero.
const EPS: f64 = 1e-9;

const MAJOR_ZERO: &str = "Major axis endpoint must differ from the centre.";
const MINOR_ZERO: &str = "Minor axis must be nonzero: pick a point off the major axis.";
const MINOR_TYPED: &str = "Enter a positive half-length for the minor axis.";
const SWEEP_ZERO: &str = "The end angle must differ from the start angle.";

/// Axes of the ellipse for a minor half-length `minor_len` measured from the
/// major axis. The one rule for typed, pointer and preview minor input: a
/// minor longer than the major swaps the axes, as AutoCAD does, so the result
/// is the same ellipse with the longer axis as the major. Returns the major
/// axis vector and the minor/major ratio, or `None` when there is no minor
/// axis to build (zero or non-finite length).
fn ellipse_shape(major: DVec3, minor_len: f64, plane: WorkingPlane) -> Option<(DVec3, f64)> {
    let major_len = major.length();
    if !minor_len.is_finite() || minor_len <= EPS || major_len <= EPS {
        return None;
    }
    if minor_len <= major_len {
        return Some((major, minor_len / major_len));
    }
    // The longer axis lies along the minor direction the ellipse uses.
    let minor_dir = plane.z.cross(major / major_len).normalize_or(plane.y);
    Some((minor_dir * minor_len, major_len / minor_len))
}

/// Unclamped distance from `pt` to the major axis line through `center`.
fn minor_distance(center: DVec3, major: DVec3, pt: DVec3) -> f64 {
    let r_major = major.length();
    if r_major < EPS {
        return 0.0;
    }
    let major_dir = major / r_major;
    let to_pt = pt - center;
    (to_pt - major_dir * to_pt.dot(major_dir)).length()
}

/// The arc from `t_start` counter-clockwise to `t_end` (parametric angles).
/// Both directions come only from the picked or typed angles.
fn ellipse_arc_result(
    center: DVec3,
    major: DVec3,
    ratio: f64,
    t_start: f64,
    t_end: f64,
    plane: WorkingPlane,
) -> CmdResult {
    let t_start = t_start.rem_euclid(TAU);
    let t_end = t_end.rem_euclid(TAU);
    if (t_end - t_start).rem_euclid(TAU) < EPS {
        return CmdResult::ReportError(SWEEP_ZERO.into());
    }
    CmdResult::CommitAndExit(EntityType::Ellipse(make_ellipse(
        center, major, ratio, t_start, t_end, plane,
    )))
}

// ── Icons ─────────────────────────────────────────────────────────────────

const ICON_CTR: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/ellipse/ellipse_ctr.svg"
));
const ICON_AXIS: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/ellipse/ellipse_axis.svg"
));
const ICON_ARC: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/ellipse/ellipse_arc.svg"
));

// ── Dropdown metadata ─────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "ELLIPSE";

/// Ribbon entries. "ELLIPSE C" is the Center entry: the app starts ELLIPSE
/// already at the centre step (see `EllipseCommand::center_flow`).
pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    ("ELLIPSE", "Axis, End", ICON_AXIS),
    ("ELLIPSE C", "Center, Axes", ICON_CTR),
    ("ELLIPSE_ARC", "Ellipse Arc", ICON_ARC),
];

pub const ICON: IconKind = ICON_AXIS;

// ── Shared helpers ────────────────────────────────────────────────────────

/// Preview wire for a full or partial ellipse.
fn ellipse_wire(
    center: DVec3,
    major: DVec3, // vector from center to major-axis endpoint
    ratio: f64,   // minor/major
    t_start: f64,
    t_end: f64,
    plane: WorkingPlane,
) -> WireModel {
    let r_major = major.length();
    if r_major < 1e-9 {
        return WireModel::solid("rubber_band".into(), vec![], WireModel::PREVIEW, false);
    }
    let major_dir = major / r_major;
    let v = plane.z.cross(major_dir).normalize_or(plane.y);
    let segs = 64u32;
    // Unwrap t_end so the arc goes counter-clockwise.
    let t_e = if t_end <= t_start { t_end + TAU } else { t_end };
    let pts: Vec<[f64; 3]> = (0..=segs)
        .map(|i| {
            let t = t_start + (t_e - t_start) * (i as f64 / segs as f64);
            let p = center + t.cos() * r_major * major_dir + t.sin() * r_major * ratio * v;
            [p.x, p.y, p.z]
        })
        .collect();
    let mut wire = WireModel::solid_f64("rubber_band".into(), pts, WireModel::PREVIEW, false);
    wire.tangent_geoms.push(TangentGeom::PlanarEllipse {
        center: [center.x, center.y, center.z],
        major_axis: [major.x, major.y, major.z],
        normal: plane.z.to_array(),
        minor_axis_ratio: ratio,
        start_param: t_start,
        end_param: t_e,
    });
    wire
}

/// Convert a world point to the parametric angle on the ellipse.
fn param_angle(center: DVec3, major_dir: DVec3, v: DVec3, pt: DVec3, ratio: f64) -> f64 {
    let d = pt - center;
    let u_proj = d.dot(major_dir);
    let v_proj = d.dot(v);
    // Inverse-map: on ellipse x=cos(t)*r_major, y=sin(t)*r_major*ratio
    // → t = atan2(v_proj / (r_major*ratio), u_proj / r_major) but we normalise
    v_proj.atan2(u_proj * ratio).rem_euclid(TAU)
}

/// Converts a typed polar angle (from the major axis, counter-clockwise) to the
/// ellipse parameter. It is the inverse of the ray mapping in `param_angle`, so
/// a typed 45 and a picked point on the 45 degree ray give the same parameter.
fn param_from_polar_angle(theta: f64, ratio: f64) -> f64 {
    theta.sin().atan2(ratio * theta.cos()).rem_euclid(TAU)
}

/// A typed ellipse parameter: a number of radians, as the PARAMETER option takes.
fn parse_typed_parameter(text: &str) -> Option<f64> {
    let value: f64 = text.trim().replace(',', ".").parse().ok()?;
    value.is_finite().then_some(value)
}

/// The polar angle from the major axis of the ellipse parameter `t`: the
/// inverse of `param_from_polar_angle`.
fn polar_from_param(t: f64, ratio: f64) -> f64 {
    (ratio * t.sin()).atan2(t.cos()).rem_euclid(TAU)
}

/// Build the final Ellipse entity.
fn make_ellipse(
    center: DVec3,
    major: DVec3,
    ratio: f64,
    t_start: f64,
    t_end: f64,
    plane: WorkingPlane,
) -> Ellipse {
    Ellipse {
        center: Vector3::new(center.x, center.y, center.z),
        major_axis: Vector3::new(major.x, major.y, major.z),
        minor_axis_ratio: ratio,
        start_parameter: t_start,
        end_parameter: t_end,
        normal: Vector3::new(plane.z.x, plane.z.y, plane.z.z),
        ..Default::default()
    }
}

// ── 1. ELLIPSE and ELLIPSE_AXIS ───────────────────────────────────────────
//   Axis flow (all three): axis endpoint 1 → axis endpoint 2 → other
//                     half-axis or Rotation.
//   Center flow (ELLIPSE, ELLIPSE_ARC): centre → axis endpoint → other
//                     half-axis or Rotation.

/// Which command a shared ellipse shape belongs to: its wording and options.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// ELLIPSE: the axis flow by default, the Center flow and Arc by keyword.
    Ellipse,
    /// ELLIPSE_AXIS: the axis flow only.
    Axis,
    /// ELLIPSE_ARC: the shape of ELLIPSE, then the arc's angles.
    Arc,
}

/// Where the shape construction stands.
#[derive(Clone, Copy)]
enum ShapeStep {
    /// Axis flow: the first axis endpoint. The Center keyword switches flows here.
    Start,
    /// Center flow: the centre.
    CenterStart,
    /// Axis flow: the second axis endpoint.
    AxisEnd { first: DVec3 },
    /// Center flow: the axis endpoint, measured from the centre.
    CenterEnd { center: DVec3 },
    /// The other half-axis, measured from the centre: a distance or a pointer.
    OtherAxis { center: DVec3, major: DVec3 },
    /// The rotation about the major axis: a typed angle or a picked point.
    Rotation { center: DVec3, major: DVec3 },
    /// Isocircle: the centre of the circle in the isometric plane.
    IsoCenter,
    /// Isocircle: the radius, typed or picked from the centre, or Diameter.
    IsoRadius { center: DVec3 },
    /// Isocircle: the diameter, typed or picked from the centre.
    IsoDiameter { center: DVec3 },
}

/// The ellipse shape ELLIPSE, ELLIPSE_AXIS and ELLIPSE_ARC build: the flow that
/// takes the centre and the major axis, then the other half-axis or a rotation.
#[derive(Clone, Copy)]
struct Shape {
    kind: Kind,
    step: ShapeStep,
    plane: WorkingPlane,
    /// The isometric plane while isometric snap is on; ELLIPSE then offers the
    /// Isocircle option (AutoCAD offers it only with isometric snap).
    iso: Option<IsoPlane>,
}

/// What an input did to a shape.
enum Built {
    /// The shape needs more input; the step has advanced.
    Next,
    /// The ellipse is fixed: centre, major half-axis vector and minor/major ratio.
    Done {
        center: DVec3,
        major: DVec3,
        ratio: f64,
    },
    /// The input is refused by name; the step is unchanged.
    Refused(String),
    /// A keyword hands the prompt to another command.
    Dispatch(&'static str),
}

/// AutoCAD's limit for a rotation about the major axis.
const ROTATION_LIMIT_DEG: f64 = 89.4;

/// Whether a rotation (radians) is in range: 0 up to the limit.
fn rotation_in_range(angle: f64) -> bool {
    (0.0..ROTATION_LIMIT_DEG.to_radians()).contains(&angle)
}

/// The rotation a picked point stands for: the angle at the centre between the
/// major axis and the point, measured as a turn about the axis. `None` when
/// the point is the centre, which gives no angle.
fn pick_angle(center: DVec3, major: DVec3, pt: DVec3) -> Option<f64> {
    let v = pt - center;
    if v.length() < EPS {
        return None;
    }
    Some(v.cross(major).length().atan2(v.dot(major)))
}

/// The major half-axis of an isocircle per unit of radius, sqrt(3/2), and its
/// minor/major ratio, 1/sqrt(3). AutoCAD 2027 draws a radius of 5 with a major
/// half-axis of 6.12372 and a ratio of 0.57735.
const ISO_MAJOR_PER_RADIUS: f64 = 1.224_744_871_391_589;
const ISO_RATIO: f64 = 0.577_350_269_189_625_8;

const ISO_RADIUS_ZERO: &str = "Radius of isocircle must be nonzero: pick a point off the centre.";
const ISO_DIAMETER_ZERO: &str = "Diameter of isocircle must be nonzero: type a diameter.";
const ISO_DIAMETER_TYPED: &str = "Type the diameter of isocircle.";

/// The major axis of an isocircle of `radius` in the isometric plane `iso`, in
/// the working plane. AutoCAD 2027 measured the Left plane's major axis at -60
/// degrees and the Top plane's at 180 degrees (horizontal, toward -X). The
/// Right plane is not measured: it is taken as the mirror of Left, at +60.
fn isocircle_major(iso: IsoPlane, plane: WorkingPlane, radius: f64) -> DVec3 {
    let degrees = match iso {
        IsoPlane::Left => -60.0_f64,
        IsoPlane::Top => 180.0,
        IsoPlane::Right => 60.0,
    };
    let (sin, cos) = degrees.to_radians().sin_cos();
    (plane.x * cos + plane.y * sin).normalize_or(plane.x) * radius * ISO_MAJOR_PER_RADIUS
}

/// The ellipse for a rotation `angle` about the major axis, refused past the
/// limit. A circle on the first axis turned by `angle` projects to an ellipse
/// whose minor/major ratio is the cosine of that angle.
fn rotated(center: DVec3, major: DVec3, angle: f64) -> Built {
    if !rotation_in_range(angle) {
        return Built::Refused(
            crate::tf!(
                "Rotation must be from 0 to {}.",
                format_angle(ROTATION_LIMIT_DEG.to_radians())
            )
            .into_owned(),
        );
    }
    Built::Done {
        center,
        major,
        ratio: angle.cos(),
    }
}

/// The refusal for a rotation that needs a typed angle.
fn typed_rotation_message() -> String {
    crate::tf!(
        "Type a rotation angle from 0 to {}.",
        format_angle(ROTATION_LIMIT_DEG.to_radians())
    )
    .into_owned()
}

impl Shape {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            step: ShapeStep::Start,
            plane: WorkingPlane::default(),
            iso: None,
        }
    }

    /// Whether the Center flow is offered at the first prompt.
    fn offers_center(&self) -> bool {
        self.kind != Kind::Axis
    }

    fn prompt(&self) -> String {
        match (self.kind, self.step) {
            (Kind::Ellipse, ShapeStep::Start) if self.iso.is_some() => {
                t!("ELLIPSE  Specify axis endpoint of ellipse or [Arc/Center/Isocircle]:")
                    .into_owned()
            }
            (Kind::Ellipse, ShapeStep::Start) => {
                t!("ELLIPSE  Specify axis endpoint of ellipse or [Arc/Center]:").into_owned()
            }
            (_, ShapeStep::IsoCenter) => t!("ELLIPSE  Specify center of isocircle:").into_owned(),
            (_, ShapeStep::IsoRadius { .. }) => {
                t!("ELLIPSE  Specify radius of isocircle or [Diameter]:").into_owned()
            }
            (_, ShapeStep::IsoDiameter { .. }) => {
                t!("ELLIPSE  Specify diameter of isocircle:").into_owned()
            }
            (Kind::Ellipse, ShapeStep::CenterStart) => {
                t!("ELLIPSE  Specify center of ellipse:").into_owned()
            }
            (Kind::Ellipse, ShapeStep::AxisEnd { .. }) => {
                t!("ELLIPSE  Specify second endpoint of axis:").into_owned()
            }
            (Kind::Ellipse, ShapeStep::CenterEnd { .. }) => {
                t!("ELLIPSE  Specify endpoint of axis:").into_owned()
            }
            (Kind::Ellipse, ShapeStep::OtherAxis { major, .. }) => crate::tf!(
                "ELLIPSE  Specify distance to other axis or [Rotation]  [major r={}]:",
                format_length(major.length())
            )
            .into_owned(),
            (Kind::Ellipse, ShapeStep::Rotation { .. }) => {
                t!("ELLIPSE  Specify rotation around major axis:").into_owned()
            }
            (Kind::Axis, ShapeStep::AxisEnd { .. }) => {
                t!("ELLIPSE (Axis)  Specify second endpoint of major axis:").into_owned()
            }
            (Kind::Axis, ShapeStep::OtherAxis { major, .. }) => crate::tf!(
                "ELLIPSE (Axis)  Specify distance to other axis or [Rotation]  [major r={}]:",
                format_length(major.length())
            )
            .into_owned(),
            (Kind::Axis, ShapeStep::Rotation { .. }) => {
                t!("ELLIPSE (Axis)  Specify rotation around major axis:").into_owned()
            }
            (Kind::Arc, ShapeStep::Start) => {
                t!("ELLIPSE ARC  Specify axis endpoint of elliptical arc or [Center]:").into_owned()
            }
            (Kind::Arc, ShapeStep::CenterStart) => t!("ELLIPSE ARC  Specify center:").into_owned(),
            (Kind::Arc, ShapeStep::AxisEnd { .. }) => {
                t!("ELLIPSE ARC  Specify second endpoint of axis:").into_owned()
            }
            (Kind::Arc, ShapeStep::CenterEnd { .. }) => {
                t!("ELLIPSE ARC  Specify endpoint of axis:").into_owned()
            }
            (Kind::Arc, ShapeStep::OtherAxis { major, .. }) => crate::tf!(
                "ELLIPSE ARC  Specify distance to other axis or [Rotation]  [major r={}]:",
                format_length(major.length())
            )
            .into_owned(),
            (Kind::Arc, ShapeStep::Rotation { .. }) => {
                t!("ELLIPSE ARC  Specify rotation around major axis:").into_owned()
            }
            // The Axis kind starts at its first endpoint and never enters the
            // centre flow, so only the first prompt is left for those steps.
            (
                Kind::Axis,
                ShapeStep::Start | ShapeStep::CenterStart | ShapeStep::CenterEnd { .. },
            ) => t!("ELLIPSE (Axis)  Specify first endpoint of major axis:").into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match (self.kind, self.step) {
            (Kind::Ellipse, ShapeStep::Start) => {
                let mut options = vec![
                    CmdOption::new("Arc", "ARC"),
                    CmdOption::new("Center", "CENTER"),
                ];
                if self.iso.is_some() {
                    options.push(CmdOption::new("Isocircle", "ISOCIRCLE"));
                }
                options
            }
            (Kind::Arc, ShapeStep::Start) => vec![CmdOption::new("Center", "CENTER")],
            (_, ShapeStep::OtherAxis { .. }) => vec![CmdOption::new("Rotation", "ROTATION")],
            (_, ShapeStep::IsoRadius { .. }) => vec![CmdOption::new("Diameter", "DIAMETER")],
            _ => vec![],
        }
    }

    fn accepts_keywords(&self) -> bool {
        !self.options().is_empty()
    }

    fn input_kind(&self) -> crate::command::InputKind {
        use crate::command::InputKind;
        // A rotation is typed in full, so its text goes straight to the
        // command line rather than through the dynamic boxes.
        match self.step {
            ShapeStep::Rotation { .. } | ShapeStep::IsoDiameter { .. } => InputKind::SingleToken,
            _ => InputKind::Point,
        }
    }

    /// Takes the major half-axis from `center`, or refuses a zero-length one.
    fn enter_other_axis(&mut self, center: DVec3, major: DVec3) -> Built {
        if major.length() < EPS {
            return Built::Refused(MAJOR_ZERO.into());
        }
        self.step = ShapeStep::OtherAxis { center, major };
        Built::Next
    }

    /// Fixes the ellipse for the other half-axis `minor_len`; a length that
    /// gives no minor axis is refused with `refusal` and the step stays.
    fn commit_other_axis(
        &self,
        center: DVec3,
        major: DVec3,
        minor_len: f64,
        refusal: &str,
    ) -> Built {
        match ellipse_shape(major, minor_len, self.plane) {
            Some((major, ratio)) => Built::Done {
                center,
                major,
                ratio,
            },
            None => Built::Refused(refusal.into()),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> Built {
        match self.step {
            ShapeStep::Start => {
                self.step = ShapeStep::AxisEnd { first: pt };
                Built::Next
            }
            ShapeStep::CenterStart => {
                self.step = ShapeStep::CenterEnd { center: pt };
                Built::Next
            }
            ShapeStep::AxisEnd { first } => {
                let center = (first + pt) * 0.5;
                self.enter_other_axis(center, pt - center)
            }
            ShapeStep::CenterEnd { center } => self.enter_other_axis(center, pt - center),
            ShapeStep::OtherAxis { center, major } => {
                self.commit_other_axis(center, major, minor_distance(center, major, pt), MINOR_ZERO)
            }
            ShapeStep::Rotation { center, major } => match pick_angle(center, major, pt) {
                Some(angle) => rotated(center, major, angle),
                None => Built::Refused(typed_rotation_message()),
            },
            ShapeStep::IsoCenter => {
                self.step = ShapeStep::IsoRadius { center: pt };
                Built::Next
            }
            ShapeStep::IsoRadius { center } => {
                self.commit_isocircle(center, (pt - center).length(), ISO_RADIUS_ZERO)
            }
            // A pointer does not give a diameter here: it is typed, as Rotation is.
            ShapeStep::IsoDiameter { .. } => Built::Refused(ISO_DIAMETER_TYPED.into()),
        }
    }

    /// The isocircle a pointer at `pt` would fix at the radius prompt, shown
    /// only where it would commit.
    fn isocircle_preview(&self, center: DVec3, pt: DVec3) -> Option<WireModel> {
        let Built::Done { major, ratio, .. } =
            self.commit_isocircle(center, (pt - center).length(), ISO_RADIUS_ZERO)
        else {
            return None;
        };
        Some(ellipse_wire(center, major, ratio, 0.0, TAU, self.plane))
    }

    /// Fixes the isocircle of `radius` about `center`. A radius that gives no
    /// circle is refused with `refusal`, and the step stays where it is.
    fn commit_isocircle(&self, center: DVec3, radius: f64, refusal: &str) -> Built {
        match self.iso {
            Some(iso) if radius.is_finite() && radius > EPS => Built::Done {
                center,
                major: isocircle_major(iso, self.plane, radius),
                ratio: ISO_RATIO,
            },
            _ => Built::Refused(refusal.into()),
        }
    }

    fn on_text(&mut self, text: &str) -> Option<Built> {
        let keyword = text.trim().to_uppercase();
        match self.step {
            // Keyword options at the first prompt: Arc hands off to the arc
            // command, Center switches to the centre flow.
            ShapeStep::Start => match keyword.as_str() {
                "A" | "ARC" if self.kind == Kind::Ellipse => Some(Built::Dispatch("ELLIPSE_ARC")),
                "C" | "CENTER" if self.offers_center() => {
                    self.step = ShapeStep::CenterStart;
                    Some(Built::Next)
                }
                "I" | "ISOCIRCLE" if self.kind == Kind::Ellipse && self.iso.is_some() => {
                    self.step = ShapeStep::IsoCenter;
                    Some(Built::Next)
                }
                _ => None,
            },
            ShapeStep::IsoRadius { center } => {
                if matches!(keyword.as_str(), "D" | "DIAMETER") {
                    self.step = ShapeStep::IsoDiameter { center };
                    return Some(Built::Next);
                }
                let radius = crate::entities::common::parse_typed_length(text)?;
                Some(self.commit_isocircle(center, radius, ISO_RADIUS_ZERO))
            }
            ShapeStep::IsoDiameter { center } => {
                let diameter = crate::entities::common::parse_typed_length(text)?;
                Some(self.commit_isocircle(center, diameter * 0.5, ISO_DIAMETER_ZERO))
            }
            ShapeStep::OtherAxis { center, major } => {
                if matches!(keyword.as_str(), "R" | "ROTATION") {
                    self.step = ShapeStep::Rotation { center, major };
                    return Some(Built::Next);
                }
                let r_minor = crate::entities::common::parse_typed_length(text)?;
                Some(self.commit_other_axis(center, major, r_minor, MINOR_TYPED))
            }
            ShapeStep::Rotation { center, major } => {
                let angle = crate::entities::common::parse_typed_angle(text)?;
                Some(rotated(center, major, angle))
            }
            _ => None,
        }
    }

    fn preview(&self, pt: DVec3) -> Option<WireModel> {
        match &self.step {
            ShapeStep::Start
            | ShapeStep::CenterStart
            | ShapeStep::IsoCenter
            | ShapeStep::IsoDiameter { .. } => None,
            ShapeStep::IsoRadius { center } => self.isocircle_preview(*center, pt),
            ShapeStep::AxisEnd { first } => Some(line_wire(*first, pt)),
            ShapeStep::CenterEnd { center } => Some(line_wire(*center, pt)),
            ShapeStep::OtherAxis { center, major } => {
                let (major, ratio) =
                    ellipse_shape(*major, minor_distance(*center, *major, pt), self.plane)?;
                Some(ellipse_wire(*center, major, ratio, 0.0, TAU, self.plane))
            }
            // The picked point's rotation, when it is in range, is the ellipse
            // the click commits.
            ShapeStep::Rotation { center, major } => {
                let angle = pick_angle(*center, *major, pt)?;
                if !rotation_in_range(angle) {
                    return None;
                }
                Some(ellipse_wire(
                    *center,
                    *major,
                    angle.cos(),
                    0.0,
                    TAU,
                    self.plane,
                ))
            }
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        match &self.step {
            // Endpoints, the centre and the rotation are ordinary point picks
            // or typed values (legacy polar anchored at the previous point).
            ShapeStep::Start
            | ShapeStep::CenterStart
            | ShapeStep::AxisEnd { .. }
            | ShapeStep::CenterEnd { .. }
            | ShapeStep::Rotation { .. }
            | ShapeStep::IsoCenter
            | ShapeStep::IsoRadius { .. }
            | ShapeStep::IsoDiameter { .. } => None,
            // Other half-axis: square to the major axis. Show the perpendicular
            // drop from the cursor onto the major axis.
            ShapeStep::OtherAxis { center, major } => Some(DynSpec {
                anchor: DynAnchor::Point(*center),
                fields: vec![DynFieldSpec::new(DynRole::Distance)],
                guide: DynGuide::Perp,
                ref_point: Some(*center + *major),
            }),
        }
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        if let ShapeStep::OtherAxis { center, major } = &self.step {
            Some(minor_distance(*center, *major, cursor))
        } else {
            None
        }
    }
}

/// The command result of a shape outcome for a plain ellipse.
fn shape_result(built: Built, plane: WorkingPlane) -> CmdResult {
    match built {
        Built::Next => CmdResult::NeedPoint,
        Built::Done {
            center,
            major,
            ratio,
        } => CmdResult::CommitAndExit(EntityType::Ellipse(make_ellipse(
            center, major, ratio, 0.0, TAU, plane,
        ))),
        Built::Refused(message) => CmdResult::ReportError(message),
        Built::Dispatch(name) => CmdResult::Dispatch(name.into()),
    }
}

pub struct EllipseCommand {
    shape: Shape,
}

impl EllipseCommand {
    pub fn new() -> Self {
        Self {
            shape: Shape::new(Kind::Ellipse),
        }
    }

    /// The command as the ribbon's Center entry starts it: already at the
    /// centre step, as if Center had been chosen at the first prompt.
    pub fn center_flow() -> Self {
        let mut cmd = Self::new();
        cmd.shape.step = ShapeStep::CenterStart;
        cmd
    }

    /// ELLIPSE with the isometric snap state the drawing keeps: `Some(plane)` while
    /// isometric drafting is on, which offers the Isocircle option in that plane.
    pub fn with_isometric_snap(iso: Option<IsoPlane>) -> Self {
        let mut cmd = Self::new();
        cmd.shape.iso = iso;
        cmd
    }
}

impl CadCommand for EllipseCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.shape.plane = plane;
    }

    fn name(&self) -> &'static str {
        "ELLIPSE"
    }

    fn prompt(&self) -> String {
        self.shape.prompt()
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        self.shape.options()
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.shape.accepts_keywords()
    }

    fn input_kind(&self) -> crate::command::InputKind {
        self.shape.input_kind()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let built = self.shape.on_point(pt);
        shape_result(built, self.shape.plane)
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let plane = self.shape.plane;
        self.shape
            .on_text(text)
            .map(|built| shape_result(built, plane))
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.shape.preview(pt)
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        self.shape.dyn_spec()
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        self.shape.dyn_live_value(cursor)
    }
}

// ── 2. ELLIPSE_AXIS (Axis, End) ───────────────────────────────────────────
//   The axis flow of ELLIPSE, with no Center or Arc option.

pub struct EllipseAxisCommand {
    shape: Shape,
}

impl EllipseAxisCommand {
    pub fn new() -> Self {
        Self {
            shape: Shape::new(Kind::Axis),
        }
    }
}

impl CadCommand for EllipseAxisCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.shape.plane = plane;
    }

    fn name(&self) -> &'static str {
        "ELLIPSE_AXIS"
    }

    fn prompt(&self) -> String {
        self.shape.prompt()
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        self.shape.options()
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.shape.accepts_keywords()
    }

    fn input_kind(&self) -> crate::command::InputKind {
        self.shape.input_kind()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let built = self.shape.on_point(pt);
        shape_result(built, self.shape.plane)
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let plane = self.shape.plane;
        self.shape
            .on_text(text)
            .map(|built| shape_result(built, plane))
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.shape.preview(pt)
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        self.shape.dyn_spec()
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        self.shape.dyn_live_value(cursor)
    }
}

// ── 3. Ellipse Arc mode ───────────────────────────────────────────────────
//   The shape as ELLIPSE (axis flow, Center option, Rotation), then the start
//   and end parametric angles.

/// The arc's steps after its shape: the shape is built first in `Shape`.
enum ArcStep {
    /// Still building the shape.
    Shape,
    /// The shape is fixed; the start angle comes next.
    StartAngle {
        center: DVec3,
        major: DVec3,
        ratio: f64,
    },
    /// The start angle is set; the end angle comes next.
    EndAngle {
        center: DVec3,
        major: DVec3,
        ratio: f64,
        t_start: f64,
    },
    /// The start is typed as an ellipse parameter (the PARAMETER option).
    StartParameter {
        center: DVec3,
        major: DVec3,
        ratio: f64,
    },
    /// The end is typed as an ellipse parameter (the PARAMETER option).
    EndParameter {
        center: DVec3,
        major: DVec3,
        ratio: f64,
        t_start: f64,
    },
    /// The end is the start plus a typed included angle (the INCLUDED option).
    IncludedAngle {
        center: DVec3,
        major: DVec3,
        ratio: f64,
        t_start: f64,
    },
}

/// The arc runs counter-clockwise from the start angle to the end angle, as
/// AutoCAD draws it. Its direction is fixed by the two picked or typed angles,
/// never by how the preview was hovered.
pub struct EllipseArcCommand {
    step: ArcStep,
    shape: Shape,
}

impl EllipseArcCommand {
    pub fn new() -> Self {
        Self {
            step: ArcStep::Shape,
            shape: Shape::new(Kind::Arc),
        }
    }

    /// Applies a shape outcome: a finished shape hands over to the start angle.
    fn apply_shape(&mut self, built: Built) -> CmdResult {
        match built {
            Built::Done {
                center,
                major,
                ratio,
            } => {
                self.step = ArcStep::StartAngle {
                    center,
                    major,
                    ratio,
                };
                CmdResult::NeedPoint
            }
            other => shape_result(other, self.shape.plane),
        }
    }
}

impl CadCommand for EllipseArcCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.shape.plane = plane;
    }

    fn name(&self) -> &'static str {
        "ELLIPSE_ARC"
    }

    fn prompt(&self) -> String {
        match &self.step {
            ArcStep::Shape => self.shape.prompt(),
            ArcStep::StartAngle { .. } => {
                t!("ELLIPSE ARC  Specify start angle point or type degrees:").into_owned()
            }
            ArcStep::EndAngle { t_start, ratio, .. } => {
                // The start is shown as the polar angle the person picked or typed.
                let sa = format!("{:.1}°", polar_from_param(*t_start, *ratio).to_degrees());
                t!(
                    "ELLIPSE ARC  Specify end angle point or type degrees  [start=%{sa}]:",
                    sa = sa
                )
                .into_owned()
            }
            ArcStep::StartParameter { .. } => {
                t!("ELLIPSE ARC  Specify start parameter:").into_owned()
            }
            ArcStep::EndParameter { .. } => t!("ELLIPSE ARC  Specify end parameter:").into_owned(),
            ArcStep::IncludedAngle { .. } => {
                t!("ELLIPSE ARC  Specify included angle:").into_owned()
            }
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match &self.step {
            ArcStep::Shape => self.shape.options(),
            ArcStep::StartAngle { .. } => vec![CmdOption::new("Parameter", "PARAMETER")],
            ArcStep::EndAngle { .. } => vec![
                CmdOption::new("Parameter", "PARAMETER"),
                CmdOption::new("Included angle", "INCLUDED"),
            ],
            ArcStep::StartParameter { .. }
            | ArcStep::EndParameter { .. }
            | ArcStep::IncludedAngle { .. } => vec![],
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        !self.options().is_empty()
    }

    fn input_kind(&self) -> crate::command::InputKind {
        match &self.step {
            ArcStep::Shape => self.shape.input_kind(),
            _ => crate::command::InputKind::Point,
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            ArcStep::Shape => {
                let built = self.shape.on_point(pt);
                self.apply_shape(built)
            }
            ArcStep::StartAngle {
                center,
                major,
                ratio,
            } => {
                let t_start = angle_from_point(center, major, ratio, pt, self.shape.plane);
                self.step = ArcStep::EndAngle {
                    center,
                    major,
                    ratio,
                    t_start,
                };
                CmdResult::NeedPoint
            }
            ArcStep::EndAngle {
                center,
                major,
                ratio,
                t_start,
            } => {
                let t_end = angle_from_point(center, major, ratio, pt, self.shape.plane);
                ellipse_arc_result(center, major, ratio, t_start, t_end, self.shape.plane)
            }
            ArcStep::StartParameter { .. }
            | ArcStep::EndParameter { .. }
            | ArcStep::IncludedAngle { .. } => CmdResult::ReportError(
                t!("ELLIPSE ARC: type a value for this option.").into_owned(),
            ),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            ArcStep::Shape => {
                let built = self.shape.on_text(text)?;
                Some(self.apply_shape(built))
            }
            ArcStep::StartAngle {
                center,
                major,
                ratio,
            } => {
                let keyword = text.trim().to_uppercase();
                if matches!(keyword.as_str(), "P" | "PARAMETER") {
                    self.step = ArcStep::StartParameter {
                        center,
                        major,
                        ratio,
                    };
                    return Some(CmdResult::NeedPoint);
                }
                // A typed angle is a polar angle from the major axis, as a
                // picked point is; it is stored as the ellipse parameter.
                let t_start = param_from_polar_angle(
                    crate::entities::common::parse_typed_angle(text)?,
                    ratio,
                );
                self.step = ArcStep::EndAngle {
                    center,
                    major,
                    ratio,
                    t_start,
                };
                Some(CmdResult::NeedPoint)
            }
            ArcStep::EndAngle {
                center,
                major,
                ratio,
                t_start,
            } => {
                let keyword = text.trim().to_uppercase();
                if matches!(keyword.as_str(), "P" | "PARAMETER") {
                    self.step = ArcStep::EndParameter {
                        center,
                        major,
                        ratio,
                        t_start,
                    };
                    return Some(CmdResult::NeedPoint);
                }
                if matches!(keyword.as_str(), "I" | "INCLUDED" | "INCLUDED ANGLE") {
                    self.step = ArcStep::IncludedAngle {
                        center,
                        major,
                        ratio,
                        t_start,
                    };
                    return Some(CmdResult::NeedPoint);
                }
                // The typed end angle is counter-clockwise from the start angle.
                let t_end = param_from_polar_angle(
                    crate::entities::common::parse_typed_angle(text)?,
                    ratio,
                );
                Some(ellipse_arc_result(
                    center,
                    major,
                    ratio,
                    t_start,
                    t_end,
                    self.shape.plane,
                ))
            }
            ArcStep::StartParameter {
                center,
                major,
                ratio,
            } => {
                // A typed parameter is the ellipse parameter itself, in radians.
                let t_start = parse_typed_parameter(text)?.rem_euclid(TAU);
                self.step = ArcStep::EndAngle {
                    center,
                    major,
                    ratio,
                    t_start,
                };
                Some(CmdResult::NeedPoint)
            }
            ArcStep::EndParameter {
                center,
                major,
                ratio,
                t_start,
            } => {
                let t_end = parse_typed_parameter(text)?.rem_euclid(TAU);
                Some(ellipse_arc_result(
                    center,
                    major,
                    ratio,
                    t_start,
                    t_end,
                    self.shape.plane,
                ))
            }
            ArcStep::IncludedAngle {
                center,
                major,
                ratio,
                t_start,
            } => {
                // The included angle is measured in the polar sense from the start
                // point, so the end is the start's polar angle plus that angle.
                let included = crate::entities::common::parse_typed_angle(text)?;
                let end_polar = polar_from_param(t_start, ratio) + included;
                let t_end = param_from_polar_angle(end_polar, ratio);
                Some(ellipse_arc_result(
                    center,
                    major,
                    ratio,
                    t_start,
                    t_end,
                    self.shape.plane,
                ))
            }
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        match self.step {
            ArcStep::Shape => self.shape.preview(pt),
            // Only the start angle is being chosen here: show a line from the
            // centre to the cursor, not a (misleading) full arc preview.
            ArcStep::StartAngle { center, .. } => Some(line_wire(center, pt)),
            ArcStep::EndAngle {
                center,
                major,
                ratio,
                t_start,
            } => {
                // Same counter-clockwise arc the click commits.
                let t_end = angle_from_point(center, major, ratio, pt, self.shape.plane);
                Some(ellipse_wire(
                    center,
                    major,
                    ratio,
                    t_start,
                    t_end,
                    self.shape.plane,
                ))
            }
            ArcStep::StartParameter { .. }
            | ArcStep::EndParameter { .. }
            | ArcStep::IncludedAngle { .. } => None,
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        match &self.step {
            ArcStep::Shape => self.shape.dyn_spec(),
            // Start / end sweep angles measured at the centre (the last point
            // is the previous pick, so anchor the angle arc at the centre).
            ArcStep::StartAngle { center, .. } | ArcStep::EndAngle { center, .. } => {
                Some(DynSpec {
                    anchor: DynAnchor::Point(*center),
                    fields: vec![DynFieldSpec::new(DynRole::Angle)],
                    guide: DynGuide::Polar,
                    ref_point: None,
                })
            }
            ArcStep::StartParameter { .. }
            | ArcStep::EndParameter { .. }
            | ArcStep::IncludedAngle { .. } => None,
        }
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        match &self.step {
            ArcStep::Shape => self.shape.dyn_live_value(cursor),
            _ => None,
        }
    }
}

// ── Internal helpers ──────────────────────────────────────────────────────

fn angle_from_point(
    center: DVec3,
    major: DVec3,
    ratio: f64,
    pt: DVec3,
    plane: WorkingPlane,
) -> f64 {
    let r_major = major.length();
    if r_major < 1e-9 {
        return 0.0;
    }
    let major_dir = major / r_major;
    let v = plane.z.cross(major_dir).normalize_or(plane.y);
    param_angle(center, major_dir, v, pt, ratio)
}

fn line_wire(from: DVec3, to: DVec3) -> WireModel {
    WireModel::solid_f64(
        "rubber_band".into(),
        vec![[from.x, from.y, from.z], [to.x, to.y, to.z]],
        WireModel::PREVIEW,
        false,
    )
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["ELLIPSE_ARC"]
}); // EllipseArcCommand
inventory::submit!(crate::command::CommandRegistration {
    names: &["ELLIPSE_AXIS"]
}); // EllipseAxisCommand
inventory::submit!(crate::command::CommandRegistration {
    names: &["ELLIPSE"]
}); // EllipseCommand

#[cfg(test)]
mod tests {
    use super::*;

    fn p(x: f64, y: f64) -> DVec3 {
        DVec3::new(x, y, 0.0)
    }

    fn committed_ellipse(res: CmdResult) -> Ellipse {
        match res {
            CmdResult::CommitAndExit(EntityType::Ellipse(e)) => e,
            _ => panic!("expected a committed ellipse"),
        }
    }

    /// Axis endpoints (-10,0) and (10,0): centre (0,0), major half-axis 10,
    /// waiting for the other half-axis.
    fn at_minor_prompt() -> EllipseCommand {
        let mut cmd = EllipseCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        cmd
    }

    /// ELLIPSE ARC with the Included angle option: a start of 0 and an included
    /// 90 degrees end the arc at parameter pi/2.
    #[test]
    fn ellipse_arc_included_angle_ends_the_arc_that_far_round_from_the_start() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        assert!(matches!(
            cmd.on_text_input("2.5"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(cmd.on_text_input("0"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("I"), Some(CmdResult::NeedPoint)));
        let Some(CmdResult::CommitAndExit(EntityType::Ellipse(e))) = cmd.on_text_input("90") else {
            panic!("the included angle finishes the arc");
        };
        assert!(
            e.start_parameter.abs() < 1e-9,
            "start parameter 0, got {}",
            e.start_parameter
        );
        assert!(
            (e.end_parameter - std::f64::consts::FRAC_PI_2).abs() < 1e-9,
            "end parameter pi/2, got {}",
            e.end_parameter
        );
    }

    /// The Parameter option takes the start and the end as ellipse parameters
    /// (radians), not as polar angles.
    #[test]
    fn ellipse_arc_parameter_option_takes_the_parameters_directly() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        assert!(matches!(
            cmd.on_text_input("2.5"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(cmd.on_text_input("P"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            cmd.on_text_input("0.5"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(matches!(
            cmd.on_text_input("PARAMETER"),
            Some(CmdResult::NeedPoint)
        ));
        let Some(CmdResult::CommitAndExit(EntityType::Ellipse(e))) = cmd.on_text_input("2") else {
            panic!("the end parameter finishes the arc");
        };
        assert!(
            (e.start_parameter - 0.5).abs() < 1e-9,
            "start parameter 0.5, got {}",
            e.start_parameter
        );
        assert!(
            (e.end_parameter - 2.0).abs() < 1e-9,
            "end parameter 2, got {}",
            e.end_parameter
        );
    }

    fn major_length(e: &Ellipse) -> f64 {
        DVec3::new(e.major_axis.x, e.major_axis.y, e.major_axis.z).length()
    }

    fn q(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    fn at(v: &Vector3) -> DVec3 {
        DVec3::new(v.x, v.y, v.z)
    }

    /// The point the committed ellipse reaches at parametric angle `t`.
    fn ellipse_point(e: &Ellipse, t: f64) -> DVec3 {
        let major = at(&e.major_axis);
        let minor = at(&e.normal).cross(major) * e.minor_axis_ratio;
        at(&e.center) + t.cos() * major + t.sin() * minor
    }

    /// The ELLIPSE prompt opens on the axis flow and offers Arc and Center.
    #[test]
    fn first_prompt_takes_an_axis_endpoint_and_offers_arc_and_center() {
        let cmd = EllipseCommand::new();
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE  Specify axis endpoint of ellipse or [Arc/Center]:"
        );
        let keywords: Vec<String> = cmd.options().into_iter().map(|o| o.keyword).collect();
        assert_eq!(keywords, ["ARC", "CENTER"]);
    }

    /// Two axis endpoints make the major axis about their midpoint; the typed
    /// other half-axis is measured from that midpoint.
    #[test]
    fn axis_endpoints_then_typed_other_half_axis_from_the_midpoint() {
        let mut cmd = EllipseCommand::new();
        assert!(matches!(cmd.on_point(p(0.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(cmd.on_point(p(10.0, 0.0)), CmdResult::NeedPoint));
        let e = committed_ellipse(cmd.on_text_input("4").expect("half-length consumed"));
        assert!(
            at(&e.center).abs_diff_eq(p(5.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(5.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 0.8).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(e.start_parameter.abs() < 1e-12);
        assert!((e.end_parameter - TAU).abs() < 1e-12);
    }

    /// The preview is the committed ellipse: every preview point lies on the
    /// committed ellipse at the same parametric angle.
    #[test]
    fn axis_flow_pointer_preview_is_the_committed_ellipse() {
        let mut cmd = EllipseCommand::new();
        cmd.on_point(p(0.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        let shown = cmd.on_mouse_move(p(5.0, 4.0)).expect("ellipse preview");
        let e = committed_ellipse(cmd.on_point(p(5.0, 4.0)));
        assert!(
            (e.minor_axis_ratio - 0.8).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        let segs = (shown.points.len() - 1) as f64;
        for (i, pt) in shown.points.iter().enumerate() {
            let shown_pt = q(pt[0] as f64, pt[1] as f64, pt[2] as f64);
            let t = TAU * i as f64 / segs;
            assert!(
                shown_pt.abs_diff_eq(ellipse_point(&e, t), 1e-4),
                "segment {i}: preview {shown_pt:?}"
            );
        }
    }

    /// Center option: centre, then the axis endpoint, then the other half-axis.
    #[test]
    fn center_option_takes_the_centre_then_an_axis_endpoint_then_the_other_half_axis() {
        let mut cmd = EllipseCommand::new();
        assert!(matches!(cmd.on_text_input("c"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify center of ellipse:");
        assert!(matches!(cmd.on_point(p(0.0, 0.0)), CmdResult::NeedPoint));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify endpoint of axis:");
        assert!(matches!(cmd.on_point(p(10.0, 0.0)), CmdResult::NeedPoint));
        let e = committed_ellipse(cmd.on_point(p(0.0, 4.0)));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 0.4).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    #[test]
    fn arc_keyword_at_the_first_prompt_starts_the_elliptical_arc() {
        let mut cmd = EllipseCommand::new();
        assert!(matches!(
            cmd.on_text_input("ARC"),
            Some(CmdResult::Dispatch(name)) if name == "ELLIPSE_ARC"
        ));
    }

    /// Coincident axis endpoints are refused by name and the axis step stays.
    #[test]
    fn coincident_axis_endpoints_are_refused_and_keep_the_axis_step() {
        let mut cmd = EllipseCommand::new();
        cmd.on_point(p(3.0, 3.0));
        assert!(matches!(
            cmd.on_point(p(3.0, 3.0)),
            CmdResult::ReportError(_)
        ));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify second endpoint of axis:");
        assert!(matches!(cmd.on_point(p(7.0, 3.0)), CmdResult::NeedPoint));
    }

    /// On a working plane the ellipse lies in that plane and the other
    /// half-axis lands on the plane's side, not the world's.
    #[test]
    fn working_plane_sets_the_normal_and_the_other_axis_side() {
        let mut cmd = EllipseCommand::new();
        cmd.set_working_plane(WorkingPlane::new(DVec3::ZERO, DVec3::X, DVec3::Z));
        cmd.on_point(q(-10.0, 0.0, 0.0));
        cmd.on_point(q(10.0, 0.0, 0.0));
        let e = committed_ellipse(cmd.on_text_input("4").expect("half-length consumed"));
        assert!(
            at(&e.normal).abs_diff_eq(q(0.0, -1.0, 0.0), 1e-12),
            "{:?}",
            e.normal
        );
        assert!(
            (e.minor_axis_ratio - 0.4).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(
            ellipse_point(&e, std::f64::consts::FRAC_PI_2).abs_diff_eq(q(0.0, 0.0, 4.0), 1e-9),
            "{:?}",
            ellipse_point(&e, std::f64::consts::FRAC_PI_2)
        );
    }

    /// A typed minor half-length takes the same length forms as every other
    /// length prompt: 1'-6" is 18 against a 10 major, so 18 becomes the major.
    #[test]
    fn typed_minor_half_length_takes_length_units() {
        let mut cmd = at_minor_prompt();
        let e = committed_ellipse(cmd.on_text_input("1'-6\"").expect("half-length consumed"));
        assert!(
            (major_length(&e) - 18.0).abs() < 1e-9,
            "{}",
            major_length(&e)
        );
    }

    #[test]
    fn typed_minor_half_length_sets_the_ratio() {
        let mut cmd = at_minor_prompt();
        let e = committed_ellipse(cmd.on_text_input("4").expect("half-length consumed"));
        assert!(
            (e.minor_axis_ratio - 0.4).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!((major_length(&e) - 10.0).abs() < 1e-12);
    }

    #[test]
    fn minor_longer_than_major_swaps_the_axes() {
        // Typed 15 against a 10 major: 15 becomes the major axis, 10 the minor.
        let mut cmd = at_minor_prompt();
        let e = committed_ellipse(cmd.on_text_input("15").expect("half-length consumed"));
        assert!(
            (major_length(&e) - 15.0).abs() < 1e-9,
            "{}",
            major_length(&e)
        );
        assert!(
            (e.minor_axis_ratio - 10.0 / 15.0).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(
            e.major_axis.x.abs() < 1e-9,
            "major must turn to the minor side"
        );
    }

    #[test]
    fn zero_typed_minor_reports_error_and_keeps_the_step() {
        let mut cmd = at_minor_prompt();
        assert!(matches!(
            cmd.on_text_input("0"),
            Some(CmdResult::ReportError(_))
        ));
        assert!(matches!(cmd.shape.step, ShapeStep::OtherAxis { .. }));
    }

    #[test]
    fn pointer_on_the_major_axis_reports_error_and_keeps_the_step() {
        let mut cmd = at_minor_prompt();
        assert!(matches!(
            cmd.on_point(p(5.0, 0.0)),
            CmdResult::ReportError(_)
        ));
        assert!(matches!(cmd.shape.step, ShapeStep::OtherAxis { .. }));
    }

    #[test]
    fn swapped_minor_preview_matches_the_committed_ellipse() {
        let mut cmd = at_minor_prompt();
        let shown = cmd.on_mouse_move(p(0.0, 15.0)).expect("ellipse preview");
        // The farthest preview point from the centre is the committed major.
        let far = shown
            .points
            .iter()
            .map(|q| DVec3::new(q[0] as f64, q[1] as f64, q[2] as f64).length())
            .fold(0.0, f64::max);
        let e = committed_ellipse(cmd.on_point(p(0.0, 15.0)));
        assert!((far - 15.0).abs() < 1e-3, "preview {far}");
        assert!(
            (major_length(&e) - 15.0).abs() < 1e-9,
            "commit {}",
            major_length(&e)
        );
    }

    #[test]
    fn elliptical_arc_runs_counter_clockwise_whatever_the_hover_did() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0)); // axis endpoints: centre (0,0), major 10
        cmd.on_point(p(10.0, 0.0));
        cmd.on_point(p(0.0, 5.0)); // other half-axis 5, ratio 0.5
        cmd.on_point(p(10.0, 0.0)); // start at parametric 0
        let on_ellipse = |deg: f64| {
            let t = deg.to_radians();
            p(10.0 * t.cos(), 5.0 * t.sin())
        };
        // Hovering clockwise first must not decide the committed direction.
        cmd.on_mouse_move(on_ellipse(90.0));
        cmd.on_mouse_move(on_ellipse(60.0));
        let e = committed_ellipse(cmd.on_point(on_ellipse(300.0)));
        assert!(e.start_parameter.abs() < 1e-9, "{}", e.start_parameter);
        assert!(
            (e.end_parameter - 300f64.to_radians()).abs() < 1e-9,
            "{}",
            e.end_parameter
        );
    }

    fn keywords(cmd: &impl CadCommand) -> Vec<String> {
        cmd.options().into_iter().map(|o| o.keyword).collect()
    }

    /// With isometric snap on, the first prompt offers Isocircle, as AutoCAD does.
    #[test]
    fn isometric_snap_offers_the_isocircle_option_at_the_first_prompt() {
        let cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Left));
        assert_eq!(keywords(&cmd), ["ARC", "CENTER", "ISOCIRCLE"]);
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE  Specify axis endpoint of ellipse or [Arc/Center/Isocircle]:"
        );
    }

    /// With isometric snap off there is no Isocircle, and its keyword is not taken.
    #[test]
    fn without_isometric_snap_there_is_no_isocircle_option() {
        let mut cmd = EllipseCommand::new();
        assert_eq!(keywords(&cmd), ["ARC", "CENTER"]);
        assert!(!cmd.prompt().contains("Isocircle"), "{}", cmd.prompt());
        assert!(cmd.on_text_input("ISOCIRCLE").is_none());
    }

    /// Radius 5 typed in the Left plane: the major half-axis is 5 * sqrt(1.5) along
    /// -60 degrees, measured as (3.06186, -5.3033), and the ratio is 1/sqrt(3).
    #[test]
    fn isocircle_typed_radius_five_in_the_left_plane_has_the_measured_axes() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Left));
        assert!(matches!(
            cmd.on_text_input("ISOCIRCLE"),
            Some(CmdResult::NeedPoint)
        ));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify center of isocircle:");
        cmd.on_point(p(0.0, 0.0));
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE  Specify radius of isocircle or [Diameter]:"
        );
        let e = committed_ellipse(cmd.on_text_input("5").expect("a typed radius is handled"));
        assert!(
            (e.major_axis.x - 3.06186).abs() < 1e-5,
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.major_axis.y + 5.30330).abs() < 1e-5,
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 0.57735).abs() < 1e-5,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// Radius 5 picked in the Top plane: the major axis is horizontal, measured as
    /// (-6.12372, 0), with the same ratio.
    #[test]
    fn isocircle_picked_radius_five_in_the_top_plane_is_horizontal() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Top));
        cmd.on_text_input("I");
        cmd.on_point(p(0.0, 0.0));
        let e = committed_ellipse(cmd.on_point(p(5.0, 0.0)));
        assert!(
            (e.major_axis.x + 6.12372).abs() < 1e-5,
            "{:?}",
            e.major_axis
        );
        assert!(e.major_axis.y.abs() < 1e-5, "{:?}", e.major_axis);
        assert!(
            (e.minor_axis_ratio - 0.57735).abs() < 1e-5,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// The Right plane's axis is derived as the mirror of Left, at +60 degrees; AutoCAD
    /// was not measured for Right.
    #[test]
    fn isocircle_in_the_right_plane_is_the_mirror_of_left() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Right));
        cmd.on_text_input("I");
        cmd.on_point(p(0.0, 0.0));
        let e = committed_ellipse(cmd.on_text_input("5").expect("a typed radius is handled"));
        assert!(
            (e.major_axis.x - 3.06186).abs() < 1e-5,
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.major_axis.y - 5.30330).abs() < 1e-5,
            "{:?}",
            e.major_axis
        );
    }

    /// A zero radius is refused and the radius prompt stays up for another answer.
    #[test]
    fn isocircle_refuses_a_zero_radius_and_keeps_the_radius_prompt() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Left));
        cmd.on_text_input("I");
        cmd.on_point(p(0.0, 0.0));
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("0") else {
            panic!("a zero radius is refused");
        };
        assert!(message.contains("Radius") && message.contains("nonzero"), "{message}");
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE  Specify radius of isocircle or [Diameter]:"
        );
    }

    /// Diameter, measured: D at the radius prompt asks for the diameter, and a
    /// diameter of 10 gives the same ellipse as a radius of 5 (major endpoint
    /// (3.06186, -5.3033), ratio 0.577350).
    #[test]
    fn isocircle_diameter_ten_gives_the_same_ellipse_as_radius_five() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Left));
        cmd.on_text_input("I");
        cmd.on_point(p(0.0, 0.0));
        assert!(matches!(cmd.on_text_input("D"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify diameter of isocircle:");
        let e = committed_ellipse(cmd.on_text_input("10").expect("a typed diameter is handled"));
        assert!((e.major_axis.x - 3.06186).abs() < 1e-5, "{:?}", e.major_axis);
        assert!((e.major_axis.y + 5.30330).abs() < 1e-5, "{:?}", e.major_axis);
        assert!((e.minor_axis_ratio - 0.577350).abs() < 1e-6, "{}", e.minor_axis_ratio);
    }

    /// The diameter is typed: a pick at the diameter prompt is refused and asks for
    /// a typed value, and a zero diameter is refused as a diameter.
    #[test]
    fn isocircle_diameter_is_typed_and_a_pick_is_refused() {
        let mut cmd = EllipseCommand::with_isometric_snap(Some(IsoPlane::Left));
        cmd.on_text_input("I");
        cmd.on_point(p(0.0, 0.0));
        cmd.on_text_input("D");
        let CmdResult::ReportError(message) = cmd.on_point(p(0.0, 5.0)) else {
            panic!("a picked diameter is refused");
        };
        assert!(message.contains("Type the diameter"), "{message}");
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify diameter of isocircle:");
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("0") else {
            panic!("a zero diameter is refused");
        };
        assert!(message.contains("Diameter") && message.contains("nonzero"), "{message}");
    }

    /// The other-axis prompt offers Rotation.
    #[test]
    fn other_axis_prompt_offers_the_rotation_option() {
        let cmd = at_minor_prompt();
        assert_eq!(keywords(&cmd), ["ROTATION"]);
        assert_eq!(
            cmd.prompt(),
            format!(
                "ELLIPSE  Specify distance to other axis or [Rotation]  [major r={}]:",
                format_length(10.0)
            )
        );
    }

    /// A typed rotation angle makes the ellipse the first axis's circle turned
    /// about that axis: the minor/major ratio is the cosine of the angle.
    #[test]
    fn rotation_takes_a_typed_angle_and_the_ratio_is_its_cosine() {
        let mut cmd = at_minor_prompt();
        assert!(matches!(cmd.on_text_input("R"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify rotation around major axis:");
        let e = committed_ellipse(cmd.on_text_input("30").expect("angle consumed"));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 30f64.to_radians().cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// Rotation 0 is a circle whose diameter is the first axis.
    #[test]
    fn zero_rotation_is_a_circle_on_the_first_axis() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("ROTATION");
        let e = committed_ellipse(cmd.on_text_input("0").expect("angle consumed"));
        assert!(
            (e.minor_axis_ratio - 1.0).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!((major_length(&e) - 10.0).abs() < 1e-12);
    }

    /// The limit is 89.4 degrees: at it, past it and below zero the angle is
    /// refused by name and the prompt stays; just under it is accepted.
    #[test]
    fn rotation_outside_zero_to_89_4_degrees_is_refused_and_keeps_the_prompt() {
        for typed in ["89.4", "90", "-5"] {
            let mut cmd = at_minor_prompt();
            cmd.on_text_input("R");
            match cmd.on_text_input(typed) {
                Some(CmdResult::ReportError(message)) => {
                    assert!(
                        message.contains(&format_angle(ROTATION_LIMIT_DEG.to_radians())),
                        "{typed}: {message}"
                    )
                }
                _ => panic!("{typed} should be refused"),
            }
            assert_eq!(cmd.prompt(), "ELLIPSE  Specify rotation around major axis:");
        }
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        let e = committed_ellipse(cmd.on_text_input("89.39").expect("angle consumed"));
        assert!(
            (e.minor_axis_ratio - 89.39f64.to_radians().cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// A picked point past the limit (90 degrees here) is refused by name and
    /// the prompt stays.
    #[test]
    fn pointer_past_the_limit_is_refused_and_keeps_the_prompt() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        match cmd.on_point(p(0.0, 3.0)) {
            CmdResult::ReportError(message) => assert!(
                message.contains(&format_angle(ROTATION_LIMIT_DEG.to_radians())),
                "{message}"
            ),
            _ => panic!("a point past the limit must not give a rotation"),
        }
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify rotation around major axis:");
    }

    /// Rotation also closes the Center flow.
    #[test]
    fn rotation_closes_the_centre_flow() {
        let mut cmd = EllipseCommand::new();
        cmd.on_text_input("C");
        cmd.on_point(p(0.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        cmd.on_text_input("r");
        let e = committed_ellipse(cmd.on_text_input("60").expect("angle consumed"));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 60f64.to_radians().cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// ELLIPSE_AXIS (Axis, End) takes the same rotation option.
    #[test]
    fn axis_command_takes_the_rotation_option() {
        let mut cmd = EllipseAxisCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        assert_eq!(keywords(&cmd), ["ROTATION"]);
        assert!(matches!(
            cmd.on_text_input("ROTATION"),
            Some(CmdResult::NeedPoint)
        ));
        let e = committed_ellipse(cmd.on_text_input("60").expect("angle consumed"));
        assert!(
            (e.minor_axis_ratio - 60f64.to_radians().cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// A picked point gives the rotation as the angle at the centre between
    /// the major axis and the point: 30 degrees here, so ratio cos(30°).
    #[test]
    fn rotation_picked_point_gives_the_angle_at_the_centre() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        let t = 30f64.to_radians();
        let e = committed_ellipse(cmd.on_point(p(10.0 * t.cos(), 10.0 * t.sin())));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - t.cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// The angle is a turn, so a point on the far side of the axis gives the
    /// same rotation.
    #[test]
    fn rotation_picked_point_on_the_far_side_gives_the_same_angle() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        let t = 30f64.to_radians();
        let e = committed_ellipse(cmd.on_point(p(10.0 * t.cos(), -10.0 * t.sin())));
        assert!(
            (e.minor_axis_ratio - t.cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
    }

    /// The rotation preview of a picked point is the committed ellipse, and
    /// there is none past the limit.
    #[test]
    fn rotation_picked_point_preview_is_the_committed_ellipse() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        let t = 30f64.to_radians();
        let pick = p(10.0 * t.cos(), 10.0 * t.sin());
        let shown = cmd.on_mouse_move(pick).expect("ellipse preview");
        let e = committed_ellipse(cmd.on_point(pick));
        let segs = (shown.points.len() - 1) as f64;
        for (i, pt) in shown.points.iter().enumerate() {
            let shown_pt = q(pt[0] as f64, pt[1] as f64, pt[2] as f64);
            let sample = TAU * i as f64 / segs;
            assert!(
                shown_pt.abs_diff_eq(ellipse_point(&e, sample), 1e-4),
                "segment {i}: preview {shown_pt:?}"
            );
        }
        let mut past = at_minor_prompt();
        past.on_text_input("R");
        assert!(past.on_mouse_move(p(0.0, 3.0)).is_none());
    }

    /// A pick at the centre gives no angle: the typed prompt is named.
    #[test]
    fn rotation_pick_at_the_centre_asks_for_a_typed_angle() {
        let mut cmd = at_minor_prompt();
        cmd.on_text_input("R");
        match cmd.on_point(p(0.0, 0.0)) {
            CmdResult::ReportError(message) => assert!(
                message.contains(&format_angle(ROTATION_LIMIT_DEG.to_radians())),
                "{message}"
            ),
            _ => panic!("a pick at the centre has no angle"),
        }
        assert_eq!(cmd.prompt(), "ELLIPSE  Specify rotation around major axis:");
    }

    /// The arc opens on the axis flow with a Center option, then takes the
    /// typed start and end polar angles from the major axis. AutoCAD 2027
    /// (axis (-10,0)-(10,0), other half-axis 5, typed 45 and 135) stores the
    /// parameters atan2(sin a, 0.5 cos a) = 1.10715 and 2.03444 rad.
    #[test]
    fn arc_axis_flow_then_typed_start_and_end_angles() {
        let mut cmd = EllipseArcCommand::new();
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE ARC  Specify axis endpoint of elliptical arc or [Center]:"
        );
        assert_eq!(keywords(&cmd), ["CENTER"]);
        assert!(cmd.on_text_input("ARC").is_none(), "the arc does not nest");
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        assert!(matches!(cmd.on_text_input("5"), Some(CmdResult::NeedPoint)));
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE ARC  Specify start angle point or type degrees:"
        );
        assert!(matches!(
            cmd.on_text_input("45"),
            Some(CmdResult::NeedPoint)
        ));
        let e = committed_ellipse(cmd.on_text_input("135").expect("end angle consumed"));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
        assert!(
            (e.minor_axis_ratio - 0.5).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(
            (e.start_parameter - 1.10715).abs() < 1e-5,
            "{}",
            e.start_parameter
        );
        assert!(
            (e.end_parameter - 2.03444).abs() < 1e-5,
            "{}",
            e.end_parameter
        );
    }

    /// A typed polar angle and a picked point on the same ray give the same
    /// parameter: the typed start 45 and a pick at 45 degrees agree.
    #[test]
    fn typed_start_angle_matches_a_pick_on_the_same_ray() {
        let typed = {
            let mut cmd = EllipseArcCommand::new();
            cmd.on_point(p(-10.0, 0.0));
            cmd.on_point(p(10.0, 0.0));
            cmd.on_text_input("5");
            cmd.on_text_input("45");
            committed_ellipse(cmd.on_text_input("135").expect("end angle consumed"))
        };
        let picked = {
            let mut cmd = EllipseArcCommand::new();
            cmd.on_point(p(-10.0, 0.0));
            cmd.on_point(p(10.0, 0.0));
            cmd.on_text_input("5");
            let s = 45f64.to_radians();
            cmd.on_point(p(10.0 * s.cos(), 10.0 * s.sin()));
            committed_ellipse(cmd.on_point(p(-10.0 * s.cos(), -10.0 * s.sin())))
        };
        assert!(
            (typed.start_parameter - picked.start_parameter).abs() < 1e-9,
            "typed {} picked {}",
            typed.start_parameter,
            picked.start_parameter
        );
    }

    /// The Center option gives the arc its centre, axis endpoint and other
    /// half-axis before the angles.
    #[test]
    fn arc_center_flow_then_angles() {
        let mut cmd = EllipseArcCommand::new();
        assert!(matches!(cmd.on_text_input("c"), Some(CmdResult::NeedPoint)));
        assert_eq!(cmd.prompt(), "ELLIPSE ARC  Specify center:");
        cmd.on_point(p(0.0, 0.0));
        assert!(matches!(cmd.on_point(p(10.0, 0.0)), CmdResult::NeedPoint));
        assert!(matches!(cmd.on_text_input("5"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.on_text_input("0"), Some(CmdResult::NeedPoint)));
        let e = committed_ellipse(cmd.on_text_input("90").expect("end angle consumed"));
        assert!(
            at(&e.center).abs_diff_eq(p(0.0, 0.0), 1e-12),
            "{:?}",
            e.center
        );
        assert!(
            (e.minor_axis_ratio - 0.5).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(e.start_parameter.abs() < 1e-12, "{}", e.start_parameter);
        assert!(
            (e.end_parameter - 90f64.to_radians()).abs() < 1e-12,
            "{}",
            e.end_parameter
        );
    }

    /// The Rotation option closes the shape of the arc too: ratio cos(60°).
    #[test]
    fn arc_rotation_then_angles() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        assert!(matches!(cmd.on_text_input("R"), Some(CmdResult::NeedPoint)));
        assert!(matches!(
            cmd.on_text_input("60"),
            Some(CmdResult::NeedPoint)
        ));
        cmd.on_text_input("0");
        let e = committed_ellipse(cmd.on_text_input("90").expect("end angle consumed"));
        assert!(
            (e.minor_axis_ratio - 60f64.to_radians().cos()).abs() < 1e-12,
            "{}",
            e.minor_axis_ratio
        );
        assert!(
            at(&e.major_axis).abs_diff_eq(p(10.0, 0.0), 1e-12),
            "{:?}",
            e.major_axis
        );
    }

    /// On a working plane the arc lies in that plane: it starts on the major
    /// axis and ends on the minor side in the plane's own direction.
    #[test]
    fn arc_on_a_working_plane_lies_in_that_plane() {
        let mut cmd = EllipseArcCommand::new();
        cmd.set_working_plane(WorkingPlane::new(DVec3::ZERO, DVec3::X, DVec3::Z));
        cmd.on_point(q(-10.0, 0.0, 0.0));
        cmd.on_point(q(10.0, 0.0, 0.0));
        cmd.on_text_input("4");
        cmd.on_text_input("0");
        let e = committed_ellipse(cmd.on_text_input("90").expect("end angle consumed"));
        assert!(
            at(&e.normal).abs_diff_eq(q(0.0, -1.0, 0.0), 1e-12),
            "{:?}",
            e.normal
        );
        assert!(
            ellipse_point(&e, e.start_parameter).abs_diff_eq(q(10.0, 0.0, 0.0), 1e-9),
            "{:?}",
            ellipse_point(&e, e.start_parameter)
        );
        assert!(
            ellipse_point(&e, e.end_parameter).abs_diff_eq(q(0.0, 0.0, 4.0), 1e-9),
            "{:?}",
            ellipse_point(&e, e.end_parameter)
        );
    }

    /// The end-angle preview is the committed arc: the same counter-clockwise
    /// sweep from the typed start to the picked end, sample for sample.
    #[test]
    fn arc_end_angle_preview_is_the_committed_arc() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        cmd.on_text_input("4");
        cmd.on_text_input("30");
        let t = 120f64.to_radians();
        let pick = p(10.0 * t.cos(), 4.0 * t.sin());
        let shown = cmd.on_mouse_move(pick).expect("arc preview");
        let e = committed_ellipse(cmd.on_point(pick));
        assert!((e.end_parameter - t).abs() < 1e-9, "{}", e.end_parameter);
        let segs = (shown.points.len() - 1) as f64;
        for (i, pt) in shown.points.iter().enumerate() {
            let shown_pt = q(pt[0] as f64, pt[1] as f64, pt[2] as f64);
            let sample =
                e.start_parameter + (e.end_parameter - e.start_parameter) * i as f64 / segs;
            assert!(
                shown_pt.abs_diff_eq(ellipse_point(&e, sample), 1e-4),
                "segment {i}: preview {shown_pt:?}"
            );
        }
    }

    /// Equal start and end angles are refused by name and the end step stays.
    #[test]
    fn arc_equal_start_and_end_angles_are_refused_and_keep_the_step() {
        let mut cmd = EllipseArcCommand::new();
        cmd.on_point(p(-10.0, 0.0));
        cmd.on_point(p(10.0, 0.0));
        cmd.on_text_input("4");
        cmd.on_text_input("30");
        assert!(matches!(
            cmd.on_text_input("30"),
            Some(CmdResult::ReportError(_))
        ));
        assert_eq!(
            cmd.prompt(),
            "ELLIPSE ARC  Specify end angle point or type degrees  [start=30.0°]:"
        );
        let e = committed_ellipse(cmd.on_text_input("120").expect("end angle consumed"));
        // The typed 120 is a polar angle: the stored parameter maps back to it.
        assert!((polar_from_param(e.end_parameter, 0.4) - 120f64.to_radians()).abs() < 1e-12);
    }
}
