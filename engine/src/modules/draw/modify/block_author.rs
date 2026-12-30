// Block Editor authoring commands (T6-D3 round 3): BPARAMETER, BACTION, -BVSTATE,
// BVHIDE/BVSHOW and BSAVEAS.
//
// Each command collects its answers through prompts (keywords, typed values,
// points, selections) and finishes with one `BAUTHOR <json>` command. The host
// applies that request through the authoring owner (`app::dynamic_author`), so
// the command never touches the document. Esc cancels without changes.
//
// The prompt strings are provisional TYREX wording; the AutoCAD GUI wording
// replaces them when captured.

use glam::DVec3;
use serde::{Deserialize, Serialize};

use codec::Handle;

use crate::command::{CadCommand, CmdOption, CmdResult};

/// One finished authoring step, as the host applies it.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AuthorRequest {
    Chain {
        request: Box<AuthorRequest>,
        chain_actions: bool,
    },
    #[serde(rename = "xy")]
    XY {
        name: String,
        description: String,
        base: [f64; 3],
        end: [f64; 3],
        labels: [String; 2],
        values: [LinearValues; 2],
        show_properties: bool,
    },
    Polar {
        name: String,
        description: String,
        base: [f64; 3],
        end: [f64; 3],
        label_point: [f64; 3],
        labels: [String; 2],
        /// Distance and angle sets; angles are stored in radians.
        values: [LinearValues; 2],
        show_properties: bool,
    },
    Alignment {
        name: String,
        base: [f64; 3],
        end: [f64; 3],
        perpendicular: bool,
    },
    BasePoint {
        name: String,
        location: [f64; 3],
    },
    Parameter {
        request: Box<AuthorRequest>,
        label: Option<String>,
        show_properties: bool,
    },
    Point {
        name: String,
        description: String,
        location: [f64; 3],
        label_point: [f64; 3],
    },
    Lookup {
        name: String,
        description: String,
        location: [f64; 3],
        grips: bool,
    },
    LookupAction {
        parameter: String,
        display: [f64; 3],
        inputs: Vec<String>,
        rows: Vec<Vec<String>>,
        reverse: bool,
    },
    Linear {
        name: String,
        description: String,
        base: [f64; 3],
        end: [f64; 3],
        values: LinearValues,
    },
    Visibility {
        name: String,
        description: String,
        grip: [f64; 3],
    },
    Stretch {
        name: String,
        parameter: String,
        display: [f64; 3],
        frame: [[f64; 2]; 2],
        members: Vec<u64>,
    },
    Move {
        name: String,
        parameter: String,
        display: [f64; 3],
        members: Vec<u64>,
    },
    Scale {
        name: String,
        parameter: String,
        display: [f64; 3],
        base: Option<[f64; 3]>,
        members: Vec<u64>,
    },
    Array {
        name: String,
        parameter: String,
        display: [f64; 3],
        column_offset: f64,
        row_offset: f64,
        members: Vec<u64>,
    },
    PolygonStretch {
        name: String,
        parameter: String,
        display: [f64; 3],
        frame: Vec<[f64; 2]>,
        members: Vec<u64>,
    },
    PolarStretch {
        name: String,
        parameter: String,
        display: [f64; 3],
        base_tied: bool,
        frame: Vec<[f64; 2]>,
        members: Vec<u64>,
        rotate: Vec<u64>,
    },
    Flip {
        name: String,
        description: String,
        base: [f64; 3],
        end: [f64; 3],
        label: [f64; 3],
        base_state: String,
        flipped_state: String,
    },
    Rotation {
        name: String,
        description: String,
        base: [f64; 3],
        angle_point: [f64; 3],
        /// Angles in radians (the command converts the degrees the user typed).
        values: LinearValues,
    },
    FlipAction {
        name: String,
        parameter: String,
        display: [f64; 3],
        members: Vec<u64>,
    },
    RotateAction {
        name: String,
        parameter: String,
        display: [f64; 3],
        base: [f64; 3],
        members: Vec<u64>,
    },
    NewState {
        name: String,
    },
    SetState {
        name: String,
    },
    DeleteState {
        name: String,
    },
    RenameState {
        old: String,
        new: String,
    },
    Visible {
        members: Vec<u64>,
        visible: bool,
        all_states: bool,
    },
    SaveAs {
        name: String,
    },
}

/// A linear parameter's value set as typed.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
#[serde(tag = "set", rename_all = "snake_case")]
pub enum LinearValues {
    None,
    List {
        values: Vec<f64>,
    },
    Increment {
        minimum: f64,
        maximum: f64,
        increment: f64,
    },
}

/// The command-line text that starts an authoring request.
pub const REQUEST_PREFIX: &str = "BAUTHOR ";

/// The prompt flows, one per command name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flow {
    Parameter,
    Action,
    States,
    Visibility { visible: bool },
    SaveAs,
}

pub(crate) fn valid_array_offset(value: f64) -> bool {
    value.is_finite() && value > 0.0
}

pub(crate) fn check_polygon_frame(points: &[[f64; 2]]) -> Result<(), String> {
    if points.len() < 3 {
        return Err("CPolygon needs at least three points.".into());
    }
    if points.iter().flatten().any(|v| !v.is_finite()) {
        return Err("The parameter points must be finite.".into());
    }
    if points.windows(2).any(|pair| pair[0] == pair[1]) {
        return Err("CPolygon cannot repeat consecutive points.".into());
    }
    if !kernel::geom2d::arrangement::signed_area(points).is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    let Some(frame) = kernel::geom2d::triangulate::polygon_frame(points, kernel::geom2d::Tolerance::default()) else {
        return Err("CPolygon must not self-intersect.".into());
    };
    if !frame.size.iter().all(|v| v.is_finite()) {
        return Err("The parameter points must be finite.".into());
    }
    Ok(())
}

/// The kind of a dynamic parameter. Linear parameters and rotation parameters
/// start with a base point and a second point (the end, or the default arm end);
/// flip parameters take an axis, a label point and their state names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterKind {
    Linear,
    Flip,
    Rotation,
    Point,
    Lookup,
    XY,
    Polar,
    Alignment,
    BasePoint,
}

#[derive(Clone, Debug)]
pub enum LookupInput {
    Linear { name: String, values: LinearValues },
    Visibility { name: String, states: Vec<String> },
    Unsupported { name: String },
}

