use kernel::space::polygon;
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{
    AreaPreviewRegion, AreaPreviewSource, CadCommand, CmdOption, CmdResult, SelectionEntity,
    WorkingPlane,
};
use crate::entities::curve::entity_curve;
use crate::entities::traits::EntityTypeOps;
use crate::scene::model::wire_model::WireModel;
use crate::modules::IconKind;

pub const ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/area.svg"));
#[derive(Clone, Copy, PartialEq, Eq)]
enum AreaMode {
    Single,
    Add,
    Subtract,
}

/// The area and perimeter of one object, as AREA and LIST report them.
#[derive(Clone, Copy)]
pub(crate) struct AreaMeasurement {
    pub(crate) area: f64,
    pub(crate) perimeter: Option<f64>,
}

/// Area and perimeter of a ring of picked corner points, measured in space.
/// AREA and MEASUREGEOM Area both report corner rings through this function.
/// `None` for fewer than three corners.
pub(crate) fn corner_ring_area_and_perimeter(points: &[DVec3]) -> Option<(f64, f64)> {
    if points.len() < 3 {
        return None;
    }
    let ring: Vec<[f64; 3]> = points.iter().map(|p| [p.x, p.y, p.z]).collect();
    Some((polygon::area(&ring), polygon::perimeter(&ring)))
}

/// The refusal for a corner that is not in the current UCS XY plane. The first
/// three corners fix the ring and may lie anywhere; from the fourth on, a corner
/// off the UCS XY plane is refused and is not added, so the same prompt repeats.
/// `None` when the corner is accepted.
pub(crate) fn refuse_off_plane_corner(
    plane: WorkingPlane,
    picked: &[DVec3],
    next: DVec3,
) -> Option<CmdResult> {
    if picked.len() < 3 {
        return None;
    }
    let local: Vec<[f64; 3]> = picked
        .iter()
        .chain(std::iter::once(&next))
        .map(|p| {
            let l = plane.to_local(*p);
            [l.x, l.y, l.z]
        })
        .collect();
    let tolerance = kernel::space::coplanarity_tolerance(&local);
    let in_plane = local.last().is_some_and(|l| l[2].abs() <= tolerance);
    (!in_plane).then(|| CmdResult::ReportError(crate::t!("Lines are not coplanar.").into_owned()))
}

pub struct AreaCommand {
    mode: AreaMode,
    points: Vec<DVec3>,
    objects_gathering: bool,
    selected_entities: Vec<SelectionEntity>,
    preview_regions: Vec<AreaPreviewRegion>,
    total_area: f64,
    total_perimeter: f64,
    plane: WorkingPlane,
}

impl AreaCommand {
    pub fn new() -> Self {
        Self {
            mode: AreaMode::Single,
            points: Vec::new(),
            objects_gathering: false,
            selected_entities: Vec::new(),
            preview_regions: Vec::new(),
            total_area: 0.0,
            total_perimeter: 0.0,
            plane: WorkingPlane::default(),
        }
    }

    fn option(label: String, keyword: &str) -> CmdOption {
        CmdOption { label, keyword: keyword.to_string() }
    }

    /// The object prompt takes objects or BACK; anything else is refused by name.
    fn object_prompt_refusal() -> CmdResult {
        CmdResult::ReportError(
            crate::t!("AREA: pick objects, or enter BACK to return to the points.").into_owned(),
        )
    }

    /// Put the counts of selected objects that had no area, and of the ones
    /// whose perimeter is missing from the total, above a measured result, so
    /// neither is ever silent.
    fn note_skipped(result: CmdResult, skipped: usize, no_perimeter: usize) -> CmdResult {
        let mut notes = Vec::new();
        if skipped > 0 {
            notes.push(
                crate::tf!(
                    "AREA: {skipped} selected object(s) skipped; they have no measurable area.",
                    skipped = skipped
                )
                .into_owned(),
            );
        }
        if no_perimeter > 0 {
            notes.push(
                crate::tf!(
                    "AREA: perimeter not available for {no_perimeter} object(s).",
                    no_perimeter = no_perimeter
                )
                .into_owned(),
            );
        }
        if notes.is_empty() {
            return result;
        }
        let note = notes.join("\n  ");
        match result {
            CmdResult::Measurement(message) => {
                CmdResult::Measurement(format!("{note}\n  {message}"))
            }
            CmdResult::ReportMeasurement(message) => {
                CmdResult::ReportMeasurement(format!("{note}\n  {message}"))
            }
            CmdResult::ReportMeasurementAndDeselect(message) => {
                CmdResult::ReportMeasurementAndDeselect(format!("{note}\n  {message}"))
            }
            other => other,
        }
    }

