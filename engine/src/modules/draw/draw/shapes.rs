// Shapes dropdown — Rectangle and Polygon creation methods.
//
// Rectangle:
//   RECT     — Two Corners (axis-aligned)
//   RECT_ROT — Rotated (corner + adjacent corner + height)
//   RECT_CEN — Center Point + corner
//
// Polygon (regular N-gon, sides typed in command line):
//   POLY   — Inscribed in circle   (vertices ON the circle)
//   POLY_C — Circumscribed about circle (edges tangent to circle)
//   POLY_E — Edge (pick two endpoints of one edge)

use codec::entities::LwVertex;
use codec::types::Vector2;
use codec::{EntityType, LwPolyline};
use kernel::geom2d::{
    arc_span, fillet_between_rays, Curve as KernelCurve, Frame as KernelFrame,
    Polyline as KernelPolyline, PolylineVertex as KernelVertex, Ray as KernelRay,
    Transform as KernelTransform, Vec2 as KernelVec2,
};
use crate::t;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::modules::draw::defaults;
use crate::modules::IconKind;
use crate::scene::model::wire_model::WireModel;
use glam::DVec3;

/// Four corners of a box centred at `c` with half-extents taken from `corner`,
/// axis-aligned in the active UCS (`ucs` = UCS→wire affine, identity = world).
fn ucs_box_around_center(c: DVec3, corner: DVec3, plane: WorkingPlane) -> [DVec3; 4] {
    let d = plane.vector_to_local(corner - c);
    let rx = plane.x * d.x.abs();
    let ry = plane.y * d.y.abs();
    [c - rx - ry, c + rx - ry, c + rx + ry, c - rx + ry]
}

const TAU: f64 = std::f64::consts::TAU;
const PI: f64 = std::f64::consts::PI;

// ── Icons ──────────────────────────────────────────────────────────────────

const ICON_RECT: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/shapes/rect_home.svg"));
const ICON_RECT_ROT: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/shapes/rect_rot.svg"
));
const ICON_RECT_CEN: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/shapes/rect_cen.svg"
));
const ICON_POLY_I: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/shapes/poly_i.svg"));
const ICON_POLY_C: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/shapes/poly_c.svg"));
const ICON_POLY_E: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/shapes/poly_e.svg"));

// ── Dropdown metadata ──────────────────────────────────────────────────────

pub const DROPDOWN_ID: &str = "SHAPES";

pub const DROPDOWN_ITEMS: &[(&str, &str, IconKind)] = &[
    ("RECT", "Rectangle - Two Corners", ICON_RECT),
    ("RECT_ROT", "Rectangle - Rotated", ICON_RECT_ROT),
    ("RECT_CEN", "Rectangle - Center", ICON_RECT_CEN),
    ("POLY", "Polygon - Inscribed", ICON_POLY_I),
    ("POLY_C", "Polygon - Circumscribed", ICON_POLY_C),
    ("POLY_E", "Polygon - Edge", ICON_POLY_E),
];

pub const ICON: IconKind = ICON_RECT;

// ── Shared geometry helpers ────────────────────────────────────────────────

fn make_pline(points: &[DVec3], plane: WorkingPlane) -> EntityType {
    let local: Vec<DVec3> = points.iter().map(|point| plane.to_local(*point)).collect();
    let elevation = local.first().map_or(0.0, |point| point.z);
    plane.place_entity(EntityType::LwPolyline(LwPolyline {
        vertices: local
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point.x, point.y)))
            .collect(),
        elevation,
        is_closed: true,
        ..Default::default()
    }))
}

#[derive(Clone, Copy)]
struct RectStyle {
    chamfer_first: f64,
    chamfer_second: f64,
    fillet_radius: f64,
    width: f64,
    thickness: f64,
}

fn rectangle_corners(
    first: DVec3,
    cursor: DVec3,
    plane: WorkingPlane,
    rotation_deg: f64,
    fixed_dimensions: Option<(f64, f64)>,
) -> Option<[DVec3; 4]> {
    let first_local = plane.to_local(first);
    let cursor_local = plane.to_local(cursor);
    if !rotation_deg.is_finite()
        || !first_local.is_finite()
        || !cursor_local.is_finite()
    {
        return None;
    }
    let rotation = KernelTransform::rotation(rotation_deg.to_radians());
    let axis_x = KernelVec2::from(rotation.apply_vector([1.0, 0.0]));
    let axis_y = KernelVec2::from(rotation.apply_vector([0.0, 1.0]));
    let first_2d = KernelVec2::new(first_local.x, first_local.y);
    let delta = KernelVec2::new(
        cursor_local.x - first_local.x,
        cursor_local.y - first_local.y,
    );
    let raw_width = delta.dot(axis_x);
    let raw_height = delta.dot(axis_y);
    let (width, height) = fixed_dimensions.map_or((raw_width, raw_height), |(w, h)| {
        (w.copysign(raw_width), h.copysign(raw_height))
    });
    if !width.is_finite()
        || !height.is_finite()
        || width.abs() <= 1.0e-9
        || height.abs() <= 1.0e-9
    {
        return None;
    }
    let local = [
        first_2d,
        first_2d + axis_x * width,
        first_2d + axis_x * width + axis_y * height,
        first_2d + axis_y * height,
    ];
    Some(local.map(|point| {
        plane.to_world(DVec3::new(point.x, point.y, first_local.z))
    }))
}

fn rectangle_polyline(
    corners: [DVec3; 4],
    plane: WorkingPlane,
    style: RectStyle,
) -> Option<(KernelPolyline, f64)> {
    if !style.chamfer_first.is_finite()
        || !style.chamfer_second.is_finite()
        || !style.fillet_radius.is_finite()
        || !style.width.is_finite()
        || !style.thickness.is_finite()
        || style.chamfer_first < 0.0
        || style.chamfer_second < 0.0
        || style.fillet_radius < 0.0
        || style.width < 0.0
    {
        return None;
    }
    let local = corners.map(|point| plane.to_local(point));
    let elevation = local[0].z;
    let frame_points = local.map(|point| [point.x, point.y, 0.0]);
    let frame = KernelFrame::around(frame_points.iter());
    let points = frame_points.map(|point| {
        let lifted = frame.lift(point);
        KernelVec2::new(lifted[0], lifted[1])
    });
    let use_fillet = style.fillet_radius > 1.0e-9;
    let use_chamfer = !use_fillet
        && (style.chamfer_first > 1.0e-9 || style.chamfer_second > 1.0e-9);
    if !use_fillet && !use_chamfer {
        return Some((
            KernelPolyline {
                vertices: local
                    .iter()
                    .map(|point| KernelVertex::straight([point.x, point.y]))
                    .collect(),
                closed: true,
            },
            elevation,
        ));
    }

    let mut trims = Vec::with_capacity(4);
    for index in 0..4 {
        let corner = points[index];
        let previous = points[(index + 3) % 4];
        let next = points[(index + 1) % 4];
        let incoming = (previous - corner).normalize()?;
        let outgoing = (next - corner).normalize()?;
        let (incoming_point, outgoing_point, bulge) = if use_fillet {
            let fillet = fillet_between_rays(
                corner.to_array(),
                incoming.to_array(),
                outgoing.to_array(),
                style.fillet_radius,
            )?;
            let sweep = arc_span(fillet.start_angle, fillet.end_angle);
            (
                KernelVec2::from(fillet.tangent1),
                KernelVec2::from(fillet.tangent2),
                (sweep * 0.25)
                    .tan()
                    .copysign(-incoming.cross(outgoing)),
            )
        } else {
            let incoming_ray = KernelCurve::Ray(KernelRay {
                origin: corner.to_array(),
                direction: incoming.to_array(),
            });
            let outgoing_ray = KernelCurve::Ray(KernelRay {
                origin: corner.to_array(),
                direction: outgoing.to_array(),
            });
            let incoming_point = incoming_ray.point_at(style.chamfer_first);
            let outgoing_point = outgoing_ray.point_at(style.chamfer_second);
            (
                KernelVec2::from(incoming_point),
                KernelVec2::from(outgoing_point),
                0.0,
            )
        };
        let incoming_distance = corner.distance(incoming_point);
        let outgoing_distance = corner.distance(outgoing_point);
        if !incoming_point.x.is_finite()
            || !incoming_point.y.is_finite()
            || !outgoing_point.x.is_finite()
            || !outgoing_point.y.is_finite()
            || !incoming_distance.is_finite()
            || !outgoing_distance.is_finite()
            || !bulge.is_finite()
        {
            return None;
        }
        trims.push((
            incoming_point,
            outgoing_point,
            incoming_distance,
            outgoing_distance,
            bulge,
        ));
    }
    for index in 0..4 {
        let next = (index + 1) % 4;
        let side_length = points[index].distance(points[next]);
        let used = trims[index].3 + trims[next].2;
        if used + side_length * 1.0e-9 >= side_length {
            return None;
        }
    }

    let mut vertices = Vec::with_capacity(8);
    for (incoming_point, outgoing_point, _, _, bulge) in trims {
        let incoming = frame.lower([incoming_point.x, incoming_point.y, 0.0]);
        let outgoing = frame.lower([outgoing_point.x, outgoing_point.y, 0.0]);
        vertices.push(KernelVertex::curved([incoming[0], incoming[1]], bulge));
        vertices.push(KernelVertex::straight([outgoing[0], outgoing[1]]));
    }
    Some((
        KernelPolyline {
            vertices,
            closed: true,
        },
        elevation,
    ))
}