impl LookupInput {
    pub fn name(&self) -> &str {
        match self {
            Self::Linear { name, .. }
            | Self::Visibility { name, .. }
            | Self::Unsupported { name } => name,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    ParameterType,
    LinearStart,
    LinearName,
    LinearLabel,
    LinearValueSet,
    LinearList,
    LinearIncrement,
    LinearEnd,
    LinearLabelPoint,
    LinearGrips,
    VisibilityGrips,
    FlipBase,
    FlipEnd,
    FlipLabel,
    FlipName,
    FlipStates,
    VisibilityLocation,
    VisibilityName,
    VisibilityLabel,
    ActionParameter,
    ActionKind,
    ActionPoint,
    ActionRotateBase,
    ActionFrameFirst,
    ActionFrameSecond,
    ActionPolygon,
    ActionObjects,
    ActionRotateObjects,
    ScaleBaseType,
    ScaleBase,
    ScaleType,
    ArrayRows,
    ArrayCellSecond,
    ArrayColumns,
    VisibilityObjects,
    VisibilityCurrent,
    StateOption,
    StateName,
    SaveAsName,
    PointLocation,
    PointLabel,
    LookupLocation,
    LookupGrips,
    Description,
    Palette,
    LookupInputs,
    LookupRow,
    LookupReverse,
    Chain,
    AlignmentBase,
    AlignmentEnd,
    BaseLocation,
}

/// The state operation a `-BVSTATE` run picked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum StateOp {
    New,
    Set,
    Delete,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ActionType {
    Move,
    Stretch,
    Scale,
    Array,
    PolarStretch,
}

/// Block Editor authoring command. `flow` says which command it is; `stage`
/// is the prompt waiting for an answer.
pub struct BlockAuthorCommand {
    flow: Flow,
    stage: Stage,
    /// Parameters of the open block (every kind), offered as BACTION choices.
    parameters: Vec<ParameterPick>,
    /// The kind of parameter BPARAMETER is making, and of the one BACTION picked.
    kind: ParameterKind,
    name: String,
    description: String,
    property_label: Option<String>,
    show_properties: bool,
    option_return: Stage,
    lookup_inputs: Vec<LookupInput>,
    table_inputs: Vec<LookupInput>,
    table_rows: Vec<Vec<String>>,
    base: Option<DVec3>,
    end: Option<DVec3>,
    grip: Option<DVec3>,
    values: Option<LinearValues>,
    secondary_label: Option<String>,
    secondary_values: Option<LinearValues>,
    angle_values_are_radians: bool,
    second_axis: bool,
    chain_actions: bool,
    perpendicular: bool,
    base_state: String,
    flipped_state: String,
    parameter: String,
    action: ActionType,
    frame_first: Option<DVec3>,
    frame: Option<[DVec3; 2]>,
    polygon: Vec<[f64; 2]>,
    base_tied: bool,
    scale_base: Option<DVec3>,
    row_offset: f64,
    column_offset: f64,
    cell_first: Option<DVec3>,
    rotate_members: Vec<Handle>,
    display: Option<DVec3>,
    rotate_base: Option<DVec3>,
    members: Vec<Handle>,
    current_only: bool,
    state_op: Option<StateOp>,
    state_name: String,
}

impl BlockAuthorCommand {
    pub fn with_lookup_inputs(mut self, inputs: Vec<LookupInput>) -> Self {
        self.lookup_inputs = inputs;
        self
    }
    /// The command for `flow`, offering `parameters` (the linear parameters of the block) as the BACTION choice.
    /// an action can take.
    pub fn new(flow: Flow, parameters: Vec<ParameterPick>) -> Self {
        let stage = match flow {
            Flow::Parameter => Stage::ParameterType,
            Flow::Action => Stage::ActionParameter,
            Flow::States => Stage::StateOption,
            Flow::Visibility { .. } => Stage::VisibilityObjects,
            Flow::SaveAs => Stage::SaveAsName,
        };
        Self {
            flow,
            stage,
            parameters,
            kind: ParameterKind::Linear,
            name: String::new(),
            description: String::new(),
            property_label: None,
            show_properties: true,
            option_return: Stage::LinearStart,
            lookup_inputs: Vec::new(),
            table_inputs: Vec::new(),
            table_rows: Vec::new(),
            base: None,
            end: None,
            grip: None,
            values: None,
            secondary_label: None,
            secondary_values: None,
            angle_values_are_radians: false,
            second_axis: false,
            chain_actions: false,
            perpendicular: true,
            base_state: String::new(),
            flipped_state: String::new(),
            parameter: String::new(),
            action: ActionType::Move,
            frame_first: None,
            frame: None,
            polygon: Vec::new(),
            base_tied: false,
            scale_base: None,
            row_offset: 0.0,
            column_offset: 0.0,
            cell_first: None,
            rotate_members: Vec::new(),
            display: None,
            rotate_base: None,
            members: Vec::new(),
            current_only: true,
            state_op: None,
            state_name: String::new(),
        }
    }

    fn command_name(&self) -> &'static str {
        match self.flow {
            Flow::Parameter => "BPARAMETER",
            Flow::Action => "BACTION",
            Flow::States => "-BVSTATE",
            Flow::Visibility { visible: false } => "BVHIDE",
            Flow::Visibility { visible: true } => "BVSHOW",
            Flow::SaveAs => "BSAVEAS",
        }
    }

    pub fn retry(request: &AuthorRequest) -> Option<Self> {
        let mut command = Self::new(Flow::Parameter, Vec::new());
        match request {
            AuthorRequest::Parameter {
                request,
                label,
                show_properties,
            } => {
                command = Self::retry(request)?;
                command.property_label = label.clone();
                command.show_properties = *show_properties;
            }
            AuthorRequest::Chain {
                request,
                chain_actions,
            } => {
                command = Self::retry(request)?;
                command.chain_actions = *chain_actions;
            }
            AuthorRequest::XY {
                name,
                description,
                base,
                end,
                labels,
                values,
                show_properties,
            }
            | AuthorRequest::Polar {
                name,
                description,
                base,
                end,
                labels,
                values,
                show_properties,
                ..
            } => {
                let polar = matches!(request, AuthorRequest::Polar { .. });
                command.kind = if polar {
                    ParameterKind::Polar
                } else {
                    ParameterKind::XY
                };
                command.name = name.clone();
                command.description = description.clone();
                command.base = Some(DVec3::from_array(*base));
                command.end = Some(DVec3::from_array(*end));
                command.property_label = Some(labels[0].clone());
                command.secondary_label = Some(labels[1].clone());
                command.values = Some(values[0].clone());
                command.secondary_values = Some(values[1].clone());
                command.angle_values_are_radians = polar;
                command.show_properties = *show_properties;
                command.stage = if polar {
                    Stage::LinearLabelPoint
                } else {
                    Stage::LinearEnd
                };
            }
            AuthorRequest::Linear {
                name,
                description,
                base,
                end,
                values,
            } => {
                command.name = name.clone();
                command.description = description.clone();
                command.base = Some(DVec3::from_array(*base));
                command.end = Some(DVec3::from_array(*end));
                command.values = Some(values.clone());
                command.stage = Stage::LinearGrips;
            }
            AuthorRequest::Point {
                name,
                description,
                location,
                ..
            } => {
                command.kind = ParameterKind::Point;
                command.name = name.clone();
                command.description = description.clone();
                command.base = Some(DVec3::from_array(*location));
                command.stage = Stage::PointLabel;
            }
            AuthorRequest::Alignment {
                name,
                base,
                end,
                perpendicular,
            } => {
                command.kind = ParameterKind::Alignment;
                command.name = name.clone();
                command.base = Some(DVec3::from_array(*base));
                command.end = Some(DVec3::from_array(*end));
                command.perpendicular = *perpendicular;
                command.stage = Stage::AlignmentEnd;
            }
            AuthorRequest::BasePoint { name, .. } => {
                command.kind = ParameterKind::BasePoint;
                command.name = name.clone();
                command.stage = Stage::BaseLocation;
            }
            AuthorRequest::Move {
                parameter,
                display,
                members,
                ..
            }
            | AuthorRequest::Stretch {
                parameter,
                display,
                members,
                ..
            } => {
                command.flow = Flow::Action;
                command.parameter = parameter.clone();
                command.display = Some(DVec3::from_array(*display));
                command.members = members.iter().map(|id| Handle::new(*id)).collect();
                command.stage = Stage::ActionObjects;
                if let AuthorRequest::Stretch { frame, .. } = request {
                    command.action = ActionType::Stretch;
                    command.frame = Some((*frame).map(|p| DVec3::new(p[0], p[1], 0.0)));
                }
            }
            AuthorRequest::Scale { parameter, display, base, members, .. } => {
                command.flow = Flow::Action;
                command.action = ActionType::Scale;
                command.parameter = parameter.clone();
                command.display = Some(DVec3::from_array(*display));
                command.scale_base = base.map(DVec3::from_array);
                command.members = members.iter().map(|id| Handle::new(*id)).collect();
                command.stage = Stage::ActionObjects;
            }
            AuthorRequest::Array { parameter, display, column_offset, row_offset, members, .. } => {
                command.flow = Flow::Action;
                command.action = ActionType::Array;
                command.parameter = parameter.clone();
                command.display = Some(DVec3::from_array(*display));
                command.column_offset = *column_offset;
                command.row_offset = *row_offset;
                command.members = members.iter().map(|id| Handle::new(*id)).collect();
                command.stage = Stage::ActionObjects;
            }
            AuthorRequest::PolygonStretch { parameter, display, frame, members, .. }
            | AuthorRequest::PolarStretch { parameter, display, frame, members, .. } => {
                command.flow = Flow::Action;
                command.action = ActionType::Stretch;
                command.parameter = parameter.clone();
                command.display = Some(DVec3::from_array(*display));
                command.polygon = frame.clone();
                command.members = members.iter().map(|id| Handle::new(*id)).collect();
                command.stage = Stage::ActionObjects;
                if let AuthorRequest::PolarStretch { base_tied, rotate, .. } = request {
                    command.kind = ParameterKind::Polar;
                    command.action = ActionType::PolarStretch;
                    command.base_tied = *base_tied;
                    command.rotate_members = rotate.iter().map(|id| Handle::new(*id)).collect();
                    command.stage = Stage::ActionObjects;
                }
            }
            _ => return None,
        }
        Some(command)
    }

    fn array(p: DVec3) -> [f64; 3] {
        [p.x, p.y, p.z]
    }

    /// Ends the flow with a request for the host.
    fn finish(&mut self, request: AuthorRequest) -> CmdResult {
        let request = if matches!(
            request,
            AuthorRequest::Linear { .. }
                | AuthorRequest::Flip { .. }
                | AuthorRequest::Rotation { .. }
                | AuthorRequest::Visibility { .. }
                | AuthorRequest::Point { .. }
                | AuthorRequest::Lookup { .. }
        ) {
            AuthorRequest::Parameter {
                request: Box::new(request),
                label: self.property_label.clone(),
                show_properties: self.show_properties,
            }
        } else {
            request
        };
        let request = if self.chain_actions
            && matches!(
                self.kind,
                ParameterKind::Linear
                    | ParameterKind::Point
                    | ParameterKind::XY
                    | ParameterKind::Polar
            )
            && self.flow == Flow::Parameter
        {
            AuthorRequest::Chain {
                request: Box::new(request),
                chain_actions: true,
            }
        } else {
            request
        };
        match serde_json::to_string(&request) {
            Ok(json) => CmdResult::Dispatch(format!("{REQUEST_PREFIX}{json}")),
            Err(error) => CmdResult::ReportError(format!("BAUTHOR: {error}")),
        }
    }

    fn members_ids(&self) -> Vec<u64> {
        self.members.iter().map(|h| h.value()).collect()
    }

    /// The stage after a point or option answer, per flow.
    fn after_linear_start(&mut self) -> CmdResult {
        self.stage = Stage::LinearEnd;
        CmdResult::NeedPoint
    }

    fn after_linear_end(&mut self) -> CmdResult {
        let (Some(base), Some(end)) = (self.base, self.end) else {
            return CmdResult::NeedPoint;
        };
        let values = self.values.clone().unwrap_or(LinearValues::None);
        match self.kind {
            ParameterKind::XY | ParameterKind::Polar => {
                let polar = self.kind == ParameterKind::Polar;
                let number = self
                    .parameters
                    .iter()
                    .filter(|p| p.kind == ParameterKind::Polar)
                    .count()
                    + 1;
                let labels = [
                    self.property_label.clone().unwrap_or_else(|| {
                        if polar {
                            format!("Distance{number}")
                        } else {
                            "Width".into()
                        }
                    }),
                    self.secondary_label.clone().unwrap_or_else(|| {
                        if polar {
                            format!("Angle{number}")
                        } else {
                            "Height".into()
                        }
                    }),
                ];
                let second = self.secondary_values.clone().unwrap_or(LinearValues::None);
                if polar {
                    let Some(label) = self.grip else {
                        return CmdResult::NeedPoint;
                    };
                    self.finish(AuthorRequest::Polar {
                        name: self.sample_name("Polar"),
                        description: self.description.clone(),
                        base: Self::array(base),
                        end: Self::array(end),
                        label_point: Self::array(label),
                        labels,
                        values: [
                            values,
                            if self.angle_values_are_radians {
                                second
                            } else {
                                Self::radians(second)
                            },
                        ],
                        show_properties: self.show_properties,
                    })
                } else {
                    self.finish(AuthorRequest::XY {
                        name: self.sample_name("XY"),
                        description: self.description.clone(),
                        base: Self::array(base),
                        end: Self::array(end),
                        labels,
                        values: [values, second],
                        show_properties: self.show_properties,
                    })
                }
            }
            ParameterKind::Rotation => self.finish(AuthorRequest::Rotation {
                name: self.name_or("Angle1"),
                description: self.description.clone(),
                base: Self::array(base),
                angle_point: Self::array(end),
                values: Self::radians(values),
            }),
            _ => self.finish(AuthorRequest::Linear {
                name: self.name_or("Linear1"),
                description: self.description.clone(),
                base: Self::array(base),
                end: Self::array(end),
                values,
            }),
        }
    }

    /// The flip parameter's request, once its axis, label point and state names are in.
    fn finish_flip(&mut self) -> CmdResult {
        let (Some(base), Some(end), Some(label)) = (self.base, self.end, self.grip) else {
            return CmdResult::NeedPoint;
        };
        let state = |text: &str, default: &str| {
            if text.trim().is_empty() {
                default.to_string()
            } else {
                text.trim().to_string()
            }
        };
        self.finish(AuthorRequest::Flip {
            name: self.name_or("Flip1"),
            description: self.description.clone(),
            base: Self::array(base),
            end: Self::array(end),
            label: Self::array(label),
            base_state: state(&self.base_state, "Base"),
            flipped_state: state(&self.flipped_state, "Flipped"),
        })
    }

    /// Angle value lists and increments are typed in degrees and stored in radians.
    fn radians(values: LinearValues) -> LinearValues {
        let r = |v: f64| v.to_radians();
        match values {
            LinearValues::None => LinearValues::None,
            LinearValues::List { values } => LinearValues::List {
                values: values.into_iter().map(r).collect(),
            },
            LinearValues::Increment {
                minimum,
                maximum,
                increment,
            } => LinearValues::Increment {
                minimum: r(minimum),
                maximum: r(maximum),
                increment: r(increment),
            },
        }
    }

    /// Stage after a BACTION parameter answer: the kind decides which action follows.
    fn after_parameter_chosen(&mut self, pick: &ParameterPick) -> CmdResult {
        if matches!(
            pick.kind,
            ParameterKind::Alignment | ParameterKind::BasePoint
        ) {
            return CmdResult::ReportError(format!("\"{}\" has no actions.", pick.name));
        }
        self.parameter = pick.name.clone();
        self.kind = pick.kind;
        self.stage = match pick.kind {
            ParameterKind::Linear
            | ParameterKind::Point
            | ParameterKind::XY
            | ParameterKind::Polar
            | ParameterKind::Flip
            | ParameterKind::Rotation => Stage::ActionKind,
            ParameterKind::Lookup => Stage::ActionPoint,
            ParameterKind::Alignment | ParameterKind::BasePoint => return CmdResult::NeedPoint,
        };
        CmdResult::NeedPoint
    }

    /// The typed name, or the default numbered as AutoCAD numbers it: the
    /// first of `<Base>1`, `<Base>2`, ... that no parameter of the block has.
    fn name_or(&self, default: &str) -> String {
        if !self.name.trim().is_empty() {
            return self.name.trim().to_string();
        }
        let base = default.trim_end_matches(|c: char| c.is_ascii_digit());
        let taken = |name: &str| {
            self.parameters
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(name))
                || self
                    .lookup_inputs
                    .iter()
                    .any(|p| p.name().eq_ignore_ascii_case(name))
        };
        (1..)
            .map(|n| format!("{base}{n}"))
            .find(|name| !taken(name))
            .unwrap_or_else(|| default.to_string())
    }

