// LENGTHEN command — extend or trim a Line or Arc by a specified delta or total.
//
// Choose an option, enter its value, then pick objects repeatedly:
//   DE <value>   — extend by delta (positive extends, negative trims)
//   TO <value>   — set total length (Line) or arc length (Arc)
//   P <pct>      — change by percentage (100 = no change, 150 = +50%)
//
// The entity is modified at whichever end is closest to the pick point.

use crate::modules::draw::modify::spline_ops::SplineFrame;
use codec::entities::{
    Spline as SplineEnt,
};
use kernel::geom2d::Curve;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::{DVec3, Vec3};
use crate::t;

use crate::command::{CadCommand, CmdResult};


pub struct LengthenCommand {
    state: LenState,
    picked: Option<EntityType>,
    measurement: Option<f64>,
    edits: usize,
}

#[derive(Clone, Copy)]
enum ValueMode { Delta, Total, Percent, DeltaAngle, TotalAngle, Dynamic }

struct LengthenDefaults { mode: ValueMode, delta: f64, total: f64, percent: f64, delta_angle: f64, total_angle: f64 }
static LENGTHEN_DEFAULTS: std::sync::Mutex<LengthenDefaults> = std::sync::Mutex::new(
    LengthenDefaults { mode: ValueMode::Total, delta: 0.0, total: 1.0, percent: 100.0, delta_angle: 0.0, total_angle: 180.0 }
);

enum LenState {
    ChooseMode,
    Value(ValueMode),
    Apply(LenMode),
    DynamicPick,
    DynamicPoint { handle: Handle, entity: EntityType, pick: DVec3 },
}

impl LengthenCommand {
    pub fn new() -> Self {
        Self { state: LenState::ChooseMode, picked: None, measurement: None, edits: 0 }
    }
}

impl CadCommand for LengthenCommand {
    fn name(&self) -> &'static str { "LENGTHEN" }

    fn prompt(&self) -> String {
        match &self.state {
            LenState::ChooseMode => {
                let prompt = t!("LENGTHEN  Select an object to measure or [Delta/Percent/Total/Dynamic]:");
                self.measurement.map_or_else(|| prompt.to_string(), |length| format!("Length: {length:.4}  {prompt}"))
            }
            LenState::Value(ValueMode::Delta) => format!("LENGTHEN  Enter delta length <{}>:", LENGTHEN_DEFAULTS.lock().unwrap().delta),
            LenState::Value(ValueMode::Total) => format!("LENGTHEN  Enter total length <{}>:", LENGTHEN_DEFAULTS.lock().unwrap().total),
            LenState::Value(ValueMode::Percent) => format!("LENGTHEN  Enter percentage length <{}>:", LENGTHEN_DEFAULTS.lock().unwrap().percent),
            LenState::Value(ValueMode::DeltaAngle) => format!(
                "LENGTHEN  Enter delta angle <{}>:",
                crate::entities::common::format_angle(
                    LENGTHEN_DEFAULTS.lock().unwrap().delta_angle.to_radians(),
                )
            ),
            LenState::Value(ValueMode::TotalAngle) => format!(
                "LENGTHEN  Enter total angle <{}>:",
                crate::entities::common::format_angle(
                    LENGTHEN_DEFAULTS.lock().unwrap().total_angle.to_radians(),
                )
            ),
            LenState::DynamicPoint { .. } => "LENGTHEN  Specify new end point:".into(),
            LenState::Apply(_) | LenState::DynamicPick | LenState::Value(ValueMode::Dynamic) => t!("LENGTHEN  Select an object to change or [Undo]:").into_owned(),
        }
    }

    fn options(&self) -> Vec<crate::command::CmdOption> {
        use crate::command::CmdOption;
        match self.state {
            LenState::ChooseMode => vec![CmdOption::new("Delta", "DE"), CmdOption::new("Percent", "P"), CmdOption::new("Total", "TO"), CmdOption::new("Dynamic", "DY")],
            LenState::Value(ValueMode::Delta | ValueMode::Total) => vec![CmdOption::new("Angle", "A")],
            LenState::Apply(_) | LenState::DynamicPick => vec![CmdOption::new("Undo", "U")],
            _ => Vec::new(),
        }
    }

