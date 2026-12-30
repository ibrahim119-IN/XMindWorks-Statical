// Ray / XLine draw commands.
//
//  RAY   — semi-infinite line: click base point, then click direction point.
//          Produces a Ray entity; repeats until Enter/Esc.
//  XLINE — infinite construction line: same two-click pattern, yields XLine.

use crate::t;
use codec::entities::{Ray as RayEnt, XLine as XLineEnt};
use codec::types::Vector3;
use codec::EntityType;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::scene::model::wire_model::WireModel;
use glam::DVec3;

const DISPLAY_EXTENT: f64 = 1_000_000.0;

// ── RAY ───────────────────────────────────────────────────────────────────

pub struct RayCommand {
    base: Option<DVec3>,
}

impl RayCommand {
    pub fn new() -> Self {
        Self { base: None }
    }
}

impl CadCommand for RayCommand {
    fn name(&self) -> &'static str {
        "RAY"
    }

    fn prompt(&self) -> String {
        if self.base.is_none() {
            crate::t!("RAY  Specify start point:").into_owned()
        } else {
            crate::t!("RAY  Specify through point:").into_owned()
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.base.is_some() {
            vec![CmdOption::enter(t!("Done").as_ref())]
        } else {
            vec![]
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if !pt.is_finite() {
            return CmdResult::NeedPoint;
        }
        if let Some(base) = self.base {
            let dir = pt - base;
            let len = dir.length();
            if len < 1e-6 {
                return CmdResult::NeedPoint;
            }
            let dir_n = dir / len;
            let ray = RayEnt::new(
                Vector3::new(base.x, base.y, base.z),
                Vector3::new(dir_n.x, dir_n.y, dir_n.z),
            );
            // Repeated through points share the original start point.
            CmdResult::CommitEntity(EntityType::Ray(ray))
        } else {
            self.base = Some(pt);
            CmdResult::NeedPoint
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let base = self.base?;
        let dir = (pt - base).normalize_or_zero();
        let far = base + dir * DISPLAY_EXTENT;
        Some(WireModel::solid_f64(
            "ray_preview".into(),
            vec![base.to_array(), far.to_array()],
            WireModel::PREVIEW,
            false,
        ))
    }
}

// ── XLINE ─────────────────────────────────────────────────────────────────

pub struct XLineCommand {
    base: Option<DVec3>,
    mode: XLineMode,
    plane: WorkingPlane,
    reference: Option<(DVec3, DVec3)>,
    picked: Option<EntityType>,
    offset: Option<f64>,
    value_origin: Option<DVec3>,
}

#[derive(Clone, Copy)]
enum XLineMode {
    Points,
    Direction(DVec3),
    Angle,
    AngleReference,
    Bisect,
    OffsetDistance,
    OffsetPick,
    OffsetSide,
}

impl XLineCommand {
    pub fn new() -> Self {
        Self {
            base: None,
            mode: XLineMode::Points,
            plane: WorkingPlane::default(),
            reference: None,
            picked: None,
            offset: None,
            value_origin: None,
        }
    }

    fn geometry(&self, pt: DVec3) -> Option<(DVec3, DVec3)> {
        if !pt.is_finite() { return None; }
        let (base, direction) = match self.mode {
            XLineMode::Points => (self.base?, pt - self.base?),
            XLineMode::Direction(dir) => (pt, dir),
            XLineMode::Bisect => {
                let base = self.base?;
                let first = self.reference?.1;
                let last = (pt - base).try_normalize()?;
                let direction = kernel::space::curve::angle_bisector(
                    first.to_array(), last.to_array(), self.plane.z.to_array())?;
                (base, DVec3::from_array(direction))
            }
            XLineMode::OffsetSide => {
                let (base, dir) = self.reference?;
                if let Some(distance) = self.offset {
                    let normal = self.plane.z.cross(dir).try_normalize()?;
                    let side = (pt - base).dot(normal);
                    if side.abs() < 1e-10 { return None; }
                    (base + normal * distance * side.signum(), dir)
                } else {
                    (pt, dir)
                }
            }
            _ => return None,
        };
        Some((base, direction.try_normalize()?))
    }
}

impl CadCommand for XLineCommand {
    fn name(&self) -> &'static str {
        "XLINE"
    }

    fn prompt(&self) -> String {
        if self.value_origin.is_some() { return "XLINE  Specify second point:".into(); }
        match self.mode {
            XLineMode::Points if self.base.is_none() => "XLINE  Specify a point or [Hor/Ver/Ang/Bisect/Offset]:",
            XLineMode::Angle => "XLINE  Enter angle of xline <0> or [Reference]:",
            XLineMode::AngleReference | XLineMode::OffsetPick => "XLINE  Select a line object:",
            XLineMode::Bisect if self.base.is_none() => "XLINE  Specify angle vertex point:",
            XLineMode::Bisect if self.reference.is_none() => "XLINE  Specify angle start point:",
            XLineMode::Bisect => "XLINE  Specify angle end point:",
            XLineMode::OffsetDistance => "XLINE  Specify offset distance or [Through] <Through>:",
            XLineMode::OffsetSide if self.offset.is_some() => "XLINE  Specify side to offset:",
            _ => "XLINE  Specify through point:",
        }.into()
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        if self.value_origin.is_some() { return vec![]; }
        match self.mode {
            XLineMode::Points if self.base.is_none() => vec![
                CmdOption::new("Hor", "H"), CmdOption::new("Ver", "V"),
                CmdOption::new("Ang", "A"), CmdOption::new("Bisect", "B"),
                CmdOption::new("Offset", "O"),
            ],
            XLineMode::Angle => vec![CmdOption::new("Reference", "R")],
            XLineMode::OffsetDistance => vec![CmdOption::new("Through", "T")],
            _ => vec![CmdOption::enter(t!("Done").as_ref())],
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if !pt.is_finite() { return CmdResult::NeedPoint; }
        if matches!(self.mode, XLineMode::Angle | XLineMode::OffsetDistance) {
            if self.value_origin.is_none() { self.value_origin = Some(pt); }
            else if let Some(value) = self.dyn_live_value(pt) {
                return self.on_text_input(&value.to_string()).unwrap_or(CmdResult::NeedPoint);
            }
            return CmdResult::NeedPoint;
        }
        if let Some((base, dir)) = self.geometry(pt) {
            let entity = XLineEnt::new(
                Vector3::new(base.x, base.y, base.z),
                Vector3::new(dir.x, dir.y, dir.z),
            );
            if matches!(self.mode, XLineMode::OffsetSide) {
                self.mode = XLineMode::OffsetPick;
                self.reference = None;
            }
            return CmdResult::CommitEntity(EntityType::XLine(entity));
        }
        match self.mode {
            XLineMode::Points | XLineMode::Bisect if self.base.is_none() => self.base = Some(pt),
            XLineMode::Bisect if self.reference.is_none() => {
                if let Some(dir) = (pt - self.base.unwrap()).try_normalize() {
                    self.reference = Some((self.base.unwrap(), dir));
                }
            }
            _ => {}
        }
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.value_origin.is_some() { return CmdResult::NeedPoint; }
        match self.mode {
            XLineMode::Angle => self.on_text_input("0").unwrap_or(CmdResult::NeedPoint),
            XLineMode::OffsetDistance => {
                self.mode = XLineMode::OffsetPick;
                CmdResult::NeedPoint
            }
            _ => CmdResult::Cancel,
        }
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) { self.plane = plane; }
    fn wants_text_input(&self) -> bool { true }
    fn point_step_accepts_keywords(&self) -> bool { true }
    fn dyn_field(&self) -> crate::command::DynField {
        match self.mode {
            XLineMode::Angle => crate::command::DynField::Angle,
            XLineMode::OffsetDistance => crate::command::DynField::Distance,
            _ => crate::command::DynField::Point,
        }
    }
    fn dyn_commit_as_text(&self) -> bool {
        matches!(self.mode, XLineMode::Angle | XLineMode::OffsetDistance)
    }
    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        let origin = self.value_origin?;
        if !cursor.is_finite() { return None; }
        match self.mode {
            XLineMode::Angle => {
                let delta = self.plane.vector_to_local(cursor - origin);
                (delta.x.hypot(delta.y) > 1e-10).then(|| {
                    let world = delta.y.atan2(delta.x);
                    match self.reference {
                        Some(_) => world.to_degrees(),
                        // Shown the way a typed direction is read: ANGBASE and ANGDIR.
                        None => {
                            let ctx = crate::entities::common::unit_context();
                            let relative = world - ctx.angbase;
                            (if ctx.angdir_cw { -relative } else { relative }).to_degrees()
                        }
                    }
                })
            }
            XLineMode::OffsetDistance => {
                let distance = kernel::space::Vec3::from(cursor.to_array()).distance(origin.to_array().into());
                (distance.is_finite() && distance > 0.0).then_some(distance)
            }
            _ => None,
        }
    }
    fn needs_entity_pick(&self) -> bool {
        matches!(self.mode, XLineMode::AngleReference | XLineMode::OffsetPick)
    }
    fn inject_before_entity_pick(&self) -> bool { true }
    fn inject_picked_entity(&mut self, entity: EntityType) { self.picked = Some(entity); }
    fn on_entity_pick(&mut self, _handle: codec::Handle, _pt: DVec3) -> CmdResult {
        let xyz = |v: Vector3| DVec3::new(v.x, v.y, v.z);
        let reference = match self.picked.take() {
            Some(EntityType::Line(line)) => Some((xyz(line.start), xyz(line.end) - xyz(line.start))),
            Some(EntityType::Ray(line)) => Some((xyz(line.base_point), xyz(line.direction))),
            Some(EntityType::XLine(line)) => Some((xyz(line.base_point), xyz(line.direction))),
            _ => None,
        };
        if let Some((base, dir)) = reference {
            if let Some(dir) = dir.try_normalize() {
                self.reference = Some((base, dir));
                self.mode = if matches!(self.mode, XLineMode::AngleReference) {
                    XLineMode::Angle
                } else { XLineMode::OffsetSide };
            }
        }
        CmdResult::NeedPoint
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let key = text.trim().to_ascii_uppercase();
        match self.mode {
            XLineMode::Points if self.base.is_none() => {
                self.mode = match key.as_str() {
                    "H" | "HOR" => XLineMode::Direction(self.plane.x),
                    "V" | "VER" => XLineMode::Direction(self.plane.y),
                    "A" | "ANG" => XLineMode::Angle,
                    "B" | "BISECT" => XLineMode::Bisect,
                    "O" | "OFFSET" => XLineMode::OffsetDistance,
                    _ => return None,
                };
            }
            XLineMode::Angle => {
                if key == "R" || key == "REFERENCE" {
                    if self.value_origin.is_some() { return None; }
                    self.mode = XLineMode::AngleReference;
                } else {
                    // A typed direction is read with ANGBASE and ANGDIR, as a
                    // picked one is. Relative to a reference line, the angle runs
                    // the way ANGDIR says.
                    let (axis, angle) = match self.reference {
                        Some((_, dir)) => {
                            let typed = crate::entities::common::parse_typed_angle(&key)?;
                            let ctx = crate::entities::common::unit_context();
                            (dir, if ctx.angdir_cw { -typed } else { typed })
                        }
                        None => (
                            self.plane.x,
                            crate::entities::common::parse_typed_direction(&key)?,
                        ),
                    };
                    if !angle.is_finite() {
                        return None;
                    }
                    let (sin, cos) = angle.sin_cos();
                    self.mode = XLineMode::Direction(axis * cos + self.plane.z.cross(axis) * sin);
                }
            }
            XLineMode::OffsetDistance => {
                self.offset = if key == "T" || key == "THROUGH" {
                    if self.value_origin.is_some() { return None; }
                    None
                } else {
                    let raw = text.trim();
                    match crate::entities::common::parse_typed_length(raw) {
                        Some(distance) if distance > 0.0 => Some(distance),
                        _ => return Some(CmdResult::ReportError(
                            crate::tf!("XLINE: offset distance must be a length greater than zero (got \"{raw}\").", raw = raw).into_owned(),
                        )),
                    }
                };
                self.mode = XLineMode::OffsetPick;
            }
            _ => return None,
        }
        self.value_origin = None;
        Some(CmdResult::NeedPoint)
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let (base, dir) = self.geometry(pt)?;
        let far_pos = base + dir * DISPLAY_EXTENT;
        let far_neg = base - dir * DISPLAY_EXTENT;
        Some(WireModel::solid_f64(
            "xline_preview".into(),
            vec![far_neg.to_array(), far_pos.to_array()],
            WireModel::PREVIEW,
            false,
        ))
    }
}

#[cfg(test)]
mod offset_input_tests {
    use super::*;

    /// The offset distance is a length: feet and inches are read, and text or
    /// a non-positive distance is refused with a message at the same prompt.
    #[test]
    fn typed_offset_distance_is_a_length_and_refusals_keep_the_prompt() {
        let mut cmd = XLineCommand::new();
        assert!(matches!(cmd.on_text_input("O"), Some(CmdResult::NeedPoint)));
        for text in ["abc", "0", "-2"] {
            let Some(CmdResult::ReportError(message)) = cmd.on_text_input(text) else {
                panic!("{text} must be refused with a message");
            };
            assert!(message.contains(text), "{text}: {message}");
            assert!(matches!(cmd.mode, XLineMode::OffsetDistance));
        }
        assert!(matches!(cmd.on_text_input("1'-0\""), Some(CmdResult::NeedPoint)));
        assert!(matches!(cmd.mode, XLineMode::OffsetPick));
        assert_eq!(cmd.offset, Some(12.0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_ray_preview_matches_committed_base_and_direction() {
        // .6875 = 11/16 and .125 = 1/8 are near the specified survey point.
        // Scale a (3,4,0) chord by 33/32: (3.09375,4.125,0), length
        // 165/32, unit direction (3/5,4/5,0). Its fractional Y step exposes
        // a direction computed after rounding the world points to f32.
        let base = DVec3::new(512345.6875, 3456789.125, 0.0);
        let through = base + DVec3::new(3.09375, 4.125, 0.0);
        let expected_dir = DVec3::new(3.0 / 5.0, 4.0 / 5.0, 0.0);
        let mut command = RayCommand::new();
        assert!(matches!(command.on_point(base), CmdResult::NeedPoint));
        let preview = command.on_mouse_move(through).expect("ray preview");
        let CmdResult::CommitEntity(EntityType::Ray(ray)) = command.on_point(through) else {
            panic!("ray must commit");
        };
        let source = [base, base + expected_dir * f64::from(DISPLAY_EXTENT)];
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
            assert!(point.abs_diff_eq(expected, 1e-6));
        }
        assert!(shown[0].abs_diff_eq(
            DVec3::new(ray.base_point.x, ray.base_point.y, ray.base_point.z),
            1e-9
        ));
        let committed_dir = DVec3::new(ray.direction.x, ray.direction.y, ray.direction.z);
        assert!(committed_dir.abs_diff_eq(expected_dir, 1e-12));
        assert!((shown[1] - shown[0])
            .normalize()
            .abs_diff_eq(committed_dir, 1e-12));
    }

    #[test]
    fn survey_xline_preview_matches_committed_base_and_direction() {
        // The same (3,4,0)*33/32 chord as the ray; opposite displayed ends have
        // midpoint base and separation 2 * DISPLAY_EXTENT along (3/5,4/5,0).
        let base = DVec3::new(512345.6875, 3456789.125, 0.0);
        let through = base + DVec3::new(3.09375, 4.125, 0.0);
        let expected_dir = DVec3::new(3.0 / 5.0, 4.0 / 5.0, 0.0);
        let mut command = XLineCommand::new();
        assert!(matches!(command.on_point(base), CmdResult::NeedPoint));
        let preview = command.on_mouse_move(through).expect("xline preview");
        let CmdResult::CommitEntity(EntityType::XLine(xline)) = command.on_point(through) else {
            panic!("xline must commit");
        };
        let offset = expected_dir * f64::from(DISPLAY_EXTENT);
        let source = [base - offset, base + offset];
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
            assert!(point.abs_diff_eq(expected, 1e-6));
        }
        assert!(((shown[0] + shown[1]) * 0.5).abs_diff_eq(
            DVec3::new(xline.base_point.x, xline.base_point.y, xline.base_point.z),
            1e-9
        ));
        let committed_dir = DVec3::new(xline.direction.x, xline.direction.y, xline.direction.z);
        assert!(committed_dir.abs_diff_eq(expected_dir, 1e-12));
        assert!((shown[1] - shown[0])
            .normalize()
            .abs_diff_eq(committed_dir, 1e-12));
    }

    fn direction(entity: EntityType) -> DVec3 {
        let EntityType::XLine(entity) = entity else {
            panic!("expected a construction line");
        };
        DVec3::new(entity.direction.x, entity.direction.y, entity.direction.z)
    }

    #[test]
    fn repeated_rays_and_xlines_keep_their_first_point() {
        let base = DVec3::new(2.0, 3.0, 4.0);
        let mut ray = RayCommand::new();
        let mut xline = XLineCommand::new();
        assert!(matches!(ray.on_point(base), CmdResult::NeedPoint));
        assert!(matches!(xline.on_point(base), CmdResult::NeedPoint));

        for through in [DVec3::new(3.0, 3.0, 4.0), DVec3::new(2.0, 5.0, 4.0)] {
            let CmdResult::CommitEntity(EntityType::Ray(entity)) = ray.on_point(through) else {
                panic!("ray was not committed");
            };
            assert_eq!(entity.base_point, Vector3::new(base.x, base.y, base.z));

            let CmdResult::CommitEntity(EntityType::XLine(entity)) = xline.on_point(through) else {
                panic!("construction line was not committed");
            };
            assert_eq!(entity.base_point, Vector3::new(base.x, base.y, base.z));
        }
    }

    #[test]
    fn ray_rejects_nonfinite_points_without_losing_its_base() {
        let mut ray = RayCommand::new();
        assert!(matches!(ray.on_point(DVec3::splat(f64::NAN)), CmdResult::NeedPoint));
        let base = DVec3::new(1.0, 2.0, 3.0);
        assert!(matches!(ray.on_point(base), CmdResult::NeedPoint));
        assert!(matches!(ray.on_point(DVec3::splat(f64::INFINITY)), CmdResult::NeedPoint));

        let CmdResult::CommitEntity(EntityType::Ray(entity)) = ray.on_point(base + DVec3::X)
        else {
            panic!("valid direction must commit a ray");
        };
        assert_eq!(entity.base_point, Vector3::new(base.x, base.y, base.z));
        assert_eq!(entity.direction, Vector3::new(1.0, 0.0, 0.0));
    }

    #[test]
    fn xline_horizontal_and_two_point_angle_use_the_working_plane() {
        let plane = WorkingPlane::new(DVec3::ZERO, DVec3::Y, DVec3::Z);
        let mut horizontal = XLineCommand::new();
        horizontal.set_working_plane(plane);
        assert!(matches!(horizontal.on_text_input("H"), Some(CmdResult::NeedPoint)));
        let CmdResult::CommitEntity(entity) = horizontal.on_point(DVec3::new(3.0, 4.0, 5.0))
        else {
            panic!("horizontal mode must commit immediately");
        };
        assert!(direction(entity).abs_diff_eq(plane.x, 1.0e-12));

        let mut angle = XLineCommand::new();
        angle.set_working_plane(plane);
        assert!(matches!(angle.on_text_input("A"), Some(CmdResult::NeedPoint)));
        assert!(matches!(angle.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(angle.on_point(plane.y * 2.0), CmdResult::NeedPoint));
        let CmdResult::CommitEntity(entity) = angle.on_point(DVec3::new(7.0, 8.0, 9.0))
        else {
            panic!("acquired angle must accept a through point");
        };
        assert!(direction(entity).abs_diff_eq(plane.y, 1.0e-12));
    }

    /// D1-015: a typed XLINE angle is a drawing direction, read with ANGDIR and
    /// ANGBASE as a picked direction is. With ANGDIR clockwise a typed 30 is the
    /// direction at -30 degrees.
    #[test]
    fn xline_typed_angle_follows_angdir() {
        use crate::entities::common::{set_unit_context, unit_context, UnitContext};
        let original = unit_context();
        set_unit_context(UnitContext { angdir_cw: true, ..original });
        let mut command = XLineCommand::new();
        let entered = command.on_text_input("A");
        let typed = command.on_text_input("30");
        let committed = command.on_point(DVec3::ZERO);
        set_unit_context(original);
        assert!(matches!(entered, Some(CmdResult::NeedPoint)));
        assert!(matches!(typed, Some(CmdResult::NeedPoint)));
        let CmdResult::CommitEntity(entity) = committed else {
            panic!("the typed direction and a base point must commit the line");
        };
        let expected = DVec3::new((-30f64).to_radians().cos(), (-30f64).to_radians().sin(), 0.0);
        assert!(direction(entity).abs_diff_eq(expected, 1.0e-12));
    }

    #[test]
    fn xline_bisector_reuses_its_vertex_and_first_ray() {
        let mut command = XLineCommand::new();
        assert!(matches!(command.on_text_input("B"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::X), CmdResult::NeedPoint));

        for end in [DVec3::Y, -DVec3::Y] {
            let CmdResult::CommitEntity(entity) = command.on_point(end) else {
                panic!("valid bisector must commit");
            };
            let expected = (DVec3::X + end).normalize();
            assert!(direction(entity).abs_diff_eq(expected, 1.0e-12));
        }
    }

    #[test]
    fn opposite_xline_rays_use_the_working_plane_orientation() {
        for (plane, expected) in [
            (WorkingPlane::default(), DVec3::Y),
            (WorkingPlane::new(DVec3::ZERO, DVec3::X, -DVec3::Y), -DVec3::Y),
        ] {
            let mut command = XLineCommand::new();
            command.set_working_plane(plane);
            command.on_text_input("BISECT");
            command.on_point(DVec3::ZERO);
            command.on_point(DVec3::X);
            let CmdResult::CommitEntity(entity) = command.on_point(-DVec3::X) else {
                panic!("opposite rays must have an oriented bisector");
            };
            assert!(direction(entity).abs_diff_eq(expected, 1.0e-12));
        }
    }

    #[test]
    fn xline_offset_distance_returns_to_source_selection() {
        let mut command = XLineCommand::new();
        assert!(matches!(command.on_text_input("O"), Some(CmdResult::NeedPoint)));
        assert!(matches!(command.on_point(DVec3::ZERO), CmdResult::NeedPoint));
        assert!(matches!(command.on_point(DVec3::Y * 2.0), CmdResult::NeedPoint));
        assert!(command.needs_entity_pick());

        let line = codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        );
        command.inject_picked_entity(EntityType::Line(line));
        assert!(matches!(
            command.on_entity_pick(codec::Handle::new(1), DVec3::ZERO),
            CmdResult::NeedPoint
        ));
        let CmdResult::CommitEntity(EntityType::XLine(entity)) =
            command.on_point(DVec3::Y)
        else {
            panic!("offset side must commit a construction line");
        };
        assert_eq!(entity.base_point, Vector3::new(0.0, 2.0, 0.0));
        assert_eq!(entity.direction, Vector3::new(1.0, 0.0, 0.0));
        assert!(command.needs_entity_pick());
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["RAY"] }); // RayCommand
inventory::submit!(crate::command::CommandRegistration {
    names: &["CONSTRUCTIONLINE", "XLINE"]
}); // XLineCommand