    fn sample_name(&self, default: &str) -> String {
        if self.name.trim().is_empty()
            && !self
                .parameters
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(default))
            && !self
                .lookup_inputs
                .iter()
                .any(|p| p.name().eq_ignore_ascii_case(default))
        {
            default.into()
        } else {
            self.name_or(default)
        }
    }

    fn paired(&self) -> bool {
        matches!(self.kind, ParameterKind::XY | ParameterKind::Polar)
    }

    fn accept_values(&mut self, values: LinearValues) -> CmdResult {
        if let Err(message) = crate::app::dynamic_author::value_spec(values.clone()).validate() {
            return CmdResult::ReportError(message);
        }
        if self.paired() && self.second_axis {
            self.secondary_values = Some(values);
            self.angle_values_are_radians = false;
            self.second_axis = false;
            self.stage = Stage::LinearStart;
        } else {
            self.values = Some(values);
            if self.paired() {
                self.second_axis = true;
                self.stage = Stage::LinearValueSet;
            } else {
                self.stage = Stage::LinearStart;
            }
        }
        CmdResult::NeedPoint
    }

    /// Stage after a parameter-type choice.
    fn choose_parameter_type(&mut self, text: &str) -> Option<CmdResult> {
        match text.to_ascii_uppercase().as_str() {
            "L" | "LINEAR" => {
                self.kind = ParameterKind::Linear;
                self.stage = Stage::LinearStart;
                Some(CmdResult::NeedPoint)
            }
            "R" | "ROTATION" => {
                self.kind = ParameterKind::Rotation;
                self.stage = Stage::LinearStart;
                Some(CmdResult::NeedPoint)
            }
            "F" | "FLIP" => {
                self.kind = ParameterKind::Flip;
                self.stage = Stage::FlipBase;
                Some(CmdResult::NeedPoint)
            }
            "V" | "VISIBILITY" => {
                self.stage = Stage::VisibilityLocation;
                Some(CmdResult::NeedPoint)
            }
            "A" | "ALIGNMENT" => {
                self.kind = ParameterKind::Alignment;
                self.stage = Stage::AlignmentBase;
                Some(CmdResult::NeedPoint)
            }
            "B" | "BASE" => {
                self.kind = ParameterKind::BasePoint;
                self.stage = Stage::BaseLocation;
                Some(CmdResult::NeedPoint)
            }
            "O" | "POINT" => {
                self.kind = ParameterKind::Point;
                self.stage = Stage::PointLocation;
                Some(CmdResult::NeedPoint)
            }
            "P" | "POLAR" | "X" | "XY" => {
                self.kind = if matches!(text.to_ascii_uppercase().as_str(), "P" | "POLAR") {
                    ParameterKind::Polar
                } else {
                    ParameterKind::XY
                };
                self.stage = Stage::LinearStart;
                Some(CmdResult::NeedPoint)
            }
            "U" | "LOOKUP" => {
                self.kind = ParameterKind::Lookup;
                self.stage = Stage::LookupLocation;
                Some(CmdResult::NeedPoint)
            }
            _ => None,
        }
    }

    /// The refusal for a parameter kind or option this version does not author. The
    /// command stays at its prompt.
    fn unsupported(what: &str) -> CmdResult {
        CmdResult::ReportError(format!("{what} is not supported in this version."))
    }

    /// A comma-separated list of distances, or none for an empty answer.
    fn linear_values_text(text: &str) -> Option<LinearValues> {
        let t = text.trim();
        if t.is_empty() || t.eq_ignore_ascii_case("none") {
            return Some(LinearValues::None);
        }
        let numbers: Option<Vec<f64>> =
            t.split(',').map(|v| v.trim().parse::<f64>().ok()).collect();
        numbers.map(|values| LinearValues::List { values })
    }

    fn increment_text(text: &str) -> Option<LinearValues> {
        let numbers: Option<Vec<f64>> = text
            .split(',')
            .map(|v| v.trim().parse::<f64>().ok())
            .collect();
        match numbers?.as_slice() {
            [minimum, maximum, increment] => Some(LinearValues::Increment {
                minimum: *minimum,
                maximum: *maximum,
                increment: *increment,
            }),
            _ => None,
        }
    }
}