    fn needs_entity_pick(&self) -> bool { matches!(self.state, LenState::ChooseMode | LenState::Apply(_) | LenState::DynamicPick) }
    fn pick_edits_object(&self) -> bool { matches!(self.state, LenState::Apply(_) | LenState::DynamicPick) }
    fn inject_before_entity_pick(&self) -> bool { true }
    fn inject_picked_entity(&mut self, entity: EntityType) { self.picked = Some(entity); }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() { return CmdResult::NeedPoint; }
        let Some(entity) = self.picked.take() else { return CmdResult::NeedPoint; };
        if let Some(message) = unsupported_reason(&entity) {
            return CmdResult::ReportError(message);
        }
        match &self.state {
            LenState::ChooseMode => {
                self.measurement = crate::entities::curve::entity_curve(&entity)
                    .map(|curve| curve.curve.length()).filter(|length| length.is_finite());
                CmdResult::NeedPoint
            }
            LenState::Apply(mode) => match lengthen_entity_precise(&entity, pt, mode) {
                Some(replacement) => CmdResult::ReplaceManyContinue(vec![(handle, vec![replacement])]),
                None => {
                    let kind = crate::entities::names::ui_name(&entity);
                    if matches!(entity, EntityType::Spline(_)) {
                        // A spline can only be shortened here; extending it past its
                        // control polygon is not implemented, and the message says so.
                        return CmdResult::ReportError(
                            crate::t!("LENGTHEN: a spline can only be shortened, not extended; nothing changed.")
                                .into_owned(),
                        );
                    }
                    CmdResult::ReportError(crate::tf!(
                        "LENGTHEN: this {kind} cannot be changed by that value; nothing changed.", kind = kind
                    ).into_owned())
                }
            },
            LenState::DynamicPick if matches!(entity, EntityType::Line(_) | EntityType::Arc(_) | EntityType::Ellipse(_)) => {
                self.state = LenState::DynamicPoint { handle, entity, pick: pt };
                CmdResult::NeedPoint
            }
            LenState::DynamicPick => {
                let kind = crate::entities::names::ui_name(&entity);
                CmdResult::ReportError(crate::tf!(
                    "LENGTHEN: Dynamic works on lines, arcs and ellipses; this {kind} cannot be lengthened that way.", kind = kind
                ).into_owned())
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_entity_replaced(&mut self, _old: Handle, _new_handles: &[Handle]) { self.edits += 1; }
    fn wants_text_input(&self) -> bool { true }
    fn dyn_commit_as_text(&self) -> bool { matches!(self.state, LenState::Value(_)) }
    fn dyn_field(&self) -> crate::command::DynField {
        if matches!(self.state, LenState::Value(ValueMode::DeltaAngle | ValueMode::TotalAngle)) { crate::command::DynField::Angle }
        else if matches!(self.state, LenState::Value(_)) { crate::command::DynField::Scalar }
        else { crate::command::DynField::Point }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if matches!(self.state, LenState::DynamicPoint { .. }) { return None; }
        let upper = text.trim().to_uppercase();
        if upper.is_empty() { return Some(self.on_enter()); }
        if matches!(self.state, LenState::Apply(_) | LenState::DynamicPick) {
            if matches!(upper.as_str(), "U" | "UNDO") {
                if self.edits == 0 {
                    return Some(CmdResult::ReportError(crate::t!("LENGTHEN: nothing to undo.").into_owned()));
                }
                self.edits -= 1;
                return Some(CmdResult::UndoDocument);
            }
            return Some(CmdResult::ReportError(
                crate::t!("LENGTHEN: pick an object to lengthen, or enter U to undo.").into_owned(),
            ));
        }
        if matches!(self.state, LenState::ChooseMode) {
            let mut parts = upper.split_whitespace();
            let mode = match parts.next().unwrap_or("") {
                "D" | "DE" | "DELTA" => ValueMode::Delta,
                "T" | "TO" | "TOTAL" => ValueMode::Total,
                "P" | "PERCENT" => ValueMode::Percent,
                "DY" | "DYNAMIC" => ValueMode::Dynamic,
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("LENGTHEN: enter Delta (D), Total (T), Percent (P) or Dynamic (DY).").into_owned(),
                    ))
                }
            };
            LENGTHEN_DEFAULTS.lock().unwrap().mode = mode;
            self.state = if matches!(mode, ValueMode::Dynamic) { LenState::DynamicPick } else { LenState::Value(mode) };
            if let Some(value) = parts.next() { return self.on_text_input(value); }
            return Some(CmdResult::NeedPoint);
        }
        let LenState::Value(mode) = self.state else { return Some(CmdResult::NeedPoint); };
        if matches!(upper.as_str(), "A" | "ANGLE") {
            self.state = match mode {
                ValueMode::Delta => LenState::Value(ValueMode::DeltaAngle),
                ValueMode::Total => LenState::Value(ValueMode::TotalAngle),
                _ => {
                    return Some(CmdResult::ReportError(
                        crate::t!("LENGTHEN: ANGLE applies to Delta and Total only.").into_owned(),
                    ))
                }
            };
            return Some(CmdResult::NeedPoint);
        }
        let angle_mode = matches!(mode, ValueMode::DeltaAngle | ValueMode::TotalAngle);
        let parsed = if angle_mode {
            crate::entities::common::parse_typed_angle(&upper).map(f64::to_degrees)
        } else {
            crate::entities::common::parse_typed_length(&upper)
        };
        let Some(value) = parsed.filter(|v| v.is_finite()) else {
            return Some(CmdResult::ReportError(
                crate::tf!(
                    "LENGTHEN: \"{text}\" is not a value for this step.",
                    text = text
                )
                .into_owned(),
            ));
        };
        if !matches!(mode, ValueMode::Delta | ValueMode::DeltaAngle) && value <= 0.0 {
            return Some(CmdResult::ReportError(
                crate::t!("LENGTHEN: enter a value greater than zero.").into_owned(),
            ));
        }
        if matches!(mode, ValueMode::TotalAngle) && value >= 360.0 {
            return Some(CmdResult::ReportError(
                crate::t!("LENGTHEN: a total angle must be less than 360 degrees.").into_owned(),
            ));
        }
        {
            let mut defaults = LENGTHEN_DEFAULTS.lock().unwrap();
            match mode { ValueMode::Delta => defaults.delta = value, ValueMode::Total => defaults.total = value, ValueMode::Percent => defaults.percent = value,
                ValueMode::DeltaAngle => defaults.delta_angle = value, ValueMode::TotalAngle => defaults.total_angle = value, ValueMode::Dynamic => {} }
        }
        self.state = LenState::Apply(match mode {
            ValueMode::Delta => LenMode::Delta(value),
            ValueMode::Total => LenMode::Total(value),
            ValueMode::Percent => LenMode::Percent(value),
            ValueMode::DeltaAngle => LenMode::DeltaAngle(value.to_radians()),
            ValueMode::TotalAngle => LenMode::TotalAngle(value.to_radians()),
            ValueMode::Dynamic => return Some(CmdResult::NeedPoint),
        });
        Some(CmdResult::NeedPoint)
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if let LenState::DynamicPoint { handle, entity, pick } = &self.state {
            if let Some(replacement) = lengthen_entity_precise(entity, *pick, &LenMode::Dynamic(pt)) {
                let handle = *handle;
                self.state = LenState::DynamicPick;
                return CmdResult::ReplaceManyContinue(vec![(handle, vec![replacement])]);
            }
        }
        CmdResult::NeedPoint
    }
    fn on_mouse_move(&mut self, pt: DVec3) -> Option<crate::scene::model::wire_model::WireModel> {
        let LenState::DynamicPoint { entity, pick, .. } = &self.state else { return None; };
        let replacement = lengthen_entity_precise(entity, *pick, &LenMode::Dynamic(pt))?;
        let curve = crate::entities::curve::entity_curve(&replacement)?;
        let points = crate::entities::curve::curve_points(&curve);
        Some(crate::scene::model::wire_model::WireModel::solid_f64(
            "lengthen_dynamic_preview".into(), points,
            crate::scene::model::wire_model::WireModel::PREVIEW, false,
        ))
    }
    fn on_enter(&mut self) -> CmdResult {
        match self.state {
            LenState::ChooseMode => {
                let mode = LENGTHEN_DEFAULTS.lock().unwrap().mode;
                self.state = if matches!(mode, ValueMode::Dynamic) { LenState::DynamicPick } else { LenState::Value(mode) };
                CmdResult::NeedPoint
            }
            LenState::Value(mode) => {
                let value = {
                    let defaults = LENGTHEN_DEFAULTS.lock().unwrap();
                    match mode { ValueMode::Delta => defaults.delta, ValueMode::Total => defaults.total, ValueMode::Percent => defaults.percent,
                        ValueMode::DeltaAngle => defaults.delta_angle, ValueMode::TotalAngle => defaults.total_angle, ValueMode::Dynamic => 0.0 }
                };
                let text = if matches!(mode, ValueMode::DeltaAngle | ValueMode::TotalAngle) {
                    format!("{value}d")
                } else {
                    value.to_string()
                };
                self.on_text_input(&text).unwrap_or(CmdResult::NeedPoint)
            }
            _ => CmdResult::Cancel,
        }
    }
}
/// Why LENGTHEN cannot take `entity`, as a command-line message; `None` when
/// it can. Checked at the pick, so an unsupported object is named there and
/// never reaches a value prompt.
fn unsupported_reason(entity: &EntityType) -> Option<String> {
    match entity {
        EntityType::Line(_)
        | EntityType::Arc(_)
        | EntityType::Ellipse(_)
        | EntityType::Spline(_)
        | EntityType::LwPolyline(_) => None,
        other => {
            let kind = crate::entities::names::ui_name(other);
            Some(crate::tf!(
                "LENGTHEN: {kind} objects cannot be lengthened; select a line, arc, ellipse, spline or polyline.", kind = kind
            )
            .into_owned())
        }
    }
}

