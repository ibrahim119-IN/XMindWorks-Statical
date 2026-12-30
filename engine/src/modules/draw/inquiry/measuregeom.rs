// MEASUREGEOM command (alias MEA) — multi-mode geometry measurement.
//
// The option prompt comes back after every measurement, as in AutoCAD:
//   Enter an option [Distance/Radius/Angle/ARea/Volume/Quick/Mode/eXit] <Distance>:
// Enter repeats the mode used last (Distance at first); eXit or Escape ends.
//
//   DISTANCE — two points → distance, angles and deltas (shared with DIST).
//   RADIUS   — pick an arc or circle → radius and diameter.
//   ANGLE    — three points (vertex + two ray endpoints) → angle in degrees.
//   AREA     — corner points until Enter → area + perimeter. Object takes one
//              closed object (area and circumference, or perimeter). Add area
//              and Subtract area keep a running total until eXit.
//   VOLUME   — an object (a solid whose volume the kernel computes exactly), or
//              corner points of a base until Enter and then a typed height: the
//              base area times the height. Add volume and Subtract volume keep a
//              running total until eXit, as ARea does.
//   Mode     — "Always default to quick measure behavior? [Yes/No] <No>:". No (or
//              Enter) keeps the option prompt as it is. Yes needs Quick, which is
//              not built, so it is refused by name and the answer stays No.
//   Quick is not built yet (a cursor readout) and is refused by name.
//
// All arithmetic is kept in f64 (picked points stay full precision; downcasting
// to f32 loses several hundredths of a unit at survey-scale coordinates).

use crate::t;
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, WorkingPlane};
use crate::modules::draw::inquiry::area::{
    corner_ring_area_and_perimeter, refuse_off_plane_corner, AreaCommand,
};
use crate::modules::draw::inquiry::dist::distance_readout;
use crate::modules::{IconKind, ModuleEvent, ToolDef};
use crate::scene::model::wire_model::WireModel;

// ── Ribbon definition ─────────────────────────────────────────────────────

/// Icon of the Utilities Measure dropdown's Radius entry (MEASUREGEOM_RADIUS).
pub const RADIUS_ICON: IconKind = IconKind::Svg(include_bytes!(
    "../../../../assets/icons/measure_radius.svg"
));
/// Icon of the Utilities Measure dropdown's Angle entry (MEASUREGEOM_ANGLE).
pub const ANGLE_ICON: IconKind =
    IconKind::Svg(include_bytes!("../../../../assets/icons/measure_angle.svg"));

#[allow(dead_code)] // ribbon definition ready for wiring; command works via the command line
pub fn tool() -> ToolDef {
    ToolDef {
        id: "MEASUREGEOM",
        label: "Measure Geometry",
        icon: IconKind::Svg(include_bytes!("../../../../assets/icons/line.svg")),
        event: ModuleEvent::Command("MEASUREGEOM".to_string()),
    }
}

// ── Mode ───────────────────────────────────────────────────────────────────

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    /// Awaiting the mode keyword.
    Choose,
    Distance,
    Area,
    Angle,
    Radius,
    Volume,
}

/// What an ARea step does with its next corner point or object.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AreaRun {
    /// A single measurement, which ends the ARea step.
    Single,
    /// Each measurement joins the running total.
    Add,
    /// Each measurement is taken from the running total.
    Subtract,
}

// ── Command implementation ──────────────────────────────────────────────────

pub struct MeasureGeomCommand {
    mode: Mode,
    /// The mode the option prompt offers: the one used last.
    default_mode: Mode,
    /// Mode was typed at the option prompt and the next keyword sets the mode
    /// it offers.
    choosing_mode: bool,
    /// Picked points for the active point-pick mode.
    points: Vec<DVec3>,
    /// The picked entity for RADIUS and ARea Object, injected before `on_entity_pick`.
    picked: Option<EntityType>,
    plane: WorkingPlane,
    area_run: AreaRun,
    /// The ARea step is waiting for an object to measure.
    awaiting_object: bool,
    /// Running total of an Add or Subtract area run.
    area_total: f64,
    perimeter_total: f64,
    /// VOLUME has its base corners and now asks for the height.
    height_step: bool,
}

impl MeasureGeomCommand {
    pub fn new() -> Self {
        Self {
            mode: Mode::Choose,
            default_mode: Mode::Distance,
            choosing_mode: false,
            points: vec![],
            picked: None,
            plane: WorkingPlane::default(),
            area_run: AreaRun::Single,
            awaiting_object: false,
            area_total: 0.0,
            perimeter_total: 0.0,
            height_step: false,
        }
    }

    /// MEASUREGEOM started in Radius mode from the ribbon: its prompt shows at
    /// once, with no option step in front of it.
    pub fn in_radius_mode() -> Self {
        Self {
            mode: Mode::Radius,
            default_mode: Mode::Radius,
            ..Self::new()
        }
    }

    /// MEASUREGEOM started in Angle mode from the ribbon, as `in_radius_mode`.
    pub fn in_angle_mode() -> Self {
        Self {
            mode: Mode::Angle,
            default_mode: Mode::Angle,
            ..Self::new()
        }
    }

    /// Build a cyan preview wire connecting the picked points and the cursor.
    fn preview_wire(name: &str, pts: Vec<[f64; 3]>) -> WireModel {
        WireModel::solid_f64(name.to_string(), pts, WireModel::PREVIEW, false)
    }

