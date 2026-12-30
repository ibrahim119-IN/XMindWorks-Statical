// Legacy centre cross and associative centre mark commands.

use codec::types::Vector3;
use codec::entities::{CenterMarkAssociation, CenterMarkSource};
use codec::{EntityType, Handle, Line};
use glam::DVec3;
use crate::t;

use crate::command::{CadCommand, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::centerline::{
    center_measure_is_relative, resolve_center_measure, CenterLineSettings,
};

// ── Ribbon definition ─────────────────────────────────────────────────────

#[allow(dead_code)] // ribbon definition ready for wiring; command works via the command line
pub fn tool() -> ToolDef {
    ToolDef {
        id: "CENTERMARK",
        label: "Center Mark",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/centermark.svg")),
        event: ModuleEvent::Command("CENTERMARK".to_string()),
    }
}

// ── Command implementation ────────────────────────────────────────────────

pub struct DimCenterCommand {
    /// The picked entity, injected by the host before `on_entity_pick` runs.
    /// `None` until the host injects it.
    picked: Option<EntityType>,
    /// DIMCEN of the active dimstyle: the size of the centre mark or lines.
    dimcen: f64,
    /// DIMSCALE of the active dimstyle, counted as 1 when it is not a usable
    /// positive scale (model space).
    dimscale: f64,
}

impl DimCenterCommand {
    /// `dimcen` and `dimscale` are the active dimstyle's DIMCEN and DIMSCALE.
    pub fn new(dimcen: f64, dimscale: f64) -> Self {
        Self {
            picked: None,
            dimcen,
            dimscale: if dimscale.is_finite() && dimscale > 1e-6 {
                dimscale
            } else {
                1.0
            },
        }
    }

    /// Extract (center, radius) from a Circle or Arc; `None` for anything else.
    fn center_radius(entity: &EntityType) -> Option<(DVec3, f64, DVec3, DVec3)> {
        match entity {
            EntityType::Circle(circle) => {
                let normal = (circle.normal.x, circle.normal.y, circle.normal.z);
                let center = crate::scene::view::transform::ocs_point_to_wcs(
                    (circle.center.x, circle.center.y, circle.center.z),
                    normal,
                );
                let (x, y) = crate::scene::view::transform::ocs_axes(normal);
                Some((
                    DVec3::new(center.0, center.1, center.2),
                    circle.radius,
                    DVec3::new(x.0, x.1, x.2),
                    DVec3::new(y.0, y.1, y.2),
                ))
            }
            EntityType::Arc(arc) => {
                let normal = (arc.normal.x, arc.normal.y, arc.normal.z);
                let center = crate::scene::view::transform::ocs_point_to_wcs(
                    (arc.center.x, arc.center.y, arc.center.z),
                    normal,
                );
                let (x, y) = crate::scene::view::transform::ocs_axes(normal);
                Some((
                    DVec3::new(center.0, center.1, center.2),
                    arc.radius,
                    DVec3::new(x.0, x.1, x.2),
                    DVec3::new(y.0, y.1, y.2),
                ))
            }
            _ => None,
        }
    }

    /// The plain LINEs DIMCENTER draws for a circle or arc, sized by
    /// s = DIMCEN × DIMSCALE as AutoCAD 2027 does (measured: DIMCEN 0.09 at
    /// DIMSCALE 1 on r=10 gives 59.91..60.09 on the axis; DIMCEN -2.5 on r=10
    /// gives the marks plus centre lines 5.0..12.5; DIMCEN 2.5 at DIMSCALE 2
    /// gives half-length 5):
    ///   s > 0: a cross of half-length s through the centre.
    ///   s < 0: the same cross of half-length |s|, plus four centre lines on the
    ///          axes from 2|s| out to radius + |s|. No centre line is drawn when
    ///          the circle is not larger than |s| (not measured in AutoCAD yet).
    ///   s = 0 (or not a usable size): nothing.
    fn build_cross(
        center: DVec3,
        radius: f64,
        x: DVec3,
        y: DVec3,
        dimcen: f64,
        dimscale: f64,
    ) -> Vec<EntityType> {
        let size = dimcen * dimscale;
        let mag = size.abs();
        if !(mag > 1e-9 && mag.is_finite()) {
            return Vec::new();
        }
        let to_vector = |point: DVec3| Vector3::new(point.x, point.y, point.z);
        let segment = |from: DVec3, to: DVec3| {
            EntityType::Line(Line::from_points(to_vector(from), to_vector(to)))
        };
        let mut lines = vec![
            segment(center - x * mag, center + x * mag),
            segment(center - y * mag, center + y * mag),
        ];
        if size < 0.0 {
            let inner = 2.0 * mag;
            let outer = radius + mag;
            if outer > inner {
                for axis in [x, -x, y, -y] {
                    lines.push(segment(center + axis * inner, center + axis * outer));
                }
            }
        }
        lines
    }
}

impl CadCommand for DimCenterCommand {
    fn name(&self) -> &'static str {
        "DIMCENTER"
    }

    fn prompt(&self) -> String {
        t!("DIMCENTER  Select arc or circle:").into_owned()
    }

    fn needs_entity_pick(&self) -> bool {
        true
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        match self.picked.as_ref().and_then(Self::center_radius) {
            Some((center, radius, x, y)) => {
                let lines = Self::build_cross(center, radius, x, y, self.dimcen, self.dimscale);
                if lines.is_empty() {
                    return CmdResult::Noted {
                        result: Box::new(CmdResult::NeedPoint),
                        note: "DIMCENTER: DIMCEN is 0 in the current dimstyle, so no centre mark is drawn."
                            .to_string(),
                    };
                }
                CmdResult::ReplaceMany(vec![], lines)
            }
            // Picked something that is not a circle or arc — keep prompting.
            None => CmdResult::NeedPoint,
        }
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

/// Associative centre-mark command. Each accepted pick commits one smart mark
/// and keeps the command active so further circular objects can be selected.
pub struct CenterMarkCommand {
    picked: Option<EntityType>,
    settings: CenterLineSettings,
}

impl CenterMarkCommand {
    pub(crate) fn new(settings: CenterLineSettings) -> Self {
        Self { picked: None, settings }
    }

    fn build_mark(
        &self,
        source: CenterMarkSource,
        center: DVec3,
        radius: f64,
        x: DVec3,
        y: DVec3,
    ) -> EntityType {
        let diameter = radius * 2.0;
        let association = CenterMarkAssociation {
            source,
            plane_origin: Vector3::new(center.x, center.y, center.z),
            plane_x: Vector3::new(x.x, x.y, x.z),
            plane_y: Vector3::new(y.x, y.y, y.z),
            center: Vector3::new(center.x, center.y, center.z),
            radius,
            cross_size: resolve_center_measure(&self.settings.cross_size, diameter, 0.1),
            cross_gap: resolve_center_measure(&self.settings.cross_gap, diameter, 0.05),
            cross_size_relative: center_measure_is_relative(&self.settings.cross_size),
            cross_gap_relative: center_measure_is_relative(&self.settings.cross_gap),
            extension_length: self.settings.extension,
            length_adjustments: [0.0; 4],
            overshoots: [0.0; 4],
            show_extensions: self.settings.mark_extensions,
            associated: true,
        };
        let mut line = Line::from_points(
            Vector3::new(center.x, center.y, center.z),
            Vector3::new(center.x, center.y, center.z),
        );
        crate::scene::centermark::update_carrier(&mut line, &association);
        EntityType::Line(line)
    }
}

impl CadCommand for CenterMarkCommand {
    fn name(&self) -> &'static str { "CENTERMARK" }

    fn prompt(&self) -> String {
        t!("CENTERMARK  Select arc or circle <finish>:").into_owned()
    }

    fn needs_entity_pick(&self) -> bool { true }
    fn inject_before_entity_pick(&self) -> bool { true }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, point: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let Some((source, center, radius, x, y)) = self
            .picked
            .as_ref()
            .and_then(|entity| crate::scene::centermark::picked_mark_source(entity, handle, point))
        else {
            return CmdResult::NeedPoint;
        };
        CmdResult::CommitEntity(self.build_mark(source, center, radius, x, y))
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult { CmdResult::NeedPoint }
    fn on_enter(&mut self) -> CmdResult { CmdResult::Cancel }
    fn on_escape(&mut self) -> CmdResult { CmdResult::Cancel }
}

pub struct CenterMarkReassociateCommand {
    target: Handle,
    picked: Option<EntityType>,
}

impl CenterMarkReassociateCommand {
    pub fn new(target: Handle) -> Self {
        Self { target, picked: None }
    }
}

impl CadCommand for CenterMarkReassociateCommand {
    fn name(&self) -> &'static str { "CENTERREASSOCIATE" }
    fn prompt(&self) -> String {
        t!("CENTERREASSOCIATE  Select new arc or circle:").into_owned()
    }
    fn needs_entity_pick(&self) -> bool { true }
    fn inject_before_entity_pick(&self) -> bool { true }
    fn inject_picked_entity(&mut self, entity: EntityType) { self.picked = Some(entity); }
    fn on_entity_pick(&mut self, source: Handle, point: DVec3) -> CmdResult {
        let valid = self.picked.as_ref().and_then(|entity| {
            crate::scene::centermark::picked_mark_source(entity, source, point)
        }).is_some();
        if !valid {
            return CmdResult::NeedPoint;
        }
        CmdResult::ReassociateCenterMark { target: self.target, source, point }
    }
    fn on_point(&mut self, _point: DVec3) -> CmdResult { CmdResult::NeedPoint }
    fn on_enter(&mut self) -> CmdResult { CmdResult::Cancel }
    fn on_escape(&mut self) -> CmdResult { CmdResult::Cancel }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["DIMCENTER", "DCE", "CENTERMARK"]
}); // DimCenterCommand

#[cfg(test)]
mod tests {
    use super::*;
    use codec::Circle;

    fn circle_pick(dimcen: f64, centre: (f64, f64), radius: f64) -> CmdResult {
        circle_pick_scaled(dimcen, 1.0, centre, radius)
    }

    fn circle_pick_scaled(
        dimcen: f64,
        dimscale: f64,
        centre: (f64, f64),
        radius: f64,
    ) -> CmdResult {
        let mut circle = Circle::new();
        circle.center = Vector3::new(centre.0, centre.1, 0.0);
        circle.radius = radius;
        let mut command = DimCenterCommand::new(dimcen, dimscale);
        command.inject_picked_entity(EntityType::Circle(circle));
        command.on_entity_pick(Handle::new(7), DVec3::new(centre.0 + radius, centre.1, 0.0))
    }

    fn key(x: f64, y: f64) -> (i64, i64) {
        ((x * 1e6).round() as i64, (y * 1e6).round() as i64)
    }

    /// Each segment as sorted endpoints, and the list sorted, so the order of
    /// the lines does not matter.
    fn normalised(mut segments: Vec<[(i64, i64); 2]>) -> Vec<[(i64, i64); 2]> {
        for seg in segments.iter_mut() {
            seg.sort();
        }
        segments.sort();
        segments
    }

    fn committed_segments(result: CmdResult) -> Vec<[(i64, i64); 2]> {
        let CmdResult::ReplaceMany(replacements, lines) = result else {
            panic!("DIMCENTER commits its lines in one step");
        };
        assert!(replacements.is_empty());
        normalised(
            lines
                .iter()
                .map(|entity| {
                    let EntityType::Line(line) = entity else {
                        panic!("DIMCENTER draws plain LINEs");
                    };
                    [key(line.start.x, line.start.y), key(line.end.x, line.end.y)]
                })
                .collect(),
        )
    }

    fn expected(segments: &[((f64, f64), (f64, f64))]) -> Vec<[(i64, i64); 2]> {
        normalised(
            segments
                .iter()
                .map(|(a, b)| [key(a.0, a.1), key(b.0, b.1)])
                .collect(),
        )
    }

    /// AutoCAD 2027: DIMCEN 0.09 on a circle of radius 10 at (60,0) gives two
    /// lines centred on the centre, 0.09 each way.
    #[test]
    fn positive_dimcen_draws_a_cross_of_that_half_length() {
        assert_eq!(
            committed_segments(circle_pick(0.09, (60.0, 0.0), 10.0)),
            expected(&[((59.91, 0.0), (60.09, 0.0)), ((60.0, -0.09), (60.0, 0.09))])
        );
    }

    /// AutoCAD 2027: DIMCEN -2.5 on a circle of radius 10 at (100,0) gives the
    /// centre mark of half-length 2.5 plus four centre lines from 5.0 to 12.5
    /// from the centre, one on each axis.
    #[test]
    fn negative_dimcen_adds_centre_lines_from_twice_its_size_to_the_radius_plus_it() {
        assert_eq!(
            committed_segments(circle_pick(-2.5, (100.0, 0.0), 10.0)),
            expected(&[
                ((97.5, 0.0), (102.5, 0.0)),
                ((100.0, -2.5), (100.0, 2.5)),
                ((95.0, 0.0), (87.5, 0.0)),
                ((105.0, 0.0), (112.5, 0.0)),
                ((100.0, -5.0), (100.0, -12.5)),
                ((100.0, 5.0), (100.0, 12.5)),
            ])
        );
    }

    /// DIMCEN 0 draws nothing and says why; the command keeps its pick prompt.
    #[test]
    fn zero_dimcen_draws_nothing_and_reports_it() {
        match circle_pick(0.0, (0.0, 0.0), 10.0) {
            CmdResult::Noted { result, note } => {
                assert!(matches!(*result, CmdResult::NeedPoint));
                assert!(note.contains("DIMCEN is 0"), "{note}");
            }
            _ => panic!("DIMCEN 0 must be reported, not committed"),
        }
    }

    /// AutoCAD 2027 (DIMCEN 2.5, DIMSCALE 2, circle r=10 at the origin): the
    /// half-length is 5 = 2.5 × 2, on both axes.
    #[test]
    fn dimscale_two_doubles_the_half_length() {
        assert_eq!(
            committed_segments(circle_pick_scaled(2.5, 2.0, (0.0, 0.0), 10.0)),
            expected(&[((-5.0, 0.0), (5.0, 0.0)), ((0.0, -5.0), (0.0, 5.0))])
        );
    }

    /// DIMSCALE multiplies every size: DIMCEN -1.25 at DIMSCALE 2 is DIMCEN -2.5
    /// at DIMSCALE 1, centre lines included.
    #[test]
    fn dimscale_multiplies_every_size_of_a_negative_dimcen() {
        assert_eq!(
            committed_segments(circle_pick_scaled(-1.25, 2.0, (100.0, 0.0), 10.0)),
            committed_segments(circle_pick(-2.5, (100.0, 0.0), 10.0))
        );
    }

    /// A DIMSCALE that is not positive counts as 1 in model space.
    #[test]
    fn a_zero_dimscale_counts_as_one() {
        assert_eq!(
            committed_segments(circle_pick_scaled(0.09, 0.0, (60.0, 0.0), 10.0)),
            committed_segments(circle_pick(0.09, (60.0, 0.0), 10.0))
        );
    }
}