// ── Mode enum (also used in CmdResult) ────────────────────────────────────

#[derive(Clone)]
pub enum LenMode {
    Delta(f64),
    Total(f64),
    Percent(f64),
    DeltaAngle(f64),
    TotalAngle(f64),
    Dynamic(DVec3),
}

// ── Geometry ───────────────────────────────────────────────────────────────

/// Apply LENGTHEN to a Line, Arc, Ellipse, or Spline.
/// `pick_pt` determines which end to extend/trim (closest end is modified).
pub fn lengthen_entity(entity: &EntityType, pick_pt: Vec3, mode: &LenMode) -> Option<EntityType> {
    lengthen_entity_precise(entity, pick_pt.as_dvec3(), mode)
}

fn lengthen_entity_precise(entity: &EntityType, pick: DVec3, mode: &LenMode) -> Option<EntityType> {
    use kernel::space::lengthen::{LengthChange, lengthen_line, lengthen_arc};
    let change = match mode {
        LenMode::Delta(value) => LengthChange::Delta(*value),
        LenMode::Total(value) => LengthChange::Total(*value),
        LenMode::Percent(value) => LengthChange::Percent(*value),
        LenMode::DeltaAngle(value) => LengthChange::DeltaAngle(*value),
        LenMode::TotalAngle(value) => LengthChange::TotalAngle(*value),
        LenMode::Dynamic(point) => LengthChange::Dynamic(point.to_array()),
    };
    match entity {
        EntityType::Line(line) => {
            let [start, end] = lengthen_line(
                [line.start.x, line.start.y, line.start.z],
                [line.end.x, line.end.y, line.end.z], pick.to_array(), change)?;
            let mut result = line.clone();
            result.common.handle = Handle::NULL;
            result.start = Vector3::new(start[0], start[1], start[2]);
            result.end = Vector3::new(end[0], end[1], end[2]);
            Some(EntityType::Line(result))
        }
        EntityType::Arc(arc) => {
            let (start, end) = lengthen_arc(&crate::entities::curve::arc_curve(arc), pick.to_array(), change)?;
            let mut result = arc.clone();
            result.common.handle = Handle::NULL;
            result.start_angle = start;
            result.end_angle = end;
            Some(EntityType::Arc(result))
        }
        EntityType::Ellipse(ellipse) => {
            let curve = crate::entities::curve::ellipse_curve(ellipse)?;
            let (start, end) = kernel::space::lengthen::lengthen_ellipse(&curve, pick.to_array(), change)?;
            let mut result = ellipse.clone();
            result.start_parameter = start;
            result.end_parameter = end;
            Some(EntityType::Ellipse(result))
        }
        EntityType::Spline(s) => lengthen_spline(s, pick.as_vec3(), mode),
        EntityType::LwPolyline(polyline) => {
            let curve = crate::entities::curve::lwpolyline_curve(polyline)?;
            let vertices = kernel::space::lengthen::lengthen_polyline(&curve, pick.to_array(), change)?;
            let mut result = polyline.clone();
            result.vertices = vertices.into_iter().map(|vertex| {
                let mut value = polyline.vertices[vertex.source].clone();
                value.location.x = vertex.position[0];
                value.location.y = vertex.position[1];
                value.bulge = vertex.bulge;
                let width_delta = value.end_width - value.start_width;
                value.end_width = value.start_width + width_delta * vertex.end_fraction;
                value.start_width += width_delta * vertex.start_fraction;
                value
            }).collect();
            if result.vertices.iter().any(|v| !v.start_width.is_finite() || !v.end_width.is_finite()
                || v.start_width < 0.0 || v.end_width < 0.0) { return None; }
            Some(EntityType::LwPolyline(result))
        }
        _ => None,
    }
}