fn make_rect_pline(
    corners: [DVec3; 4],
    plane: WorkingPlane,
    style: RectStyle,
) -> Option<EntityType> {
    let (geometry, elevation) = rectangle_polyline(corners, plane, style)?;
    let polyline = LwPolyline {
        vertices: geometry
            .vertices
            .iter()
            .map(|point| {
                let mut vertex =
                    LwVertex::new(Vector2::new(point.position[0], point.position[1]));
                vertex.bulge = point.bulge;
                vertex
            })
            .collect(),
        elevation,
        is_closed: true,
        constant_width: style.width,
        thickness: style.thickness,
        ..Default::default()
    };
    Some(plane.place_entity(EntityType::LwPolyline(polyline)))
}

fn rectangle_wire(
    corners: [DVec3; 4],
    plane: WorkingPlane,
    style: RectStyle,
) -> Option<WireModel> {
    let (polyline, elevation) = rectangle_polyline(corners, plane, style)?;
    let mut points = KernelCurve::Polyline(polyline).tessellate(8.0);
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    let points = points
        .into_iter()
        .map(|point| {
            let world = plane.to_world(DVec3::new(point[0], point[1], elevation));
            [world.x, world.y, world.z]
        })
        .collect();
    Some(wire_loop(points))
}

fn wire_loop(pts: Vec<[f64; 3]>) -> WireModel {
    let mut p = pts;
    if let Some(&first) = p.first() {
        p.push(first);
    }
    WireModel::solid_f64("rubber_band".into(), p, WireModel::PREVIEW, false)
}

fn wire_seg(a: DVec3, b: DVec3) -> WireModel {
    WireModel::solid_f64(
        "rubber_band".into(),
        vec![[a.x, a.y, a.z], [b.x, b.y, b.z]],
        WireModel::PREVIEW,
        false,
    )
}

// ── Polygon geometry ───────────────────────────────────────────────────────

fn poly_verts(
    center: DVec3,
    vertex_r: f64,
    sides: u32,
    start_angle: f64,
    plane: WorkingPlane,
) -> Vec<DVec3> {
    (0..sides)
        .map(|i| {
            let a = start_angle + (i as f64) * TAU / sides as f64;
            center + plane.x * (vertex_r * a.cos()) + plane.y * (vertex_r * a.sin())
        })
        .collect()
}

fn poly_wire(
    center: DVec3,
    vertex_r: f64,
    sides: u32,
    start_angle: f64,
    plane: WorkingPlane,
) -> WireModel {
    let pts: Vec<[f64; 3]> = poly_verts(center, vertex_r, sides, start_angle, plane)
        .into_iter()
        .map(|point| [point.x, point.y, point.z])
        .collect();
    wire_loop(pts)
}

fn angle_xy(from: DVec3, to: DVec3, plane: WorkingPlane) -> f64 {
    plane.angle(from, to).unwrap_or(0.0)
}

fn plane_distance(from: DVec3, to: DVec3, plane: WorkingPlane) -> f64 {
    let delta = plane.vector_to_local(to - from);
    delta.x.hypot(delta.y)
}

/// A typed polygon side count: a whole number from 3 to 1024. Anything else is
/// refused with the value named, so the sides prompt asks again.
/// A polygon radius at or below this is the centre itself: there is no polygon.
const POLY_RADIUS_EPS: f64 = 1.0e-9;

fn poly_zero_radius_message() -> String {
    crate::t!("POLYGON: radius must be greater than zero; pick a point away from the centre.")
        .into_owned()
}

fn parse_polygon_sides(text: &str) -> Result<u32, String> {
    let typed = text.trim();
    match typed.parse::<u32>() {
        Ok(sides) if (3..=1024).contains(&sides) => Ok(sides),
        Ok(sides) => Err(
            crate::tf!("Polygon sides must be from 3 to 1024; got {}.", sides).into_owned(),
        ),
        Err(_) => Err(
            crate::tf!("Polygon sides must be a whole number from 3 to 1024; got \"{}\".", typed)
                .into_owned(),
        ),
    }
}

/// What a polygon's radius measures: the circle through the vertices, or the
/// circle the edges touch (AutoCAD's Inscribed / Circumscribed options).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum PolyMethod {
    Inscribed,
    Circumscribed,
}

impl PolyMethod {
    /// The method the last POLYGON option answer chose. The option prompt
    /// offers it as the default, and AutoCAD keeps it between runs.
    fn remembered() -> Self {
        if defaults::get_polygon_circumscribed() {
            Self::Circumscribed
        } else {
            Self::Inscribed
        }
    }

    fn remember(self) {
        defaults::set_polygon_circumscribed(self == Self::Circumscribed);
    }

    fn letter(self) -> &'static str {
        match self {
            Self::Inscribed => "I",
            Self::Circumscribed => "C",
        }
    }
}

/// Radius of the vertex circle for a polygon radius read by `method`. The
/// circumscribed radius is the apothem, so the vertices sit at `r / cos(π/N)`.
fn method_vertex_radius(radius: f64, sides: u32, method: PolyMethod) -> f64 {
    match method {
        PolyMethod::Inscribed => radius,
        PolyMethod::Circumscribed => radius / (PI / sides as f64).cos(),
    }
}

/// First-vertex angle for a radius picked at `pt`. Inscribed: the vertex points
/// at the pick. Circumscribed: the pick is an edge midpoint, so the vertex sits
/// half a side further on.
fn picked_vertex_angle(
    center: DVec3,
    pt: DVec3,
    sides: u32,
    method: PolyMethod,
    plane: WorkingPlane,
) -> f64 {
    let angle = angle_xy(center, pt, plane);
    match method {
        PolyMethod::Inscribed => angle,
        PolyMethod::Circumscribed => angle + PI / sides as f64,
    }
}

/// First-vertex angle for a typed radius. AutoCAD draws a typed radius with a
/// horizontal bottom edge, for both methods.
fn typed_vertex_angle(sides: u32) -> f64 {
    -PI / 2.0 + PI / sides as f64
}

/// The polygon's vertices for a radius read by `method`, from the first-vertex
/// angle `start`. Preview and commit both build the polygon here.
fn method_vertices(
    center: DVec3,
    radius: f64,
    sides: u32,
    method: PolyMethod,
    start: f64,
    plane: WorkingPlane,
) -> Vec<DVec3> {
    poly_verts(
        center,
        method_vertex_radius(radius, sides, method),
        sides,
        start,
        plane,
    )
}

/// A typed polygon radius, or `None` when it cannot draw a polygon.
fn typed_poly_radius(text: &str) -> Option<Result<f64, String>> {
    let radius = crate::entities::common::parse_typed_length(text)?;
    Some(if radius.is_finite() && radius > POLY_RADIUS_EPS {
        Ok(radius)
    } else {
        Err(crate::t!("Radius must be greater than zero.").into_owned())
    })
}

// ── Command: Rectangle — Two Corners  (RECT) ──────────────────────────────

#[derive(Clone, Copy)]
enum RectStep {
    FirstCorner,
    Opposite,
    ChamferFirst,
    ChamferSecond,
    Elevation,
    Fillet,
    Thickness,
    Width,
    Rotation,
    AreaValue,
    AreaBasis(f64),
    AreaDimension { area: f64, by_length: bool },
    DimensionsLength,
    DimensionsWidth(f64),
    PlaceSized { width: f64, height: f64 },
}

pub struct RectCommand {
    step: RectStep,
    first: Option<DVec3>,
    plane: WorkingPlane,
    chamfer_first: f64,
    chamfer_second: f64,
    fillet_radius: f64,
    elevation: f64,
    thickness: f64,
    width: f64,
    rotation_deg: f64,
}