    /// Extract (radius) from a Circle or Arc; `None` for anything else.
    fn radius_of(entity: &EntityType) -> Option<f64> {
        match entity {
            EntityType::Circle(c) => Some(c.radius),
            EntityType::Arc(a) => Some(a.radius),
            _ => None,
        }
    }

    /// Area and perimeter of a ring of picked corner points, by the shoelace
    /// formula relative to the first vertex, in the working plane.
    fn polygon_measure(plane: WorkingPlane, points: &[DVec3]) -> (f64, f64) {
        let points = points
            .iter()
            .map(|point| plane.to_local(*point))
            .collect::<Vec<_>>();
        let n = points.len();
        let origin = points[0];
        let mut area_sum = 0.0f64;
        let mut perimeter = 0.0f64;
        for idx in 0..n {
            let a = points[idx] - origin;
            let b = points[(idx + 1) % n] - origin;
            area_sum += a.x * b.y - b.x * a.y;
            perimeter += (points[(idx + 1) % n] - points[idx]).length();
        }
        ((area_sum * 0.5).abs(), perimeter)
    }

    /// The area readout of a measured figure.
    fn area_message(area: f64, perimeter: f64) -> String {
        t!(
            "Area = %{area},  Perimeter = %{perimeter}",
            area = crate::entities::common::format_area(area),
            perimeter = crate::entities::common::format_length(perimeter)
        )
        .into_owned()
    }

    /// ANGLE readout: angle at `vertex` between the rays to `a` and `b`.
    fn angle_msg(vertex: DVec3, a: DVec3, b: DVec3) -> String {
        let va = a - vertex;
        let vb = b - vertex;
        let la = va.length();
        let lb = vb.length();
        if la == 0.0 || lb == 0.0 {
            let zero = crate::entities::common::format_angle(0.0);
            return t!("Angle = %{angle} (degenerate rays)", angle = zero).into_owned();
        }
        let cos = (va.dot(vb) / (la * lb)).clamp(-1.0, 1.0);
        // An angle between two rays is a size, so it is not shifted by ANGBASE.
        let angle_s = crate::entities::common::format_angle(cos.acos());
        t!("Angle = %{angle}", angle = angle_s).into_owned()
    }

    /// The name of a mode as the option prompt shows it.
    fn mode_name(mode: Mode) -> String {
        match mode {
            Mode::Radius => t!("Radius").into_owned(),
            Mode::Angle => t!("Angle").into_owned(),
            Mode::Area => t!("ARea").into_owned(),
            Mode::Volume => t!("Volume").into_owned(),
            Mode::Choose | Mode::Distance => t!("Distance").into_owned(),
        }
    }

    /// Begin `mode`. ARea starts a fresh single run with no total.
    fn start(&mut self, mode: Mode) -> CmdResult {
        self.mode = mode;
        self.points.clear();
        self.picked = None;
        self.height_step = false;
        if matches!(mode, Mode::Area | Mode::Volume) {
            self.area_run = AreaRun::Single;
            self.awaiting_object = false;
            self.area_total = 0.0;
            self.perimeter_total = 0.0;
        }
        CmdResult::NeedPoint
    }

    /// The volume of the base corners picked so far, times the typed height.
    fn finish_volume(&mut self, height_text: &str) -> CmdResult {
        let Some(height) = crate::entities::common::parse_typed_length(height_text) else {
            return CmdResult::ReportError(
                crate::t!("MEASUREGEOM: the height must be a number.").into_owned(),
            );
        };
        let (base_area, _) = Self::polygon_measure(self.plane, &self.points);
        let volume = base_area * height.abs();
        let message = Self::volume_message(volume);
        self.finish_run(Mode::Volume, message, volume, None)
    }

    fn volume_message(volume: f64) -> String {
        t!(
            "Volume = %{volume}",
            volume = crate::entities::common::format_area(volume)
        )
        .into_owned()
    }

    /// The volume of a picked solid, from its exact mass properties. A region has
    /// no volume, and a solid the kernel cannot measure exactly is refused by name.
    fn measure_volume_object(&mut self) -> CmdResult {
        let volume = match self.picked.take() {
            Some(EntityType::Solid3D(solid)) => {
                let body = crate::scene::convert::solid3d_tess::kernel_body(&solid)
                    .and_then(|body| kernel::brep::analytic_mass_properties(&body));
                match body {
                    Some(props) => props.volume.abs(),
                    None => {
                        return CmdResult::ReportError(
                            crate::t!(
                                "MEASUREGEOM: this solid's volume is not computed exactly yet."
                            )
                            .into_owned(),
                        )
                    }
                }
            }
            Some(EntityType::Region(_)) => {
                return CmdResult::ReportError(
                    crate::t!("MEASUREGEOM: a region has no volume; pick a solid.").into_owned(),
                )
            }
            _ => {
                return CmdResult::ReportError(
                    crate::t!("MEASUREGEOM: the selected object has no volume.").into_owned(),
                )
            }
        };
        self.awaiting_object = false;
        let message = Self::volume_message(volume);
        self.finish_run(Mode::Volume, message, volume, None)
    }