fn apply_mode(current: f64, mode: &LenMode) -> Option<f64> {
    match mode {
        LenMode::Delta(d) => Some(current + d),
        LenMode::Total(t) => Some(*t),
        LenMode::Percent(p) => Some(current * p / 100.0),
        _ => None,
    }
}

/// The spline grown at one end along the continuation of its end polynomial
/// until its length is `target`. The growth is solved on the curve's own length:
/// the search doubles until it is long enough, then bisects, so the result has
/// the requested length rather than an estimate of it.
fn extended_to_length(
    frame: &SplineFrame,
    template: &SplineEnt,
    at_end: bool,
    target: f64,
) -> Option<SplineEnt> {
    let base = if at_end {
        frame.curve.clone()
    } else {
        frame.curve.reversed()
    };
    let (_, t1) = base.domain();
    let tangent = base.derivative_at_knot(t1);
    let speed = tangent[0].hypot(tangent[1]);
    if !(speed.is_finite() && speed > 1e-12) {
        return None;
    }
    let length_with = |grow: f64| -> Option<f64> {
        let grown = base.extended_end(grow)?;
        Some(Curve::Nurbs(grown).length())
    };
    // Growth is in knot units; the speed at the end converts the distance still
    // to be added into a first guess.
    let current = Curve::Nurbs(base.clone()).length();
    let mut hi = (target - current) / speed;
    let mut doublings = 0u32;
    while length_with(hi)? < target {
        hi *= 2.0;
        doublings += 1;
        if doublings > EXTEND_SEARCH_DOUBLINGS {
            return None;
        }
    }
    let mut lo = 0.0;
    for _ in 0..200 {
        let mid = 0.5 * (lo + hi);
        if length_with(mid)? < target {
            lo = mid;
        } else {
            hi = mid;
        }
        if hi - lo <= 1e-13 * hi {
            break;
        }
    }
    let grown = base.extended_end(hi)?;
    let kept = if at_end { grown } else { grown.reversed() };
    Some(frame.lift(&kept, template))
}