impl RectCommand {
    pub fn new() -> Self {
        Self {
            step: RectStep::FirstCorner,
            first: None,
            plane: WorkingPlane::default(),
            chamfer_first: defaults::get_rect_chamfer1().max(0.0),
            chamfer_second: defaults::get_rect_chamfer2().max(0.0),
            fillet_radius: defaults::get_rect_fillet().max(0.0),
            elevation: defaults::get_rect_elevation(),
            thickness: defaults::get_rect_thickness(),
            width: defaults::get_rect_width().max(0.0),
            rotation_deg: defaults::get_rect_rotation(),
        }
    }

    fn style(&self) -> RectStyle {
        RectStyle {
            chamfer_first: self.chamfer_first,
            chamfer_second: self.chamfer_second,
            fillet_radius: self.fillet_radius,
            width: self.width,
            thickness: self.thickness,
        }
    }

    fn finish(&self, cursor: DVec3, fixed_dimensions: Option<(f64, f64)>) -> CmdResult {
        let Some(first) = self.first else {
            return CmdResult::NeedPoint;
        };
        let Some(corners) = rectangle_corners(
            first,
            cursor,
            self.plane,
            self.rotation_deg,
            fixed_dimensions,
        ) else {
            return CmdResult::ReportError("Rectangle width and height must be nonzero.".into());
        };
        match make_rect_pline(corners, self.plane, self.style()) {
            Some(entity) => CmdResult::CommitAndExit(entity),
            None => CmdResult::ReportError(
                "Rectangle cannot be built with these chamfer, fillet or width settings.".into(),
            ),
        }
    }

    /// Unit direction of the rectangle's width axis in world space: the
    /// working plane's X turned by the rotation angle.
    fn width_axis_world(&self) -> DVec3 {
        let (sin, cos) = self.rotation_deg.to_radians().sin_cos();
        self.plane.x * cos + self.plane.y * sin
    }
}