impl CadCommand for BlockAuthorCommand {
    fn name(&self) -> &'static str {
        self.command_name()
    }

    fn prompt(&self) -> String {
        let rotation = self.kind == ParameterKind::Rotation;
        let linear_action = self.kind == ParameterKind::Linear;
        let showing = matches!(self.flow, Flow::Visibility { visible: true });
        let verb = if showing { "show" } else { "hide" };
        match self.stage {
            Stage::ParameterType => {
                "Enter parameter type [Alignment/Base/pOint/Linear/Polar/Xy/Rotation/Flip/Visibility/lookUp]:"
                    .into()
            }
            Stage::LinearStart if rotation => "Specify base point or [Name/Label/Description/Palette/Value set]:".into(),
            Stage::LinearStart if self.paired() => "Specify base point or [Name/Label/Chain/Description/Palette/Value set]:".into(),
            Stage::LinearStart => {
                "Specify start point or [Name/Label/Chain/Description/Base/Palette/Value set]:"
                    .into()
            }
            Stage::LinearEnd if rotation => "Specify default angle point:".into(),
            Stage::LinearEnd => "Specify endpoint:".into(),
            Stage::LinearLabelPoint => "Specify label location:".into(),
            Stage::LinearGrips => "Enter number of grips [0/1/2] <2>:".into(),
            Stage::FlipBase => "Specify base point of flip axis or [Name/Label/Description/Palette]:".into(),
            Stage::FlipEnd => "Specify end point of flip axis:".into(),
            Stage::FlipLabel => "Specify label location:".into(),
            Stage::FlipName => "Enter parameter name <Flip1>:".into(),
            Stage::FlipStates => "Enter base;flipped state labels <Base;Flipped>:".into(),
            Stage::LinearName if rotation => "Enter parameter name <Angle1>:".into(),
            Stage::LinearName if self.kind == ParameterKind::Point => "Enter parameter name <Point1>:".into(),
            Stage::LinearName if self.kind == ParameterKind::Lookup => "Enter parameter name <Lookup1>:".into(),
            Stage::LinearName if self.kind == ParameterKind::Flip => "Enter parameter name <Flip1>:".into(),
            Stage::LinearName if self.kind == ParameterKind::XY => "Enter parameter name <XY>:".into(),
            Stage::LinearName if self.kind == ParameterKind::Polar => "Enter parameter name <Polar>:".into(),
            Stage::LinearName if self.kind == ParameterKind::Alignment => "Enter parameter name <Alignment>:".into(),
            Stage::LinearName if self.option_return == Stage::VisibilityLocation => "Enter parameter name <Visibility1>:".into(),
            Stage::LinearName => "Enter parameter name <Linear1>:".into(),
            Stage::LinearLabel if self.kind == ParameterKind::XY => if self.second_axis {
                "Enter vertical distance label:".into()
            } else { "Enter horizontal distance label:".into() },
            Stage::LinearLabel if self.kind == ParameterKind::Polar => if self.second_axis {
                "Enter angle label:".into()
            } else { "Enter distance label:".into() },
            Stage::LinearLabel => "Enter label:".into(),
            Stage::LinearValueSet if self.kind == ParameterKind::XY => if self.second_axis {
                "Enter vertical distance value set type [None/List/Increment] <None> :".into()
            } else { "Enter horizontal distance value set type [None/List/Increment] <None> :".into() },
            Stage::LinearValueSet if self.paired() && self.second_axis && self.kind == ParameterKind::Polar =>
                "Enter angle value set type [None/List/Increment] <None> :".into(),
            Stage::LinearValueSet => {
                "Enter distance value set type [None/List/Increment] <None> :".into()
            }
            Stage::LinearList if rotation || self.kind == ParameterKind::Polar && self.second_axis => {
                "Enter list of angle values in degrees (separated by commas):".into()
            }
            Stage::LinearList => "Enter list of distance values (separated by commas):".into(),
            Stage::LinearIncrement => "Enter minimum, maximum, increment:".into(),
            Stage::VisibilityLocation => {
                "Specify parameter location or [Name/Label/Description/Palette]:".into()
            }
            Stage::VisibilityGrips => "Enter number of grips [0/1] <1>:".into(),
            Stage::VisibilityName => "Enter parameter name <Visibility1>:".into(),
            Stage::VisibilityLabel => "Enter label:".into(),
            Stage::ActionParameter => "Select parameter:".into(),
            Stage::ActionKind if self.kind == ParameterKind::Flip => "Enter action type [Flip]:".into(),
            Stage::ActionKind if self.kind == ParameterKind::Rotation => "Enter action type [Rotate]:".into(),
            Stage::ActionKind if self.kind == ParameterKind::Point => "Enter action type [Move/sTretch]:".into(),
            Stage::ActionKind if self.kind == ParameterKind::Polar => "Enter action type [Array/Move/Scale/sTretch/Polar sTretch]:".into(),
            Stage::ActionKind => "Enter action type [Array/Move/Scale/sTretch]:".into(),
            Stage::ActionPoint if self.action == ActionType::PolarStretch => {
                "Specify parameter point to associate with action or enter [sTart point/Second point] <Second>:".into()
            }
            Stage::ActionPoint if linear_action => {
                "Specify parameter point to associate with action or enter [sTart point/Second point] <Start>:"
                    .into()
            }
            Stage::ActionPoint => "Specify action location:".into(),
            Stage::ActionRotateBase => "Specify base point of rotation:".into(),
            Stage::ActionFrameFirst => {
                "Specify first corner of stretch frame or [CPolygon]:".into()
            }
            Stage::ActionFrameSecond => "Specify opposite corner:".into(),
            Stage::ActionPolygon => "Specify polygon point:".into(),
            Stage::ActionObjects if self.action == ActionType::PolarStretch => "Select objects to stretch".into(),
            Stage::ActionObjects => "Select objects:".into(),
            Stage::ActionRotateObjects => "Select objects to rotate only".into(),
            Stage::ScaleBaseType => "Specify base type [Dependent/Independent] <Dependent>:".into(),
            Stage::ScaleBase => "Specify base point location:".into(),
            Stage::ScaleType => "Enter scale type [X/Y/XY] <XY>:".into(),
            Stage::ArrayRows | Stage::ArrayCellSecond => "Enter the distance between rows or specify unit cell (---):".into(),
            Stage::ArrayColumns => "Enter the distance between columns (|||):".into(),
            Stage::VisibilityObjects if self.members.is_empty() => {
                format!("Select objects to {verb}:")
            }
            Stage::VisibilityObjects => "Select objects:".into(),
            Stage::VisibilityCurrent => {
                let scope = if showing { "Show" } else { "Hide" };
                format!("{scope} for current state or all visibility states [Current/All] <Current>:")
            }
            Stage::StateOption => "Enter an option [New/Set/Delete] <New>:".into(),
            Stage::StateName => "Enter state name:".into(),
            Stage::SaveAsName => "Enter new block name:".into(),
            Stage::PointLocation => "Specify parameter location or [Name/Label/Chain/Description/Palette]:".into(),
            Stage::PointLabel => "Specify label location:".into(),
            Stage::LookupLocation => "Specify parameter location or [Name/Label/Description/Palette]:".into(),
            Stage::LookupGrips => "Enter number of grips [0/1] <1>:".into(),
            Stage::Description => "Enter description:".into(),
            Stage::Palette => "Show properties in palette? [Yes/No] <Yes>:".into(),
            Stage::LookupInputs => "Enter input properties (parameter names, comma-separated):".into(),
            Stage::LookupRow => "Enter lookup row <value; value; ...; lookup name> or <done>:".into(),
            Stage::LookupReverse => "Allow reverse lookup? [Yes/No] <Yes>:".into(),
            Stage::Chain => "Evaluate associated actions when parameter is edited by another action? [Yes/No] <No>:".into(),
            Stage::AlignmentBase => "Specify base point of alignment or [Name]:".into(),
            Stage::AlignmentEnd => "Specify alignment direction or alignment type [Type] <Type>:".into(),
            Stage::BaseLocation => "Specify parameter location:".into(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.stage {
            Stage::ParameterType => vec![
                CmdOption::new("Linear", "LINEAR"),
                CmdOption::new("Rotation", "ROTATION"),
                CmdOption::new("Flip", "FLIP"),
                CmdOption::new("Visibility", "VISIBILITY"),
                CmdOption::new("pOint", "POINT"),
                CmdOption::new("lookUp", "LOOKUP"),
                CmdOption::new("Alignment", "ALIGNMENT"),
                CmdOption::new("Base", "BASE"),
                CmdOption::new("Polar", "POLAR"),
                CmdOption::new("Xy", "XY"),
            ],
            Stage::LinearStart => {
                let mut options = vec![
                    CmdOption::new("Name", "NAME"),
                    CmdOption::new("Label", "LABEL"),
                    CmdOption::new("Value set", "VALUESET"),
                    CmdOption::new("Description", "DESCRIPTION"),
                    CmdOption::new("Palette", "PALETTE"),
                ];
                if self.kind != ParameterKind::Rotation {
                    options.push(CmdOption::new("Chain", "CHAIN"));
                    if self.kind == ParameterKind::Linear {
                        options.push(CmdOption::new("Base", "BASE"));
                    }
                }
                options
            }
            Stage::AlignmentBase => vec![CmdOption::new("Name", "NAME")],
            Stage::AlignmentEnd => vec![CmdOption::new("Type", "TYPE")],
            Stage::LinearValueSet => vec![
                CmdOption::new("None", "NONE"),
                CmdOption::new("List", "LIST"),
                CmdOption::new("Increment", "INCREMENT"),
            ],
            Stage::VisibilityLocation => vec![
                CmdOption::new("Name", "NAME"),
                CmdOption::new("Label", "LABEL"),
                CmdOption::new("Description", "DESCRIPTION"),
                CmdOption::new("Palette", "PALETTE"),
            ],
            Stage::PointLocation | Stage::LookupLocation | Stage::FlipBase => {
                let mut options = vec![
                    CmdOption::new("Name", "NAME"),
                    CmdOption::new("Label", "LABEL"),
                    CmdOption::new("Description", "DESCRIPTION"),
                    CmdOption::new("Palette", "PALETTE"),
                ];
                if self.stage == Stage::PointLocation {
                    options.push(CmdOption::new("Chain", "CHAIN"));
                }
                options
            }
            Stage::Palette | Stage::LookupReverse | Stage::Chain => {
                vec![CmdOption::new("Yes", "YES"), CmdOption::new("No", "NO")]
            }
            Stage::ActionParameter => self
                .parameters
                .iter()
                .map(|p| CmdOption::new(&p.name, &p.name))
                .collect(),
            Stage::ActionKind if self.kind == ParameterKind::Point => vec![
                CmdOption::new("Move", "MOVE"),
                CmdOption::new("sTretch", "STRETCH"),
            ],
            Stage::ActionKind if self.kind == ParameterKind::Flip => vec![CmdOption::new("Flip", "FLIP")],
            Stage::ActionKind if self.kind == ParameterKind::Rotation => vec![CmdOption::new("Rotate", "ROTATE")],
            Stage::ActionKind => {
                let mut options = vec![
                    CmdOption::new("Array", "ARRAY"),
                    CmdOption::new("Move", "MOVE"),
                    CmdOption::new("Scale", "SCALE"),
                    CmdOption::new("sTretch", "STRETCH"),
                ];
                if self.kind == ParameterKind::Polar {
                    options.push(CmdOption::new("Polar sTretch", "POLARSTRETCH"));
                }
                options
            }
            Stage::ActionFrameFirst => vec![CmdOption::new("CPolygon", "CPOLYGON")],
            Stage::ActionPoint if self.action == ActionType::PolarStretch || self.kind == ParameterKind::Linear => vec![
                CmdOption::new("sTart point", "START"),
                CmdOption::new("Second point", "SECOND"),
            ],
            Stage::ScaleBaseType => vec![CmdOption::new("Dependent", "DEPENDENT"), CmdOption::new("Independent", "INDEPENDENT")],
            Stage::ScaleType => vec![CmdOption::new("X", "X"), CmdOption::new("Y", "Y"), CmdOption::new("XY", "XY")],
            Stage::VisibilityCurrent => vec![
                CmdOption::new("Current", "CURRENT"),
                CmdOption::new("All", "ALL"),
            ],
            Stage::StateOption => vec![
                CmdOption::new("New", "NEW"),
                CmdOption::new("Set", "SET"),
                CmdOption::new("Delete", "DELETE"),
            ],
            _ => Vec::new(),
        }
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if !pt.is_finite() {
            return CmdResult::ReportError("The parameter points must be finite.".into());
        }
        if matches!(self.stage, Stage::LinearEnd | Stage::AlignmentEnd) {
            if let Some(base) = self.base {
                let delta = pt - base;
                let length = if matches!(self.kind, ParameterKind::Polar | ParameterKind::Alignment)
                {
                    delta.x.hypot(delta.y)
                } else {
                    delta.x.hypot(delta.y).hypot(delta.z)
                };
                if !length.is_finite() {
                    return CmdResult::ReportError("The parameter points must be finite.".into());
                }
                if self.kind == ParameterKind::Polar && !(base.x + length).is_finite() {
                    return CmdResult::ReportError("The parameter points must be finite.".into());
                }
                if length <= 1e-9
                    && matches!(
                        self.kind,
                        ParameterKind::Linear
                            | ParameterKind::Rotation
                            | ParameterKind::Polar
                            | ParameterKind::Alignment
                    )
                {
                    return CmdResult::ReportError(
                        "A parameter needs two different points.".into(),
                    );
                }
            }
        }
        match self.stage {
            Stage::ActionKind if matches!(self.kind, ParameterKind::Flip | ParameterKind::Rotation) => {
                // Keep the existing typed-location form of BACTION scripts.
                self.stage = Stage::ActionPoint;
                self.on_point(pt)
            }
            Stage::AlignmentBase => {
                self.base = Some(pt);
                self.stage = Stage::AlignmentEnd;
                CmdResult::ReportMeasurement("Alignment type = Perpendicular".into())
            }
            Stage::AlignmentEnd => self.finish(AuthorRequest::Alignment {
                name: self.sample_name("Alignment"),
                base: Self::array(self.base.unwrap_or(pt)),
                end: Self::array(pt),
                perpendicular: self.perpendicular,
            }),
            Stage::BaseLocation => self.finish(AuthorRequest::BasePoint {
                name: self.sample_name("Base Point"),
                location: Self::array(pt),
            }),
            Stage::ActionParameter => {
                // A pick on a parameter chooses it; a miss asks again.
                match nearest_parameter(&self.parameters, pt) {
                    Some(index) => {
                        let pick = self.parameters[index].clone();
                        self.after_parameter_chosen(&pick)
                    }
                    None => CmdResult::NeedPoint,
                }
            }
            Stage::FlipBase => {
                self.base = Some(pt);
                self.stage = Stage::FlipEnd;
                CmdResult::NeedPoint
            }
            Stage::FlipEnd => {
                self.end = Some(pt);
                self.stage = Stage::FlipLabel;
                CmdResult::NeedPoint
            }
            Stage::FlipLabel => {
                self.grip = Some(pt);
                self.stage = Stage::FlipName;
                CmdResult::NeedPoint
            }
            Stage::ActionRotateBase => {
                self.rotate_base = Some(pt);
                self.stage = Stage::ActionObjects;
                CmdResult::NeedPoint
            }
            Stage::LinearStart => {
                self.base = Some(pt);
                self.after_linear_start()
            }
            Stage::LinearEnd if self.kind == ParameterKind::Linear => {
                self.end = Some(pt);
                self.stage = Stage::LinearLabelPoint;
                CmdResult::NeedPoint
            }
            Stage::LinearLabelPoint if self.kind == ParameterKind::Polar => {
                if let (Some(base), Some(end)) = (self.base, self.end) {
                    let vector = |p: DVec3| codec::types::Vector3::new(p.x, p.y, p.z);
                    if let Err(message) = crate::app::dynamic_author::polar_label_offset(
                        vector(base),
                        vector(end),
                        vector(pt),
                    ) {
                        return CmdResult::ReportError(message);
                    }
                }
                self.grip = Some(pt);
                self.after_linear_end()
            }
            Stage::LinearLabelPoint => {
                // AutoCAD asks for the label location; this version accepts it but does
                // not store or draw it (labels are not supported yet).
                self.stage = Stage::LinearGrips;
                CmdResult::NeedPoint
            }
            Stage::LinearEnd => {
                self.end = Some(pt);
                if self.kind == ParameterKind::Polar {
                    self.stage = Stage::LinearLabelPoint;
                    CmdResult::NeedPoint
                } else {
                    self.after_linear_end()
                }
            }
            Stage::VisibilityLocation => {
                self.grip = Some(pt);
                self.stage = Stage::VisibilityGrips;
                CmdResult::NeedPoint
            }
            Stage::ActionPoint => {
                if self.action == ActionType::PolarStretch {
                    let (base, end) = self.parameter_points();
                    let a = (pt.x - base.x).hypot(pt.y - base.y);
                    let b = (pt.x - end.x).hypot(pt.y - end.y);
                    if !a.is_finite() || !b.is_finite() {
                        return CmdResult::ReportError("The parameter points must be finite.".into());
                    }
                    self.base_tied = a < b;
                    self.display = Some(if self.base_tied { base } else { end });
                    return self.after_associate();
                }
                self.display = Some(pt);
                self.stage = match self.kind {
                    ParameterKind::Linear
                    | ParameterKind::Point
                    | ParameterKind::XY
                    | ParameterKind::Polar
                        if self.action == ActionType::Stretch =>
                    {
                        Stage::ActionFrameFirst
                    }
                    ParameterKind::Linear | ParameterKind::Point | ParameterKind::XY | ParameterKind::Polar | ParameterKind::Flip => {
                        Stage::ActionObjects
                    }
                    ParameterKind::Rotation => Stage::ActionRotateBase,
                    ParameterKind::Lookup => Stage::LookupInputs,
                    ParameterKind::Alignment | ParameterKind::BasePoint => {
                        return CmdResult::NeedPoint
                    }
                };
                CmdResult::NeedPoint
            }
            Stage::ActionFrameFirst => {
                self.frame_first = Some(pt);
                self.stage = Stage::ActionFrameSecond;
                CmdResult::NeedPoint
            }
            Stage::ActionFrameSecond => {
                let first = self.frame_first.unwrap_or(pt);
                self.frame = Some([first, pt]);
                self.stage = Stage::ActionObjects;
                // AutoCAD prints this line before its object prompt.
                CmdResult::ReportMeasurement("Specify objects to stretch".into())
            }
            Stage::ActionPolygon => {
                let point = [pt.x, pt.y];
                if self.polygon.last() == Some(&point) {
                    return CmdResult::ReportError("CPolygon cannot repeat consecutive points.".into());
                }
                if let Some(last) = self.polygon.last() {
                    let delta = [point[0] - last[0], point[1] - last[1]];
                    if !delta[0].hypot(delta[1]).is_finite() {
                        return CmdResult::ReportError("The parameter points must be finite.".into());
                    }
                    let segment = kernel::geom2d::Curve::Line(kernel::geom2d::Line { start: *last, end: point });
                    let tolerance = kernel::geom2d::Tolerance::default();
                    for (index, pair) in self.polygon.windows(2).enumerate() {
                        let edge = kernel::geom2d::Curve::Line(kernel::geom2d::Line { start: pair[0], end: pair[1] });
                        let adjacent = index + 2 == self.polygon.len();
                        let crosses = !adjacent && (!kernel::geom2d::intersect(&edge, &segment, tolerance).is_empty()
                            || kernel::geom2d::distance_to(&edge, point) <= tolerance.linear()
                            || kernel::geom2d::distance_to(&segment, pair[1]) <= tolerance.linear());
                        if crosses || kernel::geom2d::distance_to(&segment, pair[0]) <= tolerance.linear() {
                            return CmdResult::ReportError("CPolygon must not self-intersect.".into());
                        }
                    }
                }
                self.polygon.push(point);
                CmdResult::NeedPoint
            }
            Stage::ScaleBase => {
                self.scale_base = Some(pt);
                self.after_scale_base()
            }
            Stage::ArrayRows => {
                self.cell_first = Some(pt);
                self.stage = Stage::ArrayCellSecond;
                CmdResult::NeedPoint
            }
            Stage::ArrayCellSecond => {
                let Some(first) = self.cell_first else { return CmdResult::NeedPoint };
                let column = (pt.x - first.x).abs();
                let row = (pt.y - first.y).abs();
                if !valid_array_offset(column) || !valid_array_offset(row) {
                    return CmdResult::ReportError("The array offset must be a finite distance larger than zero.".into());
                }
                self.column_offset = column;
                self.row_offset = row;
                self.finish_action()
            }
            Stage::PointLocation => {
                self.base = Some(pt);
                self.stage = Stage::PointLabel;
                CmdResult::NeedPoint
            }
            Stage::PointLabel => self.finish(AuthorRequest::Point {
                name: self.name_or("Point1"),
                description: self.description.clone(),
                location: Self::array(self.base.unwrap_or(pt)),
                label_point: Self::array(pt),
            }),
            Stage::LookupLocation => {
                self.base = Some(pt);
                self.stage = Stage::LookupGrips;
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let t = text.trim();
        if matches!(
            self.stage,
            Stage::LinearStart
                | Stage::FlipBase
                | Stage::VisibilityLocation
                | Stage::PointLocation
                | Stage::LookupLocation
                | Stage::AlignmentBase
        ) {
            let next = match t.to_ascii_uppercase().as_str() {
                "N" | "NAME" => Some(Stage::LinearName),
                "L" | "LABEL" if self.stage != Stage::AlignmentBase => Some(Stage::LinearLabel),
                "D" | "DESCRIPTION" if self.stage != Stage::AlignmentBase => {
                    Some(Stage::Description)
                }
                "P" | "PALETTE" if self.stage != Stage::AlignmentBase => Some(Stage::Palette),
                "C" | "CHAIN"
                    if self.stage == Stage::PointLocation
                        || self.stage == Stage::LinearStart
                            && self.kind != ParameterKind::Rotation =>
                {
                    Some(Stage::Chain)
                }
                _ => None,
            };
            if let Some(next) = next {
                self.option_return = self.stage;
                self.second_axis = false;
                self.stage = next;
                return Some(CmdResult::NeedPoint);
            }
        }
        match self.stage {
            Stage::ParameterType => self.choose_parameter_type(t),
            Stage::LinearStart => match t.to_ascii_uppercase().as_str() {
                "NAME" | "N" => {
                    self.stage = Stage::LinearName;
                    Some(CmdResult::NeedPoint)
                }
                "LABEL" | "L" => {
                    self.stage = Stage::LinearLabel;
                    Some(CmdResult::NeedPoint)
                }
                "VALUESET" | "VALUE" | "V" => {
                    self.second_axis = false;
                    self.stage = Stage::LinearValueSet;
                    Some(CmdResult::NeedPoint)
                }
                "DESCRIPTION" | "D" => Some(Self::unsupported("Description")),
                "BASE" | "B" => Some(Self::unsupported("Base")),
                "PALETTE" | "P" => Some(Self::unsupported("Palette")),
                _ => None,
            },
            Stage::LinearName => {
                if !t.is_empty()
                    && (self
                        .parameters
                        .iter()
                        .any(|p| p.name.eq_ignore_ascii_case(t))
                        || self
                            .lookup_inputs
                            .iter()
                            .any(|p| p.name().eq_ignore_ascii_case(t)))
                {
                    return Some(CmdResult::ReportError(format!(
                        "A parameter named \"{t}\" already exists."
                    )));
                }
                self.name = t.to_string();
                self.stage = self.option_return;
                Some(CmdResult::NeedPoint)
            }
            Stage::LinearLabel => {
                if self.paired() && self.second_axis {
                    if !t.is_empty() {
                        self.secondary_label = Some(t.to_string());
                    }
                    self.second_axis = false;
                    self.stage = self.option_return;
                } else {
                    if !t.is_empty() {
                        self.property_label = Some(t.to_string());
                    }
                    if self.paired() {
                        self.second_axis = true;
                    } else {
                        self.stage = self.option_return;
                    }
                }
                Some(CmdResult::NeedPoint)
            }
            Stage::LinearValueSet => match t.to_ascii_uppercase().as_str() {
                "" | "NONE" | "N" => {
                    Some(self.accept_values(LinearValues::None))
                }
                "LIST" | "L" => {
                    self.stage = Stage::LinearList;
                    Some(CmdResult::NeedPoint)
                }
                "INCREMENT" | "I" => {
                    self.stage = Stage::LinearIncrement;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Stage::LinearList => match Self::linear_values_text(t) {
                Some(values) => Some(self.accept_values(values)),
                None => Some(CmdResult::ReportError(
                    "Enter list of distance values (separated by commas).".into(),
                )),
            },
            Stage::LinearIncrement => match Self::increment_text(t) {
                Some(values) => Some(self.accept_values(values)),
                None => Some(CmdResult::ReportError(
                    "Enter minimum, maximum, increment.".into(),
                )),
            },
            Stage::VisibilityLocation => match t.to_ascii_uppercase().as_str() {
                "NAME" | "N" => {
                    self.stage = Stage::VisibilityName;
                    Some(CmdResult::NeedPoint)
                }
                "LABEL" | "L" => {
                    self.stage = Stage::VisibilityLabel;
                    Some(CmdResult::NeedPoint)
                }
                "DESCRIPTION" | "D" => Some(Self::unsupported("Description")),
                "PALETTE" | "P" => Some(Self::unsupported("Palette")),
                _ => None,
            },
            Stage::VisibilityGrips => match t.to_ascii_uppercase().as_str() {
                "" | "1" => Some(self.finish_visibility_parameter()),
                "0" => Some(CmdResult::ReportError(
                    "Only 1 grip is supported for a visibility parameter in this version.".into(),
                )),
                _ => None,
            },
            Stage::LinearGrips => match t {
                "" | "2" => Some(self.after_linear_end()),
                "0" | "1" => Some(CmdResult::ReportError(
                    "Only 2 grips are supported for a linear parameter in this version.".into(),
                )),
                _ => None,
            },
            Stage::VisibilityName => {
                self.name = t.to_string();
                self.stage = Stage::VisibilityLocation;
                Some(CmdResult::NeedPoint)
            }
            Stage::VisibilityLabel => {
                self.property_label = Some(t.to_string());
                self.stage = Stage::VisibilityLocation;
                Some(CmdResult::NeedPoint)
            }
            Stage::FlipName => {
                if !t.is_empty() {
                    self.name = t.to_string();
                }
                self.stage = Stage::FlipStates;
                Some(CmdResult::NeedPoint)
            }
            Stage::FlipStates => {
                let mut parts = t.split(';').map(str::trim);
                self.base_state = parts.next().unwrap_or("").to_string();
                self.flipped_state = parts.next().unwrap_or("").to_string();
                Some(self.finish_flip())
            }
            Stage::ActionParameter => {
                let found = self
                    .parameters
                    .iter()
                    .find(|p| p.name.eq_ignore_ascii_case(t))
                    .cloned();
                found.map(|pick| self.after_parameter_chosen(&pick))
            }
            Stage::ActionPoint if self.kind == ParameterKind::Linear || self.action == ActionType::PolarStretch => {
                // sTart point (T) or Second point (S) of the parameter; Enter is Start.
                let (start, second) = self.parameter_points();
                match t.to_ascii_uppercase().as_str() {
                    "T" | "START" => {
                        self.base_tied = true;
                        self.display = Some(start);
                        Some(self.after_associate())
                    }
                    "S" | "SECOND" => {
                        self.base_tied = false;
                        self.display = Some(second);
                        Some(self.after_associate())
                    }
                    _ => None,
                }
            }
            Stage::ActionFrameFirst => match t.to_ascii_uppercase().as_str() {
                "CP" | "CPOLYGON" => {
                    self.stage = Stage::ActionPolygon;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Stage::ScaleBaseType => match t.to_ascii_uppercase().as_str() {
                "D" | "DEPENDENT" => {
                    self.scale_base = None;
                    Some(self.after_scale_base())
                }
                "I" | "INDEPENDENT" => {
                    self.stage = Stage::ScaleBase;
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError("Specify Dependent or Independent.".into())),
            },
            Stage::ScaleType => match t.to_ascii_uppercase().as_str() {
                "XY" => {
                    self.stage = Stage::ActionObjects;
                    Some(CmdResult::NeedPoint)
                }
                "X" | "Y" => Some(Self::unsupported(&format!("XY scale type {}", t.to_ascii_uppercase()))),
                _ => Some(CmdResult::ReportError("Specify scale type X, Y or XY.".into())),
            },
            Stage::ArrayRows | Stage::ArrayColumns => {
                if self.stage == Stage::ArrayRows && t.contains(',') { return None; }
                let offset = match t.parse::<f64>() {
                    Ok(value) if valid_array_offset(value) => value,
                    _ => return Some(CmdResult::ReportError("The array offset must be a finite distance larger than zero.".into())),
                };
                if self.stage == Stage::ArrayRows {
                    self.row_offset = offset;
                    self.stage = Stage::ArrayColumns;
                    Some(CmdResult::NeedPoint)
                } else {
                    self.column_offset = offset;
                    Some(self.finish_action())
                }
            }
            Stage::ActionKind if matches!(self.kind, ParameterKind::Flip | ParameterKind::Rotation) => {
                let word = t.to_ascii_uppercase();
                if (self.kind == ParameterKind::Flip && matches!(word.as_str(), "F" | "FLIP"))
                    || (self.kind == ParameterKind::Rotation && matches!(word.as_str(), "R" | "ROTATE"))
                {
                    self.display = Some(self.parameter_points().1);
                    self.stage = if self.kind == ParameterKind::Flip { Stage::ActionObjects } else { Stage::ActionRotateBase };
                    Some(CmdResult::NeedPoint)
                } else { None }
            }
            Stage::ActionKind => match t.to_ascii_uppercase().as_str() {
                "ARRAY" | "A" | "SCALE" | "S" => {
                    if self.kind == ParameterKind::Point {
                        return Some(Self::unsupported(if matches!(t.to_ascii_uppercase().as_str(), "A" | "ARRAY") { "Array action on a Point parameter" } else { "Scale action on a Point parameter" }));
                    }
                    self.action = if matches!(t.to_ascii_uppercase().as_str(), "A" | "ARRAY") { ActionType::Array } else { ActionType::Scale };
                    self.display = Some(self.parameter_points().1);
                    self.stage = if self.action == ActionType::Array { Stage::ActionObjects } else { Stage::ScaleBaseType };
                    Some(CmdResult::NeedPoint)
                }
                "POLARSTRETCH" | "POLAR STRETCH" | "PT" | "POLAR" | "P" => {
                    if self.kind != ParameterKind::Polar {
                        return Some(CmdResult::ReportError("Polar Stretch requires a Polar parameter.".into()));
                    }
                    self.action = ActionType::PolarStretch;
                    self.stage = Stage::ActionPoint;
                    Some(CmdResult::NeedPoint)
                }
                "STRETCH" | "T" => {
                    self.action = ActionType::Stretch;
                    if self.paired() {
                        let (_, end) = self.parameter_points();
                        self.display = Some(end);
                        return Some(self.after_associate());
                    }
                    self.stage = Stage::ActionPoint;
                    Some(CmdResult::NeedPoint)
                }
                "MOVE" | "M" => {
                    self.action = ActionType::Move;
                    if self.paired() {
                        let (_, end) = self.parameter_points();
                        self.display = Some(end);
                        return Some(self.after_associate());
                    }
                    self.stage = Stage::ActionPoint;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Stage::VisibilityCurrent => match t.to_ascii_uppercase().as_str() {
                "" | "CURRENT" | "C" => {
                    self.current_only = true;
                    Some(self.finish_visibility())
                }
                "ALL" | "A" => {
                    self.current_only = false;
                    Some(self.finish_visibility())
                }
                _ => None,
            },
            Stage::StateOption => {
                let op = match t.to_ascii_uppercase().as_str() {
                    "NEW" | "N" => StateOp::New,
                    "SET" | "S" => StateOp::Set,
                    "DELETE" | "D" => StateOp::Delete,
                    _ => return None,
                };
                self.state_op = Some(op);
                self.stage = Stage::StateName;
                Some(CmdResult::NeedPoint)
            }
            Stage::StateName => {
                self.state_name = t.to_string();
                let name = self.state_name.clone();
                let request = match self.state_op {
                    Some(StateOp::New) => AuthorRequest::NewState { name },
                    Some(StateOp::Set) => AuthorRequest::SetState { name },
                    _ => AuthorRequest::DeleteState { name },
                };
                Some(self.finish(request))
            }
            Stage::SaveAsName => {
                if t.is_empty() {
                    return None;
                }
                let request = AuthorRequest::SaveAs {
                    name: t.to_string(),
                };
                Some(self.finish(request))
            }
            Stage::Description => {
                self.description = t.to_string();
                self.stage = self.option_return;
                Some(CmdResult::NeedPoint)
            }
            Stage::Palette => match t.to_ascii_uppercase().as_str() {
                "" | "YES" | "Y" | "NO" | "N" => {
                    self.show_properties = !matches!(t.to_ascii_uppercase().as_str(), "NO" | "N");
                    self.stage = self.option_return;
                    Some(CmdResult::NeedPoint)
                }
                _ => None,
            },
            Stage::Chain => match t.to_ascii_uppercase().as_str() {
                "" | "NO" | "N" | "YES" | "Y" => {
                    self.chain_actions = matches!(t.to_ascii_uppercase().as_str(), "YES" | "Y");
                    self.stage = self.option_return;
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError("Enter Yes or No.".into())),
            },
            Stage::AlignmentEnd if matches!(t.to_ascii_uppercase().as_str(), "TYPE" | "T") => {
                self.perpendicular = !self.perpendicular;
                Some(CmdResult::ReportMeasurement(format!(
                    "Alignment type = {}",
                    if self.perpendicular {
                        "Perpendicular"
                    } else {
                        "Tangent"
                    }
                )))
            }
            Stage::LookupGrips => match t {
                "" | "1" => Some(self.finish_lookup(true)),
                "0" => Some(self.finish_lookup(false)),
                _ => None,
            },
            Stage::LookupInputs => {
                let inputs = t.split(',').map(|name| {
                    let name = name.trim();
                    self.lookup_inputs.iter().find(|input| input.name().eq_ignore_ascii_case(name))
                        .cloned().ok_or_else(|| format!("There is no parameter \"{name}\"."))
                        .and_then(|input| match input {
                            LookupInput::Unsupported { .. } => Err("Lookup input from a rotation or flip parameter is not supported in this version.".into()),
                            _ => Ok(input),
                        })
                }).collect::<Result<Vec<_>, String>>().and_then(|inputs| {
                    match inputs.iter().enumerate().find(|(k, input)| inputs[..*k].iter().any(|other| other.name() == input.name())) {
                        Some((_, input)) => Err(format!("\"{}\" is listed twice as an input property.", input.name())),
                        None => Ok(inputs),
                    }
                });
                Some(match inputs {
                    Ok(inputs) => {
                        self.table_inputs = inputs;
                        self.stage = Stage::LookupRow;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                })
            }
            Stage::LookupRow => {
                if t.is_empty() || t.eq_ignore_ascii_case("done") {
                    return Some(self.end_lookup_rows());
                }
                let row: Vec<String> = t.split(';').map(|value| value.trim().to_string()).collect();
                let result = crate::app::dynamic_author::check_lookup_row(
                    &self.table_inputs,
                    &self.table_rows,
                    &row,
                );
                Some(match result {
                    Ok(()) => {
                        self.table_rows.push(row);
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                })
            }
            Stage::LookupReverse => match t.to_ascii_uppercase().as_str() {
                "" | "YES" | "Y" => Some(self.finish_lookup_action(true)),
                "NO" | "N" => Some(self.finish_lookup_action(false)),
                _ => None,
            },
            _ => None,
        }
    }

    /// Names and labels are free text (no case change, no expression evaluation);
    /// keyword and number-list answers are single tokens; points take keywords.
    fn input_kind(&self) -> crate::command::InputKind {
        use crate::command::InputKind;
        match self.stage {
            Stage::LinearName
            | Stage::LinearLabel
            | Stage::LinearList
            | Stage::LinearIncrement
            | Stage::VisibilityName
            | Stage::VisibilityLabel
            | Stage::FlipName
            | Stage::FlipStates
            | Stage::StateName
            | Stage::SaveAsName => InputKind::FreeText,
            Stage::Description | Stage::LookupInputs | Stage::LookupRow => InputKind::FreeText,
            Stage::Palette | Stage::LookupGrips | Stage::LookupReverse | Stage::Chain => {
                InputKind::SingleToken
            }
            Stage::ParameterType
            | Stage::LinearValueSet
            | Stage::ActionKind
            | Stage::ScaleBaseType
            | Stage::ScaleType
            | Stage::ArrayColumns
            | Stage::LinearGrips
            | Stage::VisibilityGrips
            | Stage::VisibilityCurrent
            | Stage::StateOption => InputKind::SingleToken,
            _ => InputKind::Point,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(
            self.stage,
            Stage::LinearStart
                | Stage::VisibilityLocation
                | Stage::ActionParameter
                | Stage::ActionPoint
                | Stage::ActionFrameFirst
                | Stage::ArrayRows
                | Stage::FlipBase
                | Stage::PointLocation
                | Stage::LookupLocation
                | Stage::AlignmentBase
                | Stage::AlignmentEnd
        )
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.stage, Stage::ActionObjects | Stage::ActionRotateObjects | Stage::VisibilityObjects)
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if self.stage == Stage::ActionRotateObjects {
            self.rotate_members = handles;
        } else {
            self.members = handles;
        }
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.stage {
            Stage::ParameterType => CmdResult::Cancel,
            Stage::LinearLabel if self.paired() => {
                self.on_text_input("").unwrap_or(CmdResult::NeedPoint)
            }
            Stage::LinearName | Stage::LinearLabel => {
                self.stage = self.option_return;
                CmdResult::NeedPoint
            }
            Stage::LinearStart => CmdResult::NeedPoint,
            Stage::FlipName => {
                self.stage = Stage::FlipStates;
                CmdResult::NeedPoint
            }
            Stage::FlipStates => self.finish_flip(),
            // The default answers the prompts show in angle brackets.
            Stage::LinearGrips => self.after_linear_end(),
            Stage::VisibilityGrips => self.finish_visibility_parameter(),
            Stage::ActionPoint if self.kind == ParameterKind::Linear || self.action == ActionType::PolarStretch => {
                let (start, end) = self.parameter_points();
                self.base_tied = self.action != ActionType::PolarStretch;
                self.display = Some(if self.base_tied { start } else { end });
                self.after_associate()
            }
            Stage::ScaleBaseType => self.after_scale_base(),
            Stage::ScaleType => {
                self.stage = Stage::ActionObjects;
                CmdResult::NeedPoint
            }
            Stage::ActionPolygon => {
                if let Err(message) = check_polygon_frame(&self.polygon) {
                    return CmdResult::ReportError(message);
                }
                self.stage = Stage::ActionObjects;
                CmdResult::NeedPoint
            }
            Stage::StateOption => {
                self.state_op = Some(StateOp::New);
                self.stage = Stage::StateName;
                CmdResult::NeedPoint
            }
            Stage::LinearValueSet => {
                self.accept_values(LinearValues::None)
            }
            Stage::Chain => {
                self.chain_actions = false;
                self.stage = self.option_return;
                CmdResult::NeedPoint
            }
            Stage::AlignmentEnd => {
                self.perpendicular = !self.perpendicular;
                CmdResult::ReportMeasurement(format!(
                    "Alignment type = {}",
                    if self.perpendicular {
                        "Perpendicular"
                    } else {
                        "Tangent"
                    }
                ))
            }
            Stage::ActionObjects => {
                if self.members.is_empty() {
                    return CmdResult::NeedPoint;
                }
                match self.action {
                    ActionType::Array => {
                        self.stage = if self.kind == ParameterKind::XY { Stage::ArrayRows } else { Stage::ArrayColumns };
                        CmdResult::NeedPoint
                    }
                    ActionType::PolarStretch => {
                        self.stage = Stage::ActionRotateObjects;
                        CmdResult::DeselectAndContinue
                    }
                    _ => self.finish_action(),
                }
            }
            Stage::ActionRotateObjects => self.finish_action(),
            Stage::VisibilityObjects => {
                if self.members.is_empty() {
                    return CmdResult::NeedPoint;
                }
                self.stage = Stage::VisibilityCurrent;
                CmdResult::NeedPoint
            }
            Stage::VisibilityCurrent => self.finish_visibility(),
            Stage::Description => {
                self.description.clear();
                self.stage = self.option_return;
                CmdResult::NeedPoint
            }
            Stage::Palette => {
                self.show_properties = true;
                self.stage = self.option_return;
                CmdResult::NeedPoint
            }
            Stage::LookupGrips => self.finish_lookup(true),
            Stage::LookupRow => self.end_lookup_rows(),
            Stage::LookupReverse => self.finish_lookup_action(true),
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

impl BlockAuthorCommand {
    fn finish_action(&mut self) -> CmdResult {
        let display = Self::array(self.display.unwrap_or(DVec3::ZERO));
        let members = self.members_ids();
        let parameter = self.parameter.clone();
        match self.kind {
            ParameterKind::Flip => {
                return self.finish(AuthorRequest::FlipAction {
                    name: "Flip".into(),
                    parameter,
                    display,
                    members,
                })
            }
            ParameterKind::Rotation => {
                let Some(base) = self.rotate_base else {
                    return CmdResult::NeedPoint;
                };
                return self.finish(AuthorRequest::RotateAction {
                    name: "Rotate".into(),
                    parameter,
                    display,
                    base: Self::array(base),
                    members,
                });
            }
            ParameterKind::Linear
            | ParameterKind::Point
            | ParameterKind::XY
            | ParameterKind::Polar => {}
            ParameterKind::Lookup | ParameterKind::Alignment | ParameterKind::BasePoint => {
                return CmdResult::NeedPoint
            }
        }
        match self.action {
            ActionType::Scale => return self.finish(AuthorRequest::Scale {
                name: "Scale".into(), parameter, display,
                base: self.scale_base.map(Self::array), members,
            }),
            ActionType::Array => return self.finish(AuthorRequest::Array {
                name: "Array".into(), parameter, display,
                column_offset: self.column_offset, row_offset: self.row_offset, members,
            }),
            ActionType::PolarStretch => {
                let frame = if self.polygon.is_empty() {
                    let Some([a, b]) = self.frame else { return CmdResult::NeedPoint };
                    vec![[a.x, a.y], [b.x, b.y]]
                } else { self.polygon.clone() };
                return self.finish(AuthorRequest::PolarStretch {
                    name: "Polar Stretch".into(), parameter, display,
                    base_tied: self.base_tied, frame, members,
                    rotate: self.rotate_members.iter().map(|h| h.value()).collect(),
                });
            }
            ActionType::Stretch if !self.polygon.is_empty() => return self.finish(AuthorRequest::PolygonStretch {
                name: "Stretch".into(), parameter, display,
                frame: self.polygon.clone(), members,
            }),
            _ => {}
        }
        if self.action == ActionType::Stretch {
            let Some([a, b]) = self.frame else {
                return CmdResult::NeedPoint;
            };
            self.finish(AuthorRequest::Stretch {
                name: "Stretch".into(),
                parameter,
                display,
                frame: [[a.x, a.y], [b.x, b.y]],
                members,
            })
        } else {
            self.finish(AuthorRequest::Move {
                name: "Move".into(),
                parameter,
                display,
                members,
            })
        }
    }

    fn finish_lookup(&mut self, grips: bool) -> CmdResult {
        let Some(location) = self.base else {
            return CmdResult::NeedPoint;
        };
        self.finish(AuthorRequest::Lookup {
            name: self.name_or("Lookup1"),
            description: self.description.clone(),
            location: Self::array(location),
            grips,
        })
    }

    fn end_lookup_rows(&mut self) -> CmdResult {
        if self.table_rows.is_empty() {
            return CmdResult::ReportError("A lookup table needs at least one row.".into());
        }
        self.stage = Stage::LookupReverse;
        CmdResult::NeedPoint
    }

    fn finish_lookup_action(&mut self, reverse: bool) -> CmdResult {
        let Some(display) = self.display else {
            return CmdResult::NeedPoint;
        };
        self.finish(AuthorRequest::LookupAction {
            parameter: self.parameter.clone(),
            display: Self::array(display),
            inputs: self
                .table_inputs
                .iter()
                .map(|input| input.name().to_string())
                .collect(),
            rows: self.table_rows.clone(),
            reverse,
        })
    }

    /// The start and end points of the parameter the BACTION answer chose.
    fn parameter_points(&self) -> (DVec3, DVec3) {
        self.parameters
            .iter()
            .find(|p| p.name == self.parameter)
            .map(|p| (p.base, p.end))
            .unwrap_or((DVec3::ZERO, DVec3::ZERO))
    }

    /// The stage after a linear action's parameter point: the stretch frame, or the objects for a move.
    fn after_associate(&mut self) -> CmdResult {
        self.stage = if matches!(self.action, ActionType::Stretch | ActionType::PolarStretch) {
            Stage::ActionFrameFirst
        } else {
            Stage::ActionObjects
        };
        CmdResult::NeedPoint
    }

    fn after_scale_base(&mut self) -> CmdResult {
        self.stage = if self.kind == ParameterKind::XY { Stage::ScaleType } else { Stage::ActionObjects };
        CmdResult::NeedPoint
    }

    /// The visibility parameter, once its location and grip count are answered.
    fn finish_visibility_parameter(&mut self) -> CmdResult {
        let Some(grip) = self.grip else {
            return CmdResult::NeedPoint;
        };
        self.finish(AuthorRequest::Visibility {
            name: self.name_or("Visibility1"),
            description: self.description.clone(),
            grip: Self::array(grip),
        })
    }

    fn finish_visibility(&mut self) -> CmdResult {
        let members = self.members_ids();
        let visible = matches!(self.flow, Flow::Visibility { visible: true });
        let all_states = !self.current_only;
        self.finish(AuthorRequest::Visible {
            members,
            visible,
            all_states,
        })
    }
}

/// The stretch frame's point indexes of a line: the end points inside `frame`.
/// Used by the host when it applies a stretch.
pub fn stretch_indexes(start: [f64; 2], end: [f64; 2], frame: [[f64; 2]; 2]) -> Vec<i32> {
    let inside = |p: [f64; 2]| {
        let (x0, x1) = (frame[0][0].min(frame[1][0]), frame[0][0].max(frame[1][0]));
        let (y0, y1) = (frame[0][1].min(frame[1][1]), frame[0][1].max(frame[1][1]));
        p[0] >= x0 && p[0] <= x1 && p[1] >= y0 && p[1] <= y1
    };
    let mut out = Vec::new();
    if inside(start) {
        out.push(0);
    }
    if inside(end) {
        out.push(1);
    }
    out
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["BPARAMETER"]
});
inventory::submit!(crate::command::CommandRegistration {
    names: &["BACTION"]
});
inventory::submit!(crate::command::CommandRegistration {
    names: &["BVSTATE"]
});
inventory::submit!(crate::command::CommandRegistration { names: &["BVHIDE"] });
inventory::submit!(crate::command::CommandRegistration { names: &["BVSHOW"] });
inventory::submit!(crate::command::CommandRegistration {
    names: &["BSAVEAS"]
});
inventory::submit!(crate::command::CommandRegistration {
    names: &["BTESTBLOCK"]
});

/// A parameter of the open block, as BACTION offers it: its name, its kind and the
/// two points it runs between (block coordinates). For a flip that is the axis;
/// for a rotation, the base point and the default arm end.
#[derive(Clone, Debug, PartialEq)]
pub struct ParameterPick {
    pub name: String,
    pub kind: ParameterKind,
    pub base: DVec3,
    pub end: DVec3,
}

/// The parameter a pick lands on: the nearest parameter segment within the pick
/// tolerance (a few percent of its length, at least half a unit). `None` when the
/// point is not on any parameter.
pub fn nearest_parameter(parameters: &[ParameterPick], point: DVec3) -> Option<usize> {
    let mut best: Option<(usize, f64)> = None;
    for (index, parameter) in parameters.iter().enumerate() {
        let axis = parameter.end - parameter.base;
        let length = axis.length();
        let t = if length <= f64::EPSILON {
            if !matches!(
                parameter.kind,
                ParameterKind::Point
                    | ParameterKind::Lookup
                    | ParameterKind::BasePoint
                    | ParameterKind::XY
            ) {
                continue;
            }
            0.0
        } else {
            ((point - parameter.base).dot(axis) / (length * length)).clamp(0.0, 1.0)
        };
        let distance = (parameter.base + axis * t - point).length();
        let tolerance = (0.03 * length).max(0.5);
        if distance <= tolerance && best.map_or(true, |(_, d)| distance < d) {
            best = Some((index, distance));
        }
    }
    best.map(|(index, _)| index)
}