/// How many times the search for a longer spline doubles its first guess before
/// it gives up.
const EXTEND_SEARCH_DOUBLINGS: u32 = 60;

fn lengthen_spline(spl: &SplineEnt, pick_pt: Vec3, mode: &LenMode) -> Option<EntityType> {
    // Measured and cut in the spline's own plane, so a spline off the drawing
    // plane keeps its true shape.
    let frame = SplineFrame::of(spl)?;
    let nurbs = frame.curve.clone();
    let (t0, t1) = nurbs.domain();
    if (t1 - t0).abs() < 1e-12 {
        return None;
    }
    let curve = Curve::Nurbs(nurbs.clone());
    let arc_len = curve.length();
    if arc_len < 1e-10 {
        return None;
    }
    let new_len = apply_mode(arc_len, mode)?;
    if new_len < 1e-10 || new_len == arc_len {
        return None;
    }

    let p_start = nurbs.point_at_knot(t0);
    let p_end = nurbs.point_at_knot(t1);
    let pick = frame.plane.project([pick_pt.x as f64, pick_pt.y as f64, pick_pt.z as f64])?;
    let (px, py) = (pick[0], pick[1]);
    let extend_end = (p_end[0] - px).hypot(p_end[1] - py)
        <= (p_start[0] - px).hypot(p_start[1] - py);

    if new_len > arc_len {
        // A longer spline continues its own end polynomial past the picked end.
        // A closed spline has no end to continue.
        if spl.flags.closed || spl.flags.periodic {
            return None;
        }
        return extended_to_length(&frame, spl, extend_end, new_len).map(EntityType::Spline);
    }

    // Where to cut, by distance along the curve rather than by a bisection
    // over repeated chord sums. Keeping the head means cutting `new_len` from
    // the start; keeping the tail means cutting what is left over.
    let along = if extend_end {
        new_len
    } else {
        arc_len - new_len
    };
    let at = curve.parameter_at_distance(along);
    let cut = (t0 + at * (t1 - t0)).clamp(t0 + 1e-10, t1 - 1e-10);
    let (left, right) = frame.cut(spl, cut)?;
    Some(EntityType::Spline(if extend_end { left } else { right }))
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["LENGTHEN"] });  // LengthenCommand

#[cfg(test)]
mod tests {
    use super::*;

