//! DIM: AutoCAD's smart dimension command (T5-C1, round 2 to the AutoCAD 2027 GUI).
//!
//! The prompt accepts an object or a first extension origin. Each dimension is made
//! by the existing command for its kind, so no dimension geometry lives here:
//!
//! - a line, hovered then picked: an aligned dimension of the line. While it is
//!   hovered the prompt is `Select line to specify extension lines origin:`; after
//!   the pick it asks for the dimension line location or a second line for an angle,
//!   and a second line makes an angular dimension (DIMANGULAR);
//! - a circle, hovered then picked: a diameter. While hovered the prompt is
//!   `Select circle to specify diameter or [Radius/Jogged/Angular]:`; after the pick
//!   it is `Specify diameter dimension location or [Radius/Mtext/Text/text aNgle/Undo]:`
//!   and R, J and A switch the circle to a radius, a jogged radius or an angular;
//! - an arc: a radius (DIMRADIUS);
//! - a typed or clicked origin on no object: a linear dimension (DIMLINEAR).
//!
//! The command repeats after each dimension until Enter or Escape. The start prompt
//! also takes Angular, Baseline, Continue and Ordinate (each starts that command),
//! aliGn and Distribute (arrange selected dimensions, see `CmdResult::ArrangeDimensions`),
//! Layer (see `CmdResult::SetDimensionLayer`) and Undo (see `CmdResult::UndoLastStep`).

use codec::types::Handle;
use codec::EntityType;
use glam::DVec3;

use crate::command::{
    CadCommand, CmdOption, CmdResult, DimensionPreview, DynSpec, InputKind, SelectionEntity,
    WorkingPlane,
};
use crate::modules::annotate::aligned_dim::AlignedDimensionCommand;
use crate::modules::annotate::angular_dim::AngularDimensionCommand;
use crate::modules::annotate::diameter_dim::DiameterDimensionCommand;
use crate::modules::annotate::jogged_radius_dim::JoggedRadiusDimensionCommand;
use crate::modules::annotate::linear_dim::LinearDimensionCommand;
use crate::modules::annotate::radius_dim::RadiusDimensionCommand;
use crate::scene::creation_style::DimensionCreationDefaults;
use crate::scene::model::wire_model::WireModel;
use crate::t;

const START_PROMPT: &str = "DIM  Select objects or specify first extension line origin or [Angular/Baseline/Continue/Ordinate/aliGn/Distribute/Layer/Undo]:";
const LINE_HOVER_PROMPT: &str = "Select line to specify extension lines origin:";
const ARC_HOVER_PROMPT: &str = "Select arc to specify radius:";
const CIRCLE_HOVER_PROMPT: &str = "Select circle to specify diameter or [Radius/Jogged/Angular]:";
const LINE_PLACEMENT_PROMPT: &str =
    "DIM  Specify dimension line location or second line for angle [Mtext/Text/text aNgle/Undo]:";
const CIRCLE_PLACEMENT_PROMPT: &str =
    "DIM  Specify diameter dimension location or [Radius/Mtext/Text/text aNgle/Undo]:";

/// What the object under the cursor at the start prompt would be dimensioned as.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum HoverKind {
    Line,
    Circle,
    Arc,
}

/// An object given to the command, with the point it was picked at.
struct Picked {
    handle: Handle,
    entity: EntityType,
    point: DVec3,
}

/// While a line is hovered its dimension line is previewed this many text heights to
/// the left of the line (from its start to its end): the cursor is on the line, so a
/// line placed at the cursor would lie over the object. AutoCAD previews it clear of
/// the line too; the cursor places the dimension only after the line is picked.
const HOVER_DIMENSION_OFFSET_TEXT_HEIGHTS: f64 = 2.0;

/// The object under the cursor at the start prompt, and the command previewing it.
struct Hover {
    picked: Picked,
    kind: HoverKind,
    segment: Option<usize>,
    source_points: Option<(DVec3, DVec3)>,
    /// The dimension command, given the object, whose preview follows the cursor.
    command: Box<dyn CadCommand>,
}

