//! DIMDISASSOCIATE, DIMREASSOCIATE and DIMINSPECT (T5-C1).
//!
//! Each command gathers its dimensions (or walks their definition points) and
//! then ends with one `CmdResult::EditDimensionAssociation`; the app applies it as
//! one undo step. The prompts follow AutoCAD 2027's headless DIM probes.
//!
//! - DIMDISASSOCIATE: "Select objects:" then Enter; reports "N disassociated.".
//! - DIMREASSOCIATE: "Select objects or [Disassociated]:", then for each dimension
//!   "Specify first extension line origin or [Select object] <next>:" and
//!   "Specify second extension line origin <next>:". Enter keeps a point; S picks
//!   a line for the dimension, which binds it to that line (the points move to
//!   the nearer ends).
//! - DIMINSPECT: "Add inspection data or [Remove] <Add>:". Add asks for the
//!   dimensions, the shape, the label and the rate. Remove reports "N of
//!   inspection removed". The inspection frame is not drawn yet.

use codec::types::Handle;
use codec::EntityType;
use glam::DVec3;

use crate::command::{
    CadCommand, CmdOption, CmdResult, DimensionAssociationEdit, InputKind, SelectionEntity,
};
use crate::entities::dim_inspect::{DimensionInspection, InspectionShape};
use crate::t;

fn dimension_handles(entities: &[SelectionEntity]) -> Vec<Handle> {
    entities
        .iter()
        .filter(|selected| matches!(selected.entity, EntityType::Dimension(_)))
        .map(|selected| selected.handle)
        .collect()
}

fn is_linear_or_aligned(entities: &[SelectionEntity], handle: Handle) -> bool {
    entities.iter().any(|selected| {
        selected.handle == handle
            && matches!(
                selected.entity,
                EntityType::Dimension(
                    codec::entities::Dimension::Linear(_) | codec::entities::Dimension::Aligned(_)
                )
            )
    })
}

// ── DIMDISASSOCIATE ───────────────────────────────────────────────────────

pub struct DimDisassociateCommand {
    dimensions: Vec<Handle>,
}

impl DimDisassociateCommand {
    pub fn new() -> Self {
        Self {
            dimensions: Vec::new(),
        }
    }
}