    fn spatial_line() -> EntityType {
        EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 4.0),
        ))
    }

    #[test]
    fn repeated_delta_edits_offer_one_undo_per_replacement() {
        let handle = Handle::new(11);
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DE 2"), Some(CmdResult::NeedPoint)));

        for _ in 0..2 {
            command.inject_picked_entity(spatial_line());
            let CmdResult::ReplaceManyContinue(replacements) =
                command.on_entity_pick(handle, DVec3::new(0.0, 0.0, 4.0))
            else {
                panic!("delta edit must replace the picked line");
            };
            let EntityType::Line(line) = &replacements[0].1[0] else {
                panic!("replacement must stay a line");
            };
            assert_eq!(line.end, Vector3::new(0.0, 0.0, 6.0));
            command.on_entity_replaced(handle, &[]);
        }

        assert!(matches!(command.on_text_input("U"), Some(CmdResult::UndoDocument)));
        assert!(matches!(command.on_text_input("U"), Some(CmdResult::UndoDocument)));
        assert!(matches!(command.on_text_input("U"), Some(CmdResult::ReportError(_))));
    }

    #[test]
    fn dynamic_line_endpoint_is_projected_onto_its_spatial_support() {
        let handle = Handle::new(12);
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DY"), Some(CmdResult::NeedPoint)));
        command.inject_picked_entity(spatial_line());
        assert!(matches!(
            command.on_entity_pick(handle, DVec3::new(0.0, 0.0, 4.0)),
            CmdResult::NeedPoint
        ));

        let CmdResult::ReplaceManyContinue(replacements) =
            command.on_point(DVec3::new(2.0, -3.0, 7.0))
        else {
            panic!("dynamic point must replace the line");
        };
        let EntityType::Line(line) = &replacements[0].1[0] else {
            panic!("replacement must stay a line");
        };
        assert_eq!(line.start, Vector3::new(0.0, 0.0, 0.0));
        assert_eq!(line.end, Vector3::new(0.0, 0.0, 7.0));
        assert!(command.needs_entity_pick());
    }

    #[test]
    fn circular_arc_accepts_total_angle_in_radians() {
        let arc = codec::entities::Arc::from_center_radius_angles(
            Vector3::ZERO,
            2.0,
            0.0,
            std::f64::consts::FRAC_PI_2,
        );
        let EntityType::Arc(result) = lengthen_entity_precise(
            &EntityType::Arc(arc),
            DVec3::new(0.0, 2.0, 0.0),
            &LenMode::TotalAngle(std::f64::consts::PI),
        )
        .expect("valid angular total")
        else {
            panic!("replacement must stay an arc");
        };
        assert!((result.end_angle - result.start_angle - std::f64::consts::PI).abs() < 1.0e-12);
    }

    #[test]
    fn default_total_angle_is_a_half_turn_in_degrees() {
        assert_eq!(LENGTHEN_DEFAULTS.lock().unwrap().total_angle, 180.0);
    }

    #[test]
    fn lengthen_names_an_unsupported_object_at_the_pick_and_asks_again() {
        let mut command = LengthenCommand::new();
        command.inject_picked_entity(EntityType::Circle(Default::default()));
        let CmdResult::ReportError(message) = command.on_entity_pick(Handle::new(13), DVec3::ZERO)
        else {
            panic!("a circle is refused at the pick");
        };
        assert!(message.contains("Circle"), "{message}");
        assert!(command.needs_entity_pick(), "the command asks again");
    }

    #[test]
    fn lengthen_names_an_unsupported_object_when_the_edit_is_already_chosen() {
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DE 2"), Some(CmdResult::NeedPoint)));
        command.inject_picked_entity(EntityType::Point(Default::default()));
        let CmdResult::ReportError(message) = command.on_entity_pick(Handle::new(13), DVec3::ZERO)
        else {
            panic!("a point is refused at the pick");
        };
        assert!(message.contains("Point"), "{message}");
    }

    #[test]
    fn lengthen_names_the_object_the_value_cannot_change() {
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DE -10"), Some(CmdResult::NeedPoint)));
        command.inject_picked_entity(spatial_line());
        let CmdResult::ReportError(message) =
            command.on_entity_pick(Handle::new(14), DVec3::new(0.0, 0.0, 4.0))
        else {
            panic!("a line cannot be shortened past zero");
        };
        assert!(message.contains("Line"), "{message}");
        assert!(command.needs_entity_pick(), "the command asks again");
    }

    #[test]
    fn dynamic_lengthen_names_a_polyline_it_cannot_move() {
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DY"), Some(CmdResult::NeedPoint)));
        command.inject_picked_entity(EntityType::LwPolyline(codec::entities::LwPolyline::new()));
        let CmdResult::ReportError(message) = command.on_entity_pick(Handle::new(15), DVec3::ZERO)
        else {
            panic!("a polyline is refused by the dynamic mode");
        };
        assert!(message.contains("Dynamic"), "{message}");
        assert!(message.contains("Polyline"), "{message}");
    }

    /// The pick refusal covers every kind LENGTHEN can change: a kind that
    /// lengthens for some value is accepted at the pick, and a kind it refuses
    /// at the pick has no lengthen result for any value.
    #[test]
    fn the_pick_refusal_covers_every_kind_lengthen_can_change() {
        let pick = DVec3::new(0.0, 0.0, 4.0);
        let modes = [
            LenMode::Delta(1.0),
            LenMode::Total(3.0),
            LenMode::Percent(150.0),
            LenMode::DeltaAngle(0.5),
            LenMode::TotalAngle(1.0),
        ];
        let samples = [
            spatial_line(),
            EntityType::Arc(codec::entities::Arc::from_center_radius_angles(
                Vector3::ZERO,
                2.0,
                0.0,
                std::f64::consts::FRAC_PI_2,
            )),
            EntityType::Ellipse(Default::default()),
            EntityType::Spline(Default::default()),
            EntityType::LwPolyline(codec::entities::LwPolyline::new()),
            EntityType::Circle(Default::default()),
            EntityType::Point(Default::default()),
            EntityType::Text(Default::default()),
            EntityType::Polyline2D(Default::default()),
            EntityType::Ray(Default::default()),
            EntityType::XLine(Default::default()),
            EntityType::Hatch(Default::default()),
        ];
        for entity in &samples {
            let changes = modes
                .iter()
                .any(|mode| lengthen_entity_precise(entity, pick, mode).is_some());
            let accepted = unsupported_reason(entity).is_none();
            if changes {
                assert!(accepted, "{} is lengthened, so the pick must take it", crate::entities::names::ui_name(entity));
            }
            if !accepted {
                assert!(!changes, "{} is refused at the pick, so it must not change", crate::entities::names::ui_name(entity));
            }
        }
        assert!(
            samples.iter().any(|entity| lengthen_entity_precise(entity, pick, &LenMode::Total(3.0)).is_some()),
            "the sample set includes a kind LENGTHEN changes"
        );
    }

    #[test]
    fn polyline_lengthening_preserves_plane_and_interpolates_widths() {
        let mut polyline = codec::entities::LwPolyline::new();
        polyline.normal = Vector3::new(0.0, 1.0, 0.0);
        polyline.elevation = 5.0;
        let mut start = codec::entities::LwVertex::from_coords(0.0, 0.0);
        start.start_width = 2.0;
        start.end_width = 4.0;
        polyline.vertices = vec![start, codec::entities::LwVertex::from_coords(10.0, 0.0)];
        let entity = EntityType::LwPolyline(polyline.clone());
        let pick = DVec3::from_array(crate::entities::curve::lwpolyline_curve(&polyline)
            .unwrap().point_at(1.0));

        let EntityType::LwPolyline(result) = lengthen_entity_precise(
            &entity,
            pick,
            &LenMode::Total(15.0),
        ).unwrap() else { panic!("expected polyline") };
        assert_eq!(result.normal, polyline.normal);
        assert_eq!(result.elevation, polyline.elevation);
        assert!((result.vertices.last().unwrap().location.x - 15.0).abs() < 1e-12);
        assert!((result.vertices[0].start_width - 2.0).abs() < 1e-12);
        assert!((result.vertices[0].end_width - 5.0).abs() < 1e-12);
    }

    /// A clamped cubic through `controls`, stored with `normal`.
    fn cubic_spline(controls: &[[f64; 3]], normal: Vector3) -> codec::entities::Spline {
        let mut spl = codec::entities::Spline::new();
        spl.degree = 3;
        spl.control_points = controls.iter().map(|p| Vector3::new(p[0], p[1], p[2])).collect();
        spl.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
        spl.normal = normal;
        spl
    }

    /// A spline grown at the end nearer the pick continues its end polynomial
    /// until its length is the new total. The far end stays where it was, and
    /// the length is the requested one, not an estimate of it.
    #[test]
    fn lengthen_grows_a_spline_at_the_picked_end_to_the_new_total() {
        let controls = [[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [5.0, 0.0, 0.0], [8.0, 0.0, 0.0], [10.0, 0.0, 0.0]];
        let spl = cubic_spline(&controls, Vector3::new(0.0, 0.0, 1.0));
        let before = Curve::Nurbs(SplineFrame::of(&spl).expect("planar").curve).length();
        let target = 1.2 * before;
        let Some(EntityType::Spline(grown)) = lengthen_entity(
            &EntityType::Spline(spl),
            Vec3::new(10.0, 0.0, 0.0),
            &LenMode::Total(target),
        ) else {
            panic!("the spline grows");
        };
        let frame = SplineFrame::of(&grown).expect("the grown spline is still planar");
        let length = Curve::Nurbs(frame.curve.clone()).length();
        assert!(
            (length - target).abs() <= 1e-6 * target,
            "grown length {length}, wanted {target}"
        );
        let first = grown.control_points[0];
        assert!(first.x.abs() < 1e-9 && first.y.abs() < 1e-9, "the start stays at the origin");
    }

    /// A closed spline has no end to continue, so growing it is refused.
    #[test]
    fn lengthen_refuses_to_grow_a_closed_spline() {
        let mut spl = cubic_spline(
            &[[0.0, 0.0, 0.0], [2.0, 0.0, 0.0], [5.0, 3.0, 0.0], [8.0, 0.0, 0.0], [0.0, 0.0, 0.0]],
            Vector3::new(0.0, 0.0, 1.0),
        );
        spl.flags.closed = true;
        assert!(lengthen_entity(&EntityType::Spline(spl), Vec3::new(0.0, 0.0, 0.0), &LenMode::Total(50.0)).is_none());
    }

    /// Shortening a spline keeps the part kept exactly on its own curve, for a
    /// spline in a vertical plane and one at elevation 5: every sample of the
    /// kept piece is the original curve at the same knot value, to 1e-9.
    #[test]
    fn lengthen_keeps_the_shape_of_a_spline_off_the_xy_plane() {
        use kernel::space::NurbsCurve3;
        let vertical = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 4.0],
            [5.0, 0.0, -3.0],
            [8.0, 0.0, 5.0],
            [10.0, 0.0, 0.0],
        ];
        let elevated = [
            [0.0, 0.0, 5.0],
            [2.0, 3.0, 5.0],
            [5.0, -2.0, 5.0],
            [8.0, 3.0, 5.0],
            [10.0, 0.0, 5.0],
        ];
        for (controls, normal) in [
            (vertical, Vector3::new(0.0, -1.0, 0.0)),
            (vertical, Vector3::new(0.0, 0.0, 1.0)),
            (elevated, Vector3::new(0.0, 0.0, 1.0)),
        ] {
            let spl = cubic_spline(&controls, normal);
            let weights = vec![1.0; controls.len()];
            let original = NurbsCurve3::new_strict(3, controls.to_vec(), spl.knots.clone(), weights)
                .expect("valid cubic");
            // Picked near the start, so the start is cut away and the tail kept.
            let pick = Vec3::new(0.0, 0.0, controls[0][2] as f32);
            let Some(EntityType::Spline(kept)) =
                lengthen_entity(&EntityType::Spline(spl), pick, &LenMode::Percent(50.0))
            else {
                panic!("the spline shortens");
            };
            let weights = vec![1.0; kept.control_points.len()];
            let curve = NurbsCurve3::new_strict(
                kept.degree as usize,
                kept.control_points.iter().map(|p| [p.x, p.y, p.z]).collect(),
                kept.knots.clone(),
                weights,
            )
            .expect("the kept piece is a valid cubic");
            let degree = kept.degree as usize;
            let (a, b) = (kept.knots[degree], kept.knots[kept.control_points.len()]);
            assert!(b > a);
            for step in 0..=200 {
                let u = a + (b - a) * step as f64 / 200.0;
                let got = curve.point_at_knot(u);
                let want = original.point_at_knot(u);
                let distance = ((got[0] - want[0]).powi(2)
                    + (got[1] - want[1]).powi(2)
                    + (got[2] - want[2]).powi(2))
                .sqrt();
                assert!(distance <= 1e-9, "kept point at knot {u} is {got:?}, original {want:?}");
            }
            let end = original.point_at_knot(original.domain().1);
            let kept_end = curve.point_at_knot(b);
            assert!((end[2] - kept_end[2]).abs() <= 1e-9, "the far end keeps its Z");
        }
    }
}