enum Mode {
    /// Waiting for an object or a first extension origin.
    Start,
    /// A line is dimensioned: its aligned dimension waits for the placement, or for a
    /// second line that makes an angular dimension.
    LineAligned {
        first: Picked,
        aligned: Box<dyn CadCommand>,
    },
    /// A circle is dimensioned as a diameter; R, J and A switch it.
    CircleDiameter {
        circle: Picked,
        diameter: Box<dyn CadCommand>,
    },
    /// A delegated construction is running.
    Delegated(Box<dyn CadCommand>),
    /// Layer: the layer new dimensions go on; `.` is the current layer.
    Layer,
    /// aliGn or Distribute: the base dimension.
    ArrangeBase { distribute: bool },
    /// aliGn or Distribute: the dimensions to arrange, gathered by object selection.
    ArrangeOthers {
        distribute: bool,
        base: Handle,
        others: Vec<Handle>,
    },
    /// Distribute: Equal or Offset.
    DistributeOption { base: Handle, others: Vec<Handle> },
    /// Distribute Offset: the spacing between the dimensions.
    DistributeOffset { base: Handle, others: Vec<Handle> },
}

pub struct DimSmartCommand {
    mode: Mode,
    plane: WorkingPlane,
    /// The entity injected for the next object pick.
    picked: Option<EntityType>,
    hover: Option<Hover>,
    /// The creation defaults and annotation multiplier a jogged radius needs.
    defaults: DimensionCreationDefaults,
    annotation_multiplier: f64,
    /// Dimensions this command has committed, for Undo.
    created: usize,
}

impl DimSmartCommand {
    pub fn new(defaults: DimensionCreationDefaults, annotation_multiplier: f64) -> Self {
        Self {
            mode: Mode::Start,
            plane: WorkingPlane::default(),
            picked: None,
            hover: None,
            defaults,
            annotation_multiplier,
            created: 0,
        }
    }

    fn inner(&self) -> Option<&dyn CadCommand> {
        match &self.mode {
            Mode::LineAligned { aligned, .. } => Some(aligned.as_ref()),
            Mode::CircleDiameter { diameter, .. } => Some(diameter.as_ref()),
            Mode::Delegated(command) => Some(command.as_ref()),
            _ => None,
        }
    }

    fn inner_mut(&mut self) -> Option<&mut dyn CadCommand> {
        match &mut self.mode {
            Mode::LineAligned { aligned, .. } => Some(aligned.as_mut()),
            Mode::CircleDiameter { diameter, .. } => Some(diameter.as_mut()),
            Mode::Delegated(command) => Some(command.as_mut()),
            _ => None,
        }
    }

    /// Back to the DIM prompt, keeping the command active.
    fn restart(&mut self) -> CmdResult {
        self.mode = Mode::Start;
        self.picked = None;
        self.hover = None;
        CmdResult::NeedPoint
    }

    /// A dimension that committed repeats the DIM prompt, as the command does until Enter.
    fn after(&mut self, result: CmdResult) -> CmdResult {
        match result {
            CmdResult::CommitDimension {
                entity,
                association,
                preserve_base_style,
                continue_command: _,
            } => {
                self.created += 1;
                self.restart();
                CmdResult::CommitDimension {
                    entity,
                    association,
                    preserve_base_style,
                    continue_command: true,
                }
            }
            CmdResult::Cancel => self.restart(),
            other => other,
        }
    }