    /// Area and perimeter of a ring of picked points.
    ///
    /// Measured in space rather than in projection — a picked sequence need
    /// not lie in a coordinate plane, and flattening it to XY first would
    /// report its shadow.
    fn point_measurement(points: &[DVec3], close_perimeter: bool) -> Option<AreaMeasurement> {
        // A ring needs three points to enclose anything.
        if points.len() < 3 {
            return None;
        }
        let ring: Vec<[f64; 3]> = points.iter().map(|p| [p.x, p.y, p.z]).collect();
        let perimeter = if close_perimeter {
            polygon::perimeter(&ring)
        } else {
            polygon::chain_length(&ring)
        };
        Some(AreaMeasurement {
            area: polygon::area(&ring),
            perimeter: Some(perimeter),
        })
    }

    /// Area and perimeter of an entity whose geometry is a planar curve.
    ///
    /// Both exact: the kernel measures the curve rather than a polygon
    /// through some of its points, so a bulged polyline counts each arc's own
    /// bite and length, and a spline is integrated rather than sampled.
    fn curve_measurement(entity: &EntityType) -> Option<AreaMeasurement> {
        let curve = entity_curve(entity)?;
        let perimeter = curve.length();
        Some(AreaMeasurement {
            area: curve.curve.chord_closed_area()?.abs(),
            perimeter: perimeter.is_finite().then_some(perimeter),
        })
    }

    /// The area and perimeter of one object, `None` when it encloses nothing.
    /// LIST reads the same measurement, so the two cannot disagree.
    pub(crate) fn entity_measurement(entity: &EntityType) -> Option<AreaMeasurement> {
        // A line, ray or xline encloses nothing. Its chord-closed area is a
        // zero that would read as a measurement, so it is not measurable.
        if matches!(entity, EntityType::Line(_) | EntityType::Ray(_) | EntityType::XLine(_)) {
            return None;
        }
        // Anything the converter recognises is measured from its own curve.
        if let Some(measurement) = Self::curve_measurement(entity) {
            return Some(measurement);
        }
        match entity {
            // What is left is the genuinely spatial: a 3D polyline, and a
            // spline whose points wander off any plane. Both are measured as
            // rings of points in space.
            EntityType::Polyline(polyline) => {
                let points = polyline
                    .vertices
                    .iter()
                    .map(|vertex| {
                        DVec3::new(vertex.location.x, vertex.location.y, vertex.location.z)
                    })
                    .collect::<Vec<_>>();
                Self::point_measurement(&points, polyline.is_closed())
            }
            EntityType::Polyline3D(polyline) => {
                let points = polyline
                    .vertices
                    .iter()
                    .map(|vertex| {
                        DVec3::new(vertex.position.x, vertex.position.y, vertex.position.z)
                    })
                    .collect::<Vec<_>>();
                Self::point_measurement(&points, polyline.is_closed())
            }
            EntityType::Spline(spline) => {
                let points = crate::entities::spline::measurement_polyline(spline)
                    .into_iter()
                    .map(|point| DVec3::new(point[0], point[1], point[2]))
                    .collect::<Vec<_>>();
                let mut measurement =
                    Self::point_measurement(&points, spline.flags.closed || spline.flags.periodic)?;
                // The length is the spline's exact arc length, not the chord sum of
                // its sampled polyline. Unavailable means no perimeter, not a guess (Q1-015).
                measurement.perimeter = crate::entities::curve::entity_spatial_measurement(entity)
                    .map(|curve| curve.length());
                Some(measurement)
            }
            // A hatch is measured by `entity_measurement_checked`, which can report a
            // boundary past its chord limit; this function has no way to say so.
            EntityType::Hatch(_) => None,
            _ => entity.mass_props().map(|props| AreaMeasurement {
                area: props.area,
                perimeter: Some(props.perimeter),
            }),
        }
    }

    /// An open spline that leaves its plane bounds no region, so it has no area.
    /// Its length is still measured (LIST, DIVIDE and MEASURE read it) (Q1-015).
    pub(crate) fn is_open_spatial_spline(entity: &EntityType) -> bool {
        match entity {
            EntityType::Spline(spline) => {
                !(spline.flags.closed || spline.flags.periodic) && entity_curve(entity).is_none()
            }
            _ => false,
        }
    }

    /// `entity_measurement`, with a hatch measured through its checked boundary. `Err` when
    /// a boundary curve is past its chord limit, so no area is reported for the hatch.
    pub(crate) fn entity_measurement_checked(
        entity: &EntityType,
    ) -> Result<Option<AreaMeasurement>, crate::scene::ChordLimit> {
        match entity {
            EntityType::Hatch(hatch) => Ok(Some(AreaMeasurement {
                area: crate::entities::hatch::boundary_area_checked(hatch)?,
                perimeter: None,
            })),
            _ => Ok(Self::entity_measurement(entity)),
        }
    }

