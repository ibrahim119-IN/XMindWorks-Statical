// DIST command — measure distance and angle between two picked points.

use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult, WorkingPlane};
use crate::entities::common::{format_angle, format_direction, format_length};
use crate::modules::IconKind;
use crate::scene::model::wire_model::WireModel;
pub struct DistCommand {
    // Keep the picked point in full f64 precision. Downcasting to f32 here
    // loses ~0.03–0.06 units at survey-scale coordinates (e.g. eastings near
    // 5e5), which made snapped-endpoint measurements read off by that much.
    first: Option<DVec3>,
    plane: WorkingPlane,
}
pub const ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/measure.svg"));

/// The distance readout between two world points, measured in the working
/// plane. MEASUREGEOM Distance prints the same lines.
pub(crate) fn distance_readout(plane: WorkingPlane, p1: DVec3, p2: DVec3) -> String {
    let delta = plane.vector_to_local(p2 - p1);
    let dist = delta.length();
    crate::modules::draw::defaults::set_distance(dist);
    let dx = delta.x;
    let dy = delta.y;
    let dz = delta.z;

    // Angle in XY plane: a direction from the working plane's X axis,
    // written with ANGBASE and ANGDIR as the drawing counts directions.
    let angle_xy = dy.atan2(dx);
    // Angle from XY plane toward Z (elevation angle): an angle, not a direction.
    let dist_xy = dx.hypot(dy);
    let angle_z = dz.atan2(dist_xy);

    t!(
        "Distance = %{dist},  Angle in XY Plane = %{angle_xy},  Angle from XY Plane = %{angle_z}\n  Delta X = %{dx},  Delta Y = %{dy},  Delta Z = %{dz}",
        dist = format_length(dist),
        angle_xy = format_direction(angle_xy),
        angle_z = format_angle(angle_z),
        dx = format_length(dx),
        dy = format_length(dy),
        dz = format_length(dz),
    )
    .into_owned()
}

impl DistCommand {
    pub fn new() -> Self {
        Self {
            first: None,
            plane: WorkingPlane::default(),
        }
    }
}

impl CadCommand for DistCommand {
    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn name(&self) -> &'static str {
        "DIST"
    }

    fn prompt(&self) -> String {
        if self.first.is_none() {
            t!("DIST  Specify first point:").into_owned()
        } else {
            t!("DIST  Specify second point:").into_owned()
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if let Some(p1) = self.first {
            CmdResult::Measurement(distance_readout(self.plane, p1, pt))
        } else {
            self.first = Some(pt);
            CmdResult::NeedPoint
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let p1 = self.first?;
        Some(WireModel::solid_f64(
            "dist_preview".into(),
            vec![p1.to_array(), pt.to_array()],
            WireModel::PREVIEW,
            false,
        ))
    }
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["DIST"] });  // DistCommand

#[cfg(test)]
mod tests {
    use super::*;
    use crate::command::CmdResult;
    use crate::entities::common::{set_unit_context, UnitContext};