    fn prepared<C: CadCommand + 'static>(&self, mut command: C) -> Box<dyn CadCommand> {
        command.set_working_plane(self.plane);
        Box::new(command)
    }

    /// A linear dimension whose first origin is a typed or clicked point on no object.
    fn start_linear(&mut self, point: DVec3) -> CmdResult {
        let mut linear = LinearDimensionCommand::new();
        linear.set_working_plane(self.plane);
        let result = linear.on_point(point);
        self.mode = Mode::Delegated(Box::new(linear));
        self.after(result)
    }

    /// Give an object to a construction that takes it as its first pick.
    fn delegate_with_object(
        &mut self,
        mut command: Box<dyn CadCommand>,
        picked: Picked,
    ) -> CmdResult {
        command.inject_picked_entity(picked.entity);
        let result = command.on_entity_pick(picked.handle, picked.point);
        self.mode = Mode::Delegated(command);
        self.after(result)
    }

    /// An angular dimension between two picked lines.
    fn start_angular(&mut self, first: Picked, second: Picked) -> CmdResult {
        let mut angular = AngularDimensionCommand::new();
        angular.set_working_plane(self.plane);
        angular.inject_picked_entity(first.entity);
        let _ = angular.on_entity_pick(first.handle, first.point);
        angular.inject_picked_entity(second.entity);
        let result = angular.on_entity_pick(second.handle, second.point);
        self.mode = Mode::Delegated(Box::new(angular));
        self.after(result)
    }

    /// The command that dimensions an object of this kind, given the object.
    fn command_for(&self, kind: HoverKind, picked: &Picked) -> Box<dyn CadCommand> {
        match kind {
            HoverKind::Line => {
                let mut aligned = AlignedDimensionCommand::new();
                aligned.set_working_plane(self.plane);
                aligned.inject_picked_entity(picked.entity.clone());
                let _ = aligned.on_entity_pick(picked.handle, picked.point);
                Box::new(aligned)
            }
            HoverKind::Circle => {
                let mut diameter = DiameterDimensionCommand::new();
                diameter.set_working_plane(self.plane);
                diameter.inject_picked_entity(picked.entity.clone());
                let _ = diameter.on_entity_pick(picked.handle, picked.point);
                Box::new(diameter)
            }
            HoverKind::Arc => {
                let mut radius = RadiusDimensionCommand::new();
                radius.set_working_plane(self.plane);
                radius.inject_picked_entity(picked.entity.clone());
                let _ = radius.on_entity_pick(picked.handle, picked.point);
                Box::new(radius)
            }
        }
    }

    fn source_of(
        entity: &EntityType,
        point: DVec3,
    ) -> Option<(HoverKind, Option<usize>, (DVec3, DVec3))> {
        let (first, second, segment) =
            super::linear_dim::dimension_source_points_with_segment(entity, point)?;
        let radial = crate::scene::dimension_assoc::radial_source_at(
            entity,
            codec::types::Vector3::new(point.x, point.y, point.z),
        );
        let kind = match entity {
            EntityType::Circle(_) => HoverKind::Circle,
            EntityType::Arc(_) => HoverKind::Arc,
            EntityType::Line(_) => HoverKind::Line,
            EntityType::LwPolyline(_) | EntityType::Polyline2D(_) => {
                if radial.is_some_and(|source| {
                    segment.is_some_and(|index| source.marker as usize == index)
                }) {
                    HoverKind::Arc
                } else {
                    HoverKind::Line
                }
            }
            _ => return None,
        };
        Some((kind, segment, (first, second)))
    }

    /// The kind of the object the start prompt is previewing.
    fn hovered_kind(&self) -> Option<HoverKind> {
        self.hover.as_ref().map(|hover| hover.kind)
    }

    /// Where the hovered object's dimension is previewed. A hovered line is previewed
    /// clear of itself; a hovered circle follows the cursor.
    fn hover_placement(&self, hover: &Hover, cursor: DVec3) -> DVec3 {
        if hover.kind != HoverKind::Line {
            return cursor;
        }
        let Some((start, end)) = hover.source_points else {
            return cursor;
        };
        let axis = (self.plane.to_local(end) - self.plane.to_local(start)).normalize_or_zero();
        if axis == DVec3::ZERO {
            return cursor;
        }
        // The left of the line in the working plane, as the aligned dimension measures it.
        let left = self.plane.x * -axis.y + self.plane.y * axis.x;
        let offset =
            HOVER_DIMENSION_OFFSET_TEXT_HEIGHTS * self.defaults.text_height * self.defaults.scale;
        let placement = start * 0.5 + end * 0.5 + left * offset;
        if placement.is_finite() {
            placement
        } else {
            cursor
        }
    }

    /// An object picked at the start prompt chooses the construction.
    fn start_from_object(&mut self, picked: Picked) -> CmdResult {
        let Some((kind, segment, _)) = Self::source_of(&picked.entity, picked.point) else {
            return CmdResult::ReportError(
                t!("DIM  Object cannot be dimensioned: select a line, arc, or circle.")
                    .into_owned(),
            );
        };
        // The preview built while the object was hovered is the construction.
        let hovered = self
            .hover
            .take()
            .filter(|hover| hover.picked.handle == picked.handle && hover.kind == kind && hover.segment == segment);
        let command = match hovered {
            Some(hover) => hover.command,
            None => self.command_for(kind, &picked),
        };
        match kind {
            HoverKind::Line => {
                self.mode = Mode::LineAligned {
                    first: picked,
                    aligned: command,
                };
            }
            HoverKind::Circle => {
                self.mode = Mode::CircleDiameter {
                    circle: picked,
                    diameter: command,
                };
            }
            HoverKind::Arc => self.mode = Mode::Delegated(command),
        }
        CmdResult::NeedPoint
    }

    /// Start an aliGn or Distribute arrangement: its base dimension first.
    fn begin_arrange(&mut self, distribute: bool) -> CmdResult {
        self.mode = Mode::ArrangeBase { distribute };
        self.picked = None;
        CmdResult::NeedPoint
    }

    /// The start prompt's keywords.
    fn start_keyword(&mut self, word: &str) -> Option<CmdResult> {
        let hovered = self.hovered_kind();
        // While an object is hovered the prompt offers only that object's options:
        // a line offers none, a circle offers Radius, Jogged and Angular.
        match hovered {
            Some(HoverKind::Line | HoverKind::Arc) => return None,
            Some(HoverKind::Circle)
                if !matches!(word, "R" | "RADIUS" | "J" | "JOGGED" | "A" | "ANGULAR") =>
            {
                return None;
            }
            _ => {}
        }
        Some(match word {
            "A" | "ANGULAR" if hovered == Some(HoverKind::Circle) => self.switch_hovered_circle(2),
            "A" | "ANGULAR" => CmdResult::Dispatch("DIMANGULAR".to_string()),
            "B" | "BASELINE" => CmdResult::Dispatch("DIMBASELINE".to_string()),
            "C" | "CONTINUE" => CmdResult::Dispatch("DIMCONTINUE".to_string()),
            "O" | "ORDINATE" => CmdResult::Dispatch("DIMORDINATE".to_string()),
            "G" | "ALIGN" => self.begin_arrange(false),
            "D" | "DISTRIBUTE" => self.begin_arrange(true),
            "L" | "LAYER" => {
                self.mode = Mode::Layer;
                CmdResult::NeedPoint
            }
            "U" | "UNDO" => {
                if self.created == 0 {
                    CmdResult::ReportError(t!("Nothing to undo.").into_owned())
                } else {
                    self.created -= 1;
                    CmdResult::UndoLastStep
                }
            }
            "R" | "RADIUS" if hovered == Some(HoverKind::Circle) => self.switch_hovered_circle(0),
            "J" | "JOGGED" if hovered == Some(HoverKind::Circle) => self.switch_hovered_circle(1),
            _ => return None,
        })
    }

    /// Radius (0), jogged (1) or angular (2) on the circle the cursor is over.
    fn switch_hovered_circle(&mut self, kind: u8) -> CmdResult {
        let Some(hover) = self.hover.take() else {
            return CmdResult::ReportError(t!("Invalid option keyword.").into_owned());
        };
        self.give_circle(kind, hover.picked)
    }

    /// Dimension the circle as a radius (0), a jogged radius (1) or an angular (2).
    fn give_circle(&mut self, kind: u8, circle: Picked) -> CmdResult {
        let command: Box<dyn CadCommand> = match kind {
            0 => self.prepared(RadiusDimensionCommand::new()),
            1 => self.prepared(JoggedRadiusDimensionCommand::new(
                self.defaults.clone(),
                self.annotation_multiplier,
            )),
            _ => self.prepared(AngularDimensionCommand::new()),
        };
        self.delegate_with_object(command, circle)
    }

    /// A keyword at a circle's placement prompt: R, J or A switch the circle.
    fn circle_switch(&mut self, word: &str) -> Option<CmdResult> {
        let kind = match word {
            "R" | "RADIUS" => 0,
            "J" | "JOGGED" => 1,
            "A" | "ANGULAR" => 2,
            _ => return None,
        };
        if !matches!(self.mode, Mode::CircleDiameter { .. }) {
            return None;
        }
        let Mode::CircleDiameter { circle, .. } = std::mem::replace(&mut self.mode, Mode::Start)
        else {
            return None;
        };
        Some(self.give_circle(kind, circle))
    }

    fn set_layer(&mut self, text: &str) -> CmdResult {
        let text = text.trim();
        self.restart();
        let name = if text == "." {
            String::new()
        } else {
            text.to_string()
        };
        CmdResult::SetDimensionLayer(name)
    }

    /// The end of an aliGn or Distribute selection: aliGn aligns at once, Distribute
    /// asks for Equal or Offset.
    fn finish_arrange(&mut self) -> CmdResult {
        let Mode::ArrangeOthers {
            distribute,
            base,
            others,
        } = std::mem::replace(&mut self.mode, Mode::Start)
        else {
            return CmdResult::NeedPoint;
        };
        if others.is_empty() {
            self.mode = Mode::ArrangeOthers {
                distribute,
                base,
                others,
            };
            return CmdResult::ReportError(
                t!("DIM: select one or more linear or aligned dimensions.").into_owned(),
            );
        }
        if distribute {
            self.mode = Mode::DistributeOption { base, others };
            CmdResult::NeedPoint
        } else {
            self.restart();
            CmdResult::ArrangeDimensions {
                base,
                others,
                spacing: Some(0.0),
            }
        }
    }

    /// Distribute the dimensions: `spacing` None is Equal, a value is Offset.
    fn distribute_with(
        &mut self,
        base: Handle,
        others: Vec<Handle>,
        spacing: Option<f64>,
    ) -> CmdResult {
        self.restart();
        CmdResult::ArrangeDimensions {
            base,
            others,
            spacing,
        }
    }
}