    /// The answer to "Always default to quick measure behavior?". No, or Enter,
    /// keeps the option prompt as it is. Yes needs Quick, which is not built, so
    /// it is refused and the question stays up.
    fn answer_quick_default(&mut self, token: &str) -> CmdResult {
        match token {
            "N" | "NO" => {
                self.choosing_mode = false;
                CmdResult::NeedPoint
            }
            "Y" | "YES" => CmdResult::ReportError(
                t!("MEASUREGEOM: Quick measure behavior is not available yet; the answer stays No.")
                    .into_owned(),
            ),
            _ => CmdResult::ReportError(
                t!("MEASUREGEOM: enter Yes or No.").into_owned(),
            ),
        }
    }

    /// Back to the option prompt, which offers `default` next. Used after each
    /// measurement and when a step is left by Enter.
    fn to_options(&mut self, default: Mode) {
        self.mode = Mode::Choose;
        self.default_mode = default;
        self.choosing_mode = false;
        self.points.clear();
        self.picked = None;
        self.awaiting_object = false;
        self.area_run = AreaRun::Single;
        self.height_step = false;
    }

    /// The running total after a figure joins it, with its readout line. ARea and
    /// VOLUME each keep their own wording of the total.
    fn add_to_total(&mut self, value: f64, mode: Mode) -> String {
        let sign = if self.area_run == AreaRun::Add {
            1.0
        } else {
            -1.0
        };
        self.area_total += sign * value;
        let total = crate::entities::common::format_area(self.area_total);
        match mode {
            Mode::Volume => t!("Total volume = %{total}", total = total).into_owned(),
            _ => t!("Total area = %{total}", total = total).into_owned(),
        }
    }

    /// The options a first corner prompt of ARea or VOLUME offers for the run it
    /// is in: the one that starts the run is left out.
    fn run_options(&self, mode: Mode) -> Vec<CmdOption> {
        let object = CmdOption::new(t!("Object").as_ref(), "O");
        let exit = CmdOption::new(t!("eXit").as_ref(), "X");
        let (add, subtract) = if mode == Mode::Volume {
            (
                CmdOption::new(t!("Add volume").as_ref(), "A"),
                CmdOption::new(t!("Subtract volume").as_ref(), "S"),
            )
        } else {
            (
                CmdOption::new(t!("Add area").as_ref(), "A"),
                CmdOption::new(t!("Subtract area").as_ref(), "S"),
            )
        };
        match self.area_run {
            AreaRun::Single => vec![object, add, subtract, exit],
            AreaRun::Add => vec![object, subtract, exit],
            AreaRun::Subtract => vec![object, add, exit],
        }
    }

    /// The option an ARea or VOLUME step offers for the run it is in, as a typed
    /// keyword. Object starts a measurement of one object; Add and Subtract
    /// start a run; eXit leaves the step.
    fn run_option(&mut self, token: &str, mode: Mode) -> Option<CmdResult> {
        match token {
            "O" | "OBJECT" | "OBJECTS" => {
                self.awaiting_object = true;
                Some(CmdResult::NeedPoint)
            }
            "A" | "ADD" => {
                self.area_run = AreaRun::Add;
                Some(CmdResult::NeedPoint)
            }
            "S" | "SUBTRACT" => {
                self.area_run = AreaRun::Subtract;
                Some(CmdResult::NeedPoint)
            }
            "X" | "EXIT" => {
                self.to_options(mode);
                Some(CmdResult::NeedPoint)
            }
            _ => None,
        }
    }

    /// The area of the corner points picked so far, or the refusal that says
    /// why there is none.
    fn finish_polygon(&mut self) -> CmdResult {
        if self.points.len() < 3 {
            return CmdResult::ReportError(
                crate::tf!(
                    "MEASUREGEOM: an area needs at least 3 points; {count} picked so far.",
                    count = self.points.len()
                )
                .into_owned(),
            );
        }
        // The same ring rule as AREA, so the two commands cannot disagree.
        let Some((area, perimeter)) = corner_ring_area_and_perimeter(&self.points) else {
            return CmdResult::ReportError(
                crate::t!("MEASUREGEOM: the picked points do not enclose an area.").into_owned(),
            );
        };
        let message = Self::area_message(area, perimeter);
        self.finish_run(Mode::Area, message, area, Some(perimeter))
    }

    /// Report a measured figure of `mode` (ARea or VOLUME): a single run ends the
    /// step, an Add or Subtract run prints the running total and stays at its
    /// corner prompt.
    fn finish_run(
        &mut self,
        mode: Mode,
        message: String,
        value: f64,
        perimeter: Option<f64>,
    ) -> CmdResult {
        if self.area_run == AreaRun::Single {
            if mode == Mode::Area {
                crate::modules::draw::defaults::set_area(value);
                crate::modules::draw::defaults::set_perimeter(perimeter.unwrap_or(0.0));
            }
            self.to_options(mode);
            return CmdResult::ReportMeasurement(message);
        }
        let next_perimeter = if mode == Mode::Area {
            let sign = if self.area_run == AreaRun::Add { 1.0 } else { -1.0 };
            perimeter.map(|perimeter| self.perimeter_total + sign * perimeter)
        } else { None };
        if next_perimeter.is_some_and(|perimeter| !perimeter.is_finite()) {
            return CmdResult::ReportError(t!("MEASUREGEOM: perimeter is not finite.").into_owned());
        }
        self.points.clear();
        self.awaiting_object = false;
        self.height_step = false;
        let total = self.add_to_total(value, mode);
        if mode == Mode::Area {
            crate::modules::draw::defaults::set_area(self.area_total);
            if let Some(perimeter) = next_perimeter { self.perimeter_total = perimeter; }
            crate::modules::draw::defaults::set_perimeter(next_perimeter.unwrap_or(0.0));
        }
        CmdResult::ReportMeasurement(format!("{message}\n{total}"))
    }