#[cfg(test)]
mod typed_entry_tests {
    use super::*;

    /// At the mode prompt an unknown option is refused with the modes named.
    #[test]
    fn unknown_mode_names_the_options() {
        let mut cmd = LengthenCommand::new();
        cmd.state = LenState::ChooseMode;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("ZZ") else {
            panic!("an unknown mode is refused with a message");
        };
        assert!(message.contains("Delta") && message.contains("Total"), "{message}");
        assert!(message.contains("Percent") && message.contains("Dynamic"), "{message}");
        assert!(matches!(cmd.state, LenState::ChooseMode));
    }

    /// A value that is not a number, or is not allowed in its mode, is refused
    /// and the value prompt stays up.
    #[test]
    fn a_bad_value_is_refused_and_the_prompt_stays() {
        for (mode, text) in [
            (ValueMode::Delta, "abc"),
            (ValueMode::Total, "-2"),
            (ValueMode::Total, "0"),
            (ValueMode::Percent, "0"),
        ] {
            let mut cmd = LengthenCommand::new();
            cmd.state = LenState::Value(mode);
            assert!(matches!(cmd.on_text_input(text), Some(CmdResult::ReportError(_))), "{text}");
            assert!(matches!(cmd.state, LenState::Value(_)), "{text} moved on");
        }
    }