/// The word a placement prompt takes for an option letter.
fn placement_word(word: &str) -> Option<&'static str> {
    match word {
        "M" | "MTEXT" => Some("MTEXT"),
        "T" | "TEXT" => Some("TEXT"),
        "N" | "ANGLE" => Some("ANGLE"),
        _ => None,
    }
}

impl CadCommand for DimSmartCommand {
    fn name(&self) -> &'static str {
        "DIM"
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
        if let Some(inner) = self.inner_mut() {
            inner.set_working_plane(plane);
        }
    }

    fn set_ctrl(&mut self, ctrl: bool) {
        if let Some(inner) = self.inner_mut() {
            inner.set_ctrl(ctrl);
        }
    }

    fn set_shift(&mut self, shift: bool) {
        if let Some(inner) = self.inner_mut() {
            inner.set_shift(shift);
        }
    }

    fn prompt(&self) -> String {
        match &self.mode {
            Mode::Start => match self.hovered_kind() {
                Some(HoverKind::Line) => LINE_HOVER_PROMPT.to_string(),
                Some(HoverKind::Arc) => ARC_HOVER_PROMPT.to_string(),
                Some(HoverKind::Circle) => CIRCLE_HOVER_PROMPT.to_string(),
                None => START_PROMPT.to_string(),
            },
            Mode::LineAligned { .. } => LINE_PLACEMENT_PROMPT.to_string(),
            Mode::CircleDiameter { .. } => CIRCLE_PLACEMENT_PROMPT.to_string(),
            Mode::Delegated(command) => command.prompt(),
            Mode::Layer => {
                "DIM  Enter default layer for new dimensions, or . for the current layer:"
                    .to_string()
            }
            Mode::ArrangeBase { distribute: false } => {
                "DIM  Select base dimension to align to:".to_string()
            }
            Mode::ArrangeBase { distribute: true } => {
                "DIM  Select base dimension to distribute from:".to_string()
            }
            Mode::ArrangeOthers {
                distribute: false, ..
            } => "DIM  Select dimensions to align (Enter when done):".to_string(),
            Mode::ArrangeOthers {
                distribute: true, ..
            } => "DIM  Select dimensions to distribute (Enter when done):".to_string(),
            Mode::DistributeOption { .. } => {
                "DIM  Enter distribution option [Equal/Offset] <Equal>:".to_string()
            }
            Mode::DistributeOffset { .. } => "DIM  Specify offset spacing:".to_string(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match &self.mode {
            Mode::Start => match self.hovered_kind() {
                // The chips follow the hover prompt (AutoCAD: a line shows none).
                Some(HoverKind::Line | HoverKind::Arc) => Vec::new(),
                Some(HoverKind::Circle) => vec![
                    CmdOption::new("Radius", "RADIUS"),
                    CmdOption::new("Jogged", "JOGGED"),
                    CmdOption::new("Angular", "ANGULAR"),
                ],
                None => vec![
                    CmdOption::new("Angular", "ANGULAR"),
                    CmdOption::new("Baseline", "BASELINE"),
                    CmdOption::new("Continue", "CONTINUE"),
                    CmdOption::new("Ordinate", "ORDINATE"),
                    CmdOption::new("aliGn", "ALIGN"),
                    CmdOption::new("Distribute", "DISTRIBUTE"),
                    CmdOption::new("Layer", "LAYER"),
                    CmdOption::new("Undo", "UNDO"),
                ],
            },
            Mode::DistributeOption { .. } => vec![
                CmdOption::new("Equal", "EQUAL"),
                CmdOption::new("Offset", "OFFSET"),
            ],
            Mode::LineAligned { .. } => vec![
                CmdOption::new("MText", "MTEXT"),
                CmdOption::new("Text", "TEXT"),
                CmdOption::new("text aNgle", "ANGLE"),
                CmdOption::new("Undo", "UNDO"),
            ],
            Mode::CircleDiameter { .. } => vec![
                CmdOption::new("Radius", "RADIUS"),
                CmdOption::new("Mtext", "MTEXT"),
                CmdOption::new("Text", "TEXT"),
                CmdOption::new("text aNgle", "ANGLE"),
                CmdOption::new("Undo", "UNDO"),
            ],
            Mode::Delegated(command) => command.options(),
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match &self.mode {
            Mode::Layer | Mode::DistributeOption { .. } | Mode::DistributeOffset { .. } => {
                InputKind::SingleToken
            }
            Mode::Start | Mode::ArrangeBase { .. } | Mode::ArrangeOthers { .. } => InputKind::Point,
            _ => self
                .inner()
                .map_or(InputKind::Point, |inner| inner.input_kind()),
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        match &self.mode {
            Mode::Start => true,
            Mode::LineAligned { aligned, .. } => aligned.point_step_accepts_keywords(),
            Mode::CircleDiameter { diameter, .. } => diameter.point_step_accepts_keywords(),
            Mode::Delegated(command) => command.point_step_accepts_keywords(),
            _ => false,
        }
    }

    fn needs_entity_pick(&self) -> bool {
        match &self.mode {
            // A line placement takes a second line; any other click is the placement.
            Mode::Start | Mode::ArrangeBase { .. } => true,
            Mode::LineAligned { aligned, .. } => {
                aligned.point_step_accepts_keywords() || aligned.needs_entity_pick()
            }
            Mode::Delegated(command) => command.needs_entity_pick(),
            _ => false,
        }
    }

    fn entity_pick_accepts_points(&self) -> bool {
        match &self.mode {
            Mode::Start | Mode::LineAligned { .. } => true,
            Mode::Delegated(command) => command.entity_pick_accepts_points(),
            _ => false,
        }
    }

    fn entity_pick_highlights_hover(&self) -> bool {
        true
    }

    fn inject_before_entity_pick(&self) -> bool {
        match &self.mode {
            Mode::Start | Mode::LineAligned { .. } | Mode::ArrangeBase { .. } => true,
            Mode::Delegated(command) => command.inject_before_entity_pick(),
            _ => false,
        }
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        match &mut self.mode {
            Mode::Delegated(command) => command.inject_picked_entity(entity),
            _ => self.picked = Some(entity),
        }
    }

    fn wants_hover_entity(&self, handle: Handle) -> bool {
        matches!(self.mode, Mode::Start) && !handle.is_null()
    }

    fn inject_borrowed_hover_entity(&mut self, handle: Handle, entity: &EntityType, point: DVec3) {
        if !matches!(self.mode, Mode::Start) {
            return;
        }
        let Some((first, second, segment)) =
            super::linear_dim::dimension_source_points_with_segment(entity, point)
        else {
            self.hover = None;
            return;
        };
        if self.hover.as_ref().is_some_and(|hover| {
            hover.picked.handle == handle && hover.segment == segment
        }) {
            return;
        }
        let Some((kind, _, _)) = Self::source_of(entity, point) else {
            self.hover = None;
            return;
        };
        let picked = Picked {
            handle,
            entity: entity.clone(),
            point,
        };
        let command = self.command_for(kind, &picked);
        self.hover = Some(Hover {
            picked,
            kind,
            segment,
            source_points: Some((first, second)),
            command,
        });
    }

    fn on_hover_entity(&mut self, handle: Handle, _point: DVec3) -> Vec<WireModel> {
        if !matches!(self.mode, Mode::Start) {
            return Vec::new();
        }
        if handle.is_null() {
            self.hover = None;
        }
        // The styled dimension preview follows the cursor through dimension_preview.
        Vec::new()
    }

    fn on_entity_pick(&mut self, handle: Handle, point: DVec3) -> CmdResult {
        if let Mode::LineAligned { aligned, .. } = &mut self.mode {
            if !aligned.point_step_accepts_keywords() {
                let result = aligned.on_point(point);
                return self.after(result);
            }
        }
        if let Mode::Delegated(command) = &mut self.mode {
            let result = command.on_entity_pick(handle, point);
            return self.after(result);
        }
        if handle.is_null() {
            return match self.mode {
                Mode::Start => self.start_linear(point),
                _ => CmdResult::NeedPoint,
            };
        }
        let entity = self.picked.take();
        match &self.mode {
            Mode::Start => match entity {
                Some(entity) => self.start_from_object(Picked {
                    handle,
                    entity,
                    point,
                }),
                None => CmdResult::NeedPoint,
            },
            Mode::LineAligned { first, .. } => {
                let second_line =
                    matches!(entity, Some(EntityType::Line(_))) && handle != first.handle;
                match (second_line, entity) {
                    (true, Some(entity)) => {
                        let Mode::LineAligned { first, .. } =
                            std::mem::replace(&mut self.mode, Mode::Start)
                        else {
                            return CmdResult::NeedPoint;
                        };
                        self.start_angular(
                            first,
                            Picked {
                                handle,
                                entity,
                                point,
                            },
                        )
                    }
                    _ => CmdResult::NeedPoint,
                }
            }
            Mode::ArrangeBase { distribute } => {
                let distribute = *distribute;
                let is_dimension = matches!(
                    entity,
                    Some(EntityType::Dimension(
                        codec::entities::Dimension::Linear(_)
                            | codec::entities::Dimension::Aligned(_)
                    ))
                );
                if !is_dimension {
                    return CmdResult::ReportError(
                        t!("DIM: select a linear or aligned dimension.").into_owned(),
                    );
                }
                self.mode = Mode::ArrangeOthers {
                    distribute,
                    base: handle,
                    others: Vec::new(),
                };
                CmdResult::NeedPoint
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.mode, Mode::ArrangeOthers { .. })
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        if let Mode::ArrangeOthers { base, others, .. } = &mut self.mode {
            *others = entities
                .iter()
                .filter(|selected| selected.handle != *base)
                .filter(|selected| {
                    matches!(
                        selected.entity,
                        EntityType::Dimension(
                            codec::entities::Dimension::Linear(_)
                                | codec::entities::Dimension::Aligned(_)
                        )
                    )
                })
                .map(|selected| selected.handle)
                .collect();
        }
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        match &mut self.mode {
            Mode::Start => self.start_linear(point),
            Mode::LineAligned { aligned, .. } => {
                let result = aligned.on_point(point);
                self.after(result)
            }
            Mode::CircleDiameter { diameter, .. } => {
                let result = diameter.on_point(point);
                self.after(result)
            }
            Mode::Delegated(command) => {
                let result = command.on_point(point);
                self.after(result)
            }
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match &self.mode {
            Mode::Start => CmdResult::Finish,
            Mode::Layer => self.restart(),
            Mode::ArrangeBase { .. } => self.restart(),
            Mode::ArrangeOthers { .. } => self.finish_arrange(),
            Mode::DistributeOption { base, others } => {
                let (base, others) = (*base, others.clone());
                self.distribute_with(base, others, None)
            }
            Mode::DistributeOffset { .. } => {
                CmdResult::ReportError(t!("DIM: give the offset spacing.").into_owned())
            }
            _ => {
                let result = match self.inner_mut() {
                    Some(inner) => inner.on_enter(),
                    None => CmdResult::Finish,
                };
                match result {
                    // Enter inside a placement abandons that dimension only.
                    CmdResult::Cancel => self.restart(),
                    other => self.after(other),
                }
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if self.inner().is_some_and(|inner| !inner.point_step_accepts_keywords()) {
            let result = self.inner_mut()?.on_text_input(text)?;
            return Some(self.after(result));
        }
        let word = text.trim().to_uppercase();
        match &self.mode {
            Mode::Start => match self.start_keyword(&word) {
                Some(result) => Some(result),
                None => Some(CmdResult::ReportError(
                    t!("Invalid option keyword.").into_owned(),
                )),
            },
            Mode::Layer => Some(self.set_layer(text)),
            Mode::DistributeOption { base, others } => {
                let (base, others) = (*base, others.clone());
                match word.as_str() {
                    "E" | "EQUAL" => Some(self.distribute_with(base, others, None)),
                    "O" | "OFFSET" => {
                        self.mode = Mode::DistributeOffset { base, others };
                        Some(CmdResult::NeedPoint)
                    }
                    _ => Some(CmdResult::ReportError(
                        t!("Invalid option keyword.").into_owned(),
                    )),
                }
            }
            Mode::DistributeOffset { base, others } => {
                let (base, others) = (*base, others.clone());
                match text.trim().parse::<f64>() {
                    Ok(spacing) if spacing.is_finite() && spacing > 0.0 => {
                        Some(self.distribute_with(base, others, Some(spacing)))
                    }
                    _ => Some(CmdResult::ReportError(t!("Invalid spacing.").into_owned())),
                }
            }
            Mode::LineAligned { .. } | Mode::CircleDiameter { .. } => {
                if word == "U" || word == "UNDO" {
                    return Some(self.restart());
                }
                if let Some(result) = self.circle_switch(&word) {
                    return Some(result);
                }
                let mapped = placement_word(&word)?;
                let result = self.inner_mut()?.on_text_input(mapped)?;
                Some(self.after(result))
            }
            _ => {
                let result = self.inner_mut()?.on_text_input(text)?;
                Some(self.after(result))
            }
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.inner_mut().and_then(|inner| inner.on_mouse_move(pt))
    }

    fn on_editor_text(&mut self, value: String) {
        if let Some(inner) = self.inner_mut() {
            inner.on_editor_text(value);
        }
    }

    fn on_editor_closed(&mut self, committed: bool) -> CmdResult {
        let result = self.inner_mut().map_or(CmdResult::NeedPoint, |inner| inner.on_editor_closed(committed));
        self.after(result)
    }

    fn dimension_preview(&self, cursor: DVec3) -> Option<Vec<DimensionPreview>> {
        match &self.mode {
            Mode::Start => self.hover.as_ref().and_then(|hover| {
                hover
                    .command
                    .dimension_preview(self.hover_placement(hover, cursor))
            }),
            _ => self
                .inner()
                .and_then(|inner| inner.dimension_preview(cursor)),
        }
    }

    fn dimension_acquired_points(&self) -> Vec<DVec3> {
        self.inner()
            .map_or_else(Vec::new, |inner| inner.dimension_acquired_points())
    }

    fn dimension_placement_pending(&self) -> bool {
        self.inner()
            .is_some_and(|inner| inner.dimension_placement_pending())
    }

    fn measures_through_viewports(&self) -> bool {
        self.inner()
            .map_or(true, |inner| inner.measures_through_viewports())
    }

    fn dyn_spec(&self) -> Option<DynSpec> {
        self.inner().and_then(|inner| inner.dyn_spec())
    }

    fn cursor_axis(&self) -> Option<(DVec3, DVec3)> {
        self.inner().and_then(|inner| inner.cursor_axis())
    }

    fn cursor_plane(&self) -> Option<(DVec3, DVec3)> {
        self.inner().and_then(|inner| inner.cursor_plane())
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["DIM"] });