    #[test]
    fn survey_preview_keeps_the_measured_points() {
        let start = DVec3::new(512345.678, 3456789.123, 0.0);
        let end = start + DVec3::new(3.0, 4.0, 0.0);
        let mut command = DistCommand::new();
        assert!(matches!(command.on_point(start), CmdResult::NeedPoint));
        let preview = command.on_mouse_move(end).expect("distance preview");
        assert_eq!(preview.points.len(), 2);
        assert_eq!(preview.points_low.len(), 2);
        for ((high, low), expected) in preview
            .points
            .iter()
            .zip(&preview.points_low)
            .zip([start, end])
        {
            let shown =
                DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from));
            assert!(shown.abs_diff_eq(expected, 1e-6));
        }
        assert!(matches!(command.on_point(end), CmdResult::Measurement(_)));
    }

    #[test]
    fn dist_respects_precision_zero() {
        let mut cmd = DistCommand::new();
        set_unit_context(UnitContext {
            lunits: 2,
            luprec: 0,
            aunits: 0,
            auprec: 0,
            angbase: 0.0,
            angdir_cw: false,
        });

        assert!(matches!(cmd.on_point(DVec3::new(0.0, 0.0, 0.0)), CmdResult::NeedPoint));
        let res = cmd.on_point(DVec3::new(10.0, 0.0, 0.0));
        match res {
            CmdResult::Measurement(msg) => {
                assert!(msg.contains("Distance = 10"), "Expected 'Distance = 10' in '{msg}'");
                assert!(msg.contains("Delta X = 10"), "Expected 'Delta X = 10' in '{msg}'");
                assert!(msg.contains("Delta Y = 0"), "Expected 'Delta Y = 0' in '{msg}'");
                assert!(msg.contains("Delta Z = 0"), "Expected 'Delta Z = 0' in '{msg}'");
                assert!(msg.contains("Angle in XY Plane = 0,"), "Expected 'Angle in XY Plane = 0' in '{msg}'");
            }
            _ => panic!("Expected CmdResult::Measurement"),
        }
    }

    #[test]
    fn dist_respects_precision_four() {
        let mut cmd = DistCommand::new();
        set_unit_context(UnitContext {
            lunits: 2,
            luprec: 4,
            aunits: 0,
            auprec: 2,
            angbase: 0.0,
            angdir_cw: false,
        });

        assert!(matches!(cmd.on_point(DVec3::new(0.0, 0.0, 0.0)), CmdResult::NeedPoint));
        let res = cmd.on_point(DVec3::new(10.0, 5.0, 0.0));
        match res {
            CmdResult::Measurement(msg) => {
                assert!(msg.contains("Distance = 11.1803"), "Expected 'Distance = 11.1803' in '{msg}'");
                assert!(msg.contains("Delta X = 10.0000"), "Expected 'Delta X = 10.0000' in '{msg}'");
                assert!(msg.contains("Delta Y = 5.0000"), "Expected 'Delta Y = 5.0000' in '{msg}'");
                assert!(msg.contains("Angle in XY Plane = 26.57,"), "Expected 'Angle in XY Plane = 26.57' in '{msg}'");
            }
            _ => panic!("Expected CmdResult::Measurement"),
        }
    }

    #[test]
    fn dist_respects_architectural_units() {
        let mut cmd = DistCommand::new();
        set_unit_context(UnitContext {
            lunits: 4, // Architectural
            luprec: 4,
            aunits: 0,
            auprec: 0,
            angbase: 0.0,
            angdir_cw: false,
        });

        assert!(matches!(cmd.on_point(DVec3::new(0.0, 0.0, 0.0)), CmdResult::NeedPoint));
        let res = cmd.on_point(DVec3::new(18.0, 0.0, 0.0));
        match res {
            CmdResult::Measurement(msg) => {
                // 18 inches = 1'-6"
                assert!(msg.contains("1'-6\""), "Expected 1'-6\" in '{msg}'");
            }
            _ => panic!("Expected CmdResult::Measurement"),
        }
    }

    fn measure(from: DVec3, to: DVec3) -> String {
        let mut cmd = DistCommand::new();
        assert!(matches!(cmd.on_point(from), CmdResult::NeedPoint));
        match cmd.on_point(to) {
            CmdResult::Measurement(msg) => msg,
            _ => panic!("Expected CmdResult::Measurement"),
        }
    }

    fn drawing_angles(aunits: i16, auprec: i16, angbase: f64, angdir_cw: bool) -> UnitContext {
        UnitContext { lunits: 2, luprec: 4, aunits, auprec, angbase, angdir_cw }
    }

    #[test]
    fn dist_angles_follow_the_drawing_angle_units() {
        set_unit_context(drawing_angles(1, 0, 0.0, false));
        let msg = measure(DVec3::ZERO, DVec3::new(10.0, 10.0, 0.0));
        assert!(msg.contains("Angle in XY Plane = 45d0'0\""), "DMS angle in '{msg}'");
        assert!(!msg.contains('°'), "no hard-coded degree mark in '{msg}'");

        set_unit_context(drawing_angles(2, 2, 0.0, false));
        let msg = measure(DVec3::ZERO, DVec3::new(10.0, 10.0, 0.0));
        assert!(msg.contains("Angle in XY Plane = 50.00g"), "grads angle in '{msg}'");
    }

    #[test]
    fn dist_direction_follows_angbase_and_angdir() {
        // Zero at north, counting counter-clockwise: east is 270 degrees.
        set_unit_context(drawing_angles(0, 0, std::f64::consts::FRAC_PI_2, false));
        let msg = measure(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0));
        assert!(msg.contains("Angle in XY Plane = 270,"), "ANGBASE applied in '{msg}'");

        // Zero at north, counting clockwise: east is 90 degrees.
        set_unit_context(drawing_angles(0, 0, std::f64::consts::FRAC_PI_2, true));
        let msg = measure(DVec3::ZERO, DVec3::new(10.0, 0.0, 0.0));
        assert!(msg.contains("Angle in XY Plane = 90,"), "ANGDIR applied in '{msg}'");
    }

    #[test]
    fn dist_downward_direction_reads_as_a_full_turn_angle() {
        set_unit_context(drawing_angles(0, 0, 0.0, false));
        let msg = measure(DVec3::ZERO, DVec3::new(0.0, -10.0, 0.0));
        assert!(msg.contains("Angle in XY Plane = 270,"), "a downward line reads 270 in '{msg}'");
    }

    #[test]
    fn dist_elevation_angle_follows_the_drawing_angle_units() {
        set_unit_context(drawing_angles(1, 0, 0.0, false));
        let msg = measure(DVec3::ZERO, DVec3::new(10.0, 0.0, 10.0));
        assert!(msg.contains("Angle from XY Plane = 45d0'0\""), "elevation in '{msg}'");
    }

    #[test]
    fn dist_lengths_follow_the_drawing_precision() {
        set_unit_context(UnitContext { lunits: 2, luprec: 2, aunits: 0, auprec: 0, angbase: 0.0, angdir_cw: false });
        let msg = measure(DVec3::ZERO, DVec3::new(3.0, 4.0, 0.0));
        assert!(msg.contains("Distance = 5.00,"), "length at LUPREC in '{msg}'");
        assert!(!msg.contains("5.0000"), "no fixed four places in '{msg}'");
    }
}