impl Default for DimDisassociateCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl CadCommand for DimDisassociateCommand {
    fn name(&self) -> &'static str {
        "DIMDISASSOCIATE"
    }

    fn prompt(&self) -> String {
        t!("DIMDISASSOCIATE  Select objects:").into_owned()
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        self.dimensions = dimension_handles(&entities);
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::EditDimensionAssociation(DimensionAssociationEdit::Disassociate(
            self.dimensions.clone(),
        ))
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ── DIMREASSOCIATE ────────────────────────────────────────────────────────

enum ReState {
    /// Gathering the dimensions.
    Select,
    /// The first definition point of `dimensions[index]`.
    FirstPoint { index: usize },
    /// The second definition point of `dimensions[index]`.
    SecondPoint { index: usize },
    /// Waiting for the line that point `point` of `dimensions[index]` binds to.
    Object { index: usize, point: usize },
}

pub struct DimReassociateCommand {
    state: ReState,
    /// The gathered dimensions, linear and aligned ones only.
    dimensions: Vec<Handle>,
    /// Gathered dimensions of a type this command cannot walk yet.
    unsupported: usize,
    /// The line each dimension is bound to, in walk order.
    pairs: Vec<(Handle, Handle)>,
    picked: Option<EntityType>,
}

impl DimReassociateCommand {
    pub fn new() -> Self {
        Self {
            state: ReState::Select,
            dimensions: Vec::new(),
            unsupported: 0,
            pairs: Vec::new(),
            picked: None,
        }
    }

    /// The end of the walk: apply every chosen binding.
    fn finish(&mut self) -> CmdResult {
        CmdResult::EditDimensionAssociation(DimensionAssociationEdit::Reassociate(std::mem::take(
            &mut self.pairs,
        )))
    }

    /// Move to the next dimension, or finish after the last one.
    fn next_dimension(&mut self, index: usize) -> CmdResult {
        if index + 1 < self.dimensions.len() {
            self.state = ReState::FirstPoint { index: index + 1 };
            CmdResult::NeedPoint
        } else {
            self.finish()
        }
    }
}

impl Default for DimReassociateCommand {
    fn default() -> Self {
        Self::new()
    }
}

impl CadCommand for DimReassociateCommand {
    fn name(&self) -> &'static str {
        "DIMREASSOCIATE"
    }

    fn prompt(&self) -> String {
        match self.state {
            ReState::Select => {
                t!("DIMREASSOCIATE  Select objects or [Disassociated]:").into_owned()
            }
            ReState::FirstPoint { .. } => t!(
                "DIMREASSOCIATE  Specify first extension line origin or [Select object] <next>:"
            )
            .into_owned(),
            ReState::SecondPoint { .. } => {
                t!("DIMREASSOCIATE  Specify second extension line origin <next>:").into_owned()
            }
            ReState::Object { .. } => t!("DIMREASSOCIATE  Select object:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.state {
            ReState::Select => vec![CmdOption::new("Disassociated", "DISASSOCIATED")],
            ReState::FirstPoint { .. } => vec![CmdOption::new("Select object", "SELECT")],
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        InputKind::Point
    }

    fn point_step_accepts_keywords(&self) -> bool {
        true
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.state, ReState::Select)
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        if !matches!(self.state, ReState::Select) {
            return;
        }
        self.dimensions.clear();
        self.unsupported = 0;
        for handle in dimension_handles(&entities) {
            if is_linear_or_aligned(&entities, handle) {
                self.dimensions.push(handle);
            } else {
                self.unsupported += 1;
            }
        }
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn needs_entity_pick(&self) -> bool {
        matches!(self.state, ReState::Object { .. })
    }

    fn inject_before_entity_pick(&self) -> bool {
        matches!(self.state, ReState::Object { .. })
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = Some(entity);
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        let ReState::Object { index, .. } = self.state else {
            return CmdResult::NeedPoint;
        };
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let entity = self.picked.take();
        if !matches!(entity, Some(EntityType::Line(_))) {
            return CmdResult::ReportError(
                t!("DIMREASSOCIATE: only a line can be selected yet.").into_owned(),
            );
        }
        self.pairs.push((self.dimensions[index], handle));
        self.next_dimension(index)
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        match self.state {
            ReState::Select => CmdResult::NeedPoint,
            ReState::FirstPoint { .. } | ReState::SecondPoint { .. } => {
                CmdResult::ReportError(t!("Invalid point input.").into_owned())
            }
            ReState::Object { .. } => CmdResult::NeedPoint,
        }
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_uppercase();
        match self.state {
            ReState::Select => match word.as_str() {
                // Selecting every disassociated dimension needs the drawing,
                // which this command does not read yet.
                "DISASSOCIATED" | "D" => Some(CmdResult::ReportError(
                    t!("DIMREASSOCIATE: the Disassociated option is not available yet.")
                        .into_owned(),
                )),
                _ => None,
            },
            ReState::FirstPoint { index } => match word.as_str() {
                "S" | "SELECT" => {
                    self.state = ReState::Object { index, point: 0 };
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError(
                    t!("Invalid option keyword.").into_owned(),
                )),
            },
            ReState::SecondPoint { index } => match word.as_str() {
                "S" | "SELECT" => {
                    self.state = ReState::Object { index, point: 1 };
                    Some(CmdResult::NeedPoint)
                }
                _ => Some(CmdResult::ReportError(
                    t!("Invalid option keyword.").into_owned(),
                )),
            },
            ReState::Object { .. } => None,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.state {
            ReState::Select => {
                if self.unsupported > 0 {
                    return CmdResult::ReportError(
                        t!("DIMREASSOCIATE: only linear and aligned dimensions can be reassociated yet.")
                            .into_owned(),
                    );
                }
                if self.dimensions.is_empty() {
                    return self.finish();
                }
                self.state = ReState::FirstPoint { index: 0 };
                CmdResult::NeedPoint
            }
            ReState::FirstPoint { index } => {
                self.state = ReState::SecondPoint { index };
                CmdResult::NeedPoint
            }
            ReState::SecondPoint { index } => self.next_dimension(index),
            ReState::Object { index, point } => {
                // Enter at the object prompt keeps the point it asked about.
                self.state = if point == 0 {
                    ReState::FirstPoint { index }
                } else {
                    ReState::SecondPoint { index }
                };
                CmdResult::NeedPoint
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ── DIMINSPECT ────────────────────────────────────────────────────────────

enum InspectState {
    /// Add or Remove.
    Mode,
    /// Gathering the dimensions.
    Select,
    /// The shape of the inspection frame.
    Shape,
    /// The label text.
    Label,
    /// The inspection rate.
    Rate,
}

pub struct DimInspectCommand {
    state: InspectState,
    remove: bool,
    dimensions: Vec<Handle>,
    shape: InspectionShape,
    label: Option<String>,
}

impl DimInspectCommand {
    pub fn new() -> Self {
        Self {
            state: InspectState::Mode,
            remove: false,
            dimensions: Vec::new(),
            shape: InspectionShape::Round,
            label: None,
        }
    }

    fn finish_add(&mut self, rate: String) -> CmdResult {
        let inspection = DimensionInspection {
            shape: self.shape,
            label: self.label.take(),
            rate,
        };
        CmdResult::EditDimensionAssociation(DimensionAssociationEdit::Inspect {
            dimensions: std::mem::take(&mut self.dimensions),
            inspection,
        })
    }
}

impl Default for DimInspectCommand {
    fn default() -> Self {
        Self::new()
    }
}

/// An inspection rate: a number of percent, with or without the % sign.
fn valid_rate(text: &str) -> bool {
    text.trim()
        .trim_end_matches('%')
        .trim()
        .parse::<f64>()
        .is_ok_and(|value| value.is_finite() && value >= 0.0)
}

impl CadCommand for DimInspectCommand {
    fn name(&self) -> &'static str {
        "DIMINSPECT"
    }

    fn prompt(&self) -> String {
        match self.state {
            InspectState::Mode => {
                t!("DIMINSPECT  Add inspection data or [Remove] <Add>:").into_owned()
            }
            InspectState::Select => t!("DIMINSPECT  Select dimensions:").into_owned(),
            InspectState::Shape => {
                t!("DIMINSPECT  Enter shape option [Round/Angular/None] <Round>:").into_owned()
            }
            InspectState::Label => t!("DIMINSPECT  Enter label data or <None>:").into_owned(),
            InspectState::Rate => t!("DIMINSPECT  Enter inspection rate <100%>:").into_owned(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.state {
            InspectState::Mode => vec![
                CmdOption::new("Add", "ADD"),
                CmdOption::new("Remove", "REMOVE"),
            ],
            InspectState::Shape => vec![
                CmdOption::new("Round", "ROUND"),
                CmdOption::new("Angular", "ANGULAR"),
                CmdOption::new("None", "NONE"),
            ],
            _ => Vec::new(),
        }
    }

    fn input_kind(&self) -> InputKind {
        match self.state {
            InspectState::Mode | InspectState::Shape | InspectState::Rate => InputKind::SingleToken,
            InspectState::Label => InputKind::FreeText,
            InspectState::Select => InputKind::Point,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.state, InspectState::Select)
    }

    fn is_selection_gathering(&self) -> bool {
        matches!(self.state, InspectState::Select)
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        if matches!(self.state, InspectState::Select) {
            self.dimensions = dimension_handles(&entities);
        }
    }

    fn on_selection_complete(&mut self, _handles: Vec<Handle>) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let word = text.trim().to_uppercase();
        Some(match self.state {
            InspectState::Mode => match word.as_str() {
                "A" | "ADD" => {
                    self.remove = false;
                    self.state = InspectState::Select;
                    CmdResult::NeedPoint
                }
                "R" | "REMOVE" => {
                    self.remove = true;
                    self.state = InspectState::Select;
                    CmdResult::NeedPoint
                }
                _ => CmdResult::ReportError(t!("Invalid option keyword.").into_owned()),
            },
            InspectState::Select => return None,
            InspectState::Shape => match InspectionShape::from_option(text) {
                Some(shape) => {
                    self.shape = shape;
                    self.state = InspectState::Label;
                    CmdResult::NeedPoint
                }
                None => CmdResult::ReportError(t!("Invalid option keyword.").into_owned()),
            },
            InspectState::Label => {
                let label = text.trim();
                self.label = (!label.is_empty()).then(|| label.to_string());
                self.state = InspectState::Rate;
                CmdResult::NeedPoint
            }
            InspectState::Rate => {
                if valid_rate(text) {
                    self.finish_add(text.trim().to_string())
                } else {
                    CmdResult::ReportError(t!("Invalid inspection rate.").into_owned())
                }
            }
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.state {
            InspectState::Mode => {
                self.state = InspectState::Select;
                CmdResult::NeedPoint
            }
            InspectState::Select => {
                if self.remove {
                    CmdResult::EditDimensionAssociation(DimensionAssociationEdit::RemoveInspection(
                        std::mem::take(&mut self.dimensions),
                    ))
                } else {
                    self.state = InspectState::Shape;
                    CmdResult::NeedPoint
                }
            }
            InspectState::Shape => {
                self.shape = InspectionShape::Round;
                self.state = InspectState::Label;
                CmdResult::NeedPoint
            }
            InspectState::Label => {
                self.label = None;
                self.state = InspectState::Rate;
                CmdResult::NeedPoint
            }
            InspectState::Rate => self.finish_add("100%".to_string()),
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["DIMDISASSOCIATE"]
});
inventory::submit!(crate::command::CommandRegistration {
    names: &["DIMREASSOCIATE"]
});
inventory::submit!(crate::command::CommandRegistration {
    names: &["DIMINSPECT"]
});