    fn selection_entity_measurement(
        entity: &SelectionEntity,
    ) -> Result<Option<AreaMeasurement>, crate::scene::ChordLimit> {
        if Self::is_open_spatial_spline(&entity.entity) {
            return Ok(None);
        }
        Ok(Self::entity_measurement_checked(&entity.entity)?.or_else(|| {
            entity.surface_area.map(|(area, _)| AreaMeasurement {
                area,
                perimeter: None,
            })
        }))
    }

    /// The measurement of the selection, the handles that were measured, how
    /// many selected objects have no area to measure, how many measured ones
    /// have no perimeter, and the source note for a total that includes a
    /// display-mesh area. `None` when no object has an area.
    ///
    /// The perimeter is the sum of the perimeters that exist, so a missing one is
    /// counted and noted rather than blanking the whole total (Q1-012).
    fn selection_measurement(
        &self,
    ) -> Result<Option<(AreaMeasurement, Vec<Handle>, usize, usize, Option<String>)>, crate::scene::ChordLimit>
    {
        let mut skipped = 0;
        let mut measured = Vec::new();
        let mut labels: Vec<String> = Vec::new();
        for entity in &self.selected_entities {
            match Self::selection_entity_measurement(entity)? {
                Some(measurement) => {
                    measured.push((entity.handle, measurement));
                    if let Some(label) = entity.surface_area.and_then(|(_, source)| source.label()) {
                        if !labels.contains(&label) {
                            labels.push(label);
                        }
                    }
                }
                None => skipped += 1,
            }
        }
        if measured.is_empty() {
            return Ok(None);
        }
        let note = (!labels.is_empty()).then(|| labels.join(", "));

        let area = measured.iter().map(|(_, measurement)| measurement.area).sum();
        let perimeters: Vec<f64> = measured
            .iter()
            .filter_map(|(_, measurement)| measurement.perimeter)
            .collect();
        let no_perimeter = measured.len() - perimeters.len();
        let perimeter = (!perimeters.is_empty()).then(|| perimeters.iter().sum());
        let handles = measured.into_iter().map(|(handle, _)| handle).collect();
        Ok(Some((AreaMeasurement { area, perimeter }, handles, skipped, no_perimeter, note)))
    }

    /// The area as shown, with its source note in brackets when there is one
    /// (a solid's area from the display mesh says so).
    fn area_text(area: f64, note: Option<&str>) -> String {
        let area = crate::entities::common::format_area(area);
        match note {
            Some(note) => format!("{area} ({note})"),
            None => area,
        }
    }

    fn result_message(measurement: AreaMeasurement, note: Option<&str>) -> String {
        match measurement.perimeter {
            Some(perimeter) => crate::tr!(
                "area", "result",
                area = Self::area_text(measurement.area, note),
                perimeter = crate::entities::common::format_length(perimeter),
            ),
            None => crate::tr!(
                "area", "result-area-only",
                area = Self::area_text(measurement.area, note),
            ),
        }
    }

    fn running_result_message(&self, measurement: AreaMeasurement, note: Option<&str>) -> String {
        match measurement.perimeter {
            Some(perimeter) => crate::tr!(
                "area", "running-result",
                area = Self::area_text(measurement.area, note),
                perimeter = crate::entities::common::format_length(perimeter),
                total_area = crate::entities::common::format_area(self.total_area),
                total_perimeter = crate::entities::common::format_length(self.total_perimeter),
            ),
            None => crate::tr!(
                "area", "running-result-area-only",
                area = Self::area_text(measurement.area, note),
                total_area = crate::entities::common::format_area(self.total_area),
            ),
        }
    }

    fn finish_measurement(
        &mut self,
        measurement: AreaMeasurement,
        note: Option<String>,
        deselect: bool,
    ) -> CmdResult {
        if self.mode == AreaMode::Single {
            crate::modules::draw::defaults::set_area(measurement.area);
            crate::modules::draw::defaults::set_perimeter(measurement.perimeter.unwrap_or(0.0));
            return CmdResult::Measurement(Self::result_message(measurement, note.as_deref()));
        }

        let sign = if self.mode == AreaMode::Add { 1.0 } else { -1.0 };
        self.total_area += sign * measurement.area;
        if let Some(perimeter) = measurement.perimeter {
            self.total_perimeter += sign * perimeter;
            crate::modules::draw::defaults::set_perimeter(self.total_perimeter);
        } else {
            crate::modules::draw::defaults::set_perimeter(0.0);
        }
        crate::modules::draw::defaults::set_area(self.total_area);
        self.points.clear();
        self.objects_gathering = false;
        self.selected_entities.clear();
        let message = self.running_result_message(measurement, note.as_deref());
        if deselect {
            CmdResult::ReportMeasurementAndDeselect(message)
        } else {
            CmdResult::ReportMeasurement(message)
        }
    }
}

