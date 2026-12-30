// DIVIDE and MEASURE place points or block references along a curve.

use codec::entities::{Insert, Point as PointEnt};
use codec::types::Vector3;
use codec::{Entity, EntityType, Handle};
use kernel::space::PlanarCurve;
use glam::DVec3;

use crate::command::{CadCommand, CmdOption, CmdResult, CurveMarker, WorkingPlane};
use crate::entities::common::{format_length, parse_typed_length};
use crate::entities::curve::{entity_curve, entity_spatial_measurement};

/// The most markers one DIVIDE or MEASURE places, and the largest segment
/// count DIVIDE takes.
pub const MAX_MARKERS: usize = 32767;

#[derive(Clone, Copy, PartialEq)]
enum Step {
    Pick,
    Amount,
    BlockName,
    Align,
}

pub struct CurveMarkerCommand<const MEASURE: bool> {
    target: Option<Handle>,
    pick_point: DVec3,
    step: Step,
    blocks: Vec<String>,
    block: Option<String>,
    align: bool,
    plane: WorkingPlane,
    /// The picked object's length, when it can be divided or measured.
    length: Option<f64>,
    /// The picked object's type, named when it is refused.
    kind: &'static str,
    value_origin: Option<DVec3>,
}

pub type DivideCommand = CurveMarkerCommand<false>;
pub type MeasureCommand = CurveMarkerCommand<true>;

impl<const MEASURE: bool> CurveMarkerCommand<MEASURE> {
    pub fn new() -> Self {
        Self {
            target: None,
            pick_point: DVec3::ZERO,
            step: Step::Pick,
            blocks: Vec::new(),
            block: None,
            align: true,
            plane: WorkingPlane::default(),
            length: None,
            kind: "",
            value_origin: None,
        }
    }

    pub fn with_blocks(mut self, blocks: Vec<String>) -> Self {
        self.blocks = blocks;
        self
    }

    fn marker(&self) -> Option<CurveMarker> {
        self.block.as_ref().map(|name| CurveMarker {
            block: name.clone(),
            align: self.align,
            plane: self.plane,
        })
    }

    /// A typed MEASURE segment length. A length that is not positive, longer
    /// than the object, or that would place more markers than the limit is
    /// refused with its own message, and the prompt stays up.
    fn measure_amount(&self, text: &str) -> CmdResult {
        let verb = self.name();
        let Some(segment_length) = parse_typed_length(text) else {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: \"{text}\" is not a length.",
                    verb = verb,
                    text = text
                )
                .into_owned(),
            );
        };
        if segment_length <= 0.0 {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: a segment length must be greater than zero; \"{text}\" is not.",
                    verb = verb,
                    text = text
                )
                .into_owned(),
            );
        }
        let (Some(total), Some(handle)) = (self.length, self.target) else {
            return CmdResult::NeedPoint;
        };
        let count = (total / segment_length).floor();
        if count < 1.0 {
            let object = format_length(total);
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: a segment length of {text} is longer than the object ({object}).",
                    verb = verb,
                    text = text,
                    object = object
                )
                .into_owned(),
            );
        }
        if count > MAX_MARKERS as f64 {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: a segment length of {text} would place {count:.0} markers; the limit is {limit}.",
                    limit = MAX_MARKERS, verb = verb, text = text, count = count,
                )
                .into_owned(),
            );
        }
        CmdResult::MeasureEntity {
            handle,
            segment_length,
            pick_point: self.pick_point,
            marker: self.marker(),
        }
    }

    /// A typed DIVIDE segment count: a whole number from 2 up to the marker
    /// limit. Anything else is refused with its own message.
    fn divide_amount(&self, text: &str) -> CmdResult {
        let verb = self.name();
        let whole = text.parse::<f64>().ok().filter(|count| count.fract() == 0.0);
        let Some(count) = whole else {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: \"{text}\" is not a whole number of segments.",
                    verb = verb,
                    text = text
                )
                .into_owned(),
            );
        };
        if count < 2.0 {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: a count of {text} is too small; at least 2 segments are needed.",
                    verb = verb,
                    text = text
                )
                .into_owned(),
            );
        }
        if count > MAX_MARKERS as f64 {
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: {count:.0} segments exceeds the limit of {limit} markers.",
                    limit = MAX_MARKERS,
                    verb = verb,
                    count = count,
                )
                .into_owned(),
            );
        }
        match self.target {
            Some(handle) => CmdResult::DivideEntity {
                handle,
                n: count as usize,
                marker: self.marker(),
            },
            None => CmdResult::NeedPoint,
        }
    }
}