    /// The object picked for ARea Object: its area and circumference or
    /// perimeter, or its area alone when it has no perimeter (a hatch). An object
    /// that encloses nothing, or an open spline that leaves its plane, is refused
    /// and asked for again.
    fn measure_object(&mut self) -> CmdResult {
        if self
            .picked
            .as_ref()
            .is_some_and(AreaCommand::is_open_spatial_spline)
        {
            return CmdResult::ReportError(
                crate::t!("MEASUREGEOM: an open spline that leaves its plane has no area.")
                    .into_owned(),
            );
        }
        let Some(measured) = self
            .picked
            .as_ref()
            .and_then(AreaCommand::entity_measurement)
        else {
            return CmdResult::ReportError(
                crate::t!("MEASUREGEOM: the selected object has no area.").into_owned(),
            );
        };
        let area_text = crate::entities::common::format_area(measured.area);
        let message = match measured.perimeter {
            Some(perimeter) if matches!(self.picked, Some(EntityType::Circle(_))) => t!(
                "Area = %{area},  Circumference = %{circumference}",
                area = area_text,
                circumference = crate::entities::common::format_length(perimeter)
            )
            .into_owned(),
            Some(perimeter) => Self::area_message(measured.area, perimeter),
            None => t!("Area = %{area}", area = area_text).into_owned(),
        };
        self.picked = None;
        self.finish_run(Mode::Area, message, measured.area, measured.perimeter)
    }
}