impl CadCommand for RectCommand {
    fn name(&self) -> &'static str {
        "RECT"
    }
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }
    fn prompt(&self) -> String {
        match self.step {
            RectStep::FirstCorner => crate::t!("RECT  Specify first corner:").into_owned(),
            RectStep::Opposite => crate::t!("RECT  Specify opposite corner:").into_owned(),
            RectStep::ChamferFirst => crate::tf!(
                "RECT  Specify first chamfer distance <{}>:",
                crate::entities::common::format_length(self.chamfer_first)
            )
            .into_owned(),
            RectStep::ChamferSecond => crate::tf!(
                "RECT  Specify second chamfer distance <{}>:",
                crate::entities::common::format_length(self.chamfer_second)
            )
            .into_owned(),
            RectStep::Elevation => {
                crate::tf!(
                    "RECT  Specify elevation <{}>:",
                    crate::entities::common::format_length(self.elevation)
                )
                .into_owned()
            }
            RectStep::Fillet => {
                crate::tf!(
                    "RECT  Specify fillet radius <{}>:",
                    crate::entities::common::format_length(self.fillet_radius)
                )
                .into_owned()
            }
            RectStep::Thickness => {
                crate::tf!(
                    "RECT  Specify thickness <{}>:",
                    crate::entities::common::format_length(self.thickness)
                )
                .into_owned()
            }
            RectStep::Width => crate::tf!(
                "RECT  Specify width <{}>:",
                crate::entities::common::format_length(self.width)
            )
            .into_owned(),
            RectStep::Rotation => {
                crate::tf!(
                    "RECT  Specify rotation angle <{}>:",
                    crate::entities::common::format_direction(self.rotation_deg.to_radians())
                )
                .into_owned()
            }
            RectStep::AreaValue => crate::t!("RECT  Specify rectangle area:").into_owned(),
            RectStep::AreaBasis(_) => crate::t!(
                "RECT  Calculate dimensions based on [Length / Width] <Length>:"
            )
            .into_owned(),
            RectStep::AreaDimension { by_length: true, .. } => {
                crate::t!("RECT  Specify rectangle length:").into_owned()
            }
            RectStep::AreaDimension { by_length: false, .. } => {
                crate::t!("RECT  Specify rectangle width:").into_owned()
            }
            RectStep::DimensionsLength => {
                crate::t!("RECT  Specify rectangle length:").into_owned()
            }
            RectStep::DimensionsWidth(_) => {
                crate::t!("RECT  Specify rectangle width:").into_owned()
            }
            RectStep::PlaceSized { .. } => crate::t!(
                "RECT  Specify orientation from the first corner:"
            )
            .into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.step {
            RectStep::FirstCorner => vec![
                CmdOption::new("Chamfer", "CHAMFER"),
                CmdOption::new("Elevation", "ELEVATION"),
                CmdOption::new("Fillet", "FILLET"),
                CmdOption::new("Thickness", "THICKNESS"),
                CmdOption::new("Width", "WIDTH"),
            ],
            RectStep::Opposite => vec![
                CmdOption::new("Area", "AREA"),
                CmdOption::new("Dimensions", "DIMENSIONS"),
                CmdOption::new("Rotation", "ROTATION"),
            ],
            RectStep::AreaBasis(_) => vec![
                CmdOption::new("Length", "LENGTH"),
                CmdOption::new("Width", "WIDTH"),
            ],
            _ => vec![],
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, RectStep::FirstCorner | RectStep::Opposite)
    }

    fn wants_text_input(&self) -> bool {
        !matches!(self.step, RectStep::PlaceSized { .. })
    }

    fn dyn_field(&self) -> crate::command::DynField {
        match self.step {
            RectStep::Rotation => crate::command::DynField::Angle,
            RectStep::ChamferFirst
            | RectStep::ChamferSecond
            | RectStep::Elevation
            | RectStep::Fillet
            | RectStep::Thickness
            | RectStep::Width
            | RectStep::AreaValue
            | RectStep::AreaBasis(_)
            | RectStep::AreaDimension { .. }
            | RectStep::DimensionsLength
            | RectStep::DimensionsWidth(_) => crate::command::DynField::Scalar,
            _ => crate::command::DynField::Point,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let upper = text.trim().to_uppercase();
        match self.step {
            RectStep::FirstCorner => {
                return match upper.as_str() {
                    "C" | "CHAMFER" => {
                        self.step = RectStep::ChamferFirst;
                        Some(CmdResult::NeedPoint)
                    }
                    "E" | "ELEVATION" => {
                        self.step = RectStep::Elevation;
                        Some(CmdResult::NeedPoint)
                    }
                    "F" | "FILLET" => {
                        self.step = RectStep::Fillet;
                        Some(CmdResult::NeedPoint)
                    }
                    "T" | "THICKNESS" => {
                        self.step = RectStep::Thickness;
                        Some(CmdResult::NeedPoint)
                    }
                    "W" | "WIDTH" => {
                        self.step = RectStep::Width;
                        Some(CmdResult::NeedPoint)
                    }
                    _ => None,
                };
            }
            RectStep::Opposite => {
                return match upper.as_str() {
                    "A" | "AREA" => {
                        self.step = RectStep::AreaValue;
                        Some(CmdResult::NeedPoint)
                    }
                    "D" | "DIMENSIONS" => {
                        self.step = RectStep::DimensionsLength;
                        Some(CmdResult::NeedPoint)
                    }
                    "R" | "ROTATION" => {
                        self.step = RectStep::Rotation;
                        Some(CmdResult::NeedPoint)
                    }
                    _ => None,
                };
            }
            RectStep::AreaBasis(area) => {
                return match upper.as_str() {
                    "L" | "LENGTH" => {
                        self.step = RectStep::AreaDimension {
                            area,
                            by_length: true,
                        };
                        Some(CmdResult::NeedPoint)
                    }
                    "W" | "WIDTH" => {
                        self.step = RectStep::AreaDimension {
                            area,
                            by_length: false,
                        };
                        Some(CmdResult::NeedPoint)
                    }
                    _ => None,
                };
            }
            _ => {}
        }

        if matches!(self.step, RectStep::Rotation) {
            let angle = crate::entities::common::parse_typed_direction(text)?;
            if !angle.is_finite() {
                return None;
            }
            self.rotation_deg = angle.to_degrees();
            defaults::set_rect_rotation(self.rotation_deg);
            self.step = RectStep::Opposite;
            return Some(CmdResult::NeedPoint);
        }
        // Value steps refuse text and out-of-range values by name. Point steps
        // return None so a typed point or a distance reaches the point reader.
        let raw = text.trim();
        let value_step = matches!(
            self.step,
            RectStep::ChamferFirst
                | RectStep::ChamferSecond
                | RectStep::Elevation
                | RectStep::Fillet
                | RectStep::Thickness
                | RectStep::Width
                | RectStep::AreaValue
                | RectStep::AreaDimension { .. }
                | RectStep::DimensionsLength
                | RectStep::DimensionsWidth(_)
        );
        let parsed = match self.step {
            RectStep::AreaValue => raw.replace(',', ".").parse::<f64>().ok(),
            _ => crate::entities::common::parse_typed_length(raw),
        }
        .filter(|value| value.is_finite());
        let Some(value) = parsed else {
            if !value_step {
                return None;
            }
            let message = if matches!(self.step, RectStep::AreaValue) {
                crate::tf!("Area must be a number (got \"{raw}\").", raw = raw).into_owned()
            } else {
                crate::tf!("Length must be a number (got \"{raw}\").", raw = raw).into_owned()
            };
            return Some(CmdResult::ReportError(message));
        };
        match self.step {
            RectStep::ChamferFirst | RectStep::ChamferSecond if value < 0.0 => {
                return Some(CmdResult::ReportError(
                    crate::tf!(
                        "Chamfer distance cannot be negative (got \"{raw}\").",
                        raw = raw
                    )
                    .into_owned(),
                ));
            }
            RectStep::Fillet if value < 0.0 => {
                return Some(CmdResult::ReportError(
                    crate::tf!(
                        "Fillet radius cannot be negative (got \"{raw}\").",
                        raw = raw
                    )
                    .into_owned(),
                ));
            }
            RectStep::Width if value < 0.0 => {
                return Some(CmdResult::ReportError(
                    crate::tf!("Width cannot be negative (got \"{raw}\").", raw = raw).into_owned(),
                ));
            }
            RectStep::AreaValue if value <= 0.0 => {
                return Some(CmdResult::ReportError(
                    crate::tf!("Area must be greater than zero (got \"{raw}\").", raw = raw)
                        .into_owned(),
                ));
            }
            RectStep::AreaDimension { .. }
            | RectStep::DimensionsLength
            | RectStep::DimensionsWidth(_)
                if value <= 0.0 =>
            {
                return Some(CmdResult::ReportError(
                    crate::tf!(
                        "Side length must be greater than zero (got \"{raw}\").",
                        raw = raw
                    )
                    .into_owned(),
                ));
            }
            RectStep::ChamferFirst if value >= 0.0 => {
                self.chamfer_first = value;
                defaults::set_rect_chamfer1(value);
                self.step = RectStep::ChamferSecond;
            }
            RectStep::ChamferSecond if value >= 0.0 => {
                self.chamfer_second = value;
                self.fillet_radius = 0.0;
                defaults::set_rect_chamfer2(value);
                defaults::set_rect_fillet(0.0);
                self.step = RectStep::FirstCorner;
            }
            RectStep::Elevation => {
                self.elevation = value;
                defaults::set_rect_elevation(value);
                self.step = RectStep::FirstCorner;
            }
            RectStep::Fillet if value >= 0.0 => {
                self.fillet_radius = value;
                self.chamfer_first = 0.0;
                self.chamfer_second = 0.0;
                defaults::set_rect_fillet(value);
                defaults::set_rect_chamfer1(0.0);
                defaults::set_rect_chamfer2(0.0);
                self.step = RectStep::FirstCorner;
            }
            RectStep::Thickness => {
                self.thickness = value;
                defaults::set_rect_thickness(value);
                self.step = RectStep::FirstCorner;
            }
            RectStep::Width if value >= 0.0 => {
                self.width = value;
                defaults::set_rect_width(value);
                self.step = RectStep::FirstCorner;
            }
            RectStep::AreaValue if value > 0.0 => {
                self.step = RectStep::AreaBasis(value);
            }
            RectStep::AreaDimension { area, by_length } if value > 0.0 => {
                let (width, height) = if by_length {
                    (value, area / value)
                } else {
                    (area / value, value)
                };
                if !width.is_finite() || !height.is_finite() {
                    return None;
                }
                self.step = RectStep::PlaceSized { width, height };
            }
            RectStep::DimensionsLength if value > 0.0 => {
                self.step = RectStep::DimensionsWidth(value);
            }
            RectStep::DimensionsWidth(length) if value > 0.0 => {
                self.step = RectStep::PlaceSized {
                    width: length,
                    height: value,
                };
            }
            _ => return None,
        }
        Some(CmdResult::NeedPoint)
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            RectStep::FirstCorner => {
                let mut local = self.plane.to_local(pt);
                local.z = self.elevation;
                self.first = Some(self.plane.to_world(local));
                self.step = RectStep::Opposite;
                CmdResult::NeedPoint
            }
            RectStep::Opposite => self.finish(pt, None),
            RectStep::PlaceSized { width, height } => {
                self.finish(pt, Some((width, height)))
            }
            RectStep::Rotation => {
                let Some(first) = self.first else {
                    return CmdResult::NeedPoint;
                };
                let delta = self.plane.vector_to_local(pt - first);
                if delta.x.hypot(delta.y) <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                self.rotation_deg = delta.y.atan2(delta.x).to_degrees();
                defaults::set_rect_rotation(self.rotation_deg);
                self.step = RectStep::Opposite;
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            RectStep::FirstCorner => CmdResult::Cancel,
            RectStep::ChamferFirst => {
                self.step = RectStep::ChamferSecond;
                CmdResult::NeedPoint
            }
            RectStep::ChamferSecond => {
                self.fillet_radius = 0.0;
                defaults::set_rect_fillet(0.0);
                self.step = RectStep::FirstCorner;
                CmdResult::NeedPoint
            }
            RectStep::Elevation
            | RectStep::Fillet
            | RectStep::Thickness
            | RectStep::Width => {
                self.step = RectStep::FirstCorner;
                CmdResult::NeedPoint
            }
            RectStep::Rotation => {
                self.step = RectStep::Opposite;
                CmdResult::NeedPoint
            }
            RectStep::AreaBasis(area) => {
                self.step = RectStep::AreaDimension {
                    area,
                    by_length: true,
                };
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let first = self.first?;
        let fixed_dimensions = match self.step {
            RectStep::PlaceSized { width, height } => Some((width, height)),
            RectStep::Opposite => None,
            _ => return None,
        };
        let corners = rectangle_corners(
            first,
            pt,
            self.plane,
            self.rotation_deg,
            fixed_dimensions,
        )?;
        rectangle_wire(corners, self.plane, self.style())
    }
    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        if !matches!(self.step, RectStep::Opposite) {
            return None;
        }
        // Width and Height stay the boxes at any rotation. `ref_point` is the far
        // end of the width axis from the first corner, which gives the rotated
        // frame the boxes and the rectangle sides are measured in.
        self.first.map(|first| DynSpec {
            anchor: DynAnchor::Point(first),
            fields: vec![
                DynFieldSpec::new(DynRole::Width),
                DynFieldSpec::new(DynRole::Height),
            ],
            guide: DynGuide::RectSides,
            ref_point: Some(first + self.width_axis_world()),
        })
    }
}

// ── Command: Rectangle — Rotated  (RECT_ROT) ──────────────────────────────
//   Step 0: pick corner A
//   Step 1: pick adjacent corner B  (defines one edge direction + length)
//   Step 2: pick height point  (perpendicular offset from the A-B edge)

pub struct RectRotCommand {
    step: u8,
    a: DVec3,
    b: DVec3,
    plane: WorkingPlane,
}

impl RectRotCommand {
    pub fn new() -> Self {
        Self {
            step: 0,
            a: DVec3::ZERO,
            b: DVec3::ZERO,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for RectRotCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "RECT_ROT"
    }
    fn prompt(&self) -> String {
        match self.step {
            0 => crate::t!("RECT ROT  Specify first corner:").into_owned(),
            1 => crate::t!("RECT ROT  Specify adjacent corner (defines edge direction):").into_owned(),
            _ => crate::t!("RECT ROT  Specify height (perpendicular pick):").into_owned(),
        }
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            0 => {
                self.a = pt;
                self.step = 1;
                CmdResult::NeedPoint
            }
            1 => {
                if plane_distance(self.a, pt, self.plane) <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                self.b = pt;
                self.step = 2;
                CmdResult::NeedPoint
            }
            _ => {
                let (a, b, pt) = (
                    self.plane.to_local(self.a),
                    self.plane.to_local(self.b),
                    self.plane.to_local(pt),
                );
                let dir = (b - a).normalize_or_zero();
                let perp = DVec3::new(-dir.y, dir.x, 0.0);
                let h = (pt - b).dot(perp); // signed height
                if h.abs() <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                let c = b + perp * h;
                let d = a + perp * h;
                let corners = [a, b, c, d].map(|point| self.plane.to_world(point));
                CmdResult::CommitAndExit(make_pline(&corners, self.plane))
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
        match self.step {
            1 => Some(wire_seg(self.a, pt)),
            2 => {
                let (a, b, pt) = (
                    self.plane.to_local(self.a),
                    self.plane.to_local(self.b),
                    self.plane.to_local(pt),
                );
                let dir = (b - a).normalize_or_zero();
                let perp = DVec3::new(-dir.y, dir.x, 0.0);
                let h = (pt - b).dot(perp);
                let c = b + perp * h;
                let d = a + perp * h;
                let points = [a, b, c, d].map(|point| self.plane.to_world(point));
                Some(wire_loop(
                    points.into_iter().map(|p| [p.x, p.y, p.z]).collect(),
                ))
            }
            _ => None,
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        // Step 0: corner A (point). Step 1: adjacent corner — the base edge,
        // needs direction + length (legacy polar). Step 2: height — measured
        // square to the fixed base edge A→B, so show the perpendicular drop
        // and take the perpendicular distance (no angle).
        (self.step == 2).then(|| DynSpec {
            anchor: DynAnchor::Point(self.b),
            fields: vec![DynFieldSpec::new(DynRole::Distance)],
            guide: DynGuide::PerpDim,
            ref_point: Some(self.a),
        })
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        // Live height = perpendicular distance from the cursor to the base edge.
        (self.step == 2).then(|| {
            let dir = self
                .plane
                .vector_to_local(self.b - self.a)
                .normalize_or_zero();
            let perp = DVec3::new(-dir.y, dir.x, 0.0);
            self.plane.vector_to_local(cursor - self.b).dot(perp).abs()
        })
    }
}

// ── Command: Rectangle — Center  (RECT_CEN) ───────────────────────────────
//   Step 0: pick center
//   Step 1: pick any corner  (half-width = |cx|, half-height = |cy|)

pub struct RectCenCommand {
    center: Option<DVec3>,
    plane: WorkingPlane,
}

impl RectCenCommand {
    pub fn new() -> Self {
        Self {
            center: None,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for RectCenCommand {
    fn name(&self) -> &'static str {
        "RECT_CEN"
    }
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }
    fn prompt(&self) -> String {
        if self.center.is_none() {
            t!("RECT CEN  Specify center point:").into_owned()
        } else {
            t!("RECT CEN  Specify corner point:").into_owned()
        }
    }
    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.center {
            None => {
                self.center = Some(pt);
                CmdResult::NeedPoint
            }
            Some(c) => {
                let delta = self.plane.vector_to_local(pt - c);
                if delta.x.abs() <= 1.0e-9 || delta.y.abs() <= 1.0e-9 {
                    return CmdResult::NeedPoint;
                }
                let q = ucs_box_around_center(c, pt, self.plane);
                CmdResult::CommitAndExit(make_pline(&q, self.plane))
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
        let c = self.center?;
        let q = ucs_box_around_center(c, pt, self.plane);
        Some(wire_loop(vec![
            [q[0].x, q[0].y, q[0].z],
            [q[1].x, q[1].y, q[1].z],
            [q[2].x, q[2].y, q[2].z],
            [q[3].x, q[3].y, q[3].z],
        ]))
    }
    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        // Corner from the centre gives the half-width / half-height; show them
        // on dotted axis legs out of the centre.
        self.center.map(|c| DynSpec {
            anchor: DynAnchor::Point(c),
            fields: vec![
                DynFieldSpec::new(DynRole::Width),
                DynFieldSpec::new(DynRole::Height),
            ],
            guide: DynGuide::AxisDelta,
            ref_point: None,
        })
    }
}

// ── Command: Polygon  (POLY) ──────────────────────────────────────────────
//   Enter number of sides → Specify center of polygon or [Edge] → Enter an
//   option [Inscribed/Circumscribed] <last used> → Specify radius of circle.
//   A typed radius draws a horizontal bottom edge (AutoCAD's orientation); a
//   picked point sets the direction. Edge takes the two endpoints of one side
//   instead of a center and an option.

pub struct PolyCommand {
    sides: u32,
    /// 0 sides, 1 center or Edge, 2 option, 3 radius, 4 and 5 the Edge endpoints.
    step: u8,
    method: PolyMethod,
    center: DVec3,
    edge_start: DVec3,
    plane: WorkingPlane,
}

impl PolyCommand {
    pub fn new() -> Self {
        Self {
            sides: defaults::get_polygon_sides() as u32,
            step: 0,
            method: PolyMethod::remembered(),
            center: DVec3::ZERO,
            edge_start: DVec3::ZERO,
            plane: WorkingPlane::default(),
        }
    }

    /// Answers the option prompt: the method applies now and is remembered.
    fn choose(&mut self, method: PolyMethod) {
        self.method = method;
        method.remember();
        self.step = 3;
    }
}

impl CadCommand for PolyCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "POLY"
    }

    fn wants_text_input(&self) -> bool {
        matches!(self.step, 0 | 2)
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.step {
            1 => vec![CmdOption::new("Edge", "EDGE")],
            2 => vec![
                CmdOption::new("Inscribed", "I"),
                CmdOption::new("Circumscribed", "CIRCUMSCRIBED"),
            ],
            _ => vec![],
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.step == 1
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if self.step == 0 {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        // One radius box. A typed radius commits as text, so its orientation is
        // AutoCAD's; the cursor direction sets a picked one.
        (self.step == 3).then(|| DynSpec {
            anchor: DynAnchor::Point(self.center),
            fields: vec![DynFieldSpec::new(DynRole::Radius)],
            guide: DynGuide::Radius,
            ref_point: None,
        })
    }

    fn dyn_commit_as_text(&self) -> bool {
        self.step == 3
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            0 => Some(match parse_polygon_sides(text) {
                Ok(sides) => {
                    self.sides = sides;
                    defaults::set_polygon_sides(sides as f64);
                    self.step = 1;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            // The Edge keyword at the center prompt asks for the edge's endpoints.
            1 => match text.trim().to_uppercase().as_str() {
                "E" | "EDGE" => {
                    self.step = 4;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            2 => match text.trim().to_uppercase().as_str() {
                "I" | "INSCRIBED" => {
                    self.choose(PolyMethod::Inscribed);
                    Some(CmdResult::NeedPoint)
                }
                "C" | "CIRCUMSCRIBED" => {
                    self.choose(PolyMethod::Circumscribed);
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            3 => match typed_poly_radius(text)? {
                Ok(radius) => {
                    let vertices = method_vertices(
                        self.center,
                        radius,
                        self.sides,
                        self.method,
                        typed_vertex_angle(self.sides),
                        self.plane,
                    );
                    Some(CmdResult::CommitAndExit(make_pline(&vertices, self.plane)))
                }
                Err(message) => Some(CmdResult::ReportError(message)),
            },
            _ => None,
        }
    }

    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        if self.step != 3 {
            return None;
        }
        let radius = typed_poly_radius(text)?.ok()?;
        Some(vec![poly_wire(
            self.center,
            method_vertex_radius(radius, self.sides, self.method),
            self.sides,
            typed_vertex_angle(self.sides),
            self.plane,
        )])
    }

    fn prompt(&self) -> String {
        match self.step {
            0 => crate::tf!("POLYGON  Enter number of sides <{}>:", self.sides).into_owned(),
            1 => crate::t!("POLYGON  Specify center of polygon or [Edge]:").into_owned(),
            2 => crate::tf!(
                "POLYGON  Enter an option [Inscribed in circle/Circumscribed about circle] <{}>:",
                PolyMethod::remembered().letter()
            )
            .into_owned(),
            3 => crate::t!("POLYGON  Specify radius of circle:").into_owned(),
            4 => crate::t!("POLYGON  Specify first endpoint of edge:").into_owned(),
            _ => crate::t!("POLYGON  Specify second endpoint of edge:").into_owned(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            // A click at the sides prompt takes the default count; the click is the center.
            0 | 1 => {
                self.center = pt;
                self.step = 2;
                CmdResult::NeedPoint
            }
            // The option prompt takes keywords only.
            2 => CmdResult::NeedPoint,
            3 => {
                let r = plane_distance(self.center, pt, self.plane);
                if r <= POLY_RADIUS_EPS {
                    return CmdResult::ReportError(poly_zero_radius_message());
                }
                let start =
                    picked_vertex_angle(self.center, pt, self.sides, self.method, self.plane);
                let vertices =
                    method_vertices(self.center, r, self.sides, self.method, start, self.plane);
                CmdResult::CommitAndExit(make_pline(&vertices, self.plane))
            }
            4 => {
                self.edge_start = pt;
                self.step = 5;
                CmdResult::NeedPoint
            }
            _ => {
                if let Some((center, vr, sa)) =
                    edge_poly_params(self.edge_start, pt, self.sides, self.plane)
                {
                    let vertices = poly_verts(center, vr, self.sides, sa, self.plane);
                    CmdResult::CommitAndExit(make_pline(&vertices, self.plane))
                } else {
                    // Coincident endpoints define no edge: the command keeps its
                    // second-endpoint prompt.
                    CmdResult::ReportError(
                        crate::t!("The two edge endpoints must be different points.").into_owned(),
                    )
                }
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            0 => {
                self.step = 1;
                CmdResult::NeedPoint
            }
            // Enter at the option prompt keeps the remembered method.
            2 => {
                self.method = PolyMethod::remembered();
                self.step = 3;
                CmdResult::NeedPoint
            }
            _ => CmdResult::Cancel,
        }
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        match self.step {
            3 => {
                let r = plane_distance(self.center, pt, self.plane);
                if r <= POLY_RADIUS_EPS {
                    return None;
                }
                let start =
                    picked_vertex_angle(self.center, pt, self.sides, self.method, self.plane);
                Some(poly_wire(
                    self.center,
                    method_vertex_radius(r, self.sides, self.method),
                    self.sides,
                    start,
                    self.plane,
                ))
            }
            5 => Some(
                match edge_poly_params(self.edge_start, pt, self.sides, self.plane) {
                    Some((center, vr, sa)) => poly_wire(center, vr, self.sides, sa, self.plane),
                    None => wire_seg(self.edge_start, pt),
                },
            ),
            _ => None,
        }
    }
}

// ── Command: Polygon — Circumscribed  (POLY_C) ────────────────────────────
//   Enter number of sides → Specify center → Specify edge-midpoint radius, or a
//   typed radius (the apothem), drawn like POLY's circumscribed polygon.

pub struct PolyCCommand {
    sides: u32,
    step: u8,
    center: DVec3,
    plane: WorkingPlane,
}

impl PolyCCommand {
    pub fn new() -> Self {
        Self {
            sides: defaults::get_polygon_sides() as u32,
            step: 0,
            center: DVec3::ZERO,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for PolyCCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "POLY_C"
    }

    fn wants_text_input(&self) -> bool {
        self.step == 0
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if self.step == 0 {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match self.step {
            0 => Some(match parse_polygon_sides(text) {
                Ok(sides) => {
                    self.sides = sides;
                    defaults::set_polygon_sides(sides as f64);
                    self.step = 1;
                    CmdResult::NeedPoint
                }
                Err(message) => CmdResult::ReportError(message),
            }),
            2 => match typed_poly_radius(text)? {
                Ok(inradius) => {
                    let vertices = method_vertices(
                        self.center,
                        inradius,
                        self.sides,
                        PolyMethod::Circumscribed,
                        typed_vertex_angle(self.sides),
                        self.plane,
                    );
                    Some(CmdResult::CommitAndExit(make_pline(&vertices, self.plane)))
                }
                Err(message) => Some(CmdResult::ReportError(message)),
            },
            _ => None,
        }
    }

    fn dyn_spec(&self) -> Option<crate::command::DynSpec> {
        use crate::command::{DynAnchor, DynFieldSpec, DynGuide, DynRole, DynSpec};
        // One radius box, as POLY's: a typed value commits as text.
        (self.step == 2).then(|| DynSpec {
            anchor: DynAnchor::Point(self.center),
            fields: vec![DynFieldSpec::new(DynRole::Radius)],
            guide: DynGuide::Radius,
            ref_point: None,
        })
    }

    fn dyn_commit_as_text(&self) -> bool {
        self.step == 2
    }

    fn on_text_preview(&mut self, text: &str) -> Option<Vec<WireModel>> {
        if self.step != 2 {
            return None;
        }
        let inradius = typed_poly_radius(text)?.ok()?;
        Some(vec![poly_wire(
            self.center,
            method_vertex_radius(inradius, self.sides, PolyMethod::Circumscribed),
            self.sides,
            typed_vertex_angle(self.sides),
            self.plane,
        )])
    }

    fn prompt(&self) -> String {
        match self.step {
            0 => crate::tf!("POLYGON C  Enter number of sides <{}>:", self.sides).into_owned(),
            1 => crate::tf!("POLYGON C  Specify center [{} sides]:", self.sides).into_owned(),
            _ => crate::tf!(
                "POLYGON C  Specify edge-midpoint radius [{} sides circumscribed]:",
                self.sides
            )
            .into_owned(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            0 | 1 => {
                self.center = pt;
                self.step = 2;
                CmdResult::NeedPoint
            }
            _ => {
                let inradius = plane_distance(self.center, pt, self.plane);
                if inradius <= POLY_RADIUS_EPS {
                    return CmdResult::ReportError(poly_zero_radius_message());
                }
                let start = picked_vertex_angle(
                    self.center,
                    pt,
                    self.sides,
                    PolyMethod::Circumscribed,
                    self.plane,
                );
                let vertices = method_vertices(
                    self.center,
                    inradius,
                    self.sides,
                    PolyMethod::Circumscribed,
                    start,
                    self.plane,
                );
                CmdResult::CommitAndExit(make_pline(&vertices, self.plane))
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.step == 0 {
            self.step = 1;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        if self.step < 2 {
            return None;
        }
        let inradius = plane_distance(self.center, pt, self.plane);
        if inradius <= POLY_RADIUS_EPS {
            return None;
        }
        let start = picked_vertex_angle(
            self.center,
            pt,
            self.sides,
            PolyMethod::Circumscribed,
            self.plane,
        );
        Some(poly_wire(
            self.center,
            method_vertex_radius(inradius, self.sides, PolyMethod::Circumscribed),
            self.sides,
            start,
            self.plane,
        ))
    }
}

// ── Command: Polygon — Edge  (POLY_E) ─────────────────────────────────────
//   Type sides → pick edge start A → pick edge end B.
//   Center is computed from the edge and the polygon geometry.

pub struct PolyECommand {
    sides: u32,
    step: u8,
    a: DVec3,
    plane: WorkingPlane,
}

impl PolyECommand {
    pub fn new() -> Self {
        Self {
            sides: defaults::get_polygon_sides() as u32,
            step: 0,
            a: DVec3::ZERO,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for PolyECommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "POLY_E"
    }

    fn wants_text_input(&self) -> bool {
        self.step == 0
    }

    fn dyn_field(&self) -> crate::command::DynField {
        if self.step == 0 {
            crate::command::DynField::Scalar
        } else {
            crate::command::DynField::Point
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.step != 0 {
            return None;
        }
        match parse_polygon_sides(text) {
            Ok(sides) => {
                self.sides = sides;
                defaults::set_polygon_sides(sides as f64);
                self.step = 1;
                Some(CmdResult::NeedPoint)
            }
            Err(message) => Some(CmdResult::ReportError(message)),
        }
    }

    fn prompt(&self) -> String {
        match self.step {
            0 => {
                let n = self.sides;
                t!("POLYGON E  Enter number of sides <%{n}>:", n = n).into_owned()
            }
            1 => {
                let n = self.sides;
                t!(
                    "POLYGON E  Specify first endpoint of edge [%{n} sides]:",
                    n = n
                )
                .into_owned()
            }
            _ => {
                let n = self.sides;
                t!(
                    "POLYGON E  Specify second endpoint of edge [%{n} sides]:",
                    n = n
                )
                .into_owned()
            }
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            0 => {
                self.a = pt;
                self.step = 2;
                CmdResult::NeedPoint
            }
            1 => {
                self.a = pt;
                self.step = 2;
                CmdResult::NeedPoint
            }
            _ => {
                if let Some((center, vr, sa)) =
                    edge_poly_params(self.a, pt, self.sides, self.plane)
                {
                    let vertices = poly_verts(center, vr, self.sides, sa, self.plane);
                    CmdResult::CommitAndExit(make_pline(&vertices, self.plane))
                } else {
                    // Coincident endpoints define no edge: the command keeps its
                    // second-endpoint prompt.
                    CmdResult::ReportError(
                        crate::t!("The two edge endpoints must be different points.").into_owned(),
                    )
                }
            }
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.step == 0 {
            self.step = 1;
            return CmdResult::NeedPoint;
        }
        CmdResult::Cancel
    }
    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        if self.step < 2 {
            return None;
        }
        if let Some((center, vr, sa)) =
            edge_poly_params(self.a, pt, self.sides, self.plane)
        {
            Some(poly_wire(center, vr, self.sides, sa, self.plane))
        } else {
            Some(wire_seg(self.a, pt))
        }
    }
}

/// Compute polygon center, vertex-radius and start-angle from two edge endpoints.
/// The polygon is placed on the left side of A→B (CCW convention).
fn edge_poly_params(
    a: DVec3,
    b: DVec3,
    sides: u32,
    plane: WorkingPlane,
) -> Option<(DVec3, f64, f64)> {
    let (a, b) = (plane.to_local(a), plane.to_local(b));
    let edge_len = a.distance(b);
    if edge_len < 1e-6 {
        return None;
    }
    // vertex_radius = edge_len / (2 * sin(π/N))
    let vr = edge_len / (2.0 * (PI / sides as f64).sin());
    // inradius = vr * cos(π/N) = edge_len / (2 * tan(π/N))
    let inradius = vr * (PI / sides as f64).cos();
    // Center: on the left perpendicular bisector of A→B
    let dir = (b - a) / edge_len;
    let perp = DVec3::new(-dir.y, dir.x, 0.0); // CCW left
    let mid = (a + b) * 0.5;
    let center = mid + perp * inradius;
    // First vertex = A
    let center_world = plane.to_world(center);
    let sa = angle_xy(center_world, plane.to_world(a), plane);
    Some((center_world, vr, sa))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn polygon_variants_share_last_valid_side_count() {
        let mut inscribed = PolyCommand::new();
        let _ = inscribed.on_text_input("7");
        assert_eq!(PolyCCommand::new().sides, 7);
        assert_eq!(PolyECommand::new().sides, 7);

        let mut circumscribed = PolyCCommand::new();
        let _ = circumscribed.on_text_input("8");
        assert_eq!(PolyCommand::new().sides, 8);
        assert_eq!(PolyECommand::new().sides, 8);

        let mut edge = PolyECommand::new();
        let _ = edge.on_text_input("9");
        assert_eq!(PolyCommand::new().sides, 9);
        assert_eq!(PolyCCommand::new().sides, 9);

        let _ = edge.on_text_input("2");
        assert_eq!(PolyCommand::new().sides, 9);
    }

    fn committed_polyline(res: CmdResult) -> LwPolyline {
        match res {
            CmdResult::CommitAndExit(EntityType::LwPolyline(polyline)) => polyline,
            _ => panic!("expected a committed rectangle polyline"),
        }
    }

    /// Unit vectors of a rectangle rotated by `deg` in the world XY plane.
    fn rotated_axes(deg: f64) -> (DVec3, DVec3) {
        let (s, c) = deg.to_radians().sin_cos();
        (DVec3::new(c, s, 0.0), DVec3::new(-s, c, 0.0))
    }

    #[test]
    fn zero_height_rectangle_reports_error_and_stays_at_opposite_corner() {
        let mut cmd = RectCommand::new();
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        let res = cmd.on_point(DVec3::new(5.0, 0.0, 0.0));
        assert!(matches!(res, CmdResult::ReportError(_)));
        assert!(matches!(cmd.step, RectStep::Opposite));
    }

    #[test]
    fn rectangle_8_by_4_commits_exactly_at_zero_and_thirty_degrees() {
        for deg in [0.0, 30.0] {
            let mut cmd = RectCommand::new();
            cmd.rotation_deg = deg;
            let first = DVec3::new(2.0, 1.0, 0.0);
            cmd.on_point(first);
            let (ax, ay) = rotated_axes(deg);
            let corner = first + ax * 8.0 + ay * 4.0;
            // The preview shows the corner the commit will place.
            let shown = cmd.on_mouse_move(corner).expect("rectangle preview");
            assert!(
                shown.points.iter().any(|p| {
                    (DVec3::new(p[0] as f64, p[1] as f64, p[2] as f64) - corner).length() < 1e-4
                }),
                "preview lacks the 8x4 corner at {deg} degrees"
            );
            let polyline = committed_polyline(cmd.on_point(corner));
            let v = |i: usize| {
                let l = polyline.vertices[i].location;
                DVec3::new(l.x, l.y, 0.0)
            };
            assert!((v(0) - first).length() < 1e-9, "{deg}");
            assert!((v(1) - (first + ax * 8.0)).length() < 1e-9, "{deg}");
            assert!((v(2) - corner).length() < 1e-9, "{deg}");
            assert!((v(3) - (first + ay * 4.0)).length() < 1e-9, "{deg}");
        }
    }

    #[test]
    fn rotated_rectangle_keeps_width_and_height_boxes_in_its_frame() {
        use crate::command::{DynRole, DynSpec};
        let mut cmd = RectCommand::new();
        cmd.rotation_deg = 30.0;
        let first = DVec3::new(2.0, 1.0, 0.0);
        cmd.on_point(first);
        let spec: DynSpec = cmd
            .dyn_spec()
            .expect("a rotated rectangle keeps its Width/Height boxes");
        assert_eq!(spec.fields.len(), 2);
        assert!(matches!(spec.fields[0].role, DynRole::Width));
        assert!(matches!(spec.fields[1].role, DynRole::Height));
        let (ax, _) = rotated_axes(30.0);
        let frame_x = (spec.ref_point.expect("rotated frame reference") - first).normalize();
        assert!((frame_x - ax).length() < 1e-9, "{frame_x:?}");
    }

    /// Rectangle lengths take feet and inches. A value that cannot be used is
    /// refused with a message naming it, and the step it was typed at stays.
    #[test]
    fn rectangle_value_refusals_name_the_value_and_keep_the_step() {
        let mut cmd = RectCommand::new();
        assert!(matches!(cmd.on_text_input("C"), Some(CmdResult::NeedPoint)));
        for text in ["-1", "abc"] {
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(text) else {
                panic!("chamfer {text} must be refused with a message");
            };
            assert!(message.contains(text), "{text}: {message}");
            assert!(matches!(cmd.step, RectStep::ChamferFirst));
        }
        assert!(matches!(cmd.on_text_input("1'-0\""), Some(CmdResult::NeedPoint)));
        assert!((cmd.chamfer_first - 12.0).abs() < 1e-9, "{}", cmd.chamfer_first);
        assert!(matches!(cmd.step, RectStep::ChamferSecond));
    }

    /// An area is a plain positive number; zero and text are refused by name.
    #[test]
    fn rectangle_area_refusals_name_the_value() {
        let mut cmd = RectCommand::new();
        cmd.step = RectStep::Opposite;
        assert!(matches!(cmd.on_text_input("A"), Some(CmdResult::NeedPoint)));
        for text in ["0", "abc"] {
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(text) else {
                panic!("area {text} must be refused with a message");
            };
            assert!(message.contains(text), "{text}: {message}");
            assert!(matches!(cmd.step, RectStep::AreaValue));
        }
        assert!(matches!(cmd.on_text_input("16"), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.step, RectStep::AreaBasis(area) if (area - 16.0).abs() < 1e-12));
    }

    /// A refused side count names the value, changes no side count and keeps
    /// the sides prompt, in all three polygon methods.
    #[test]
    fn polygon_side_count_refusals_name_the_value_and_ask_again() {
        for typed in ["2", "1025", "3.5", "abc"] {
            let mut inscribed = PolyCommand::new();
            let mut circumscribed = PolyCCommand::new();
            let mut edge = PolyECommand::new();
            let before = (inscribed.sides, circumscribed.sides, edge.sides);
            for res in [
                inscribed.on_text_input(typed),
                circumscribed.on_text_input(typed),
                edge.on_text_input(typed),
            ] {
                match res {
                    Some(CmdResult::ReportError(message)) => {
                        assert!(message.contains(typed), "{typed}: {message}");
                    }
                    _ => panic!("{typed} must be refused with a message"),
                }
            }
            assert_eq!((inscribed.step, circumscribed.step, edge.step), (0, 0, 0));
            assert_eq!((inscribed.sides, circumscribed.sides, edge.sides), before);
        }
    }

    /// A vertex on the centre would commit a polygon of one point. Both radius
    /// methods refuse it with a message, draw no preview, and keep the vertex
    /// prompt, so a real vertex still commits.
    #[test]
    fn polygon_zero_radius_is_refused_and_the_vertex_is_asked_again() {
        let mut inscribed = PolyCommand::new();
        assert!(matches!(inscribed.on_text_input("6"), Some(CmdResult::NeedPoint)));
        inscribed.on_point(DVec3::ZERO);
        // The option prompt takes Enter (the remembered method), then the radius.
        assert!(matches!(inscribed.on_enter(), CmdResult::NeedPoint));
        let res = inscribed.on_point(DVec3::ZERO);
        assert!(
            matches!(res, CmdResult::ReportError(ref m) if m.contains("radius")),
            "inscribed zero radius must be refused with a message"
        );
        assert_eq!(inscribed.step, 3);
        assert!(inscribed.on_mouse_move(DVec3::ZERO).is_none());
        assert!(matches!(
            inscribed.on_point(DVec3::new(5.0, 0.0, 0.0)),
            CmdResult::CommitAndExit(_)
        ));

        let mut circumscribed = PolyCCommand::new();
        assert!(matches!(circumscribed.on_text_input("6"), Some(CmdResult::NeedPoint)));
        circumscribed.on_point(DVec3::ZERO);
        let res = circumscribed.on_point(DVec3::ZERO);
        assert!(
            matches!(res, CmdResult::ReportError(ref m) if m.contains("radius")),
            "circumscribed zero radius must be refused with a message"
        );
        assert_eq!(circumscribed.step, 2);
        assert!(circumscribed.on_mouse_move(DVec3::ZERO).is_none());
    }

    /// POLYGON Edge with coincident endpoints keeps the command at the second
    /// endpoint prompt; a distinct second endpoint still commits.
    #[test]
    fn polygon_edge_coincident_endpoints_keep_the_command_alive() {
        let mut cmd = PolyECommand::new();
        assert!(matches!(cmd.on_text_input("6"), Some(CmdResult::NeedPoint)));
        cmd.on_point(DVec3::new(1.0, 1.0, 0.0));
        let res = cmd.on_point(DVec3::new(1.0, 1.0, 0.0));
        assert!(matches!(res, CmdResult::ReportError(_)));
        assert_eq!(cmd.step, 2);
        let res = cmd.on_point(DVec3::new(5.0, 1.0, 0.0));
        assert!(matches!(res, CmdResult::CommitAndExit(_)));
    }

    /// Vertex (x, y) pairs of a committed polygon.
    fn polygon_xy(res: CmdResult) -> Vec<(f64, f64)> {
        committed_polyline(res)
            .vertices
            .iter()
            .map(|v| (v.location.x, v.location.y))
            .collect()
    }

    /// Every expected vertex is one of the actual ones, and there are no others.
    fn assert_same_vertices(actual: &[(f64, f64)], expected: &[(f64, f64)], label: &str) {
        assert_eq!(actual.len(), expected.len(), "{label}: {actual:?}");
        for (ex, ey) in expected {
            assert!(
                actual
                    .iter()
                    .any(|(x, y)| (x - ex).abs() < 1e-4 && (y - ey).abs() < 1e-4),
                "{label}: no vertex at ({ex}, {ey}) in {actual:?}"
            );
        }
    }

    /// A typed POLYGON radius draws the polygon AutoCAD draws: the vertex
    /// circle for Inscribed, the apothem circle for Circumscribed, and always a
    /// horizontal bottom edge. The expected vertices are AutoCAD 2027's LIST
    /// output for `POLYGON`, centre 0,0, radius 50.
    #[test]
    fn typed_polygon_radius_matches_autocad_orientation() {
        let typed = |sides: &str, method: &str| {
            let mut cmd = PolyCommand::new();
            assert!(matches!(
                cmd.on_text_input(sides),
                Some(CmdResult::NeedPoint)
            ));
            cmd.on_point(DVec3::ZERO);
            assert!(matches!(
                cmd.on_text_input(method),
                Some(CmdResult::NeedPoint)
            ));
            polygon_xy(cmd.on_text_input("50").expect("radius answered"))
        };
        assert_same_vertices(
            &typed("6", "I"),
            &[
                (-25.0, 43.3013),
                (-50.0, 0.0),
                (-25.0, -43.3013),
                (25.0, -43.3013),
                (50.0, 0.0),
                (25.0, 43.3013),
            ],
            "POLYGON 6 I 50",
        );
        assert_same_vertices(
            &typed("4", "I"),
            &[
                (-35.3553, 35.3553),
                (-35.3553, -35.3553),
                (35.3553, -35.3553),
                (35.3553, 35.3553),
            ],
            "POLYGON 4 I 50",
        );
        assert_same_vertices(
            &typed("5", "I"),
            &[
                (0.0, 50.0),
                (-47.5528, 15.4508),
                (-29.3893, -40.4508),
                (29.3893, -40.4508),
                (47.5528, 15.4508),
            ],
            "POLYGON 5 I 50",
        );
        assert_same_vertices(
            &typed("6", "C"),
            &[
                (-28.8675, 50.0),
                (-57.7350, 0.0),
                (-28.8675, -50.0),
                (28.8675, -50.0),
                (57.7350, 0.0),
                (28.8675, 50.0),
            ],
            "POLYGON 6 C 50",
        );
    }

    /// The option prompt offers the Inscribed and Circumscribed chips, shows the
    /// remembered method as its default, and Enter keeps that method.
    #[test]
    fn polygon_option_prompt_remembers_the_last_method() {
        let mut first = PolyCommand::new();
        assert!(first.on_text_input("6").is_some());
        first.on_point(DVec3::ZERO);
        let keywords: Vec<String> = first.options().into_iter().map(|o| o.keyword).collect();
        assert_eq!(keywords, ["I", "CIRCUMSCRIBED"]);
        assert!(first.prompt().contains("<I>"), "{}", first.prompt());
        assert!(matches!(
            first.on_text_input("C"),
            Some(CmdResult::NeedPoint)
        ));

        let mut second = PolyCommand::new();
        assert!(second.on_text_input("6").is_some());
        second.on_point(DVec3::ZERO);
        assert!(second.prompt().contains("<C>"), "{}", second.prompt());
        assert!(matches!(second.on_enter(), CmdResult::NeedPoint));
        let vertices = polygon_xy(second.on_text_input("50").expect("typed radius answered"));
        // Circumscribed: the vertices sit at 50 / cos(30°) from the centre.
        let vertex_r = 50.0 / (PI / 6.0).cos();
        for (x, y) in vertices {
            assert!(((x * x + y * y).sqrt() - vertex_r).abs() < 1e-9);
        }
    }

    /// POLYGON Edge takes the two endpoints of one side and no centre.
    #[test]
    fn polygon_edge_option_takes_two_endpoints() {
        let mut cmd = PolyCommand::new();
        assert!(cmd.on_text_input("6").is_some());
        assert!(matches!(
            cmd.on_text_input("EDGE"),
            Some(CmdResult::NeedPoint)
        ));
        assert!(
            cmd.prompt().contains("first endpoint of edge"),
            "{}",
            cmd.prompt()
        );
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        assert!(
            cmd.prompt().contains("second endpoint of edge"),
            "{}",
            cmd.prompt()
        );
        let vertices = polygon_xy(cmd.on_point(DVec3::new(10.0, 0.0, 0.0)));
        assert_eq!(vertices.len(), 6);
        // The first side is the picked edge: one of its vertices is each endpoint.
        assert!(vertices
            .iter()
            .any(|(x, y)| x.abs() < 1e-6 && y.abs() < 1e-6));
        assert!(vertices
            .iter()
            .any(|(x, y)| (x - 10.0).abs() < 1e-6 && y.abs() < 1e-6));
    }

    /// A typed radius that cannot draw a polygon is refused by name and the
    /// radius is asked again; the preview of a typed radius is the committed polygon.
    #[test]
    fn polygon_typed_radius_preview_is_the_committed_polygon() {
        let mut cmd = PolyCommand::new();
        assert!(cmd.on_text_input("6").is_some());
        cmd.on_point(DVec3::ZERO);
        assert!(cmd.on_text_input("I").is_some());
        let preview = cmd.on_text_preview("50").expect("typed radius previews");
        let shown: Vec<(f64, f64)> = preview[0]
            .points
            .iter()
            .map(|p| (p[0] as f64, p[1] as f64))
            .collect();
        let committed = polygon_xy(cmd.on_text_input("50").expect("typed radius answered"));
        for (x, y) in &committed {
            assert!(
                shown
                    .iter()
                    .any(|(sx, sy)| (sx - x).abs() < 1e-3 && (sy - y).abs() < 1e-3),
                "preview lacks the committed vertex ({x}, {y})"
            );
        }

        let mut cmd = PolyCommand::new();
        assert!(cmd.on_text_input("6").is_some());
        cmd.on_point(DVec3::ZERO);
        assert!(cmd.on_text_input("I").is_some());
        let res = cmd.on_text_input("0").expect("zero radius answered");
        assert!(
            matches!(res, CmdResult::ReportError(ref m) if m.contains("Radius must be greater than zero")),
            "zero typed radius must be refused by name"
        );
        assert_eq!(cmd.step, 3);
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["POLY_C"] });  // PolyCCommand
inventory::submit!(crate::command::CommandRegistration { names: &["POLY", "POLYGON"] });  // PolyCommand
inventory::submit!(crate::command::CommandRegistration { names: &["POLY_E"] });  // PolyECommand
inventory::submit!(crate::command::CommandRegistration { names: &["RECT_CEN"] });  // RectCenCommand
inventory::submit!(crate::command::CommandRegistration { names: &["RECT", "RECTANG"] });  // RectCommand
inventory::submit!(crate::command::CommandRegistration { names: &["RECT_ROT"] });  // RectRotCommand