impl<const MEASURE: bool> CadCommand for CurveMarkerCommand<MEASURE> {
    fn name(&self) -> &'static str {
        if MEASURE { "MEASURE" } else { "DIVIDE" }
    }

    fn prompt(&self) -> String {
        if MEASURE && self.value_origin.is_some() {
            return "MEASURE  Specify second point:".into();
        }
        let prompt = match self.step {
            Step::Pick if MEASURE => "Select object to measure:",
            Step::Pick => "Select object to divide:",
            Step::BlockName => "Enter name of block to insert:",
            Step::Align => "Align block with object? [Yes/No] <Yes>:",
            Step::Amount if MEASURE && self.block.is_none() => {
                "Specify length of segment or [Block]:"
            }
            Step::Amount if MEASURE => "Specify length of segment:",
            Step::Amount if self.block.is_none() => "Enter number of segments or [Block]:",
            Step::Amount => "Enter number of segments:",
        };
        format!("{}  {prompt}", self.name())
    }

    fn options(&self) -> Vec<CmdOption> {
        if self.value_origin.is_some() {
            return vec![];
        }
        match self.step {
            Step::Amount if self.block.is_none() => vec![CmdOption::new("Block", "B")],
            Step::Align => vec![CmdOption::new("Yes", "Y"), CmdOption::new("No", "N")],
            _ => vec![],
        }
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn needs_entity_pick(&self) -> bool {
        self.step == Step::Pick
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.length = measurable(&entity).map(|(_, total)| total);
        self.kind = crate::entities::names::ui_name(&entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, point: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        if self.length.is_none() {
            let verb = self.name();
            let kind = self.kind;
            return CmdResult::ReportError(
                crate::tf!(
                    "{verb}: {kind} cannot be {action}; select a line, arc, circle, ellipse, polyline or spline.",
                    action = if MEASURE { "measured" } else { "divided" }, verb = verb, kind = kind,
                )
                .into_owned(),
            );
        }
        self.target = Some(handle);
        self.pick_point = point;
        self.step = Step::Amount;
        CmdResult::NeedPoint
    }

    fn wants_text_input(&self) -> bool {
        self.step != Step::Pick
    }

    fn dyn_field(&self) -> crate::command::DynField {
        match (MEASURE, self.step) {
            (true, Step::Amount) => crate::command::DynField::Distance,
            (false, Step::Amount) => crate::command::DynField::Scalar,
            _ => crate::command::DynField::Point,
        }
    }

    fn dyn_commit_as_text(&self) -> bool {
        self.step == Step::Amount
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let text = text.trim();
        let verb = self.name();
        match self.step {
            Step::BlockName => {
                let Some(name) = self.blocks.iter().find(|name| name.eq_ignore_ascii_case(text)) else {
                    return Some(CmdResult::ReportError(
                        crate::tf!(
                            "{verb}: no block named \"{text}\" is defined.",
                            verb = verb,
                            text = text
                        )
                        .into_owned(),
                    ));
                };
                self.block = Some(name.clone());
                self.step = Step::Align;
            }
            Step::Align => {
                self.align = match text.to_ascii_uppercase().as_str() {
                    "Y" | "YES" => true,
                    "N" | "NO" => false,
                    _ => {
                        return Some(CmdResult::ReportError(
                            crate::tf!(
                                "{verb}: \"{text}\" is not Yes or No.",
                                verb = verb,
                                text = text
                            )
                            .into_owned(),
                        ))
                    }
                };
                self.step = Step::Amount;
            }
            Step::Amount => {
                if self.block.is_none()
                    && self.value_origin.is_none()
                    && matches!(text.to_ascii_uppercase().as_str(), "B" | "BLOCK")
                {
                    self.step = Step::BlockName;
                } else if MEASURE {
                    return Some(self.measure_amount(text));
                } else {
                    return Some(self.divide_amount(text));
                }
            }
            Step::Pick => return None,
        }
        Some(CmdResult::NeedPoint)
    }

    fn dyn_live_value(&self, cursor: DVec3) -> Option<f64> {
        if !MEASURE || self.step != Step::Amount || !cursor.is_finite() {
            return None;
        }
        let origin = self.value_origin?;
        let distance = kernel::space::Vec3::from(cursor.to_array())
            .distance(origin.to_array().into());
        (distance.is_finite() && distance > 0.0).then_some(distance)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if MEASURE && self.step == Step::Amount && point.is_finite() {
            if self.value_origin.is_none() {
                self.value_origin = Some(point);
            } else if let Some(value) = self.dyn_live_value(point) {
                return self
                    .on_text_input(&value.to_string())
                    .unwrap_or(CmdResult::NeedPoint);
            }
        }
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if self.step == Step::Align {
            self.align = true;
            self.step = Step::Amount;
            CmdResult::NeedPoint
        } else {
            CmdResult::Cancel
        }
    }
}

pub fn divide_entity(
    entity: &EntityType,
    n: usize,
    marker: Option<&CurveMarker>,
) -> Vec<EntityType> {
    if !(2..=MAX_MARKERS).contains(&n) {
        return vec![];
    }
    let Some((curve, total)) = measurable(entity) else {
        return vec![];
    };
    let step = total / n as f64;
    let last = if curve.is_closed() { n } else { n - 1 };
    (1..=last)
        .map(|index| make_marker(&curve, step * index as f64, false, marker))
        .collect()
}

pub fn measure_entity(
    entity: &EntityType,
    segment_length: f64,
    pick_point: DVec3,
    marker: Option<&CurveMarker>,
) -> Vec<EntityType> {
    if !segment_length.is_finite() || segment_length <= 0.0 {
        return vec![];
    }
    let Some((curve, total)) = measurable(entity) else {
        return vec![];
    };
    let first = DVec3::from_array(curve.point_at_distance(0.0));
    let last = DVec3::from_array(curve.point_at_distance(total));
    let reverse = !curve.is_closed()
        && pick_point.distance_squared(last) < pick_point.distance_squared(first);
    let count = (total / segment_length).floor();
    if !count.is_finite() || count > MAX_MARKERS as f64 {
        return vec![];
    }
    (1..=count as usize)
        .map(|index| {
            let walked = segment_length * index as f64;
            make_marker(
                &curve,
                if reverse { total - walked } else { walked },
                reverse,
                marker,
            )
        })
        .collect()
}

fn make_marker(
    curve: &MeasuredCurve,
    distance: f64,
    reverse: bool,
    marker: Option<&CurveMarker>,
) -> EntityType {
    let position = curve.point_at_distance(distance);
    let Some(marker) = marker else {
        let mut point = PointEnt::new();
        point.location = Vector3::new(position[0], position[1], position[2]);
        return EntityType::Point(point);
    };
    let local = marker.plane.to_local(DVec3::from_array(position));
    let mut insert = Insert::new(
        marker.block.clone(),
        Vector3::new(local.x, local.y, local.z),
    );
    if marker.align {
        let tangent = DVec3::from_array(curve.tangent_at(curve.parameter_at_distance(distance)));
        let tangent = marker
            .plane
            .vector_to_local(if reverse { -tangent } else { tangent });
        insert.rotation = tangent.y.atan2(tangent.x);
    }
    insert.apply_transform(&marker.plane.to_world_transform());
    EntityType::Insert(insert)
}

enum MeasuredCurve {
    Planar(PlanarCurve),
    Spatial(kernel::space::ArcLengthCurve3),
}

impl MeasuredCurve {
    fn is_closed(&self) -> bool {
        match self {
            Self::Planar(curve) => curve.is_closed(),
            Self::Spatial(curve) => curve.is_closed(),
        }
    }

    fn point_at_distance(&self, distance: f64) -> [f64; 3] {
        match self {
            Self::Planar(curve) => curve.point_at_distance(distance),
            Self::Spatial(curve) => curve.point_at_distance(distance),
        }
    }

    fn parameter_at_distance(&self, distance: f64) -> f64 {
        match self {
            Self::Planar(curve) => curve.parameter_at_distance(distance),
            Self::Spatial(curve) => curve.parameter_at_distance(distance),
        }
    }

    fn tangent_at(&self, parameter: f64) -> [f64; 3] {
        match self {
            Self::Planar(curve) => curve.tangent_at(parameter),
            Self::Spatial(curve) => curve.tangent_at(parameter),
        }
    }
}

fn measurable(entity: &EntityType) -> Option<(MeasuredCurve, f64)> {
    let (curve, total) = if let Some(curve) = entity_curve(entity) {
        let total = curve.length();
        (MeasuredCurve::Planar(curve), total)
    } else {
        let curve = entity_spatial_measurement(entity)?;
        let total = curve.length();
        (MeasuredCurve::Spatial(curve), total)
    };
    (total.is_finite() && total > 1e-10).then_some((curve, total))
}

inventory::submit!(crate::command::CommandRegistration { names: &["DIVIDE"] });
inventory::submit!(crate::command::CommandRegistration { names: &["MEASURE"] });

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Circle, Line};

    fn point(entity: &EntityType) -> DVec3 {
        let EntityType::Point(point) = entity else { panic!("expected point") };
        DVec3::new(point.location.x, point.location.y, point.location.z)
    }

    /// A typed MEASURE segment length takes feet and inches, and text that is
    /// not a finite length is refused by name at the same prompt.
    #[test]
    fn measure_segment_length_is_a_length_and_bad_text_is_named() {
        let mut line = Line::default();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(36.0, 0.0, 0.0);
        let mut cmd = MeasureCommand::new();
        cmd.inject_picked_entity(EntityType::Line(line));
        assert!(matches!(cmd.on_entity_pick(Handle::new(7), DVec3::ZERO), CmdResult::NeedPoint));
        for text in ["inf", "nan", "abc"] {
            match cmd.on_text_input(text) {
                Some(CmdResult::ReportError(message)) => {
                    assert!(message.contains(text), "{text}: {message}");
                }
                _ => panic!("{text} must be refused with a message"),
            }
        }
        assert!(matches!(
            cmd.on_text_input("1'-6\""),
            Some(CmdResult::MeasureEntity { segment_length, .. }) if (segment_length - 18.0).abs() < 1e-9
        ));
    }

    #[test]
    fn divide_uses_open_and_closed_marker_counts() {
        let mut line = Line::default();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(9.0, 0.0, 0.0);
        let open = divide_entity(&EntityType::Line(line), 3, None);
        assert_eq!(open.len(), 2);
        assert_eq!(point(&open[0]), DVec3::new(3.0, 0.0, 0.0));

        let mut circle = Circle::default();
        circle.radius = 2.0;
        let closed = divide_entity(&EntityType::Circle(circle), 4, None);
        assert_eq!(closed.len(), 4);
    }

    #[test]
    fn measure_starts_at_the_selected_open_end() {
        let mut line = Line::default();
        line.start = Vector3::new(0.0, 0.0, 0.0);
        line.end = Vector3::new(10.0, 0.0, 0.0);
        let markers = measure_entity(
            &EntityType::Line(line),
            4.0,
            DVec3::new(9.0, 0.0, 0.0),
            None,
        );
        assert_eq!(markers.len(), 2);
        assert_eq!(point(&markers[0]), DVec3::new(6.0, 0.0, 0.0));
        assert_eq!(point(&markers[1]), DVec3::new(2.0, 0.0, 0.0));
    }

    #[test]
    fn measure_rejects_an_unbounded_marker_count() {
        let mut line = Line::default();
        line.end = Vector3::new(1.0, 0.0, 0.0);
        assert!(measure_entity(&EntityType::Line(line), f64::MIN_POSITIVE,
            DVec3::ZERO, None).is_empty());
    }

    fn line_of_length(length: f64) -> EntityType {
        let mut line = Line::default();
        line.end = Vector3::new(length, 0.0, 0.0);
        EntityType::Line(line)
    }

    /// A command that has picked `entity` and is waiting for its amount, as the
    /// app leaves it after the pick.
    fn at_amount_prompt<const M: bool>(entity: EntityType) -> CurveMarkerCommand<M> {
        let mut cmd = CurveMarkerCommand::<M>::new();
        cmd.inject_picked_entity(entity);
        assert!(matches!(cmd.on_entity_pick(Handle::new(1), DVec3::ZERO), CmdResult::NeedPoint));
        assert!(cmd.step == Step::Amount);
        cmd
    }

    fn refusal(result: Option<CmdResult>) -> String {
        match result {
            Some(CmdResult::ReportError(message)) => message,
            _ => panic!("expected the input to be refused with a message"),
        }
    }

    #[test]
    fn divide_count_over_the_marker_limit_is_refused_and_asked_again() {
        let mut cmd = at_amount_prompt::<false>(line_of_length(10.0));
        let message = refusal(cmd.on_text_input("40000"));
        assert!(message.contains("32767") && message.contains("40000"), "{message}");
        assert!(cmd.step == Step::Amount, "the count prompt stays up");
    }

    #[test]
    fn divide_count_that_is_not_a_whole_number_of_segments_is_refused_with_its_value() {
        for typed in ["3.5", "abc", "1", "0", "-2"] {
            let mut cmd = at_amount_prompt::<false>(line_of_length(10.0));
            let message = refusal(cmd.on_text_input(typed));
            assert!(message.contains(typed), "the message names {typed:?}: {message}");
            assert!(cmd.step == Step::Amount, "the count prompt stays up after {typed:?}");
        }
    }

    #[test]
    fn divide_accepts_a_whole_count() {
        let mut cmd = at_amount_prompt::<false>(line_of_length(10.0));
        assert!(matches!(
            cmd.on_text_input("4"),
            Some(CmdResult::DivideEntity { n: 4, .. })
        ));
    }

    #[test]
    fn measure_segment_longer_than_the_object_is_refused_and_asked_again() {
        let mut cmd = at_amount_prompt::<true>(line_of_length(10.0));
        let message = refusal(cmd.on_text_input("20"));
        assert!(message.contains("20"), "{message}");
        assert!(cmd.step == Step::Amount, "the length prompt stays up");
    }

    #[test]
    fn measure_count_over_the_marker_limit_is_refused_by_name() {
        let mut cmd = at_amount_prompt::<true>(line_of_length(100000.0));
        let message = refusal(cmd.on_text_input("1"));
        assert!(message.contains("100000") && message.contains("32767"), "{message}");
        assert!(cmd.step == Step::Amount);
    }

    #[test]
    fn measure_length_that_is_not_a_positive_length_is_refused_with_its_value() {
        for typed in ["abc", "0", "-5"] {
            let mut cmd = at_amount_prompt::<true>(line_of_length(10.0));
            let message = refusal(cmd.on_text_input(typed));
            assert!(message.contains(typed), "the message names {typed:?}: {message}");
            assert!(cmd.step == Step::Amount, "the length prompt stays up after {typed:?}");
        }
    }

    #[test]
    fn measure_reads_a_typed_length_in_drawing_notation() {
        let mut cmd = at_amount_prompt::<true>(line_of_length(36.0));
        let Some(CmdResult::MeasureEntity { segment_length, .. }) = cmd.on_text_input("1'-6\"") else {
            panic!("a feet-and-inches length is accepted");
        };
        assert!((segment_length - 18.0).abs() < 1e-12);
    }

    #[test]
    fn an_object_without_a_length_is_refused_at_the_pick_by_name() {
        for measure in [false, true] {
            let mut cmd: Box<dyn CadCommand> = if measure {
                Box::new(CurveMarkerCommand::<true>::new())
            } else {
                Box::new(CurveMarkerCommand::<false>::new())
            };
            cmd.inject_picked_entity(EntityType::Point(PointEnt::new()));
            let message = match cmd.on_entity_pick(Handle::new(2), DVec3::ZERO) {
                CmdResult::ReportError(message) => message,
                _ => panic!("a point is refused at the pick"),
            };
            assert!(message.contains("Point"), "the refusal names the type: {message}");
        }
    }
}