impl CadCommand for AreaCommand {
    fn name(&self) -> &'static str {
        "AREA"
    }

    fn prompt(&self) -> String {
        if self.objects_gathering {
            return crate::tr!(
                "area", "prompt-objects",
                count = self.selected_entities.len()
            );
        }
        if !self.points.is_empty() {
            return crate::tr!("area", "prompt-next", count = self.points.len());
        }
        match self.mode {
            AreaMode::Single => crate::tr!("area", "prompt-first"),
            AreaMode::Add => crate::tr!("area", "prompt-add"),
            AreaMode::Subtract => crate::tr!("area", "prompt-subtract"),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.objects_gathering {
            return vec![Self::option(crate::tr!("area", "option-back"), "BACK")];
        }
        if !self.points.is_empty() {
            return Vec::new();
        }
        let objects = || Self::option(crate::tr!("area", "option-objects"), "OBJECTS");
        let add = || Self::option(crate::tr!("area", "option-add"), "ADD");
        let subtract = || Self::option(crate::tr!("area", "option-subtract"), "SUBTRACT");
        match self.mode {
            AreaMode::Single => vec![objects(), add(), subtract()],
            AreaMode::Add => vec![objects(), subtract()],
            AreaMode::Subtract => vec![objects(), add()],
        }
    }

    fn wants_text_input(&self) -> bool {
        !self.objects_gathering
    }

    fn point_step_accepts_keywords(&self) -> bool {
        !self.objects_gathering
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let input = text.trim().to_ascii_uppercase();
        if self.objects_gathering {
            if matches!(input.as_str(), "B" | "BACK") {
                let measured = match self.selection_measurement() {
                    Ok(measured) => measured,
                    Err(limit) => {
                        return Some(CmdResult::ReportError(crate::scene::chord_limit_message(
                            "AREA", &limit,
                        )))
                    }
                };
                if let Some((measurement, handles, skipped, no_perimeter, note)) = measured {
                    if self.mode != AreaMode::Single {
                        self.preview_regions.push(AreaPreviewRegion {
                            source: AreaPreviewSource::Handles(handles),
                            subtract: self.mode == AreaMode::Subtract,
                        });
                    }
                    let result = self.finish_measurement(measurement, note, true);
                    return Some(Self::note_skipped(result, skipped, no_perimeter));
                }
                let had_selection = !self.selected_entities.is_empty();
                self.objects_gathering = false;
                self.selected_entities.clear();
                if had_selection {
                    return Some(CmdResult::ReportMeasurementAndDeselect(crate::tr!(
                        "area", "objects-not-measurable"
                    )));
                }
                return Some(CmdResult::DeselectAndContinue);
            }
            return Some(Self::object_prompt_refusal());
        }
        // Past the first corner only a point is wanted: the app reads the
        // text as a coordinate (or refuses it), so it is not consumed here.
        if !self.points.is_empty() {
            return None;
        }
        match input.as_str() {
            "O" | "OBJECT" | "OBJECTS" => self.objects_gathering = true,
            "A" | "ADD" => self.mode = AreaMode::Add,
            "S" | "SUBTRACT" => self.mode = AreaMode::Subtract,
            _ => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn is_selection_gathering(&self) -> bool {
        self.objects_gathering
    }

    fn selection_forces_add(&self) -> bool {
        self.objects_gathering
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        self.selected_entities = entities;
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if self.objects_gathering {
            return Self::object_prompt_refusal();
        }
        if let Some(refusal) = refuse_off_plane_corner(self.plane, &self.points, point) {
            return refusal;
        }
        self.points.push(point);
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.objects_gathering {
            let measured = match self.selection_measurement() {
                Ok(measured) => measured,
                Err(limit) => {
                    return CmdResult::ReportError(crate::scene::chord_limit_message(
                        "AREA", &limit,
                    ))
                }
            };
            let Some((measurement, handles, skipped, no_perimeter, note)) = measured else {
                self.selected_entities.clear();
                return CmdResult::ReportMeasurementAndDeselect(crate::tr!(
                    "area", "objects-not-measurable"
                ));
            };
            if self.mode != AreaMode::Single {
                self.preview_regions.push(AreaPreviewRegion {
                    source: AreaPreviewSource::Handles(handles),
                    subtract: self.mode == AreaMode::Subtract,
                });
            }
            let result = self.finish_measurement(measurement, note, true);
            return Self::note_skipped(result, skipped, no_perimeter);
        }
        if self.points.is_empty() {
            self.objects_gathering = true;
            return CmdResult::NeedPoint;
        }
        if self.points.len() < 3 {
            return CmdResult::ReportError(
                crate::tf!(
                    "AREA: an area needs at least 3 points; {count} picked so far.",
                    count = self.points.len()
                )
                .into_owned(),
            );
        }
        let Some((area, perimeter)) = corner_ring_area_and_perimeter(&self.points) else {
            return CmdResult::ReportError(crate::t!(
                "AREA: the picked points do not enclose an area."
            )
            .into_owned());
        };
        let measurement = AreaMeasurement { area, perimeter: Some(perimeter) };
        if self.mode != AreaMode::Single {
            self.preview_regions.push(AreaPreviewRegion {
                source: AreaPreviewSource::Boundary(
                    self.points.iter().map(|point| [point.x, point.y]).collect(),
                ),
                subtract: self.mode == AreaMode::Subtract,
            });
        }
        self.finish_measurement(measurement, None, false)
    }

    fn on_mouse_move(&mut self, point: DVec3) -> Option<WireModel> {
        if self.objects_gathering || self.points.is_empty() {
            return None;
        }
        let to_render = |p: DVec3| [p.x as f32, p.y as f32, p.z as f32];
        let mut points = self.points.iter().map(|point| to_render(*point)).collect::<Vec<_>>();
        points.push(to_render(point));
        points.push(to_render(self.points[0]));
        Some(WireModel {
            bg_adapt: None,
            point_marker: None,
            taper_widths: Vec::new(),
            pattern_stations: Vec::new(),
            world_width: 0.0,
            depth_override: None,
            display_visible: true,
            snap_only: false,
            plot_visible: true,
            fill_is_3d: false,
            fill_is_2d_solid: false,
            render_instance: None,
            pick_tris: Vec::new(),
            pick_tris_low: Vec::new(),
            dash_from_start: false,
            dash_align_end: None,
            text_verts: Vec::new(),
            name: "area_preview".into(),
            points,
            points_low: Vec::new(),
            color: WireModel::PREVIEW,
            selected: false,
            pattern_length: 0.0,
            pattern: [0.0; 8],
            line_weight_px: 1.0,
            snap_pts: Vec::new(),
            tangent_geoms: Vec::new(),
            aci: 0,
            key_vertices: Vec::new(),
            aabb: WireModel::UNBOUNDED_AABB,
            plinegen: true,
            fill_tris: Vec::new(),
            fill_tris_low: Vec::new(),
        
            ..Default::default()
})
    }

    fn area_preview_regions(&self) -> Option<Vec<AreaPreviewRegion>> {
        let mut regions = self.preview_regions.clone();
        if self.objects_gathering {
            let handles = self
                .selected_entities
                .iter()
                .map(|entity| entity.handle)
                .collect::<Vec<_>>();
            if !handles.is_empty() {
                regions.push(AreaPreviewRegion {
                    source: AreaPreviewSource::Handles(handles),
                    subtract: self.mode == AreaMode::Subtract,
                });
            }
        } else if self.points.len() >= 3 {
            regions.push(AreaPreviewRegion {
                source: AreaPreviewSource::Boundary(
                    self.points.iter().map(|point| [point.x, point.y]).collect(),
                ),
                subtract: self.mode == AreaMode::Subtract,
            });
        }
        Some(regions)
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["AREA"] });

/// The corner rule AREA and MEASUREGEOM share (Q1-014). Expected values are the
/// AutoCAD 2027 measurements the coordinator recorded.
#[cfg(test)]
mod corner_rule_tests {
    use super::*;
    use crate::entities::common::format_area;
    use crate::modules::draw::inquiry::measuregeom::MeasureGeomCommand;

    fn corner(x: f64, y: f64, z: f64) -> DVec3 {
        DVec3::new(x, y, z)
    }

    /// The results of each corner picked and of Enter, for AREA.
    fn area_run(points: &[DVec3], plane: Option<WorkingPlane>) -> (Vec<CmdResult>, CmdResult) {
        let mut command = AreaCommand::new();
        if let Some(plane) = plane {
            command.set_working_plane(plane);
        }
        let picks = points.iter().map(|point| command.on_point(*point)).collect();
        (picks, command.on_enter())
    }

    /// The results of each corner picked and of Enter, for MEASUREGEOM Area.
    fn measure_run(points: &[DVec3], plane: Option<WorkingPlane>) -> (Vec<CmdResult>, CmdResult) {
        let mut command = MeasureGeomCommand::new();
        command.on_text_input("AR");
        if let Some(plane) = plane {
            command.set_working_plane(plane);
        }
        let picks = points.iter().map(|point| command.on_point(*point)).collect();
        (picks, command.on_enter())
    }

    fn refused_with_not_coplanar(result: &CmdResult) -> bool {
        matches!(result, CmdResult::ReportError(message) if message == "Lines are not coplanar.")
    }

    /// Three typed corners in space give the true triangle area, not its XY
    /// shadow: (0,0,0), (1,0,0), (1,1,3) is 1.581139 with perimeter 7.478902.
    #[test]
    fn three_corners_in_space_give_the_true_triangle_area() {
        let points = [corner(0.0, 0.0, 0.0), corner(1.0, 0.0, 0.0), corner(1.0, 1.0, 3.0)];
        let (area, perimeter) = corner_ring_area_and_perimeter(&points).expect("three corners");
        assert!((area - 1.581139).abs() < 1e-6, "{area}");
        assert!((perimeter - 7.478902).abs() < 1e-6, "{perimeter}");

        let (_, done) = area_run(&points, None);
        assert!(
            matches!(&done, CmdResult::Measurement(message) if message.contains(&format_area(area))),
            "AREA reports the same area"
        );
        let (_, measured) = measure_run(&points, None);
        assert!(
            matches!(&measured, CmdResult::ReportMeasurement(message) if message.contains(&format_area(area))),
            "MEASUREGEOM reports the same area"
        );
    }

    /// A fourth corner off the UCS XY plane is refused with the same prompt and is
    /// not added: the square at WCS z = 10 keeps its first three corners, area 0.5
    /// and perimeter 3.414214, in both commands.
    #[test]
    fn a_fourth_corner_off_the_ucs_plane_is_refused_in_both_commands() {
        let square = [
            corner(0.0, 0.0, 10.0),
            corner(1.0, 0.0, 10.0),
            corner(1.0, 1.0, 10.0),
            corner(0.0, 1.0, 10.0),
        ];
        let (picks, done) = area_run(&square, None);
        assert!(picks[..3].iter().all(|pick| matches!(pick, CmdResult::NeedPoint)));
        assert!(refused_with_not_coplanar(&picks[3]), "the fourth corner is refused");
        let (area, perimeter) = corner_ring_area_and_perimeter(&square[..3]).expect("three corners");
        assert!((area - 0.5).abs() < 1e-9 && (perimeter - 3.414214).abs() < 1e-6, "{area} {perimeter}");
        assert!(
            matches!(&done, CmdResult::Measurement(message) if message.contains(&format_area(area))),
            "AREA keeps the three corners"
        );

        let (measured_picks, measured) = measure_run(&square, None);
        assert!(refused_with_not_coplanar(&measured_picks[3]), "MEASUREGEOM refuses it too");
        assert!(
            matches!(&measured, CmdResult::ReportMeasurement(message) if message.contains(&format_area(area))),
            "MEASUREGEOM keeps the three corners"
        );
    }

    /// Corners in the current UCS XY plane are accepted: a UCS whose origin is at
    /// z = 10 contains the square at WCS z = 10, which measures 1.0 with perimeter 4.0.
    #[test]
    fn corners_in_the_ucs_xy_plane_are_accepted() {
        let square = [
            corner(0.0, 0.0, 10.0),
            corner(1.0, 0.0, 10.0),
            corner(1.0, 1.0, 10.0),
            corner(0.0, 1.0, 10.0),
        ];
        let plane = WorkingPlane::new(corner(0.0, 0.0, 10.0), DVec3::X, DVec3::Y);
        let (picks, done) = area_run(&square, Some(plane));
        assert!(picks.iter().all(|pick| matches!(pick, CmdResult::NeedPoint)), "every corner is accepted");
        assert!(
            matches!(&done, CmdResult::Measurement(message) if message.contains(&format_area(1.0))),
            "AREA measures the unit square"
        );
        let (_, measured) = measure_run(&square, Some(plane));
        assert!(
            matches!(&measured, CmdResult::ReportMeasurement(message) if message.contains(&format_area(1.0))),
            "MEASUREGEOM measures the unit square"
        );
    }

    /// A unit square in a tilted UCS: its XY plane contains the square, so all four
    /// corners are accepted and the area is 1.0.
    #[test]
    fn a_unit_square_in_a_tilted_ucs_plane_is_accepted() {
        let up = DVec3::new(0.0, 0.5f64.sqrt(), 0.5f64.sqrt());
        let plane = WorkingPlane::new(DVec3::ZERO, DVec3::X, up);
        let square = [DVec3::ZERO, DVec3::X, DVec3::X + up, up];
        let (picks, done) = area_run(&square, Some(plane));
        assert!(picks.iter().all(|pick| matches!(pick, CmdResult::NeedPoint)), "every corner is accepted");
        assert!(
            matches!(&done, CmdResult::Measurement(message) if message.contains(&format_area(1.0))),
            "AREA measures the unit square in its plane"
        );
    }

    /// The tilted four-point square of the coordinator's note is refused at its
    /// fourth corner in the WCS, because that corner is not in the UCS XY plane.
    #[test]
    fn a_tilted_square_is_refused_at_its_fourth_corner_in_the_wcs() {
        let tilted = [
            corner(0.0, 0.0, 0.0),
            corner(1.0, 0.0, 0.0),
            corner(1.0, 1.0, 1.0),
            corner(0.0, 1.0, 1.0),
        ];
        let (picks, done) = area_run(&tilted, None);
        assert!(refused_with_not_coplanar(&picks[3]), "the fourth corner is refused");
        assert!(matches!(&done, CmdResult::Measurement(_)), "the three corners still measure");
        let (measured_picks, _) = measure_run(&tilted, None);
        assert!(refused_with_not_coplanar(&measured_picks[3]), "MEASUREGEOM refuses it too");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::common::format_area;
    use codec::entities::{Circle, Line};
    use codec::types::Vector3;

    fn selection(handle: u64, entity: EntityType) -> SelectionEntity {
        SelectionEntity { handle: Handle::new(handle), entity, surface_area: None }
    }

    fn line(length: f64) -> EntityType {
        EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(length, 0.0, 0.0),
        ))
    }

    fn circle(radius: f64) -> EntityType {
        let mut circle = Circle::default();
        circle.radius = radius;
        EntityType::Circle(circle)
    }

    /// The text of any result that carries a message.
    fn message_of(result: CmdResult) -> String {
        match result {
            CmdResult::Measurement(message)
            | CmdResult::ReportMeasurement(message)
            | CmdResult::ReportMeasurementAndDeselect(message)
            | CmdResult::ReportError(message) => message,
            _ => panic!("expected a result with a message"),
        }
    }

    #[test]
    fn an_area_with_fewer_than_three_points_is_refused_and_asked_again() {
        let mut cmd = AreaCommand::new();
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        cmd.on_point(DVec3::new(10.0, 0.0, 0.0));
        let message = message_of(cmd.on_enter());
        assert!(message.contains("3 points"), "the refusal states the minimum: {message}");
        cmd.on_point(DVec3::new(10.0, 10.0, 0.0));
        cmd.on_point(DVec3::new(0.0, 10.0, 0.0));
        let message = message_of(cmd.on_enter());
        assert!(message.contains("Area"), "a closed ring of four points measures: {message}");
    }

    #[test]
    fn a_line_has_no_area_so_objects_mode_refuses_it_instead_of_reporting_zero() {
        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        cmd.inject_selection_entities(vec![selection(1, line(10.0))]);
        let message = message_of(cmd.on_enter());
        assert!(message.contains("measurable"), "the refusal says why: {message}");
        assert!(!message.contains("Area ="), "no fake area is reported: {message}");
    }

    #[test]
    fn objects_without_an_area_are_named_as_skipped_beside_the_measured_ones() {
        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        cmd.inject_selection_entities(vec![selection(1, circle(1.0)), selection(2, line(10.0))]);
        let message = message_of(cmd.on_enter());
        assert!(message.contains("Area ="), "the circle is still measured: {message}");
        assert!(message.contains("skipped"), "the line is named as skipped: {message}");
    }

    /// A token that is no AREA option is left to the app, which reads a
    /// coordinate as the corner point. The command must not swallow it.
    #[test]
    fn a_coordinate_at_the_corner_prompt_is_left_to_the_point_resolver() {
        let mut cmd = AreaCommand::new();
        assert!(cmd.on_text_input("0,0").is_none());
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        assert!(cmd.on_text_input("10,0").is_none());
        assert!(cmd.on_text_input("ZZ").is_none(), "unknown text goes to the app too");
    }

    /// At the object prompt, where BACK is the only keyword, unknown text and a
    /// typed point are refused with the valid option named, not dropped.
    #[test]
    fn unknown_text_at_the_object_prompt_names_back() {
        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        let message = message_of(cmd.on_text_input("ZZ").expect("the step answers"));
        assert!(message.contains("BACK"), "the valid option is named: {message}");
        let message = message_of(cmd.on_point(DVec3::ZERO));
        assert!(message.contains("BACK"), "a typed point is refused by name: {message}");
    }

    /// A rectangle of the given size as a hatch whose boundary is its four edges.
    fn rectangle_hatch(width: f64, height: f64) -> EntityType {
        use codec::entities::{BoundaryEdge, BoundaryPath, Hatch, LineEdge};
        use codec::types::Vector2;
        let corners = [(0.0, 0.0), (width, 0.0), (width, height), (0.0, height), (0.0, 0.0)];
        let mut path = BoundaryPath::new();
        for pair in corners.windows(2) {
            path.edges.push(BoundaryEdge::Line(LineEdge {
                start: Vector2::new(pair[0].0, pair[0].1),
                end: Vector2::new(pair[1].0, pair[1].1),
            }));
        }
        let mut hatch = Hatch::default();
        hatch.paths.push(path);
        EntityType::Hatch(hatch)
    }

    /// A hatch measures the area of its boundary, as LIST reports it, and has no
    /// perimeter of its own (Q1-011).
    #[test]
    fn a_hatch_is_measured_by_its_boundary_area_without_a_perimeter() {
        let hatch = rectangle_hatch(10.0, 5.0);
        let measured = AreaCommand::entity_measurement_checked(&hatch).expect("no chord limit").expect("a hatch has an area");
        assert!((measured.area - 50.0).abs() < 1e-6, "{}", measured.area);
        assert!(measured.perimeter.is_none(), "a hatch has no perimeter of its own");

        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        cmd.inject_selection_entities(vec![selection(1, hatch)]);
        let message = message_of(cmd.on_enter());
        assert!(message.contains("Area ="), "the hatch's area is shown: {message}");
        assert!(!message.contains("skipped"), "the hatch is measured, not skipped: {message}");
    }

    /// One object with no perimeter is named, and the total still shows the
    /// perimeter of the objects that have one (Q1-012).
    #[test]
    fn a_missing_perimeter_is_noted_and_the_rest_still_total() {
        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        cmd.inject_selection_entities(vec![
            selection(1, circle(1.0)),
            SelectionEntity {
                handle: Handle::new(2),
                entity: line(10.0),
                surface_area: Some((5.0, crate::scene::model::mesh_model::SurfaceAreaSource::Kernel)),
            },
        ]);
        let message = message_of(cmd.on_enter());
        assert!(message.contains("perimeter not available for 1 object(s)"), "{message}");
        assert!(message.contains("Perimeter ="), "the circle's perimeter is still shown: {message}");
        assert!(message.contains("Area ="), "{message}");
    }

    /// A solid's area that the display mesh gave, because the kernel could not
    /// integrate it, is shown with the display mesh and the reason beside the
    /// value; the kernel's exact area is shown without a label (X1-026).
    #[test]
    fn a_selected_solid_area_from_the_display_mesh_says_so_beside_the_value() {
        use crate::scene::model::mesh_model::SurfaceAreaSource;
        let mut cmd = AreaCommand::new();
        cmd.on_text_input("OBJECTS");
        cmd.inject_selection_entities(vec![SelectionEntity {
            handle: Handle::new(2),
            entity: line(10.0),
            surface_area: Some((12.0, SurfaceAreaSource::DisplayMesh(Some("NURBS surface")))),
        }]);
        let message = message_of(cmd.on_enter());
        assert!(
            message.contains(&format!("{} (display mesh: NURBS surface)", format_area(12.0))),
            "{message}"
        );

        let mut exact = AreaCommand::new();
        exact.on_text_input("OBJECTS");
        exact.inject_selection_entities(vec![SelectionEntity {
            handle: Handle::new(2),
            entity: line(10.0),
            surface_area: Some((12.0, SurfaceAreaSource::Kernel)),
        }]);
        let message = message_of(exact.on_enter());
        assert!(message.contains(&format_area(12.0)), "{message}");
        assert!(!message.contains("display mesh"), "{message}");
    }

    /// A spatial open spline's length is the exact arc length DIVIDE and MEASURE
    /// use, not the chord sum of its polyline. It has no area, so AREA skips it
    /// (Q1-015).
    #[test]
    fn an_open_spatial_spline_has_its_exact_length_and_no_area() {
        use codec::entities::Spline;
        use codec::types::Vector3;
        let mut spline = Spline::default();
        spline.degree = 3;
        spline.fit_points = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(2.0, 0.0, 1.0),
            Vector3::new(2.0, 2.0, 3.0),
            Vector3::new(0.0, 2.0, 1.0),
        ];
        let polyline = crate::entities::spline::measurement_polyline(&spline);
        let chord_sum = polygon::chain_length(&polyline);
        let entity = EntityType::Spline(spline);
        let exact = crate::entities::curve::entity_spatial_measurement(&entity)
            .expect("a spatial spline has an arc length")
            .length();
        assert!(
            (exact - chord_sum).abs() > 1e-6,
            "the chord sum is not the exact length: {exact} vs {chord_sum}"
        );
        let measured = AreaCommand::entity_measurement(&entity).expect("a spline is measured");
        assert_eq!(measured.perimeter, Some(exact), "LIST reads the exact arc length");
        assert!(AreaCommand::is_open_spatial_spline(&entity));
        assert!(AreaCommand::selection_entity_measurement(&selection(3, entity)).expect("no chord limit").is_none());
    }
}