impl CadCommand for MeasureGeomCommand {
    fn name(&self) -> &'static str {
        "MEASUREGEOM"
    }

    fn prompt(&self) -> String {
        match self.mode {
            Mode::Choose if self.choosing_mode => {
                t!("MEASUREGEOM  Always default to quick measure behavior? [Yes/No] <No>:")
                    .into_owned()
            }
            Mode::Choose => t!(
                "MEASUREGEOM  Enter an option [Distance/Radius/Angle/ARea/Volume/Quick/Mode/eXit] <%{default}>:",
                default = Self::mode_name(self.default_mode)
            )
            .into_owned(),
            Mode::Volume if self.height_step => t!("MEASUREGEOM  Specify height:").into_owned(),
            Mode::Volume if self.awaiting_object => t!("MEASUREGEOM  Select solid:").into_owned(),
            Mode::Volume if !self.points.is_empty() => t!(
                "MEASUREGEOM  Specify next corner point of base (%{n} picked, Enter for height):",
                n = self.points.len()
            )
            .into_owned(),
            Mode::Volume => match self.area_run {
                AreaRun::Single => t!(
                    "MEASUREGEOM  Specify first corner point or [Object/Add volume/Subtract volume/eXit] <Object>:"
                )
                .into_owned(),
                AreaRun::Add => {
                    t!("MEASUREGEOM  Specify first corner point or [Object/Subtract volume/eXit]:")
                        .into_owned()
                }
                AreaRun::Subtract => {
                    t!("MEASUREGEOM  Specify first corner point or [Object/Add volume/eXit]:")
                        .into_owned()
                }
            },
            Mode::Distance => {
                if self.points.is_empty() {
                    t!("MEASUREGEOM  Specify first point:").into_owned()
                } else {
                    t!("MEASUREGEOM  Specify second point:").into_owned()
                }
            }
            Mode::Area => {
                if self.awaiting_object {
                    t!("MEASUREGEOM  Select objects:").into_owned()
                } else if !self.points.is_empty() {
                    let n = self.points.len();
                    t!(
                        "MEASUREGEOM  Specify next point (%{n} picked, Enter to calculate):",
                        n = n
                    )
                    .into_owned()
                } else {
                    match self.area_run {
                        AreaRun::Single => t!(
                            "MEASUREGEOM  Specify first corner point or [Object/Add area/Subtract area/eXit] <Object>:"
                        )
                        .into_owned(),
                        AreaRun::Add => {
                            t!("MEASUREGEOM  Specify first corner point or [Object/Subtract area/eXit]:")
                                .into_owned()
                        }
                        AreaRun::Subtract => {
                            t!("MEASUREGEOM  Specify first corner point or [Object/Add area/eXit]:")
                                .into_owned()
                        }
                    }
                }
            }
            Mode::Angle => match self.points.len() {
                0 => t!("MEASUREGEOM  Specify vertex point:").into_owned(),
                1 => t!("MEASUREGEOM  Specify first ray point:").into_owned(),
                _ => t!("MEASUREGEOM  Specify second ray point:").into_owned(),
            },
            Mode::Radius => t!("MEASUREGEOM  Select arc or circle:").into_owned(),
        }
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn wants_text_input(&self) -> bool {
        match self.mode {
            Mode::Choose => true,
            Mode::Area | Mode::Volume => !self.awaiting_object,
            _ => false,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.mode, Mode::Area | Mode::Volume) && !self.awaiting_object
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.mode {
            Mode::Choose if self.choosing_mode => vec![
                CmdOption::new(t!("Yes").as_ref(), "Y"),
                CmdOption::new(t!("No").as_ref(), "N"),
            ],
            Mode::Choose => vec![
                CmdOption::new(t!("Distance").as_ref(), "D"),
                CmdOption::new(t!("Radius").as_ref(), "R"),
                CmdOption::new(t!("Angle").as_ref(), "A"),
                CmdOption::new(t!("ARea").as_ref(), "AR"),
                CmdOption::new(t!("Volume").as_ref(), "V"),
                CmdOption::new(t!("Quick").as_ref(), "Q"),
                CmdOption::new(t!("Mode").as_ref(), "M"),
                CmdOption::new(t!("eXit").as_ref(), "X"),
            ],
            Mode::Volume
                if self.points.is_empty() && !self.awaiting_object && !self.height_step =>
            {
                self.run_options(Mode::Volume)
            }
            Mode::Area if self.points.is_empty() && !self.awaiting_object => {
                self.run_options(Mode::Area)
            }
            _ => Vec::new(),
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.mode == Mode::Radius
            || (matches!(self.mode, Mode::Area | Mode::Volume) && self.awaiting_object)
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let token = text.trim().to_uppercase();
        match self.mode {
            Mode::Choose if self.choosing_mode => Some(self.answer_quick_default(&token)),
            Mode::Choose => Some(match token.as_str() {
                "D" | "DISTANCE" => self.start(Mode::Distance),
                "R" | "RADIUS" => self.start(Mode::Radius),
                "A" | "ANGLE" => self.start(Mode::Angle),
                "AR" | "AREA" => self.start(Mode::Area),
                "X" | "EXIT" => CmdResult::Cancel,
                "V" | "VOLUME" => self.start(Mode::Volume),
                "Q" | "QUICK" => CmdResult::ReportError(
                    t!("MEASUREGEOM: %{option} is not available yet.", option = "Quick")
                        .into_owned(),
                ),
                "M" | "MODE" => {
                    self.choosing_mode = true;
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError(
                    t!("MEASUREGEOM: enter D (Distance), R (Radius), A (Angle), AR (ARea) or X (eXit).")
                        .into_owned(),
                ),
            }),
            // At the ARea corner prompt a keyword is an option; anything else is
            // left to the point resolver.
            Mode::Area if !self.awaiting_object && self.points.is_empty() => {
                self.run_option(&token, Mode::Area)
            }
            // The height is typed; the number is read from the text as typed.
            Mode::Volume if self.height_step => Some(self.finish_volume(text.trim())),
            // Object, Add, Subtract and eXit are the options of the first corner
            // prompt; a corner typed as coordinates is left to the point resolver.
            Mode::Volume if !self.awaiting_object && self.points.is_empty() => {
                self.run_option(&token, Mode::Volume)
            }
            _ => None,
        }
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        if self.mode == Mode::Area && self.awaiting_object {
            return self.measure_object();
        }
        if self.mode == Mode::Volume && self.awaiting_object {
            return self.measure_volume_object();
        }
        match self.picked.as_ref().and_then(Self::radius_of) {
            Some(radius) => {
                let diameter = radius * 2.0;
                let radius_s = crate::entities::common::format_length(radius);
                let diameter_s = crate::entities::common::format_length(diameter);
                let message = t!(
                    "Radius = %{radius},  Diameter = %{diameter}",
                    radius = radius_s,
                    diameter = diameter_s
                )
                .into_owned();
                self.picked = None;
                self.to_options(Mode::Radius);
                CmdResult::ReportMeasurement(message)
            }
            // Picked something that is not a circle or arc: refused, and asked again.
            None => CmdResult::ReportError(
                crate::t!("MEASUREGEOM: pick an arc or circle.").into_owned(),
            ),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.mode {
            Mode::Distance => {
                self.points.push(pt);
                if self.points.len() == 2 {
                    let message = distance_readout(self.plane, self.points[0], self.points[1]);
                    self.to_options(Mode::Distance);
                    CmdResult::ReportMeasurement(message)
                } else {
                    CmdResult::NeedPoint
                }
            }
            Mode::Angle => {
                self.points.push(pt);
                if self.points.len() == 3 {
                    let message = Self::angle_msg(self.points[0], self.points[1], self.points[2]);
                    self.to_options(Mode::Angle);
                    CmdResult::ReportMeasurement(message)
                } else {
                    CmdResult::NeedPoint
                }
            }
            Mode::Area if self.awaiting_object => CmdResult::ReportError(
                crate::t!("MEASUREGEOM: pick an object, or press Enter to go back.").into_owned(),
            ),
            Mode::Area => {
                if let Some(refusal) = refuse_off_plane_corner(self.plane, &self.points, pt) {
                    return refusal;
                }
                self.points.push(pt);
                CmdResult::NeedPoint
            }
            Mode::Volume if self.height_step => CmdResult::ReportError(
                crate::t!("MEASUREGEOM: type the height of the volume.").into_owned(),
            ),
            Mode::Volume if self.awaiting_object => CmdResult::ReportError(
                crate::t!("MEASUREGEOM: pick a solid, or press Enter to go back.").into_owned(),
            ),
            Mode::Volume => {
                self.points.push(pt);
                CmdResult::NeedPoint
            }
            // Choose / Radius do not take point picks.
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.mode {
            // Enter repeats the mode the prompt offers.
            Mode::Choose => {
                // Enter at the Mode prompt keeps the mode it offers.
                if self.choosing_mode {
                    self.choosing_mode = false;
                    return CmdResult::NeedPoint;
                }
                let mode = self.default_mode;
                self.start(mode)
            }
            Mode::Volume => {
                if self.height_step {
                    return CmdResult::ReportError(
                        crate::t!("MEASUREGEOM: type the height of the volume.").into_owned(),
                    );
                }
                if self.awaiting_object {
                    self.awaiting_object = false;
                    return CmdResult::NeedPoint;
                }
                if self.points.is_empty() {
                    // Object is the default at the first Volume prompt, as at ARea;
                    // a run of Add or Subtract volume ends on Enter, as ARea does.
                    if self.area_run != AreaRun::Single {
                        self.to_options(Mode::Volume);
                        return CmdResult::NeedPoint;
                    }
                    self.awaiting_object = true;
                    return CmdResult::NeedPoint;
                }
                if self.points.len() < 3 {
                    return CmdResult::ReportError(crate::tf!(
                        "MEASUREGEOM: a base needs at least 3 corner points; {count} picked so far.",
                        count = self.points.len()
                    )
                    .into_owned());
                }
                self.height_step = true;
                CmdResult::NeedPoint
            }
            Mode::Area => {
                if self.awaiting_object {
                    self.awaiting_object = false;
                    return CmdResult::NeedPoint;
                }
                if !self.points.is_empty() {
                    return self.finish_polygon();
                }
                match self.area_run {
                    // Object is the default at the ARea prompt.
                    AreaRun::Single => {
                        self.awaiting_object = true;
                        CmdResult::NeedPoint
                    }
                    AreaRun::Add | AreaRun::Subtract => {
                        self.to_options(Mode::Area);
                        CmdResult::NeedPoint
                    }
                }
            }
            // Enter before the points of a distance or angle returns to the options.
            _ => {
                self.to_options(self.default_mode);
                CmdResult::NeedPoint
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        match self.mode {
            Mode::Distance | Mode::Angle => {
                if self.points.is_empty() {
                    return None;
                }
                let mut pts: Vec<[f64; 3]> = self.points.iter().map(|p| p.to_array()).collect();
                pts.push(pt.to_array());
                Some(Self::preview_wire("measuregeom_preview", pts))
            }
            Mode::Area => {
                if self.points.is_empty() {
                    return None;
                }
                let mut pts: Vec<[f64; 3]> = self.points.iter().map(|p| p.to_array()).collect();
                pts.push(pt.to_array());
                pts.push(self.points[0].to_array());
                Some(Self::preview_wire("measuregeom_preview", pts))
            }
            _ => None,
        }
    }
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["MEASUREGEOM", "MEA"]
}); // MeasureGeomCommand

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn survey_distance_angle_and_area_previews_keep_the_measured_points() {
        let base = DVec3::new(512345.678, 3456789.123, 0.0);
        let east = base + DVec3::X * 3.0;
        let north = base + DVec3::Y * 4.0;
        for mode in ["D", "A", "AR"] {
            let mut command = MeasureGeomCommand::new();
            assert!(matches!(
                command.on_text_input(mode),
                Some(CmdResult::NeedPoint)
            ));
            assert!(matches!(command.on_point(base), CmdResult::NeedPoint));
            let cursor = if mode == "D" {
                east
            } else {
                assert!(matches!(command.on_point(east), CmdResult::NeedPoint));
                north
            };
            let preview = command.on_mouse_move(cursor).expect("measurement preview");
            let source = match mode {
                "D" => vec![base, east],
                "A" => vec![base, east, north],
                _ => vec![base, east, north, base],
            };
            assert_eq!(preview.points.len(), source.len());
            assert_eq!(preview.points_low.len(), source.len());
            for ((high, low), expected) in
                preview.points.iter().zip(&preview.points_low).zip(source)
            {
                let shown =
                    DVec3::from_array(high.map(f64::from)) + DVec3::from_array(low.map(f64::from));
                assert!(shown.abs_diff_eq(expected, 1e-6));
            }
            let result = command.on_point(cursor);
            let result = if mode == "AR" {
                assert!(matches!(result, CmdResult::NeedPoint));
                command.on_enter()
            } else {
                result
            };
            assert!(matches!(result, CmdResult::ReportMeasurement(_)));
        }
    }

    #[test]
    fn area_enter_with_too_few_points_says_how_many_are_needed() {
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("AR");
        cmd.on_point(DVec3::new(0.0, 0.0, 0.0));
        cmd.on_point(DVec3::new(10.0, 0.0, 0.0));
        let CmdResult::ReportError(message) = cmd.on_enter() else {
            panic!("an area of two points is refused with a message");
        };
        assert!(message.contains("3 points"), "{message}");
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 10.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(
            cmd.on_point(DVec3::new(0.0, 10.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(cmd.on_enter(), CmdResult::ReportMeasurement(_)));
    }

    /// Unknown text at the opening option prompt is refused with the options
    /// named, and the prompt stays up for another try.
    #[test]
    fn unknown_option_at_the_opening_prompt_names_the_options() {
        let mut cmd = MeasureGeomCommand::new();
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown option is refused with a message");
        };
        assert!(
            message.contains("Distance") && message.contains("ARea"),
            "{message}"
        );
        assert!(matches!(cmd.on_text_input("D"), Some(CmdResult::NeedPoint)));
    }

    /// Once a mode is chosen, a coordinate at its point prompt is left to the
    /// app's point resolver.
    #[test]
    fn a_coordinate_at_a_measure_point_prompt_is_left_to_the_point_resolver() {
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("D");
        assert!(cmd.on_text_input("0,0").is_none());
    }

    /// The measurement a mode completes with, and the mode the option prompt
    /// offers next.
    fn picked(mode: &str, points: &[DVec3]) -> (String, Mode) {
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input(mode);
        let mut last = CmdResult::NeedPoint;
        for point in points {
            last = cmd.on_point(*point);
        }
        match last {
            CmdResult::ReportMeasurement(message) | CmdResult::Measurement(message) => {
                (message, cmd.default_mode)
            }
            _ => panic!("the measurement completes"),
        }
    }

    #[test]
    fn angle_readout_follows_the_drawing_angle_units() {
        crate::entities::common::set_unit_context(crate::entities::common::UnitContext {
            lunits: 2,
            luprec: 4,
            aunits: 1,
            auprec: 0,
            angbase: 0.0,
            angdir_cw: false,
        });
        let (message, _) = picked(
            "A",
            &[
                DVec3::ZERO,
                DVec3::new(10.0, 0.0, 0.0),
                DVec3::new(0.0, 10.0, 0.0),
            ],
        );
        assert!(
            message.contains("Angle = 90d0'0\""),
            "DMS angle in '{message}'"
        );
        assert!(
            !message.contains('°'),
            "no hard-coded degree mark in '{message}'"
        );
    }

    #[test]
    fn distance_readout_follows_the_drawing_angle_units() {
        crate::entities::common::set_unit_context(crate::entities::common::UnitContext {
            lunits: 2,
            luprec: 4,
            aunits: 2,
            auprec: 2,
            angbase: 0.0,
            angdir_cw: false,
        });
        let (message, _) = picked("D", &[DVec3::ZERO, DVec3::new(10.0, 10.0, 0.0)]);
        assert!(
            message.contains("Angle in XY Plane = 50.00g"),
            "grads angle in '{message}'"
        );
    }

    /// A completed distance hands the option prompt back, offering Distance.
    #[test]
    fn a_completed_distance_returns_to_the_option_prompt_with_distance_as_the_default() {
        let (_, default) = picked("D", &[DVec3::ZERO, DVec3::new(3.0, 4.0, 0.0)]);
        assert!(default == Mode::Distance);
    }

    /// Typed M asks the quick-measure question, as AutoCAD does; No keeps the option
    /// prompt and its default.
    #[test]
    fn mode_asks_the_quick_default_question_and_no_keeps_the_option_prompt() {
        let mut cmd = MeasureGeomCommand::new();
        assert!(matches!(cmd.on_text_input("M"), Some(CmdResult::NeedPoint)));
        assert_eq!(
            cmd.prompt(),
            "MEASUREGEOM  Always default to quick measure behavior? [Yes/No] <No>:"
        );
        assert!(matches!(cmd.on_text_input("N"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().contains("<Distance>"), "{}", cmd.prompt());
        assert!(cmd.prompt().contains("eXit"), "{}", cmd.prompt());
    }

    /// Enter at the quick-default question is No: the option prompt comes back.
    #[test]
    fn enter_at_the_quick_default_question_is_no() {
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("M");
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        assert!(cmd.prompt().contains("<Distance>"), "{}", cmd.prompt());
    }

    /// Yes needs Quick, which is not built: it is refused by name and the question
    /// stays up with the answer still No.
    #[test]
    fn yes_at_the_quick_default_question_is_refused_by_name() {
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("M");
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("Y") else {
            panic!("Yes is refused with a message");
        };
        assert!(
            message.contains("Quick") && message.contains("not available"),
            "{message}"
        );
        assert!(
            cmd.prompt().contains("quick measure behavior?"),
            "{}",
            cmd.prompt()
        );
    }

    /// The default the option prompt offers is the mode used last: a radius
    /// measurement hands Radius back.
    #[test]
    fn a_radius_measurement_hands_radius_back_as_the_default() {
        use codec::entities::Circle;

        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("R");
        let mut circle = Circle::default();
        circle.radius = 2.0;
        cmd.inject_picked_entity(EntityType::Circle(circle));
        let CmdResult::ReportMeasurement(message) = cmd.on_entity_pick(Handle::new(7), DVec3::ZERO)
        else {
            panic!("the circle is measured");
        };
        assert!(message.contains("Radius"), "{message}");
        assert!(cmd.prompt().contains("<Radius>"), "{}", cmd.prompt());
    }

    /// Quick (a cursor readout) is not built yet and is refused by name.
    #[test]
    fn quick_is_still_refused_by_name() {
        let mut cmd = MeasureGeomCommand::new();
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("Q") else {
            panic!("Quick is refused with a message");
        };
        assert!(
            message.contains("Quick") && message.contains("not available"),
            "{message}"
        );
    }

    /// VOLUME takes the corners of a base, then a typed height: the base area times
    /// the height. Enter with fewer than three corners asks for more.
    #[test]
    fn volume_of_a_rectangular_base_times_a_typed_height() {
        use crate::entities::common::{set_unit_context, UnitContext};
        set_unit_context(UnitContext {
            lunits: 2,
            luprec: 4,
            aunits: 0,
            auprec: 4,
            angbase: 0.0,
            angdir_cw: false,
        });
        let mut cmd = MeasureGeomCommand::new();
        assert!(matches!(cmd.on_text_input("V"), Some(CmdResult::NeedPoint)));
        assert_eq!(
            cmd.prompt(),
            "MEASUREGEOM  Specify first corner point or [Object/Add volume/Subtract volume/eXit] <Object>:"
        );
        assert!(matches!(
            cmd.on_point(DVec3::new(0.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 0.0, 0.0)),
            CmdResult::NeedPoint
        ));
        let CmdResult::ReportError(message) = cmd.on_enter() else {
            panic!("two corners are not a base");
        };
        assert!(message.contains("at least 3 corner points"), "{message}");
        assert!(matches!(
            cmd.on_point(DVec3::new(10.0, 5.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(
            cmd.on_point(DVec3::new(0.0, 5.0, 0.0)),
            CmdResult::NeedPoint
        ));
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        assert!(cmd.prompt().contains("Specify height"), "{}", cmd.prompt());
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("tall") else {
            panic!("a height that is not a number is refused");
        };
        assert!(message.contains("height must be a number"), "{message}");
        let Some(CmdResult::ReportMeasurement(message)) = cmd.on_text_input("3") else {
            panic!("the volume is reported");
        };
        assert_eq!(message, "Volume = 150.0000");
        assert!(cmd.prompt().contains("<Volume>"), "{}", cmd.prompt());
    }

    /// Add volume and Subtract volume keep a running total until eXit, and the
    /// corner prompt comes back after each volume without the option that is
    /// already running.
    #[test]
    fn add_and_subtract_volume_keep_a_running_total_until_exit() {
        use crate::entities::common::{set_unit_context, UnitContext};
        set_unit_context(UnitContext {
            lunits: 2,
            luprec: 4,
            aunits: 0,
            auprec: 4,
            angbase: 0.0,
            angdir_cw: false,
        });
        let mut cmd = MeasureGeomCommand::new();
        cmd.on_text_input("V");
        cmd.on_text_input("A");
        assert_eq!(
            cmd.prompt(),
            "MEASUREGEOM  Specify first corner point or [Object/Subtract volume/eXit]:"
        );
        let base = |w: f64, h: f64| {
            [
                DVec3::new(0.0, 0.0, 0.0),
                DVec3::new(w, 0.0, 0.0),
                DVec3::new(w, h, 0.0),
                DVec3::new(0.0, h, 0.0),
            ]
        };
        for corner in base(10.0, 5.0) {
            cmd.on_point(corner);
        }
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        let Some(CmdResult::ReportMeasurement(message)) = cmd.on_text_input("3") else {
            panic!("the first volume is reported");
        };
        assert_eq!(message, "Volume = 150.0000\nTotal volume = 150.0000");
        assert_eq!(
            cmd.prompt(),
            "MEASUREGEOM  Specify first corner point or [Object/Subtract volume/eXit]:"
        );

        cmd.on_text_input("S");
        assert_eq!(
            cmd.prompt(),
            "MEASUREGEOM  Specify first corner point or [Object/Add volume/eXit]:"
        );
        for corner in base(2.0, 5.0) {
            cmd.on_point(corner);
        }
        assert!(matches!(cmd.on_enter(), CmdResult::NeedPoint));
        let Some(CmdResult::ReportMeasurement(message)) = cmd.on_text_input("1") else {
            panic!("the subtracted volume is reported");
        };
        assert_eq!(message, "Volume = 10.0000\nTotal volume = 140.0000");

        assert!(matches!(cmd.on_text_input("X"), Some(CmdResult::NeedPoint)));
        assert!(cmd.prompt().contains("<Volume>"), "{}", cmd.prompt());
    }

    /// In Radius mode a pick that is neither an arc nor a circle is refused by
    /// name, and the Radius prompt stays up for another pick.
    #[test]
    fn radius_refuses_a_pick_that_is_not_an_arc_or_circle_and_asks_again() {
        use codec::entities::{Circle, Line};
        use codec::types::Vector3;

        let mut cmd = MeasureGeomCommand::in_radius_mode();
        cmd.inject_picked_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(5.0, 0.0, 0.0),
        )));
        let CmdResult::ReportError(message) = cmd.on_entity_pick(Handle::new(9), DVec3::ZERO)
        else {
            panic!("a line is refused with a message");
        };
        assert!(message.contains("arc or circle"), "{message}");
        assert!(cmd.prompt().contains("arc or circle"), "{}", cmd.prompt());

        let mut circle = Circle::default();
        circle.radius = 2.0;
        cmd.inject_picked_entity(EntityType::Circle(circle));
        assert!(matches!(
            cmd.on_entity_pick(Handle::new(10), DVec3::ZERO),
            CmdResult::ReportMeasurement(_)
        ));
    }
}