    /// A total angle of a full turn or more is refused.
    #[test]
    fn a_total_angle_of_a_full_turn_or_more_is_refused() {
        let mut cmd = LengthenCommand::new();
        cmd.state = LenState::Value(ValueMode::TotalAngle);
        assert!(matches!(cmd.on_text_input("400"), Some(CmdResult::ReportError(_))));
        assert!(matches!(cmd.state, LenState::Value(ValueMode::TotalAngle)));
    }

    /// At the object pick typed text is refused with what the pick takes, and
    /// the pick stays up; U still undoes.
    #[test]
    fn typed_text_at_the_object_pick_is_refused_with_what_it_takes() {
        let mut cmd = LengthenCommand::new();
        cmd.state = LenState::DynamicPick;
        let Some(CmdResult::ReportError(message)) = cmd.on_text_input("0,0") else {
            panic!("a typed point at the object pick is refused with a message");
        };
        assert!(message.contains("pick an object"), "{message}");
        assert!(matches!(cmd.state, LenState::DynamicPick));
        assert!(matches!(cmd.on_text_input("U"), Some(CmdResult::ReportError(_))), "nothing to undo yet");
    }
}

#[cfg(test)]
mod delta_input_tests {
    use super::*;

    /// A delta reads a mixed number as the length prompts do: `9-1/2` adds 9.5.
    #[test]
    fn delta_reads_a_mixed_number() {
        let handle = Handle::new(11);
        let line = EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(0.0, 0.0, 4.0),
        ));
        let mut command = LengthenCommand::new();
        assert!(matches!(command.on_text_input("DE 9-1/2"), Some(CmdResult::NeedPoint)));
        command.inject_picked_entity(line);
        let CmdResult::ReplaceManyContinue(replacements) =
            command.on_entity_pick(handle, DVec3::new(0.0, 0.0, 4.0))
        else {
            panic!("delta edit must replace the picked line");
        };
        let EntityType::Line(grown) = &replacements[0].1[0] else {
            panic!("replacement must stay a line");
        };
        assert!((grown.end.z - 13.5).abs() < 1e-9, "lengthened by 9.5: end at {}", grown.end.z);
    }
}
