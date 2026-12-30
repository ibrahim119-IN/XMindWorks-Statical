//! Dynamic-block authoring in an open Block Editor session (T6-D3).
//!
//! The session holds a `DynamicDraft`: the visibility parameter, the linear
//! parameters, point/lookup parameters and their actions of the block being edited. Operations
//! validate first and change the draft only on success, so an ordinary error
//! leaves the draft unchanged. BSAVE commits the draft to the document as the
//! objects AutoCAD writes: `BLOCKVISIBILITYPARAMETER` / `BLOCKVISIBILITYGRIP`,
//! `BLOCKLINEARPARAMETER` / `BLOCKLINEARGRIP`, `BLOCKGRIPLOCATIONCOMPONENT`,
//! `BLOCKSTRETCHACTION` / `BLOCKMOVEACTION`, the `ACAD_EVALUATION_GRAPH` that
//! links them, and an `ACAD_ENHANCEDBLOCK` dictionary owned by the block record.
//!
//! The graph layout comes from AutoCAD's sample drawings (plan/autocad/ref):
//! - one node per object, numbered in order: each parameter, then its grip and
//!   the grip's X and Y location components, then the actions that the parameter
//!   drives. A node's evaluation id is its position plus one.
//! - edges: grip -> parameter, parameter -> X and Y location component,
//!   parameter -> action. Edges from one node form a sibling chain in the
//!   outgoing slots 2 (previous) and 3 (next).
//! - node data: incoming edge (twice), first and last outgoing edge.
//!
//! Only blocks without an existing graph can be authored in this version; a
//! block that already has dynamic parameters is refused with a message.

use codec::objects::{
    block_element_tag, BlockAction, BlockActionOffsets, BlockActionWithBasePoint,
    BlockBasePointAction, BlockConnection, BlockElement, BlockEvalExpression, BlockEvalValue,
    BlockEvaluationEdge, BlockEvaluationGraph, BlockEvaluationNode, BlockFlipAction, BlockFlipGrip,
    BlockFlipParameter, BlockGrip, BlockGripExpression, BlockLinearParameter, BlockMoveAction,
    BlockOrientedGrip, BlockParameter, BlockParameterProperty, BlockParameterValueSet,
    BlockRotationParameter, BlockStretchAction, BlockStretchHandle, BlockTwoPointParameter,
    BlockVisibilityParameter, BlockVisibilityState, BlockOnePointParameter, BlockPointParameter,
    BlockLookupParameter, BlockLookupAction, BlockLookupColumn, Dictionary, DynamicBlockData,
    DynamicBlockObject, ObjectType, BLOCK_ELEMENT_TAG_APP,
    BlockXYParameter, BlockPolarParameter, BlockAlignmentParameter, BlockBasePointParameter, BlockStretchCode,
    BlockScaleAction, BlockArrayAction, BlockPolarStretchAction,
};
use codec::types::{Vector2, Vector3};
use codec::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use codec::{CadDocument, Handle};

use std::collections::HashMap;

use crate::scene::model::wire_model::WireModel;
use codec::entities::{Block, BlockEnd, Insert};
use codec::tables::BlockRecord;
use codec::EntityType;

use super::OpenCADStudio;
use crate::modules::draw::modify::block_author::{
    AuthorRequest, LinearValues, LookupInput, ParameterKind,
};

/// Dictionary key AutoCAD uses for the evaluation graph of a dynamic block.
pub(crate) const ENHANCED_BLOCK_KEY: &str = "ACAD_ENHANCEDBLOCK";
/// The element/eval flags AutoCAD writes on every dynamic object.
const EVAL_MAJOR: i32 = 33;
const EVAL_MINOR: i32 = 427;
/// Value-set flags as AutoCAD writes them: none, list, increment. An angle
/// parameter with no value set is written as "any angle" (flags 3, range 0 to 2 pi),
/// as the AutoCAD sample Architectural - Metric has it.
const VALUE_SET_NONE: i32 = 1;
const VALUE_SET_LIST: i32 = 8;
const VALUE_SET_INCREMENT: i32 = 7;
const VALUE_SET_ANY_ANGLE: i32 = 3;

/// A linear parameter's value set, as the Properties Custom row lists it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ValueSetSpec {
    /// Any distance.
    None,
    /// Only the listed distances, in the order given.
    List(Vec<f64>),
    /// Distances from `minimum` to `maximum` in steps of `increment`.
    Increment {
        minimum: f64,
        maximum: f64,
        increment: f64,
    },
}

impl ValueSetSpec {
    /// Checks the spec as the reader will see it: finite, non-empty list, and an
    /// increment with a positive step inside a non-empty range.
    pub(crate) fn validate(&self) -> Result<(), String> {
        match self {
            Self::None => Ok(()),
            Self::List(values) => {
                if values.is_empty() {
                    return Err("A value list needs at least one value.".into());
                }
                if values.iter().any(|v| !v.is_finite()) {
                    return Err("Every value in the list must be a finite number.".into());
                }
                Ok(())
            }
            Self::Increment {
                minimum,
                maximum,
                increment,
            } => {
                if ![minimum, maximum, increment].iter().all(|v| v.is_finite()) {
                    return Err("The increment limits must be finite numbers.".into());
                }
                if maximum <= minimum {
                    return Err("The maximum must be larger than the minimum.".into());
                }
                if *increment <= 0.0 {
                    return Err("The increment must be larger than zero.".into());
                }
                Ok(())
            }
        }
    }
}

/// One visibility state: its name and the members visible while it is active.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct StateDraft {
    pub name: String,
    pub visible: Vec<Handle>,
}

/// The block's visibility parameter (AutoCAD allows one per block).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct VisibilityDraft {
    pub name: String,
    pub description: String,
    /// Location of the visibility grip in block coordinates.
    pub grip: Vector3,
    pub states: Vec<StateDraft>,
    /// Index of the state the block editor shows.
    pub current: usize,
}

/// A linear parameter: a distance from `base` to `end` along the block.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LinearDraft {
    pub name: String,
    pub description: String,
    pub base: Vector3,
    pub end: Vector3,
    pub values: ValueSetSpec,
}

/// What an action moves, and so which kind of parameter drives it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum ActionKind {
    /// Stretch: the member points listed in `members` move with the parameter;
    /// `frame` is the crossing window the stretch was made with.
    Stretch {
        frame: (Vector2, Vector2),
        members: Vec<(Handle, Vec<i32>)>,
        /// Every member the stretch acts on, in block order.
        dependencies: Vec<Handle>,
    },
    /// Move: whole members move with a linear parameter.
    Move { members: Vec<Handle> },
    Scale {
        base: Vector3,
        offset: Vector3,
        dependent: bool,
        members: Vec<Handle>,
    },
    Array {
        column_offset: f64,
        row_offset: f64,
        members: Vec<Handle>,
    },
    PolarStretch {
        frame: Vec<Vector2>,
        members: Vec<(Handle, Vec<i32>)>,
        dependencies: Vec<Handle>,
        rotate: Vec<Handle>,
        base_tied: bool,
        angle_offset: f64,
    },
    /// Flip: whole members mirror about a flip parameter's axis when it is flipped.
    Flip { members: Vec<Handle> },
    /// Rotate: whole members turn about `base` by a rotation parameter's angle.
    Rotate { base: Vector3, members: Vec<Handle> },
}

impl ActionKind {
    /// The kind of parameter that drives this action.
    pub(crate) fn driver(&self) -> ParameterKind {
        match self {
            Self::Stretch { .. } | Self::Move { .. } | Self::Scale { .. } | Self::Array { .. } => ParameterKind::Linear,
            Self::PolarStretch { .. } => ParameterKind::Polar,
            Self::Flip { .. } => ParameterKind::Flip,
            Self::Rotate { .. } => ParameterKind::Rotation,
        }
    }
}

/// A stretch, move, flip or rotate action driven by one parameter.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ActionDraft {
    pub name: String,
    /// Index into the driving kind's list: `DynamicDraft::linear` for stretch and
    /// move, `flips` for flip, `rotations` for rotate.
    pub parameter: usize,
    pub display: Vector3,
    pub kind: ActionKind,
    /// AutoCAD's distance multiplier for the action (1.0 for a full move).
    pub multiplier: f64,
    /// Parameter ids the action lists (group 91); kept as read from a drawing.
    pub parameter_ids: Vec<i32>,
}

/// A flip parameter: a flip about the axis from `base` to `end`. Its label sits
/// at `label`, and the two states it switches between are named.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct FlipDraft {
    pub name: String,
    pub description: String,
    pub base: Vector3,
    pub end: Vector3,
    pub label: Vector3,
    pub base_state: String,
    pub flipped_state: String,
}

/// A rotation parameter: the arm from `base` to `angle_point` is the default
/// angle, and `values` limits the angles (`None` is any angle).
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct RotationDraft {
    pub name: String,
    pub description: String,
    pub base: Vector3,
    pub angle_point: Vector3,
    pub values: ValueSetSpec,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct PointDraft {
    pub name: String,
    pub description: String,
    pub location: Vector3,
    pub label_point: Vector3,
    pub grip: bool,
    pub chain_actions: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LookupDraft {
    pub name: String,
    pub description: String,
    pub location: Vector3,
    pub grips: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct LookupActionDraft {
    pub name: String,
    pub parameter: usize,
    pub display: Vector3,
    pub inputs: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub reverse: bool,
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) struct ParameterOptions {
    pub label: String,
    pub show_properties: bool,
}

/// The dynamic parameters and actions of one block being edited.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct DynamicDraft {
    pub visibility: Option<VisibilityDraft>,
    pub linear: Vec<LinearDraft>,
    pub flips: Vec<FlipDraft>,
    pub rotations: Vec<RotationDraft>,
    pub points: Vec<PointDraft>,
    pub xy: Vec<BlockXYParameter>,
    pub polar: Vec<BlockPolarParameter>,
    pub alignments: Vec<BlockAlignmentParameter>,
    pub base_points: Vec<BlockBasePointParameter>,
    pub chain_parameters: Vec<String>,
    pub planar_actions: HashMap<usize, ParameterKind>,
    pub action_offsets: HashMap<usize, BlockActionOffsets>,
    pub action_connections: HashMap<usize, [BlockConnection; 2]>,
    pub action_codes: HashMap<usize, Vec<BlockStretchCode>>,
    pub action_frames: HashMap<usize, Vec<Vector2>>,
    /// Saved parameter handles, so actions carrying parameters survive a new graph.
    pub parameter_handles: HashMap<Handle, String>,
    pub parameter_grips: HashMap<String, Vec<DynamicBlockData>>,
    pub lookups: Vec<LookupDraft>,
    pub lookup_actions: Vec<LookupActionDraft>,
    pub parameter_options: HashMap<String, ParameterOptions>,
    /// Action indexes whose Move/Stretch driver is a point parameter.
    pub point_actions: Vec<usize>,
    pub actions: Vec<ActionDraft>,
    /// Handles of the objects the last commit wrote; a commit replaces them.
    pub committed: Vec<Handle>,
}

impl DynamicDraft {
    fn action_driver(&self, index: usize) -> ParameterKind {
        if let Some(kind) = self.planar_actions.get(&index) {
            *kind
        } else if self.point_actions.contains(&index) {
            ParameterKind::Point
        } else {
            self.actions[index].kind.driver()
        }
    }

    pub(crate) fn lookup_inputs(&self) -> Vec<LookupInput> {
        let values = |spec: &ValueSetSpec| match spec {
            ValueSetSpec::None => LinearValues::None,
            ValueSetSpec::List(values) => LinearValues::List {
                values: values.clone(),
            },
            ValueSetSpec::Increment {
                minimum,
                maximum,
                increment,
            } => LinearValues::Increment {
                minimum: *minimum,
                maximum: *maximum,
                increment: *increment,
            },
        };
        self.linear
            .iter()
            .map(|parameter| LookupInput::Linear {
                name: parameter.name.clone(),
                values: values(&parameter.values),
            })
            .chain(self.visibility.iter().map(|parameter| {
                LookupInput::Visibility {
                    name: parameter.name.clone(),
                    states: parameter
                        .states
                        .iter()
                        .map(|state| state.name.clone())
                        .collect(),
                }
            }))
            .chain(
                self.rotations
                    .iter()
                    .map(|parameter| LookupInput::Unsupported {
                        name: parameter.name.clone(),
                    }),
            )
            .chain(self.flips.iter().map(|parameter| LookupInput::Unsupported {
                name: parameter.name.clone(),
            }))
            .collect()
    }
    /// A parameter name is unique within the block, across every parameter kind:
    /// the Properties panel and the actions name a parameter by it.
    fn ensure_unique_name(&self, name: &str) -> Result<(), String> {
        let taken = self
            .visibility
            .iter()
            .map(|v| v.name.as_str())
            .chain(self.linear.iter().map(|p| p.name.as_str()))
            .chain(self.flips.iter().map(|p| p.name.as_str()))
            .chain(self.rotations.iter().map(|p| p.name.as_str()))
            .chain(self.points.iter().map(|p| p.name.as_str()))
            .chain(self.lookups.iter().map(|p| p.name.as_str()))
            .chain(
                self.xy
                    .iter()
                    .map(|p| p.parameter.parameter.element.name.as_str()),
            )
            .chain(
                self.polar
                    .iter()
                    .map(|p| p.parameter.parameter.element.name.as_str()),
            )
            .chain(
                self.alignments
                    .iter()
                    .map(|p| p.parameter.parameter.element.name.as_str()),
            )
            .chain(
                self.base_points
                    .iter()
                    .map(|p| p.parameter.parameter.element.name.as_str()),
            )
            .any(|existing| existing.eq_ignore_ascii_case(name));
        if taken {
            return Err(format!("A parameter named \"{name}\" already exists."));
        }
        Ok(())
    }

    /// Adds a flip parameter and returns its index. The axis needs two points.
    pub(crate) fn add_flip(&mut self, flip: FlipDraft) -> Result<usize, String> {
        let name = non_empty(&flip.name, "A parameter name")?;
        self.ensure_unique_name(&name)?;
        if ![flip.base, flip.end, flip.label]
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
        {
            return Err("The flip points must be finite.".into());
        }
        if distance(flip.base, flip.end) <= 1e-9 {
            return Err("A flip parameter needs two different points for its axis.".into());
        }
        let base_state = non_empty(&flip.base_state, "A flip state label")?;
        let flipped_state = non_empty(&flip.flipped_state, "A flip state label")?;
        self.flips.push(FlipDraft {
            name,
            description: flip.description,
            base: flip.base,
            end: flip.end,
            label: flip.label,
            base_state,
            flipped_state,
        });
        Ok(self.flips.len() - 1)
    }

    /// Adds a rotation parameter and returns its index. The arm needs a length.
    pub(crate) fn add_rotation(&mut self, rotation: RotationDraft) -> Result<usize, String> {
        let name = non_empty(&rotation.name, "A parameter name")?;
        self.ensure_unique_name(&name)?;
        if ![rotation.base, rotation.angle_point]
            .iter()
            .all(|p| p.x.is_finite() && p.y.is_finite() && p.z.is_finite())
        {
            return Err("The rotation points must be finite.".into());
        }
        if distance(rotation.base, rotation.angle_point) <= 1e-9 {
            return Err(
                "A rotation parameter needs a radius point away from its base point.".into(),
            );
        }
        rotation.values.validate()?;
        self.rotations.push(RotationDraft {
            name,
            description: rotation.description,
            base: rotation.base,
            angle_point: rotation.angle_point,
            values: rotation.values,
        });
        Ok(self.rotations.len() - 1)
    }

    /// Adds the block's visibility parameter with no states yet.
    pub(crate) fn add_visibility(
        &mut self,
        name: &str,
        description: &str,
        grip: Vector3,
    ) -> Result<(), String> {
        if self.visibility.is_some() {
            return Err("This block already has a visibility parameter.".into());
        }
        let name = non_empty(name, "A parameter name")?;
        self.ensure_unique_name(&name)?;
        self.visibility = Some(VisibilityDraft {
            name,
            description: description.to_string(),
            grip,
            states: Vec::new(),
            current: 0,
        });
        Ok(())
    }

    fn visibility_mut(&mut self) -> Result<&mut VisibilityDraft, String> {
        self.visibility
            .as_mut()
            .ok_or_else(|| "This block has no visibility parameter.".to_string())
    }

    fn state_index(&self, name: &str) -> Result<usize, String> {
        let vis = self
            .visibility
            .as_ref()
            .ok_or_else(|| "This block has no visibility parameter.".to_string())?;
        vis.states
            .iter()
            .position(|s| s.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| format!("There is no visibility state \"{name}\"."))
    }

    /// Adds a state. Every new state starts with no visible members.
    pub(crate) fn add_state(&mut self, name: &str) -> Result<(), String> {
        let name = non_empty(name, "A state name")?;
        let vis = self.visibility_mut()?;
        if vis
            .states
            .iter()
            .any(|s| s.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!("A visibility state \"{name}\" already exists."));
        }
        vis.states.push(StateDraft {
            name,
            visible: Vec::new(),
        });
        Ok(())
    }

    /// Renames a state. The name must stay unique.
    pub(crate) fn rename_state(&mut self, old: &str, new: &str) -> Result<(), String> {
        let index = self.state_index(old)?;
        let new = non_empty(new, "A state name")?;
        let vis = self.visibility_mut()?;
        if vis
            .states
            .iter()
            .enumerate()
            .any(|(i, s)| i != index && s.name.eq_ignore_ascii_case(&new))
        {
            return Err(format!("A visibility state \"{new}\" already exists."));
        }
        let old_name = std::mem::replace(&mut vis.states[index].name, new.clone());
        let parameter = vis.name.clone();
        // Lookup rows name the state; they follow the rename.
        for column in self.visibility_columns(&parameter) {
            for row in &mut self.lookup_actions[column.0].rows {
                if row[column.1].eq_ignore_ascii_case(&old_name) {
                    row[column.1] = new.clone();
                }
            }
        }
        Ok(())
    }

    /// The (lookup action, column) pairs whose input is the visibility parameter.
    fn visibility_columns(&self, parameter: &str) -> Vec<(usize, usize)> {
        self.lookup_actions
            .iter()
            .enumerate()
            .flat_map(|(a, action)| {
                action
                    .inputs
                    .iter()
                    .enumerate()
                    .filter(|(_, input)| input.eq_ignore_ascii_case(parameter))
                    .map(move |(c, _)| (a, c))
            })
            .collect()
    }

    /// Deletes a state. The state that was current stays current if it still
    /// exists, otherwise the first state becomes current.
    pub(crate) fn delete_state(&mut self, name: &str) -> Result<(), String> {
        let index = self.state_index(name)?;
        if let Some(vis) = &self.visibility {
            let state = &vis.states[index].name;
            let used = self.visibility_columns(&vis.name).into_iter().any(|(a, c)| {
                self.lookup_actions[a]
                    .rows
                    .iter()
                    .any(|row| row.get(c).is_some_and(|v| v.eq_ignore_ascii_case(state)))
            });
            if used {
                return Err(format!(
                    "The visibility state \"{state}\" is used by a lookup table; change the table first."
                ));
            }
        }
        let vis = self.visibility_mut()?;
        vis.states.remove(index);
        if vis.current >= vis.states.len() {
            vis.current = 0;
        } else if vis.current > index {
            vis.current -= 1;
        }
        Ok(())
    }

    /// Makes a state the one the block editor shows.
    pub(crate) fn make_current(&mut self, name: &str) -> Result<usize, String> {
        let index = self.state_index(name)?;
        self.visibility_mut()?.current = index;
        Ok(index)
    }

    /// Makes members visible or hidden in the current state, or in every state.
    /// `members` must be members of the block (`all_members`).
    pub(crate) fn set_visibility(
        &mut self,
        members: &[Handle],
        visible: bool,
        all_states: bool,
        all_members: &[Handle],
    ) -> Result<(), String> {
        for handle in members {
            if !all_members.contains(handle) {
                return Err(format!("Member {:X} is not in this block.", handle.value()));
            }
        }
        let vis = self.visibility_mut()?;
        if vis.states.is_empty() {
            return Err("This block has no visibility states yet.".into());
        }
        let targets: Vec<usize> = if all_states {
            (0..vis.states.len()).collect()
        } else {
            vec![vis.current]
        };
        for index in targets {
            let state = &mut vis.states[index];
            if visible {
                for handle in members {
                    if !state.visible.contains(handle) {
                        state.visible.push(*handle);
                    }
                }
            } else {
                state.visible.retain(|h| !members.contains(h));
            }
            // Keep the state's members in block order, as AutoCAD lists them.
            state
                .visible
                .sort_by_key(|h| all_members.iter().position(|m| m == h));
        }
        Ok(())
    }

    /// Adds a linear parameter and returns its index.
    pub(crate) fn add_linear(
        &mut self,
        name: &str,
        description: &str,
        base: Vector3,
        end: Vector3,
        values: ValueSetSpec,
    ) -> Result<usize, String> {
        let name = non_empty(name, "A parameter name")?;
        self.ensure_unique_name(&name)?;
        values.validate()?;
        let length = distance(base, end);
        if ![base.x, base.y, base.z, end.x, end.y, end.z, length]
            .iter()
            .all(|v| v.is_finite())
        {
            return Err("The parameter points must be finite.".into());
        }
        if length <= 1e-9 {
            return Err("A linear parameter needs two different points.".into());
        }
        self.linear.push(LinearDraft {
            name,
            description: description.to_string(),
            base,
            end,
            values,
        });
        Ok(self.linear.len() - 1)
    }

    /// Adds an action. Its driver index must name a parameter of the kind the
    /// action needs (linear for stretch and move, flip, rotation).
    pub(crate) fn add_action(&mut self, action: ActionDraft) -> Result<usize, String> {
        let driver = action.kind.driver();
        self.add_driven_action(action, driver)
    }

    fn add_driven_action(
        &mut self,
        action: ActionDraft,
        driver: ParameterKind,
    ) -> Result<usize, String> {
        let count = match driver {
            ParameterKind::Linear => self.linear.len(),
            ParameterKind::Flip => self.flips.len(),
            ParameterKind::Rotation => self.rotations.len(),
            ParameterKind::Point => self.points.len(),
            ParameterKind::Lookup => self.lookups.len(),
            ParameterKind::XY => self.xy.len(),
            ParameterKind::Polar => self.polar.len(),
            ParameterKind::Alignment | ParameterKind::BasePoint => 0,
        };
        if action.parameter >= count {
            return Err(match driver {
                ParameterKind::Linear => "The action needs a linear parameter of this block.",
                ParameterKind::Flip => "The action needs a flip parameter of this block.",
                ParameterKind::Rotation => "The action needs a rotation parameter of this block.",
                ParameterKind::Point => "The action needs a point parameter of this block.",
                ParameterKind::Lookup => "The action needs a parameter of this block.",
                ParameterKind::XY
                | ParameterKind::Polar
                | ParameterKind::Alignment
                | ParameterKind::BasePoint => "The action needs a parameter of this block.",
            }
            .into());
        }
        let name = non_empty(&action.name, "An action name")?;
        let mut action = action;
        action.name = name;
        if driver == ParameterKind::Point {
            self.point_actions.push(self.actions.len());
        }
        if matches!(driver, ParameterKind::XY | ParameterKind::Polar) {
            self.planar_actions.insert(self.actions.len(), driver);
        }
        self.actions.push(action);
        Ok(self.actions.len() - 1)
    }
}

pub(crate) fn check_lookup_row(
    inputs: &[LookupInput],
    rows: &[Vec<String>],
    row: &[String],
) -> Result<(), String> {
    if row.len() != inputs.len() + 1 {
        return Err("A lookup row needs one value per input property and a lookup name.".into());
    }
    let name = non_empty(&row[inputs.len()], "A lookup name")?;
    if rows.iter().any(|existing| {
        existing
            .last()
            .is_some_and(|existing| existing.eq_ignore_ascii_case(&name))
    }) {
        return Err(format!("A lookup name \"{name}\" already exists."));
    }
    for (input, text) in inputs.iter().zip(row) {
        match input {
            LookupInput::Linear { name, values } => {
                let value = text
                    .parse::<f64>()
                    .map_err(|_| format!("\"{text}\" is not a number."))?;
                if !value.is_finite() || value <= 0.0 {
                    return Err(format!("{name} must be a positive distance."));
                }
                super::dynamic_eval::ValueSet::from_codec(&value_set(&value_spec(values.clone())))
                    .check(name, value)?;
            }
            LookupInput::Visibility { states, .. } => {
                if !states.iter().any(|state| state == text) {
                    return Err(format!("There is no visibility state \"{text}\"."));
                }
            }
            LookupInput::Unsupported { .. } => return Err(
                "Lookup input from a rotation or flip parameter is not supported in this version."
                    .into(),
            ),
        }
    }
    Ok(())
}

/// The value set a typed BPARAMETER answer names.
pub(crate) fn value_spec(values: LinearValues) -> ValueSetSpec {
    match values {
        LinearValues::None => ValueSetSpec::None,
        LinearValues::List { values } => ValueSetSpec::List(values),
        LinearValues::Increment {
            minimum,
            maximum,
            increment,
        } => ValueSetSpec::Increment {
            minimum,
            maximum,
            increment,
        },
    }
}

fn non_empty(value: &str, what: &str) -> Result<String, String> {
    let trimmed = value.trim();
    if trimmed.is_empty() {
        return Err(format!("{what} cannot be empty."));
    }
    Ok(trimmed.to_string())
}

fn distance(a: Vector3, b: Vector3) -> f64 {
    ((b.x - a.x).powi(2) + (b.y - a.y).powi(2) + (b.z - a.z).powi(2)).sqrt()
}

fn eval(node: i32) -> BlockEvalExpression {
    BlockEvalExpression {
        parent_id: BlockEvalExpression::NO_PARENT,
        major: EVAL_MAJOR,
        minor: EVAL_MINOR,
        value_code: -9999,
        value: BlockEvalValue::None,
        node_id: node,
    }
}

fn element(node: i32, name: &str) -> BlockElement {
    BlockElement {
        eval: eval(node),
        name: name.to_string(),
        major: EVAL_MAJOR,
        minor: EVAL_MINOR,
        eed_1071: 0,
    }
}

fn value_set(spec: &ValueSetSpec) -> BlockParameterValueSet {
    match spec {
        ValueSetSpec::None => BlockParameterValueSet {
            flags: VALUE_SET_NONE,
            ..Default::default()
        },
        ValueSetSpec::List(values) => BlockParameterValueSet {
            flags: VALUE_SET_LIST,
            values: values.clone(),
            ..Default::default()
        },
        ValueSetSpec::Increment {
            minimum,
            maximum,
            increment,
        } => BlockParameterValueSet {
            flags: VALUE_SET_INCREMENT,
            minimum: *minimum,
            maximum: *maximum,
            increment: *increment,
            ..Default::default()
        },
    }
}

fn connection(code: i32, name: &str) -> BlockConnection {
    BlockConnection {
        code,
        name: name.to_string(),
    }
}

/// The two-point part every linear, flip and rotation parameter carries.
fn two_point_parameter(
    name: &str,
    eval: i32,
    base: Vector3,
    end: Vector3,
    states: [i32; 4],
    properties: [BlockParameterProperty; 4],
) -> BlockTwoPointParameter {
    BlockTwoPointParameter {
        parameter: BlockParameter {
            element: element(eval, name),
            show_properties: true,
            chain_actions: false,
        },
        definition_base_point: base,
        definition_end_point: end,
        properties,
        property_states: states,
        parameter_base_location: 0,
        updated_base_point: None,
        base_point: None,
        updated_end_point: None,
        end_point: None,
    }
}

/// The displacement properties of a linear or rotation parameter: both driven by
/// its grip (AutoCAD names them DisplacementX and DisplacementY).
fn displacement_properties(grip: i32) -> [BlockParameterProperty; 4] {
    let driven = |name: &str| BlockParameterProperty {
        connections: vec![connection(grip, name)],
    };
    [
        BlockParameterProperty::default(),
        BlockParameterProperty::default(),
        driven("DisplacementX"),
        driven("DisplacementY"),
    ]
}

/// The value set of an angle parameter. No value set is AutoCAD's "any angle":
/// flags 3 with the range 0 to 2 pi. Lists and increments are in radians.
fn angle_value_set(spec: &ValueSetSpec) -> BlockParameterValueSet {
    match spec {
        ValueSetSpec::None => BlockParameterValueSet {
            flags: VALUE_SET_ANY_ANGLE,
            minimum: 0.0,
            maximum: std::f64::consts::TAU,
            ..Default::default()
        },
        other => value_set(other),
    }
}

/// A polar value set: AutoCAD's Tag polar 946 writes no flags when the distance or
/// the angle has no set.
fn polar_value_set(spec: &ValueSetSpec) -> BlockParameterValueSet {
    match spec {
        ValueSetSpec::None => BlockParameterValueSet::default(),
        other => value_set(other),
    }
}

/// The angle of the arm from `base` to `angle_point`, in [0, 2 pi).
fn default_angle(base: Vector3, angle_point: Vector3) -> f64 {
    (angle_point.y - base.y)
        .atan2(angle_point.x - base.x)
        .rem_euclid(std::f64::consts::TAU)
}

pub(crate) fn polar_label_offset(
    base: Vector3,
    end: Vector3,
    label: Vector3,
) -> Result<f64, String> {
    let dx = end.x - base.x;
    let dy = end.y - base.y;
    let length = dx.hypot(dy);
    if !length.is_finite() || length <= 1e-9 {
        return Err("A parameter needs two different points.".into());
    }
    let offset = (dx / length) * (label.y - base.y) - (dy / length) * (label.x - base.x);
    if !offset.is_finite() {
        return Err("The parameter points must be finite.".into());
    }
    let (nx, ny) = (-dy / length, dx / length);
    if ![
        base.x + length,
        base.x + nx * offset,
        base.y + ny * offset,
        end.x + nx * offset,
        end.y + ny * offset,
    ]
    .iter()
    .all(|value| value.is_finite())
    {
        return Err("The parameter points must be finite.".into());
    }
    Ok(offset)
}

fn extra_two_point(
    draft: &DynamicDraft,
    kind: ParameterKind,
    index: usize,
) -> &BlockTwoPointParameter {
    match kind {
        ParameterKind::XY => &draft.xy[index].parameter,
        ParameterKind::Polar => &draft.polar[index].parameter,
        ParameterKind::Alignment => &draft.alignments[index].parameter,
        _ => unreachable!("only the new two-point parameter groups"),
    }
}

fn checked_two_point(
    name: &str,
    base: [f64; 3],
    end: [f64; 3],
    direction: bool,
) -> Result<BlockTwoPointParameter, String> {
    let name = non_empty(name, "A parameter name")?;
    let delta = [end[0] - base[0], end[1] - base[1], end[2] - base[2]];
    let length = delta[0].hypot(delta[1]);
    if !base
        .iter()
        .chain(end.iter())
        .chain(delta.iter())
        .all(|v| v.is_finite())
        || !length.is_finite()
    {
        return Err("The parameter points must be finite.".into());
    }
    if direction && length <= 1e-9 {
        return Err("A parameter needs two different points.".into());
    }
    Ok(two_point_parameter(
        &name,
        0,
        v3(base),
        v3(end),
        [0; 4],
        Default::default(),
    ))
}

/// One object of the graph under construction: its handle and eval id.
struct Node {
    handle: Handle,
    eval: i32,
}

/// Writes the draft into `doc` as the definition's dynamic objects, replacing
/// the objects of the previous commit. Returns the handles this commit wrote,
/// which the caller keeps as the draft's `committed` list.
pub(crate) fn commit(
    doc: &mut CadDocument,
    definition: Handle,
    draft: &DynamicDraft,
) -> Result<Vec<Handle>, String> {
    let previous_nodes: HashMap<i32, String> = draft
        .parameter_handles
        .iter()
        .filter_map(|(handle, name)| match doc.objects.get(handle) {
            Some(ObjectType::DynamicBlock(object)) => {
                data_parameter(&object.data).map(|p| (p.element.eval.node_id, name.clone()))
            }
            _ => None,
        })
        .collect();
    let all_members: Vec<Handle> = doc
        .block_records
        .iter()
        .find(|b| b.handle == definition)
        .ok_or_else(|| "The block definition is missing.".to_string())?
        .entity_handles
        .clone();
    if let Some(vis) = &draft.visibility {
        for state in &vis.states {
            for handle in &state.visible {
                if !all_members.contains(handle) {
                    return Err(format!("Member {:X} is not in this block.", handle.value()));
                }
            }
        }
    }
    for handle in &draft.committed {
        doc.objects.remove(handle);
        doc.block_visibility_params.remove(handle);
    }

    let graph = doc.allocate_handle();
    let vis_handles = draft.visibility.as_ref().map(|_| {
        [
            doc.allocate_handle(),
            doc.allocate_handle(),
            doc.allocate_handle(),
            doc.allocate_handle(),
        ]
    });
    // Linear and rotation groups: parameter, grip, X and Y location components.
    // A flip group adds the combined-state component that the flip grip reads.
    let linear_handles: Vec<[Handle; 4]> = draft
        .linear
        .iter()
        .map(|_| [0; 4].map(|_| doc.allocate_handle()))
        .collect();
    let flip_handles: Vec<[Handle; 5]> = draft
        .flips
        .iter()
        .map(|_| [0; 5].map(|_| doc.allocate_handle()))
        .collect();
    let rotation_handles: Vec<[Handle; 4]> = draft
        .rotations
        .iter()
        .map(|_| [0; 4].map(|_| doc.allocate_handle()))
        .collect();
    let mut extra_groups = Vec::new();
    for (kind, count) in [
        (ParameterKind::XY, draft.xy.len()),
        (ParameterKind::Polar, draft.polar.len()),
        (ParameterKind::Alignment, draft.alignments.len()),
    ] {
        for index in 0..count {
            let parameter = extra_two_point(draft, kind, index);
            let grips = parameter.property_states[..2]
                .iter()
                .filter(|id| **id != 0)
                .count();
            let handles: Vec<Handle> = (0..1 + 3 * grips).map(|_| doc.allocate_handle()).collect();
            extra_groups.push((kind, index, handles));
        }
    }
    let base_handles: Vec<Handle> = draft
        .base_points
        .iter()
        .map(|_| doc.allocate_handle())
        .collect();
    let action_handles: Vec<Handle> = draft
        .actions
        .iter()
        .map(|_| doc.allocate_handle())
        .collect();
    let point_handles: Vec<[Handle; 4]> = draft
        .points
        .iter()
        .map(|_| [0; 4].map(|_| doc.allocate_handle()))
        .collect();
    let lookup_handles: Vec<Vec<Handle>> = draft
        .lookups
        .iter()
        .map(|parameter| {
            (0..if parameter.grips { 4 } else { 1 })
                .map(|_| doc.allocate_handle())
                .collect()
        })
        .collect();
    let lookup_action_handles: Vec<Handle> = draft
        .lookup_actions
        .iter()
        .map(|_| doc.allocate_handle())
        .collect();

    // Node order: the visibility group, then each linear, flip and rotation group
    // followed by the actions its parameter drives. Eval id = position + 1.
    let mut nodes: Vec<Node> = Vec::new();
    let node_of = |handle: Handle, nodes: &mut Vec<Node>| -> i32 {
        let eval = nodes.len() as i32 + 1;
        nodes.push(Node { handle, eval });
        eval
    };
    let driven_by = |kind: ParameterKind, index: usize| -> Vec<usize> {
        draft
            .actions
            .iter()
            .enumerate()
            .filter(|(ai, a)| draft.action_driver(*ai) == kind && a.parameter == index)
            .map(|(ai, _)| ai)
            .collect()
    };
    let vis_eval = vis_handles.map(|h| h.map(|handle| node_of(handle, &mut nodes)));
    let linear_eval: Vec<[i32; 4]> = linear_handles
        .iter()
        .enumerate()
        .map(|(index, h)| {
            let eval = h.map(|handle| node_of(handle, &mut nodes));
            for ai in driven_by(ParameterKind::Linear, index)
                .into_iter()
                .filter(|_| draft.lookups.is_empty())
            {
                node_of(action_handles[ai], &mut nodes);
            }
            eval
        })
        .collect();
    let flip_eval: Vec<[i32; 5]> = flip_handles
        .iter()
        .enumerate()
        .map(|(index, h)| {
            let eval = h.map(|handle| node_of(handle, &mut nodes));
            for ai in driven_by(ParameterKind::Flip, index)
                .into_iter()
                .filter(|_| draft.lookups.is_empty())
            {
                node_of(action_handles[ai], &mut nodes);
            }
            eval
        })
        .collect();
    let rotation_eval: Vec<[i32; 4]> = rotation_handles
        .iter()
        .enumerate()
        .map(|(index, h)| {
            let eval = h.map(|handle| node_of(handle, &mut nodes));
            for ai in driven_by(ParameterKind::Rotation, index)
                .into_iter()
                .filter(|_| draft.lookups.is_empty())
            {
                node_of(action_handles[ai], &mut nodes);
            }
            eval
        })
        .collect();
    for (kind, index, handles) in &extra_groups {
        for handle in handles {
            node_of(*handle, &mut nodes);
        }
        for ai in driven_by(*kind, *index)
            .into_iter()
            .filter(|_| draft.lookups.is_empty())
        {
            node_of(action_handles[ai], &mut nodes);
        }
    }
    for handle in &base_handles {
        node_of(*handle, &mut nodes);
    }
    let point_eval: Vec<[i32; 4]> = point_handles
        .iter()
        .enumerate()
        .map(|(index, handles)| {
            let eval = if draft.points[index].grip {
                handles.map(|handle| node_of(handle, &mut nodes))
            } else {
                [node_of(handles[0], &mut nodes), 0, 0, 0]
            };
            for ai in driven_by(ParameterKind::Point, index)
                .into_iter()
                .filter(|_| draft.lookups.is_empty())
            {
                node_of(action_handles[ai], &mut nodes);
            }
            eval
        })
        .collect();
    for handles in &lookup_handles {
        for handle in handles {
            node_of(*handle, &mut nodes);
        }
    }
    for handle in &lookup_action_handles {
        node_of(*handle, &mut nodes);
    }
    if !draft.lookups.is_empty() {
        for handle in &action_handles {
            node_of(*handle, &mut nodes);
        }
    }
    let eval_of = |handle: Handle| -> i32 {
        nodes
            .iter()
            .find(|n| n.handle == handle)
            .map(|n| n.eval)
            .unwrap_or(0)
    };
    let node_index = |handle: Handle| -> i32 {
        nodes.iter().position(|n| n.handle == handle).unwrap_or(0) as i32
    };
    let new_parameter_handle = |name: &str| -> Option<Handle> {
        draft
            .linear
            .iter()
            .position(|p| p.name == name)
            .map(|index| linear_handles[index][0])
            .or_else(|| {
                draft
                    .points
                    .iter()
                    .position(|p| p.name == name)
                    .map(|index| point_handles[index][0])
            })
            .or_else(|| {
                draft
                    .flips
                    .iter()
                    .position(|p| p.name == name)
                    .map(|index| flip_handles[index][0])
            })
            .or_else(|| {
                draft
                    .rotations
                    .iter()
                    .position(|p| p.name == name)
                    .map(|index| rotation_handles[index][0])
            })
            .or_else(|| {
                draft
                    .lookups
                    .iter()
                    .position(|p| p.name == name)
                    .map(|index| lookup_handles[index][0])
            })
            .or_else(|| {
                extra_groups
                    .iter()
                    .find(|(kind, index, _)| {
                        extra_two_point(draft, *kind, *index).parameter.element.name == name
                    })
                    .map(|(_, _, handles)| handles[0])
            })
            .or_else(|| {
                draft
                    .base_points
                    .iter()
                    .position(|p| p.parameter.parameter.element.name == name)
                    .map(|index| base_handles[index])
            })
    };
    let remap_handle = |handle: Handle| -> Handle {
        draft
            .parameter_handles
            .get(&handle)
            .and_then(|name| new_parameter_handle(name))
            .unwrap_or(handle)
    };
    let remap_node = |node: i32| -> i32 {
        previous_nodes
            .get(&node)
            .and_then(|name| new_parameter_handle(name))
            .map(&eval_of)
            .unwrap_or(node)
    };

    // Edges as AutoCAD emits them. Visibility: grip -> parameter, then the two
    // location components. Linear and rotation: the two location components,
    // grip -> parameter, then parameter -> each action. Flip: grip -> parameter,
    // then parameter -> its combined-state, X and Y components, then parameter ->
    // each action. Each edge is (source, destination, kind).
    let mut edges: Vec<(i32, i32, i32)> = Vec::new();
    let mut action_edges = Vec::new();
    // AutoCAD: ScaleArc 118 has five connections, Array Grid 993 four,
    // and Polar Stretch 94A six; the edge carries that connection count.
    let action_edge_kind = |index: usize| match &draft.actions[index].kind {
        ActionKind::Scale { .. } => 5,
        ActionKind::Array { .. } => 4,
        ActionKind::PolarStretch { .. } => 6,
        _ => 2,
    };
    if let Some([p, g, x, y]) = vis_handles {
        let (pi, gi, xi, yi) = (node_index(p), node_index(g), node_index(x), node_index(y));
        edges.push((gi, pi, 1));
        edges.push((pi, xi, 1));
        edges.push((pi, yi, 1));
    }
    for (index, [p, g, x, y]) in linear_handles.iter().copied().enumerate() {
        let (pi, gi, xi, yi) = (node_index(p), node_index(g), node_index(x), node_index(y));
        edges.push((pi, xi, 1));
        edges.push((pi, yi, 1));
        edges.push((gi, pi, 2));
        for ai in driven_by(ParameterKind::Linear, index) {
            let target = if draft.lookups.is_empty() {
                &mut edges
            } else {
                &mut action_edges
            };
            target.push((pi, node_index(action_handles[ai]), action_edge_kind(ai)));
        }
    }
    for (index, [p, g, c, x, y]) in flip_handles.iter().copied().enumerate() {
        let (pi, gi, ci, xi, yi) = (
            node_index(p),
            node_index(g),
            node_index(c),
            node_index(x),
            node_index(y),
        );
        edges.push((pi, ci, 1));
        edges.push((pi, xi, 1));
        edges.push((pi, yi, 1));
        edges.push((gi, pi, 2));
        for ai in driven_by(ParameterKind::Flip, index) {
            let target = if draft.lookups.is_empty() {
                &mut edges
            } else {
                &mut action_edges
            };
            target.push((pi, node_index(action_handles[ai]), action_edge_kind(ai)));
        }
    }
    for (index, [p, g, x, y]) in rotation_handles.iter().copied().enumerate() {
        let (pi, gi, xi, yi) = (node_index(p), node_index(g), node_index(x), node_index(y));
        edges.push((pi, xi, 1));
        edges.push((pi, yi, 1));
        edges.push((gi, pi, 2));
        for ai in driven_by(ParameterKind::Rotation, index) {
            let target = if draft.lookups.is_empty() {
                &mut edges
            } else {
                &mut action_edges
            };
            target.push((pi, node_index(action_handles[ai]), action_edge_kind(ai)));
        }
    }

    for (kind, index, handles) in &extra_groups {
        let pi = node_index(handles[0]);
        for grip in handles[1..].chunks_exact(3) {
            edges.push((pi, node_index(grip[1]), 1));
            edges.push((pi, node_index(grip[2]), 1));
            edges.push((node_index(grip[0]), pi, 2));
        }
        for ai in driven_by(*kind, *index) {
            let target = if draft.lookups.is_empty() {
                &mut edges
            } else {
                &mut action_edges
            };
            target.push((pi, node_index(action_handles[ai]), action_edge_kind(ai)));
        }
    }
    for (index, [p, g, x, y]) in point_handles.iter().copied().enumerate() {
        let pi = node_index(p);
        if draft.points[index].grip {
            edges.push((pi, node_index(x), 1));
            edges.push((pi, node_index(y), 1));
            edges.push((node_index(g), pi, 2));
        }
        for ai in driven_by(ParameterKind::Point, index) {
            let target = if draft.lookups.is_empty() {
                &mut edges
            } else {
                &mut action_edges
            };
            target.push((pi, node_index(action_handles[ai]), action_edge_kind(ai)));
        }
    }
    for handles in &lookup_handles {
        if let [p, g, x, y] = handles.as_slice() {
            let pi = node_index(*p);
            edges.push((node_index(*g), pi, 1));
            edges.push((pi, node_index(*x), 1));
            edges.push((pi, node_index(*y), 1));
        }
    }
    edges.extend(action_edges);
    let input_handle = |name: &str| -> Result<Handle, String> {
        if let Some(index) = draft
            .linear
            .iter()
            .position(|parameter| parameter.name.eq_ignore_ascii_case(name))
        {
            return Ok(linear_handles[index][0]);
        }
        if draft
            .visibility
            .as_ref()
            .is_some_and(|parameter| parameter.name.eq_ignore_ascii_case(name))
        {
            if let Some(handles) = vis_handles {
                return Ok(handles[0]);
            }
        }
        Err(format!("There is no parameter \"{name}\"."))
    };
    for (index, action) in draft.lookup_actions.iter().enumerate() {
        let ai = node_index(lookup_action_handles[index]);
        for name in &action.inputs {
            let pi = node_index(input_handle(name)?);
            edges.push((pi, ai, 1));
            edges.push((ai, pi, 1));
        }
        let handles = lookup_handles
            .get(action.parameter)
            .ok_or_else(|| "The action needs a lookup parameter of this block.".to_string())?;
        let pi = node_index(handles[0]);
        edges.push((ai, pi, 1));
        edges.push((pi, ai, 1));
    }

    // Elevation 856 -> 854: an action carrying a parameter has a kind-1 edge to it.
    for (ai, action) in draft.actions.iter().enumerate() {
        let dependencies = match &action.kind {
            ActionKind::Move { members }
            | ActionKind::Scale { members, .. }
            | ActionKind::Array { members, .. }
            | ActionKind::Flip { members }
            | ActionKind::Rotate { members, .. } => members,
            ActionKind::Stretch { dependencies, .. }
            | ActionKind::PolarStretch { dependencies, .. } => dependencies,
        };
        for handle in dependencies {
            if draft.parameter_handles.contains_key(handle) {
                let edge = (
                    node_index(action_handles[ai]),
                    node_index(remap_handle(*handle)),
                    1,
                );
                if !edges.contains(&edge) {
                    edges.push(edge);
                }
            }
        }
    }
    let graph_nodes: Vec<BlockEvaluationNode> = nodes
        .iter()
        .enumerate()
        .map(|(k, node)| {
            let k = k as i32;
            let incoming: Vec<i32> = edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| edge.1 == k)
                .map(|(index, _)| index as i32)
                .collect();
            let outgoing: Vec<i32> = edges
                .iter()
                .enumerate()
                .filter(|(_, e)| e.0 == k)
                .map(|(i, _)| i as i32)
                .collect();
            BlockEvaluationNode {
                id: k,
                edge_flags: 32,
                next_id: node.eval,
                expression: node.handle,
                node_data: [
                    incoming.first().copied().unwrap_or(-1),
                    incoming.last().copied().unwrap_or(-1),
                    outgoing.first().copied().unwrap_or(-1),
                    outgoing.last().copied().unwrap_or(-1),
                ],
                active_cycles: None,
            }
        })
        .collect();
    let graph_edges: Vec<BlockEvaluationEdge> = edges
        .iter()
        .enumerate()
        .map(|(id, (src, dst, kind))| {
            let id = id as i32;
            let siblings: Vec<i32> = edges
                .iter()
                .enumerate()
                .filter(|(_, e)| e.0 == *src)
                .map(|(i, _)| i as i32)
                .collect();
            let pos = siblings.iter().position(|s| *s == id).unwrap_or(0);
            let incoming: Vec<i32> = edges
                .iter()
                .enumerate()
                .filter(|(_, edge)| edge.1 == *dst)
                .map(|(index, _)| index as i32)
                .collect();
            let incoming_pos = incoming.iter().position(|edge| *edge == id).unwrap_or(0);
            BlockEvaluationEdge {
                id,
                next_id: 0,
                incoming_edge: *kind,
                source_node: *src,
                destination_node: *dst,
                outgoing_edges: [
                    if incoming_pos > 0 {
                        incoming[incoming_pos - 1]
                    } else {
                        -1
                    },
                    incoming.get(incoming_pos + 1).copied().unwrap_or(-1),
                    if pos > 0 { siblings[pos - 1] } else { -1 },
                    siblings.get(pos + 1).copied().unwrap_or(-1),
                    // A two-way link (lookup <-> input) names its reverse edge, as
                    // AutoCAD's t6x3c stud lookup does; other edges have none.
                    edges
                        .iter()
                        .position(|e| e.0 == *dst && e.1 == *src)
                        .map_or(-1, |reverse| reverse as i32),
                ],
            }
        })
        .collect();
    let max_eval = nodes.iter().map(|n| n.eval).max().unwrap_or(0);

    let dictionary = graph_dictionary(doc, definition, graph);
    insert_dynamic(
        doc,
        graph,
        dictionary,
        DynamicBlockData::EvaluationGraph(BlockEvaluationGraph {
            first_node_id: max_eval,
            first_node_id_copy: max_eval,
            nodes: graph_nodes,
            edges: graph_edges,
        }),
        "ACAD_EVALUATION_GRAPH",
        "AcDbEvalGraph",
    );
    let mut written = vec![graph, dictionary];

    if let (Some(vis), Some([p, g, x, y]), Some([pe, ge, xe, ye])) =
        (&draft.visibility, vis_handles, vis_eval)
    {
        let mut param = BlockVisibilityParameter {
            handle: p,
            owner: graph,
            // A DWG stores the parent id of every expression; 0 is unreadable.
            eval_parent_id: BlockEvalExpression::NO_PARENT,
            eval_node_id: pe,
            eval_major: EVAL_MAJOR,
            eval_minor: EVAL_MINOR,
            eval_value_code: -9999,
            eval_value: BlockEvalValue::None,
            // AutoCAD's samples keep this fixed element name; the parameter's
            // name is the property label below.
            element_name: "Visibility State".into(),
            element_major: EVAL_MAJOR,
            element_minor: EVAL_MINOR,
            element_eed_1071: 0,
            show_properties: true,
            chain_actions: false,
            name: vis.name.clone(),
            description: vis.description.clone(),
            def_point: vis.grip,
            property_info_count: 2,
            is_initialized: true,
            all_blocks: all_members.clone(),
            states: vis
                .states
                .iter()
                .map(|state| BlockVisibilityState {
                    name: state.name.clone(),
                    visible_blocks: state.visible.clone(),
                    visible_params: vec![p, g],
                })
                .collect(),
            ..Default::default()
        };
        // The grip and its location components as AutoCAD lays them out.
        param.eval_value_code = -9999;
        doc.block_visibility_params.insert(p, param.clone());
        doc.objects
            .insert(p, ObjectType::BlockVisibilityParameter(param));
        insert_dynamic(
            doc,
            g,
            graph,
            DynamicBlockData::VisibilityGrip(BlockGrip {
                element: element(ge, "Grip"),
                flags_91: xe,
                flags_92: ye,
                location: vis.grip,
                insert_cycling: false,
                insert_cycling_weight: -1,
            }),
            "BLOCKVISIBILITYGRIP",
            "AcDbBlockVisibilityGrip",
        );
        // A location component's grip type is the parameter it belongs to.
        insert_component(doc, x, graph, xe, pe, "UpdatedX");
        insert_component(doc, y, graph, ye, pe, "UpdatedY");
        written.extend([p, g, x, y]);
    }

    for (index, linear) in draft.linear.iter().enumerate() {
        let [p, g, x, y] = linear_handles[index];
        let [pe, ge, xe, ye] = linear_eval[index];
        let mut two_point = two_point_parameter(
            &linear.name,
            pe,
            linear.base,
            linear.end,
            [0, ge, 0, 0],
            displacement_properties(ge),
        );
        two_point.parameter.chain_actions = draft
            .chain_parameters
            .iter()
            .any(|name| name == &linear.name);
        insert_dynamic(
            doc,
            p,
            graph,
            DynamicBlockData::LinearParameter(BlockLinearParameter {
                parameter: two_point,
                distance_name: linear.name.clone(),
                distance_description: linear.description.clone(),
                distance: distance(linear.base, linear.end),
                value_set: value_set(&linear.values),
            }),
            "BLOCKLINEARPARAMETER",
            "AcDbBlockLinearParameter",
        );
        insert_dynamic(
            doc,
            g,
            graph,
            DynamicBlockData::LinearGrip(BlockOrientedGrip {
                grip: BlockGrip {
                    element: element(ge, "End Grip"),
                    flags_91: xe,
                    flags_92: ye,
                    location: linear.end,
                    insert_cycling: false,
                    insert_cycling_weight: -1,
                },
                orientation: linear.end,
            }),
            "BLOCKLINEARGRIP",
            "AcDbBlockLinearGrip",
        );
        insert_component(doc, x, graph, xe, pe, "UpdatedEndX");
        insert_component(doc, y, graph, ye, pe, "UpdatedEndY");
        written.extend([p, g, x, y]);
    }

    for (index, flip) in draft.flips.iter().enumerate() {
        let [p, g, c, x, y] = flip_handles[index];
        let [pe, ge, ce, xe, ye] = flip_eval[index];
        let param = BlockFlipParameter {
            parameter: two_point_parameter(
                &flip.name,
                pe,
                flip.base,
                flip.end,
                [ge, 0, 0, 0],
                Default::default(),
            ),
            flip_label: flip.name.clone(),
            flip_label_description: flip.description.clone(),
            base_state_label: flip.base_state.clone(),
            flipped_state_label: flip.flipped_state.clone(),
            definition_label_point: flip.label,
            // AutoCAD repeats the flip grip's node here.
            flags_96: ge,
            tooltip: "UpdatedFlip".into(),
        };
        insert_dynamic(
            doc,
            p,
            graph,
            DynamicBlockData::FlipParameter(param),
            "BLOCKFLIPPARAMETER",
            "AcDbBlockFlipParameter",
        );
        // The flip grip sits at the axis base; its orientation is the axis from base to end.
        insert_dynamic(
            doc,
            g,
            graph,
            DynamicBlockData::FlipGrip(BlockFlipGrip {
                grip: BlockGrip {
                    element: element(ge, "Grip"),
                    flags_91: xe,
                    flags_92: ye,
                    location: flip.base,
                    insert_cycling: false,
                    insert_cycling_weight: -1,
                },
                combined_state: ce,
                orientation: flip.end - flip.base,
            }),
            "BLOCKFLIPGRIP",
            "AcDbBlockFlipGrip",
        );
        insert_component(doc, c, graph, ce, pe, "UpdatedFlip");
        insert_component(doc, x, graph, xe, pe, "UpdatedBaseX");
        insert_component(doc, y, graph, ye, pe, "UpdatedBaseY");
        written.extend([p, g, c, x, y]);
    }

    for (index, rotation) in draft.rotations.iter().enumerate() {
        let [p, g, x, y] = rotation_handles[index];
        let [pe, ge, xe, ye] = rotation_eval[index];
        let mut two_point = two_point_parameter(
            &rotation.name,
            pe,
            rotation.base,
            rotation.angle_point,
            [0, ge, 0, 0],
            displacement_properties(ge),
        );
        two_point.parameter.chain_actions = draft
            .chain_parameters
            .iter()
            .any(|name| name == &rotation.name);
        let param = BlockRotationParameter {
            parameter: two_point,
            definition_base_angle_point: rotation.angle_point,
            angle_name: rotation.name.clone(),
            angle_description: rotation.description.clone(),
            angle: default_angle(rotation.base, rotation.angle_point),
            value_set: angle_value_set(&rotation.values),
        };
        insert_dynamic(
            doc,
            p,
            graph,
            DynamicBlockData::RotationParameter(param),
            "BLOCKROTATIONPARAMETER",
            "AcDbBlockRotationParameter",
        );
        // The rotation grip sits at the default arm end and cycles with inserts.
        insert_dynamic(
            doc,
            g,
            graph,
            DynamicBlockData::RotationGrip(BlockGrip {
                element: element(ge, "Grip"),
                flags_91: xe,
                flags_92: ye,
                location: rotation.angle_point,
                insert_cycling: true,
                insert_cycling_weight: -1,
            }),
            "BLOCKROTATIONGRIP",
            "AcDbBlockRotationGrip",
        );
        insert_component(doc, x, graph, xe, pe, "UpdatedEndX");
        insert_component(doc, y, graph, ye, pe, "UpdatedEndY");
        written.extend([p, g, x, y]);
    }

    for (kind, index, handles) in &extra_groups {
        let original = extra_two_point(draft, *kind, *index);
        let mut parameter = original.clone();
        let pe = eval_of(handles[0]);
        parameter.parameter.element.eval.node_id = pe;
        parameter.property_states = [0; 4];
        let mut grip_codes = HashMap::new();
        let mut grips = handles[1..].chunks_exact(3);
        let mut saved_grips = draft
            .parameter_grips
            .get(&original.parameter.element.name)
            .into_iter()
            .flatten();
        for side in [1, 0] {
            let old_grip = original.property_states[side];
            if old_grip == 0 {
                continue;
            }
            let Some(group) = grips.next() else {
                return Err("The action needs a parameter of this block.".into());
            };
            let (ge, xe, ye) = (eval_of(group[0]), eval_of(group[1]), eval_of(group[2]));
            parameter.property_states[side] = ge;
            grip_codes.insert(old_grip, ge);
            let base = parameter.definition_base_point;
            let end = parameter.definition_end_point;
            // AutoCAD's Tag polar grip 947 lies on the parameter's end point.
            let location = if side == 0 { base } else { end };
            let name = if *kind == ParameterKind::Alignment {
                "Grip"
            } else if side == 0 {
                "Base Grip"
            } else {
                "End Grip"
            };
            let mut grip_element = element(ge, name);
            grip_element.major = parameter.parameter.element.major;
            grip_element.minor = parameter.parameter.element.minor;
            grip_element.eval.major = parameter.parameter.element.eval.major;
            grip_element.eval.minor = parameter.parameter.element.eval.minor;
            let grip = BlockGrip {
                element: grip_element,
                flags_91: xe,
                flags_92: ye,
                location,
                insert_cycling: true,
                insert_cycling_weight: if matches!(kind, ParameterKind::XY | ParameterKind::Polar) {
                    0
                } else {
                    -1
                },
            };
            let (mut data, dxf, cpp) = match kind {
                ParameterKind::XY => (
                    DynamicBlockData::XYGrip(grip),
                    "BLOCKXYGRIP",
                    "AcDbBlockXYGrip",
                ),
                ParameterKind::Polar => (
                    DynamicBlockData::PolarGrip(grip),
                    "BLOCKPOLARGRIP",
                    "AcDbBlockPolarGrip",
                ),
                ParameterKind::Alignment => (
                    DynamicBlockData::AlignmentGrip(BlockOrientedGrip {
                        grip,
                        orientation: end - base,
                    }),
                    "BLOCKALIGNMENTGRIP",
                    "AcDbBlockAlignmentGrip",
                ),
                _ => unreachable!("new parameter group"),
            };
            if let Some(saved) = saved_grips.next() {
                data = saved.clone();
                let grip = match &mut data {
                    DynamicBlockData::XYGrip(grip) | DynamicBlockData::PolarGrip(grip) => grip,
                    DynamicBlockData::AlignmentGrip(grip) => &mut grip.grip,
                    _ => return Err("The action needs a parameter of this block.".into()),
                };
                grip.element.eval.node_id = ge;
                grip.flags_91 = xe;
                grip.flags_92 = ye;
            }
            insert_dynamic(doc, group[0], graph, data, dxf, cpp);
            let (x_name, y_name) = if side == 0 {
                ("UpdatedBaseX", "UpdatedBaseY")
            } else {
                ("UpdatedEndX", "UpdatedEndY")
            };
            insert_component(doc, group[1], graph, xe, pe, x_name);
            insert_component(doc, group[2], graph, ye, pe, y_name);
            for handle in &group[1..] {
                if let Some(ObjectType::DynamicBlock(object)) = doc.objects.get_mut(handle) {
                    if let DynamicBlockData::GripLocationComponent(component) = &mut object.data {
                        component.eval.major = parameter.parameter.element.eval.major;
                        component.eval.minor = parameter.parameter.element.eval.minor;
                    }
                }
            }
        }
        for property in &mut parameter.properties {
            for connection in &mut property.connections {
                if let Some(code) = grip_codes.get(&connection.code) {
                    connection.code = *code;
                }
            }
        }
        let (data, dxf, cpp) = match kind {
            ParameterKind::XY => {
                let mut value = draft.xy[*index].clone();
                value.parameter = parameter;
                (
                    DynamicBlockData::XYParameter(value),
                    "BLOCKXYPARAMETER",
                    "AcDbBlockXYParameter",
                )
            }
            ParameterKind::Polar => {
                let mut value = draft.polar[*index].clone();
                value.parameter = parameter;
                (
                    DynamicBlockData::PolarParameter(value),
                    "BLOCKPOLARPARAMETER",
                    "AcDbBlockPolarParameter",
                )
            }
            ParameterKind::Alignment => {
                let mut value = draft.alignments[*index].clone();
                value.parameter = parameter;
                (
                    DynamicBlockData::AlignmentParameter(value),
                    "BLOCKALIGNMENTPARAMETER",
                    "AcDbBlockAlignmentParameter",
                )
            }
            _ => unreachable!("new parameter group"),
        };
        insert_dynamic(doc, handles[0], graph, data, dxf, cpp);
        written.extend(handles.iter().copied());
    }
    for (index, base) in draft.base_points.iter().enumerate() {
        let mut parameter = base.clone();
        parameter.parameter.parameter.element.eval.node_id = eval_of(base_handles[index]);
        insert_dynamic(
            doc,
            base_handles[index],
            graph,
            DynamicBlockData::BasePointParameter(parameter),
            "BLOCKBASEPOINTPARAMETER",
            "AcDbBlockBasepointParameter",
        );
        written.push(base_handles[index]);
    }
    for (ai, action) in draft.actions.iter().enumerate() {
        let handle = action_handles[ai];
        let eval_node = eval_of(handle);
        let driver = draft.action_driver(ai);
        let driver_handle = match driver {
            ParameterKind::Linear => linear_handles[action.parameter][0],
            ParameterKind::Flip => flip_handles[action.parameter][0],
            ParameterKind::Rotation => rotation_handles[action.parameter][0],
            ParameterKind::Point => point_handles[action.parameter][0],
            ParameterKind::XY | ParameterKind::Polar => extra_groups
                .iter()
                .find(|(kind, index, _)| *kind == driver && *index == action.parameter)
                .map(|(_, _, handles)| handles[0])
                .ok_or_else(|| "The action needs a parameter of this block.".to_string())?,
            ParameterKind::Lookup | ParameterKind::Alignment | ParameterKind::BasePoint => {
                return Err("The action needs a parameter of this block.".into())
            }
        };
        let param_eval = eval_of(driver_handle);
        let mut connections = [
            connection(
                param_eval,
                if driver == ParameterKind::Point {
                    "XDelta"
                } else {
                    "EndXDelta"
                },
            ),
            connection(
                param_eval,
                if driver == ParameterKind::Point {
                    "YDelta"
                } else {
                    "EndYDelta"
                },
            ),
        ];
        if let Some(saved) = draft.action_connections.get(&ai) {
            connections = (*saved).clone().map(|mut c| {
                c.code = param_eval;
                c
            });
        }
        let offsets = draft.action_offsets.get(&ai).cloned().unwrap_or(BlockActionOffsets {
            distance_multiplier: action.multiplier,
            angle_offset: 0.0,
            flags: 0,
        });
        match &action.kind {
            ActionKind::Stretch {
                frame,
                members,
                dependencies,
            } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::StretchAction(BlockStretchAction {
                    action: BlockAction {
                        element: element(eval_node, &action.name),
                        display_location: action.display,
                        dependencies: dependencies.iter().map(|h| remap_handle(*h)).collect(),
                        parameter_ids: action
                            .parameter_ids
                            .iter()
                            .map(|id| remap_node(*id))
                            .collect(),
                    },
                    connections,
                    points: draft.action_frames.get(&ai).cloned().unwrap_or_else(|| vec![frame.0, frame.1]),
                    handles: members
                        .iter()
                        .map(|(member, indexes)| BlockStretchHandle {
                            handle: remap_handle(*member),
                            indexes: indexes.clone(),
                        })
                        .collect(),
                    codes: draft
                        .action_codes
                        .get(&ai)
                        .cloned()
                        .unwrap_or_default()
                        .into_iter()
                        .map(|mut code| {
                            code.code = remap_node(code.code);
                            code
                        })
                        .collect(),
                    offsets,
                }),
                "BLOCKSTRETCHACTION",
                "AcDbBlockStretchAction",
            ),
            ActionKind::Move { members } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::MoveAction(BlockMoveAction {
                    action: BlockAction {
                        element: element(eval_node, &action.name),
                        display_location: action.display,
                        dependencies: members.iter().map(|h| remap_handle(*h)).collect(),
                        parameter_ids: action
                            .parameter_ids
                            .iter()
                            .map(|id| remap_node(*id))
                            .collect(),
                    },
                    connections,
                    offsets,
                }),
                "BLOCKMOVEACTION",
                "AcDbBlockMoveAction",
            ),
            ActionKind::Scale { base, offset, dependent, members } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::ScaleAction(BlockScaleAction {
                    action: BlockActionWithBasePoint {
                        action: BlockAction {
                            element: element(eval_node, &action.name),
                            display_location: action.display,
                            dependencies: members.iter().map(|h| remap_handle(*h)).collect(),
                            parameter_ids: action.parameter_ids.iter().map(|id| remap_node(*id)).collect(),
                        },
                        offset: *offset,
                        connections: vec![connection(param_eval, "UpdatedBaseX"), connection(param_eval, "UpdatedBaseY")],
                        dependent: *dependent,
                        base_point: *base,
                    },
                    connections: ["Scale", "XScale", "YScale"].map(|name| connection(param_eval, name)).to_vec(),
                    flags: 0,
                }),
                "BLOCKSCALEACTION",
                "AcDbBlockScaleAction",
            ),
            ActionKind::Array { column_offset, row_offset, members } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::ArrayAction(BlockArrayAction {
                    action: BlockAction {
                        element: element(eval_node, &action.name),
                        display_location: action.display,
                        dependencies: members.iter().map(|h| remap_handle(*h)).collect(),
                        parameter_ids: action.parameter_ids.iter().map(|id| remap_node(*id)).collect(),
                    },
                    connections: ["Base", "End", "UpdatedBase", "UpdatedEnd"].map(|name| connection(param_eval, name)),
                    column_offset: *column_offset,
                    row_offset: *row_offset,
                }),
                "BLOCKARRAYACTION",
                "AcDbBlockArrayAction",
            ),
            ActionKind::PolarStretch { frame, members, dependencies, rotate, base_tied, angle_offset } => {
                let names = if *base_tied { ["BaseXDelta", "BaseYDelta"] } else { ["EndXDelta", "EndYDelta"] };
                insert_dynamic(
                    doc,
                    handle,
                    graph,
                    DynamicBlockData::PolarStretchAction(BlockPolarStretchAction {
                        action: BlockAction {
                            element: element(eval_node, &action.name),
                            display_location: action.display,
                            dependencies: dependencies.iter().map(|h| remap_handle(*h)).collect(),
                            parameter_ids: action.parameter_ids.iter().map(|id| remap_node(*id)).collect(),
                        },
                        connections: [names[0], names[1], "Base", "End", "UpdatedBase", "UpdatedEnd"].map(|name| connection(param_eval, name)),
                        points: frame.clone(),
                        handles: rotate.iter().map(|h| remap_handle(*h)).collect(),
                        bindings: members.iter().map(|(handle, indexes)| BlockStretchHandle { handle: remap_handle(*handle), indexes: indexes.clone() }).collect(),
                        codes: Vec::new(),
                        distance_multiplier: action.multiplier,
                        angle_offset: *angle_offset,
                        extra: Vec::new(),
                    }),
                    "BLOCKPOLARSTRETCHACTION",
                    "AcDbBlockPolarStretchAction",
                );
            }
            ActionKind::Flip { members } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::FlipAction(BlockFlipAction {
                    action: BlockAction {
                        element: element(eval_node, &action.name),
                        display_location: action.display,
                        dependencies: members.clone(),
                        parameter_ids: action.parameter_ids.clone(),
                    },
                    // All four connections name the flip parameter, as AutoCAD writes them.
                    connections: [
                        connection(param_eval, "Flip"),
                        connection(param_eval, "UpdatedFlip"),
                        connection(param_eval, "UpdatedBase"),
                        connection(param_eval, "UpdatedEnd"),
                    ],
                }),
                "BLOCKFLIPACTION",
                "AcDbBlockFlipAction",
            ),
            ActionKind::Rotate { base, members } => insert_dynamic(
                doc,
                handle,
                graph,
                DynamicBlockData::RotateAction(BlockBasePointAction {
                    action: BlockActionWithBasePoint {
                        action: BlockAction {
                            element: element(eval_node, &action.name),
                            display_location: action.display,
                            dependencies: members.clone(),
                            parameter_ids: action.parameter_ids.clone(),
                        },
                        // A dependent rotate turns about the parameter base plus
                        // group 1011; AutoCAD leaves 1012 at zero.
                        offset: *base
                            - draft
                                .rotations
                                .get(action.parameter)
                                .ok_or("A rotate action names a missing rotation parameter.")?
                                .base,
                        connections: vec![
                            connection(param_eval, "UpdatedBaseX"),
                            connection(param_eval, "UpdatedBaseY"),
                        ],
                        dependent: true,
                        base_point: Vector3::ZERO,
                    },
                    connections: vec![connection(param_eval, "AngleDelta")],
                }),
                "BLOCKROTATEACTION",
                "AcDbBlockRotateAction",
            ),
        }
        written.push(handle);
    }
    for (index, point) in draft.points.iter().enumerate() {
        let [p, g, x, y] = point_handles[index];
        let [pe, ge, xe, ye] = point_eval[index];
        insert_dynamic(
            doc,
            p,
            graph,
            DynamicBlockData::PointParameter(BlockPointParameter {
                parameter: BlockOnePointParameter {
                    parameter: BlockParameter {
                        element: element(pe, &point.name),
                        show_properties: true,
                        chain_actions: point.chain_actions,
                    },
                    definition_point: point.location,
                    properties: if point.grip {
                        ["DisplacementX", "DisplacementY"].map(|name| BlockParameterProperty {
                            connections: vec![connection(ge, name)],
                        })
                    } else {
                        Default::default()
                    },
                    property_count: ge,
                },
                position_name: "Position".into(),
                position_description: point.description.clone(),
                definition_label_point: point.label_point,
            }),
            "BLOCKPOINTPARAMETER",
            "AcDbBlockPointParameter",
        );
        if point.grip {
            insert_dynamic(
                doc,
                g,
                graph,
                DynamicBlockData::XYGrip(BlockGrip {
                    element: element(ge, "Grip"),
                    flags_91: xe,
                    flags_92: ye,
                    location: point.location,
                    insert_cycling: true,
                    insert_cycling_weight: -1,
                }),
                "BLOCKXYGRIP",
                "AcDbBlockXYGrip",
            );
            insert_component(doc, x, graph, xe, pe, "UpdatedX");
            insert_component(doc, y, graph, ye, pe, "UpdatedY");
            written.extend([p, g, x, y]);
        } else {
            written.push(p);
        }
    }
    for (index, lookup) in draft.lookups.iter().enumerate() {
        let handles = &lookup_handles[index];
        let p = handles[0];
        let ge = handles.get(1).map(|handle| eval_of(*handle)).unwrap_or(0);
        let action = draft
            .lookup_actions
            .iter()
            .position(|action| action.parameter == index)
            .map(|index| eval_of(lookup_action_handles[index]))
            .unwrap_or(0);
        insert_dynamic(
            doc,
            p,
            graph,
            DynamicBlockData::LookupParameter(BlockLookupParameter {
                parameter: BlockOnePointParameter {
                    parameter: BlockParameter {
                        element: element(eval_of(p), &lookup.name),
                        show_properties: true,
                        chain_actions: false,
                    },
                    definition_point: lookup.location,
                    properties: Default::default(),
                    property_count: ge,
                },
                index: action,
                lookup_name: lookup.name.clone(),
                lookup_description: lookup.description.clone(),
            }),
            "BLOCKLOOKUPPARAMETER",
            "AcDbBlockLookupParameter",
        );
        if let [_, g, x, y] = handles.as_slice() {
            insert_dynamic(
                doc,
                *g,
                graph,
                DynamicBlockData::LookupGrip(BlockGrip {
                    element: element(ge, "Grip"),
                    flags_91: eval_of(*x),
                    flags_92: eval_of(*y),
                    location: lookup.location,
                    insert_cycling: true,
                    insert_cycling_weight: 0,
                }),
                "BLOCKLOOKUPGRIP",
                "AcDbBlockLookupGrip",
            );
            insert_component(doc, *x, graph, eval_of(*x), eval_of(p), "UpdatedX");
            insert_component(doc, *y, graph, eval_of(*y), eval_of(p), "UpdatedY");
        }
        written.extend(handles.iter().copied());
    }
    for (index, action) in draft.lookup_actions.iter().enumerate() {
        let mut columns = Vec::new();
        for name in &action.inputs {
            let linear = draft
                .linear
                .iter()
                .any(|parameter| parameter.name.eq_ignore_ascii_case(name));
            columns.push(BlockLookupColumn {
                node_id: eval_of(input_handle(name)?),
                value_type: if linear { 40 } else { 1 },
                property_type: if linear { 2 } else { 0 },
                lookup_property: false,
                unmatched_name: "Custom".into(),
                writable: false,
                connection_name: if linear {
                    "UpdatedDistance"
                } else {
                    "VisibilityState"
                }
                .into(),
            });
        }
        columns.push(BlockLookupColumn {
            node_id: eval_of(lookup_handles[action.parameter][0]),
            value_type: 1,
            property_type: 0,
            lookup_property: true,
            unmatched_name: "Custom".into(),
            writable: action.reverse,
            connection_name: "lookupString".into(),
        });
        let row_count = i32::try_from(action.rows.len())
            .map_err(|_| "A lookup table has too many rows.".to_string())?;
        let column_count = i32::try_from(columns.len())
            .map_err(|_| "A lookup table has too many columns.".to_string())?;
        let handle = lookup_action_handles[index];
        insert_dynamic(
            doc,
            handle,
            graph,
            DynamicBlockData::LookupAction(BlockLookupAction {
                action: BlockAction {
                    element: element(eval_of(handle), &action.name),
                    display_location: action.display,
                    dependencies: Vec::new(),
                    parameter_ids: Vec::new(),
                },
                row_count,
                column_count,
                expressions: action.rows.iter().flatten().cloned().collect(),
                columns,
                flag_280: true,
            }),
            "BLOCKLOOKUPACTION",
            "AcDbBlockLookupAction",
        );
        written.push(handle);
    }
    // Labels belong to the property fields; the element name remains the authoring name.
    for handle in &written {
        if let Some(ObjectType::DynamicBlock(object)) = doc.objects.get_mut(handle) {
            let fields = match &mut object.data {
                DynamicBlockData::LinearParameter(p) => {
                    Some((&mut p.parameter.parameter, &mut p.distance_name))
                }
                DynamicBlockData::RotationParameter(p) => {
                    Some((&mut p.parameter.parameter, &mut p.angle_name))
                }
                DynamicBlockData::FlipParameter(p) => {
                    Some((&mut p.parameter.parameter, &mut p.flip_label))
                }
                DynamicBlockData::PointParameter(p) => {
                    Some((&mut p.parameter.parameter, &mut p.position_name))
                }
                DynamicBlockData::LookupParameter(p) => {
                    Some((&mut p.parameter.parameter, &mut p.lookup_name))
                }
                _ => None,
            };
            if let Some((parameter, label)) = fields {
                if let Some(options) = draft.parameter_options.get(&parameter.element.name) {
                    parameter.show_properties = options.show_properties;
                    *label = options.label.clone();
                }
            }
        }
        if let Some(ObjectType::BlockVisibilityParameter(parameter)) = doc.objects.get_mut(handle) {
            // AutoCAD keeps the parameter's name and its palette label in the one name field.
            if let Some(options) = draft.parameter_options.get(&parameter.name) {
                parameter.show_properties = options.show_properties;
                parameter.name = options.label.clone();
            }
            doc.block_visibility_params
                .insert(*handle, parameter.clone());
        }
    }
    Ok(written)
}

/// The dictionary that holds the graph, owned by the block definition. Reuses
/// the definition's existing `ACAD_ENHANCEDBLOCK` dictionary when there is one.
fn graph_dictionary(doc: &mut CadDocument, definition: Handle, graph: Handle) -> Handle {
    let existing = doc.objects.values().find_map(|object| match object {
        ObjectType::Dictionary(dict)
            if dict.owner == definition
                && dict
                    .entries
                    .iter()
                    .any(|(key, _)| key == ENHANCED_BLOCK_KEY) =>
        {
            Some(dict.handle)
        }
        _ => None,
    });
    if let Some(dictionary) = existing {
        // Keep the dictionary's other entries (sort order, purge preventer).
        if let Some(ObjectType::Dictionary(dict)) = doc.objects.get_mut(&dictionary) {
            for entry in dict
                .entries
                .iter_mut()
                .filter(|(key, _)| key == ENHANCED_BLOCK_KEY)
            {
                entry.1 = graph;
            }
        }
        return dictionary;
    }
    let dictionary = doc.allocate_handle();
    let mut dict = Dictionary::new();
    dict.handle = dictionary;
    dict.owner = definition;
    dict.entries = vec![(ENHANCED_BLOCK_KEY.to_string(), graph)];
    dict.hard_owner_entries = vec![ENHANCED_BLOCK_KEY.to_string()];
    doc.objects.insert(dictionary, ObjectType::Dictionary(dict));
    dictionary
}

fn insert_dynamic(
    doc: &mut CadDocument,
    handle: Handle,
    owner: Handle,
    data: DynamicBlockData,
    dxf_name: &str,
    cpp_class: &str,
) {
    let mut object = DynamicBlockObject::new(dxf_name, cpp_class);
    object.handle = handle;
    object.owner = owner;
    object.data = data;
    doc.objects.insert(handle, ObjectType::DynamicBlock(object));
}

fn insert_component(
    doc: &mut CadDocument,
    handle: Handle,
    owner: Handle,
    node: i32,
    grip_type: i32,
    name: &str,
) {
    insert_dynamic(
        doc,
        handle,
        owner,
        DynamicBlockData::GripLocationComponent(BlockGripExpression {
            eval: eval(node),
            grip_type,
            expression: name.to_string(),
        }),
        "BLOCKGRIPLOCATIONCOMPONENT",
        "AcDbBlockGripExpr",
    );
}

/// Gives every member of the block the `AcDbBlockRepETag` identity tag it is
/// matched by, when it has none. Tags are numbered after the largest existing one.
pub(crate) fn ensure_member_tags(doc: &mut CadDocument, definition: Handle) -> Result<(), String> {
    let members: Vec<Handle> = doc
        .block_records
        .iter()
        .find(|b| b.handle == definition)
        .ok_or_else(|| "The block definition is missing.".to_string())?
        .entity_handles
        .clone();
    // Extended data names its application: the APPID entry must exist in the file.
    if !doc.app_ids.contains(BLOCK_ELEMENT_TAG_APP) {
        let mut app_id = codec::tables::AppId::new(BLOCK_ELEMENT_TAG_APP);
        app_id.handle = doc.allocate_handle();
        let _ = doc.app_ids.add(app_id);
    }
    let mut next = members
        .iter()
        .filter_map(|h| {
            doc.get_entity(*h)
                .and_then(|e| block_element_tag(&e.common().extended_data))
        })
        .max()
        .unwrap_or(0)
        + 1;
    for handle in members {
        let untagged = doc
            .get_entity(handle)
            .map(|e| block_element_tag(&e.common().extended_data).is_none())
            .unwrap_or(false);
        if !untagged {
            continue;
        }
        let mut record = ExtendedDataRecord::new(BLOCK_ELEMENT_TAG_APP);
        record.add_value(XDataValue::Integer16(1));
        record.add_value(XDataValue::Integer32(next));
        record.add_value(XDataValue::Handle(handle));
        let mut xdata = ExtendedData::new();
        xdata.add_record(record);
        if let Some(entity) = doc.get_entity_mut(handle) {
            entity.common_mut().extended_data = xdata;
        }
        next += 1;
    }
    Ok(())
}

/// True when the block already carries dynamic objects that this draft did not
/// write (a graph or a visibility parameter read from a drawing). Such a block is
/// not authored here: its objects would be duplicated.
pub(crate) fn has_other_dynamics(
    doc: &CadDocument,
    definition: Handle,
    committed: &[Handle],
) -> bool {
    let graph_other = doc.objects.iter().any(|(handle, object)| match object {
        ObjectType::DynamicBlock(value) => {
            matches!(value.data, DynamicBlockData::EvaluationGraph(_))
                && !committed.contains(handle)
                && doc.owner_chain_reaches(value.owner, definition)
        }
        _ => false,
    });
    let visibility_other = doc.block_visibility_params.iter().any(|(handle, param)| {
        !committed.contains(handle) && doc.owner_chain_reaches(param.owner, definition)
    });
    graph_other || visibility_other
}

/// Members of `definition`, in block order.
fn members_of(doc: &CadDocument, definition: Handle) -> Vec<Handle> {
    doc.block_records
        .iter()
        .find(|b| b.handle == definition)
        .map(|b| b.entity_handles.clone())
        .unwrap_or_default()
}

/// Sets each member's invisibility to the open state: a member is hidden unless
/// the current state lists it. Only the visibility states drive this.
fn show_current_state(doc: &mut CadDocument, draft: &DynamicDraft, members: &[Handle]) {
    let Some(vis) = &draft.visibility else {
        return;
    };
    let Some(state) = vis.states.get(vis.current) else {
        return;
    };
    for handle in members {
        let visible = state.visible.contains(handle);
        if let Some(entity) = doc.get_entity_mut(*handle) {
            entity.common_mut().invisible = !visible;
        }
    }
}

impl OpenCADStudio {
    /// The open block editor index and the definition it edits, refused when the
    /// block has dynamic objects this draft cannot edit.
    pub(crate) fn author_target(&self, i: usize) -> Result<(usize, Handle), String> {
        let index = self.tabs[i]
            .active_block_edit
            .filter(|index| *index < self.tabs[i].block_edits.len())
            .ok_or_else(|| "No block editor is open.".to_string())?;
        let session = &self.tabs[i].block_edits[index];
        if has_other_dynamics(
            &self.tabs[i].scene.document,
            session.br_handle,
            &session.dynamic.committed,
        ) {
            return Err(format!(
                "\"{}\" already has dynamic parameters that this version cannot edit.",
                session.block_name
            ));
        }
        Ok((index, session.br_handle))
    }

    /// Runs one authoring operation on the open session's draft and the
    /// document. The draft changes only when the operation succeeds.
    fn author_op<T>(
        &mut self,
        i: usize,
        op: impl FnOnce(&mut DynamicDraft, &mut CadDocument, Handle) -> Result<T, String>,
    ) -> Result<T, String> {
        let (index, definition) = self.author_target(i)?;
        let tab = &mut self.tabs[i];
        let mut next = tab.block_edits[index].dynamic.clone();
        let value = op(&mut next, &mut tab.scene.document, definition)?;
        tab.block_edits[index].dynamic = next;
        self.refresh_block_overlay(i, None);
        Ok(value)
    }

    /// Adds the visibility parameter to the open block (one per block).
    pub(crate) fn author_add_visibility(
        &mut self,
        i: usize,
        name: &str,
        description: &str,
        grip: Vector3,
    ) -> Result<(), String> {
        self.author_op(i, |draft, _, _| {
            draft.add_visibility(name, description, grip)
        })
    }

    /// Adds a visibility state with no visible members.
    pub(crate) fn author_add_state(&mut self, i: usize, name: &str) -> Result<(), String> {
        self.author_op(i, |draft, _, _| draft.add_state(name))
    }

    pub(crate) fn author_rename_state(
        &mut self,
        i: usize,
        old: &str,
        new: &str,
    ) -> Result<(), String> {
        self.author_op(i, |draft, _, _| draft.rename_state(old, new))
    }

    pub(crate) fn author_delete_state(&mut self, i: usize, name: &str) -> Result<(), String> {
        self.author_op(i, |draft, _, _| draft.delete_state(name))
    }

    /// Makes a state current: the block editor shows its visible members.
    pub(crate) fn author_make_current(&mut self, i: usize, name: &str) -> Result<(), String> {
        self.author_op(i, |draft, doc, definition| {
            draft.make_current(name)?;
            show_current_state(doc, draft, &members_of(doc, definition));
            Ok(())
        })
    }

    /// Shows or hides members in the current state, or in every state.
    pub(crate) fn author_set_visibility(
        &mut self,
        i: usize,
        members: &[Handle],
        visible: bool,
        all_states: bool,
    ) -> Result<(), String> {
        self.author_op(i, |draft, doc, definition| {
            let all = members_of(doc, definition);
            draft.set_visibility(members, visible, all_states, &all)?;
            show_current_state(doc, draft, &all);
            Ok(())
        })
    }

    /// Adds a linear parameter and returns its index in the draft.
    pub(crate) fn author_add_linear(
        &mut self,
        i: usize,
        name: &str,
        description: &str,
        base: Vector3,
        end: Vector3,
        values: ValueSetSpec,
    ) -> Result<usize, String> {
        self.author_op(i, |draft, _, _| {
            draft.add_linear(name, description, base, end, values)
        })
    }

    /// Adds a flip parameter and returns its index in the draft.
    pub(crate) fn author_add_flip(&mut self, i: usize, flip: FlipDraft) -> Result<usize, String> {
        self.author_op(i, |draft, _, _| draft.add_flip(flip))
    }

    /// Adds a rotation parameter and returns its index in the draft.
    pub(crate) fn author_add_rotation(
        &mut self,
        i: usize,
        rotation: RotationDraft,
    ) -> Result<usize, String> {
        self.author_op(i, |draft, _, _| draft.add_rotation(rotation))
    }

    /// Adds a stretch, move, flip or rotate action driven by a parameter of the
    /// draft. Every object it moves must be a member of the block.
    pub(crate) fn author_add_action(
        &mut self,
        i: usize,
        action: ActionDraft,
    ) -> Result<usize, String> {
        let driver = action.kind.driver();
        self.author_add_driven_action(i, action, driver)
    }

    fn author_add_driven_action(
        &mut self,
        i: usize,
        mut action: ActionDraft,
        driver: ParameterKind,
    ) -> Result<usize, String> {
        self.author_op(i, |draft, doc, definition| {
            let members = members_of(doc, definition);
            let moved: Vec<Handle> = match &action.kind {
                ActionKind::Stretch { dependencies, .. } => dependencies.clone(),
                ActionKind::PolarStretch { dependencies, rotate, .. } => dependencies.iter().chain(rotate).copied().collect(),
                ActionKind::Move { members }
                | ActionKind::Scale { members, .. }
                | ActionKind::Array { members, .. }
                | ActionKind::Flip { members }
                | ActionKind::Rotate { members, .. } => members.clone(),
            };
            if let Some(handle) = moved
                .iter()
                .find(|h| !members.contains(h) && !draft.parameter_handles.contains_key(h))
            {
                return Err(format!("Member {:X} is not in this block.", handle.value()));
            }
            if !action.multiplier.is_finite()
                || ![action.display.x, action.display.y, action.display.z]
                    .iter()
                    .all(|v| v.is_finite())
            {
                return Err("The parameter points must be finite.".into());
            }
            match &action.kind {
                ActionKind::Scale { base, offset, .. } => {
                    if ![base.x, base.y, base.z, offset.x, offset.y, offset.z].iter().all(|v| v.is_finite()) {
                        return Err("The parameter points must be finite.".into());
                    }
                }
                ActionKind::Array { column_offset, row_offset, .. } => {
                    if !crate::modules::draw::modify::block_author::valid_array_offset(*column_offset)
                        || (driver == ParameterKind::XY && !crate::modules::draw::modify::block_author::valid_array_offset(*row_offset))
                        || !row_offset.is_finite()
                    {
                        return Err("The array offset must be a finite distance larger than zero.".into());
                    }
                }
                ActionKind::PolarStretch { angle_offset, .. } => {
                    if !angle_offset.is_finite() {
                        return Err("The parameter points must be finite.".into());
                    }
                    if moved.iter().any(|h| draft.parameter_handles.contains_key(h)) {
                        return Err("Polar Stretch parameter bindings are not supported in this version.".into());
                    }
                }
                _ => {}
            }
            for handle in &moved {
                if let Some(ObjectType::DynamicBlock(object)) = doc.objects.get(handle) {
                    if let Some(parameter) = data_parameter(&object.data) {
                        let node = parameter.element.eval.node_id;
                        if !action.parameter_ids.contains(&node) {
                            action.parameter_ids.push(node);
                        }
                    }
                }
            }
            if let ActionKind::Stretch { members, .. } = &mut action.kind {
                let mut codes = Vec::new();
                members.retain(|(handle, indexes)| {
                    if let Some(ObjectType::DynamicBlock(object)) = doc.objects.get(handle) {
                        if let Some(parameter) = data_parameter(&object.data) {
                            codes.push(BlockStretchCode {
                                code: parameter.element.eval.node_id,
                                indexes: indexes.clone(),
                            });
                            return false;
                        }
                    }
                    true
                });
                if !codes.is_empty() {
                    draft.action_codes.insert(draft.actions.len(), codes);
                }
            }
            if driver == action.kind.driver() {
                draft.add_action(action)
            } else {
                draft.add_driven_action(action, driver)
            }
        })
    }

    /// BSAVE: gives every member its identity tag, writes the dynamic objects, and
    /// makes the draft the saved state.
    pub(crate) fn author_save_block(&mut self, i: usize, index: usize) -> Result<(), String> {
        let definition = self.tabs[i].block_edits[index].br_handle;
        if has_other_dynamics(
            &self.tabs[i].scene.document,
            definition,
            &self.tabs[i].block_edits[index].dynamic.committed,
        ) {
            return Err(format!(
                "\"{}\" already has dynamic parameters that this version cannot edit.",
                self.tabs[i].block_edits[index].block_name
            ));
        }
        let tab = &mut self.tabs[i];
        let mut document = tab.scene.document.clone();
        ensure_member_tags(&mut document, definition)?;
        let session = &mut tab.block_edits[index];
        let written = commit(&mut document, definition, &session.dynamic)?;
        let saved = load_draft(&document, definition)?
            .ok_or_else(|| "The block definition is missing.".to_string())?;
        session.dynamic.xy = saved.xy;
        session.dynamic.polar = saved.polar;
        session.dynamic.alignments = saved.alignments;
        session.dynamic.base_points = saved.base_points;
        session.dynamic.parameter_handles = saved.parameter_handles;
        session.dynamic.parameter_grips = saved.parameter_grips;
        session.dynamic.action_offsets = saved.action_offsets;
        session.dynamic.action_connections = saved.action_connections;
        session.dynamic.action_codes = saved.action_codes;
        session.dynamic.action_frames = saved.action_frames;
        session.dynamic.actions = saved.actions;
        session.dynamic.committed = written;
        session.dynamic_saved = session.dynamic.clone();
        tab.scene.document = document;
        // The object-data cache lists the dynamic objects the Properties panel reads
        // (Dynamic Block, Custom rows). It is built once per load, so a commit must
        // rebuild it here; otherwise existing references stay non-dynamic until reopen.
        tab.scene.object_data_cache =
            crate::entities::object_data::build_cache(&tab.scene.document);
        self.refresh_block_overlay(i, None);
        Ok(())
    }
}

/// The document object that owns `object`, for the dynamic objects of a graph.
fn owner_of(object: &ObjectType) -> Option<Handle> {
    match object {
        ObjectType::DynamicBlock(value) => Some(value.owner),
        ObjectType::BlockVisibilityParameter(param) => Some(param.owner),
        _ => None,
    }
}

fn data_parameter(data: &DynamicBlockData) -> Option<&BlockParameter> {
    match data {
        DynamicBlockData::LinearParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::XYParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::PolarParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::AlignmentParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::BasePointParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::PointParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::FlipParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::RotationParameter(p) => Some(&p.parameter.parameter),
        DynamicBlockData::LookupParameter(p) => Some(&p.parameter.parameter),
        _ => None,
    }
}

/// Reads the draft of a definition back from the document, so BEDIT can edit a
/// block that TYREX saved or AutoCAD wrote. Only the kinds the owner authors load:
/// a visibility parameter, linear parameters with a none, list or increment value
/// set, and stretch and move actions, with the grips and location components that
/// come with them. `Ok(None)` when the definition has no evaluation graph. `Err`
/// names the first object this version cannot author; such a block stays editable
/// as geometry and is refused for authoring. The graph and its objects are marked
/// committed, so the next BSAVE replaces them.
pub(crate) fn load_draft(
    doc: &CadDocument,
    definition: Handle,
) -> Result<Option<DynamicDraft>, String> {
    let Some(graph) = doc
        .objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::DynamicBlock(value)
                if matches!(value.data, DynamicBlockData::EvaluationGraph(_))
                    && doc.owner_chain_reaches(value.owner, definition) =>
            {
                Some(*handle)
            }
            _ => None,
        })
    else {
        return Ok(None);
    };
    let members = members_of(doc, definition);
    let is_member = |handle: &Handle| members.contains(handle);

    let mut committed = vec![graph];
    let mut visibility: Option<&BlockVisibilityParameter> = None;
    let mut linear: Vec<(i32, &BlockLinearParameter)> = Vec::new();
    let mut flips: Vec<(i32, &BlockFlipParameter)> = Vec::new();
    let mut rotations: Vec<(i32, &BlockRotationParameter)> = Vec::new();
    let mut points: Vec<(i32, &BlockPointParameter)> = Vec::new();
    let mut xy: Vec<BlockXYParameter> = Vec::new();
    let mut polar: Vec<BlockPolarParameter> = Vec::new();
    let mut alignments: Vec<BlockAlignmentParameter> = Vec::new();
    let mut base_points: Vec<BlockBasePointParameter> = Vec::new();
    let mut chain_parameters = Vec::new();
    let mut parameter_handles = HashMap::new();
    let mut grips_by_node = HashMap::new();
    let mut lookups: Vec<(i32, &BlockLookupParameter)> = Vec::new();
    let mut lookup_actions: Vec<&BlockLookupAction> = Vec::new();
    let mut parameter_options = HashMap::new();
    let mut actions: Vec<&DynamicBlockData> = Vec::new();
    let mut children: Vec<(&Handle, &ObjectType)> = doc
        .objects
        .iter()
        .filter(|(_, object)| owner_of(object) == Some(graph))
        .collect();
    children.sort_by_key(|(handle, _)| **handle);
    for (handle, object) in children {
        committed.push(*handle);
        if let ObjectType::DynamicBlock(value) = object {
            let grip_node = match &value.data {
                DynamicBlockData::XYGrip(grip) | DynamicBlockData::PolarGrip(grip) => {
                    Some(grip.element.eval.node_id)
                }
                DynamicBlockData::AlignmentGrip(grip) => Some(grip.grip.element.eval.node_id),
                _ => None,
            };
            if let Some(node) = grip_node {
                grips_by_node.insert(node, value.data.clone());
            }
            if let Some(parameter) = data_parameter(&value.data) {
                parameter_handles.insert(*handle, parameter.element.name.clone());
                if parameter.chain_actions
                    && matches!(
                        &value.data,
                        DynamicBlockData::LinearParameter(_) | DynamicBlockData::RotationParameter(_)
                    )
                {
                    chain_parameters.push(parameter.element.name.clone());
                }
            }
        }
        match object {
            ObjectType::BlockVisibilityParameter(param) => {
                parameter_options.insert(
                    param.name.clone(),
                    ParameterOptions {
                        label: param.name.clone(),
                        show_properties: param.show_properties,
                    },
                );
                if visibility.replace(param).is_some() {
                    return Err(
                        "This block has two visibility parameters; AutoCAD allows one.".into(),
                    );
                }
            }
            ObjectType::DynamicBlock(value) => match &value.data {
                DynamicBlockData::EvaluationGraph(_)
                | DynamicBlockData::VisibilityGrip(_)
                | DynamicBlockData::GripLocationComponent(_)
                | DynamicBlockData::LinearGrip(_)
                | DynamicBlockData::FlipGrip(_)
                | DynamicBlockData::XYGrip(_)
                | DynamicBlockData::PolarGrip(_)
                | DynamicBlockData::AlignmentGrip(_)
                | DynamicBlockData::LookupGrip(_)
                | DynamicBlockData::RotationGrip(_) => {}
                DynamicBlockData::LinearParameter(param) => {
                    parameter_options.insert(
                        param.parameter.parameter.element.name.clone(),
                        ParameterOptions {
                            label: param.distance_name.clone(),
                            show_properties: param.parameter.parameter.show_properties,
                        },
                    );
                    linear.push((param.parameter.parameter.element.eval.node_id, param))
                }
                DynamicBlockData::FlipParameter(param) => {
                    parameter_options.insert(
                        param.parameter.parameter.element.name.clone(),
                        ParameterOptions {
                            label: param.flip_label.clone(),
                            show_properties: param.parameter.parameter.show_properties,
                        },
                    );
                    flips.push((param.parameter.parameter.element.eval.node_id, param))
                }
                DynamicBlockData::RotationParameter(param) => {
                    parameter_options.insert(
                        param.parameter.parameter.element.name.clone(),
                        ParameterOptions {
                            label: param.angle_name.clone(),
                            show_properties: param.parameter.parameter.show_properties,
                        },
                    );
                    rotations.push((param.parameter.parameter.element.eval.node_id, param))
                }
                DynamicBlockData::PointParameter(param) => {
                    parameter_options.insert(
                        param.parameter.parameter.element.name.clone(),
                        ParameterOptions {
                            label: param.position_name.clone(),
                            show_properties: param.parameter.parameter.show_properties,
                        },
                    );
                    points.push((param.parameter.parameter.element.eval.node_id, param));
                }
                DynamicBlockData::XYParameter(param) => xy.push(param.clone()),
                DynamicBlockData::PolarParameter(param) => polar.push(param.clone()),
                DynamicBlockData::AlignmentParameter(param) => alignments.push(param.clone()),
                DynamicBlockData::BasePointParameter(param) => base_points.push(param.clone()),
                DynamicBlockData::LookupParameter(param) => {
                    parameter_options.insert(
                        param.parameter.parameter.element.name.clone(),
                        ParameterOptions {
                            label: param.lookup_name.clone(),
                            show_properties: param.parameter.parameter.show_properties,
                        },
                    );
                    lookups.push((param.parameter.parameter.element.eval.node_id, param));
                }
                DynamicBlockData::LookupAction(action) => lookup_actions.push(action),
                DynamicBlockData::StretchAction(_)
                | DynamicBlockData::MoveAction(_)
                | DynamicBlockData::FlipAction(_)
                | DynamicBlockData::ScaleAction(_)
                | DynamicBlockData::ArrayAction(_)
                | DynamicBlockData::PolarStretchAction(_)
                | DynamicBlockData::RotateAction(_) => actions.push(&value.data),
                _ => {
                    return Err(format!(
                        "\"{}\" is not authored in this version.",
                        value.dxf_name
                    ))
                }
            },
            _ => return Err("An object of this block is not authored in this version.".into()),
        }
    }

    let visibility = match visibility {
        Some(param) => {
            if param
                .states
                .iter()
                .any(|s| s.visible_blocks.iter().any(|h| !is_member(h)))
            {
                return Err("A visibility state lists an object that is not in the block.".into());
            }
            let states: Vec<StateDraft> = param
                .states
                .iter()
                .map(|s| StateDraft {
                    name: s.name.clone(),
                    visible: s.visible_blocks.clone(),
                })
                .collect();
            // The state the saved members show: the first one that matches them.
            let shown = |handle: &Handle| {
                doc.get_entity(*handle)
                    .map(|e| !e.common().invisible)
                    .unwrap_or(true)
            };
            let current = (0..states.len())
                .find(|k| {
                    members
                        .iter()
                        .all(|m| states[*k].visible.contains(m) == shown(m))
                })
                .unwrap_or(0);
            Some(VisibilityDraft {
                name: param.name.clone(),
                description: param.description.clone(),
                grip: param.def_point,
                states,
                current,
            })
        }
        None => None,
    };

    linear.sort_by_key(|(eval, _)| *eval);
    let mut linear_drafts = Vec::with_capacity(linear.len());
    for (_, param) in &linear {
        let set = &param.value_set;
        let values = match set.flags {
            VALUE_SET_NONE => ValueSetSpec::None,
            VALUE_SET_LIST if !set.values.is_empty() => ValueSetSpec::List(set.values.clone()),
            VALUE_SET_INCREMENT => ValueSetSpec::Increment {
                minimum: set.minimum,
                maximum: set.maximum,
                increment: set.increment,
            },
            _ => {
                return Err(format!(
                    "\"{}\" has a value set this version does not author.",
                    param.distance_name
                ))
            }
        };
        linear_drafts.push(LinearDraft {
            name: param.parameter.parameter.element.name.clone(),
            description: param.distance_description.clone(),
            base: param.parameter.definition_base_point,
            end: param.parameter.definition_end_point,
            values,
        });
    }
    flips.sort_by_key(|(eval, _)| *eval);
    let mut flip_drafts = Vec::with_capacity(flips.len());
    for (_, param) in &flips {
        // The draft writes the flip's two-point part from its own fields; any
        // property connection of the stored parameter would be lost, so refuse it.
        if param
            .parameter
            .properties
            .iter()
            .any(|p| !p.connections.is_empty())
        {
            return Err(format!(
                "Flip parameter \"{}\" has property connections this version does not author.",
                param.flip_label
            ));
        }
        flip_drafts.push(FlipDraft {
            name: param.parameter.parameter.element.name.clone(),
            description: param.flip_label_description.clone(),
            base: param.parameter.definition_base_point,
            end: param.parameter.definition_end_point,
            label: param.definition_label_point,
            base_state: param.base_state_label.clone(),
            flipped_state: param.flipped_state_label.clone(),
        });
    }
    rotations.sort_by_key(|(eval, _)| *eval);
    let mut rotation_drafts = Vec::with_capacity(rotations.len());
    for (_, param) in &rotations {
        let set = &param.value_set;
        // "Any angle" is flags 3 over the whole circle; other angle sets are lists or increments.
        let values = match set.flags {
            VALUE_SET_ANY_ANGLE
                if set.minimum == 0.0
                    && (set.maximum - std::f64::consts::TAU).abs() < 1e-9
                    && set.increment == 0.0 =>
            {
                ValueSetSpec::None
            }
            VALUE_SET_LIST if !set.values.is_empty() => ValueSetSpec::List(set.values.clone()),
            VALUE_SET_INCREMENT => ValueSetSpec::Increment {
                minimum: set.minimum,
                maximum: set.maximum,
                increment: set.increment,
            },
            _ => {
                return Err(format!(
                    "Rotation parameter \"{}\" has a value set this version does not author.",
                    param.angle_name
                ))
            }
        };
        rotation_drafts.push(RotationDraft {
            name: param.parameter.parameter.element.name.clone(),
            description: param.angle_description.clone(),
            base: param.parameter.definition_base_point,
            angle_point: param.definition_base_angle_point,
            values,
        });
    }

    points.sort_by_key(|(eval, _)| *eval);
    xy.sort_by_key(|p| p.parameter.parameter.element.eval.node_id);
    polar.sort_by_key(|p| p.parameter.parameter.element.eval.node_id);
    alignments.sort_by_key(|p| p.parameter.parameter.element.eval.node_id);
    base_points.sort_by_key(|p| p.parameter.parameter.element.eval.node_id);
    let mut parameter_grips = HashMap::new();
    for parameter in xy
        .iter()
        .map(|p| &p.parameter)
        .chain(polar.iter().map(|p| &p.parameter))
        .chain(alignments.iter().map(|p| &p.parameter))
    {
        let mut grips = Vec::new();
        for side in [1, 0] {
            let node = parameter.property_states[side];
            if node != 0 {
                let grip = grips_by_node.get(&node).ok_or_else(|| {
                    format!(
                        "Parameter \"{}\" is missing its grip.",
                        parameter.parameter.element.name
                    )
                })?;
                grips.push(grip.clone());
            }
        }
        parameter_grips.insert(parameter.parameter.element.name.clone(), grips);
    }
    lookups.sort_by_key(|(eval, _)| *eval);
    let point_drafts = points
        .iter()
        .map(|(_, parameter)| PointDraft {
            name: parameter.parameter.parameter.element.name.clone(),
            description: parameter.position_description.clone(),
            location: parameter.parameter.definition_point,
            label_point: parameter.definition_label_point,
            grip: parameter.parameter.property_count != 0,
            chain_actions: parameter.parameter.parameter.chain_actions,
        })
        .collect();
    let lookup_drafts = lookups
        .iter()
        .map(|(_, parameter)| LookupDraft {
            name: parameter.parameter.parameter.element.name.clone(),
            description: parameter.lookup_description.clone(),
            location: parameter.parameter.definition_point,
            grips: parameter.parameter.property_count != 0,
        })
        .collect();
    let lookup_model = super::dynamic_eval::LookupModel::build(doc, definition)?;
    let mut lookup_action_drafts = Vec::new();
    for action in lookup_actions {
        if action
            .columns
            .iter()
            .filter(|column| column.lookup_property)
            .count()
            != 1
            || !action
                .columns
                .last()
                .is_some_and(|column| column.lookup_property)
        {
            return Err("\"BLOCKLOOKUPACTION\" is not authored in this version.".into());
        }
        let output = action
            .columns
            .iter()
            .find(|column| column.lookup_property)
            .ok_or_else(|| "The action needs a lookup parameter of this block.".to_string())?;
        let parameter = lookups
            .iter()
            .position(|(node, _)| *node == output.node_id)
            .ok_or_else(|| "The action needs a lookup parameter of this block.".to_string())?;
        let table = lookup_model
            .table(output.node_id)
            .ok_or_else(|| "A lookup table needs at least one row.".to_string())?;
        let inputs = action
            .columns
            .iter()
            .filter(|column| !column.lookup_property)
            .map(|column| {
                linear
                    .iter()
                    .find(|(node, _)| *node == column.node_id)
                    .map(|(_, parameter)| parameter.parameter.parameter.element.name.clone())
                    .or_else(|| visibility.as_ref().map(|parameter| parameter.name.clone()))
                    .ok_or_else(|| "The action needs a parameter of this block.".to_string())
            })
            .collect::<Result<Vec<_>, String>>()?;
        lookup_action_drafts.push(LookupActionDraft {
            name: action.action.element.name.clone(),
            parameter,
            display: action.action.display_location,
            inputs,
            rows: table.rows.clone(),
            reverse: output.writable,
        });
    }
    let parameter_of = |code: i32| {
        linear
            .iter()
            .position(|(eval, _)| *eval == code)
            .map(|index| (index, ParameterKind::Linear))
            .or_else(|| {
                points
                    .iter()
                    .position(|(eval, _)| *eval == code)
                    .map(|index| (index, ParameterKind::Point))
            })
            .or_else(|| {
                xy.iter()
                    .position(|p| p.parameter.parameter.element.eval.node_id == code)
                    .map(|index| (index, ParameterKind::XY))
            })
            .or_else(|| {
                polar
                    .iter()
                    .position(|p| p.parameter.parameter.element.eval.node_id == code)
                    .map(|index| (index, ParameterKind::Polar))
            })
    };
    let flip_of = |code: i32| flips.iter().position(|(eval, _)| *eval == code);
    let rotation_of = |code: i32| rotations.iter().position(|(eval, _)| *eval == code);

    let mut action_drafts = Vec::with_capacity(actions.len());
    let mut point_actions = Vec::new();
    let mut planar_actions = HashMap::new();
    let mut action_offsets = HashMap::new();
    let mut action_connections = HashMap::new();
    let mut action_codes = HashMap::new();
    let mut action_frames = HashMap::new();
    for data in actions {
        let action = match data {
            DynamicBlockData::StretchAction(stretch) => {
                let same_driver = stretch.connections[0].code == stretch.connections[1].code;
                let parameter = parameter_of(stretch.connections[0].code).filter(|_| same_driver);
                let (Some((parameter, driver)), [p0, p1, ..]) =
                    (parameter, stretch.points.as_slice())
                else {
                    return Err("A stretch action is not driven by one linear parameter.".into());
                };
                if stretch.points.len() > 2 {
                    let frame: Vec<_> = stretch.points.iter().map(|p| [p.x, p.y]).collect();
                    crate::modules::draw::modify::block_author::check_polygon_frame(&frame)?;
                    action_frames.insert(action_drafts.len(), stretch.points.clone());
                }
                if driver == ParameterKind::Point {
                    point_actions.push(action_drafts.len());
                }
                if matches!(driver, ParameterKind::XY | ParameterKind::Polar) {
                    planar_actions.insert(action_drafts.len(), driver);
                }
                action_offsets.insert(action_drafts.len(), stretch.offsets.clone());
                action_connections.insert(action_drafts.len(), stretch.connections.clone());
                // BSAVE renumbers the graph and remaps only parameter nodes, so a
                // code or carried id naming any other node would be written stale.
                if stretch
                    .codes
                    .iter()
                    .map(|code| code.code)
                    .chain(stretch.action.parameter_ids.iter().copied())
                    .any(|node| parameter_of(node).is_none())
                {
                    return Err(format!(
                        "\"{}\" refers to an element this version does not author.",
                        stretch.action.element.name
                    ));
                }
                if !stretch.codes.is_empty() {
                    action_codes.insert(action_drafts.len(), stretch.codes.clone());
                }
                if stretch.offsets.flags != 0 {
                    return Err(format!(
                        "\"{}\" has offsets this version does not author.",
                        stretch.action.element.name
                    ));
                }
                ActionDraft {
                    name: stretch.action.element.name.clone(),
                    parameter,
                    display: stretch.action.display_location,
                    kind: ActionKind::Stretch {
                        frame: (*p0, *p1),
                        members: stretch
                            .handles
                            .iter()
                            .filter(|h| {
                                is_member(&h.handle) || parameter_handles.contains_key(&h.handle)
                            })
                            .map(|h| (h.handle, h.indexes.clone()))
                            .collect(),
                        dependencies: stretch
                            .action
                            .dependencies
                            .iter()
                            .copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h))
                            .collect(),
                    },
                    multiplier: stretch.offsets.distance_multiplier,
                    parameter_ids: stretch.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::MoveAction(mov) => {
                let same_driver = mov.connections[0].code == mov.connections[1].code;
                let Some((parameter, driver)) =
                    parameter_of(mov.connections[0].code).filter(|_| same_driver)
                else {
                    return Err("A move action is not driven by one linear parameter.".into());
                };
                if driver == ParameterKind::Point {
                    point_actions.push(action_drafts.len());
                }
                if matches!(driver, ParameterKind::XY | ParameterKind::Polar) {
                    planar_actions.insert(action_drafts.len(), driver);
                }
                action_offsets.insert(action_drafts.len(), mov.offsets.clone());
                action_connections.insert(action_drafts.len(), mov.connections.clone());
                if mov
                    .action
                    .parameter_ids
                    .iter()
                    .any(|node| parameter_of(*node).is_none())
                {
                    return Err(format!(
                        "\"{}\" refers to an element this version does not author.",
                        mov.action.element.name
                    ));
                }
                if mov.offsets.flags != 0 {
                    return Err(format!(
                        "\"{}\" has offsets this version does not author.",
                        mov.action.element.name
                    ));
                }
                ActionDraft {
                    name: mov.action.element.name.clone(),
                    parameter,
                    display: mov.action.display_location,
                    kind: ActionKind::Move {
                        members: mov
                            .action
                            .dependencies
                            .iter()
                            .copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h))
                            .collect(),
                    },
                    multiplier: mov.offsets.distance_multiplier,
                    parameter_ids: mov.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::ScaleAction(scale) => {
                let source = scale.connections.first().map(|c| c.code)
                    .ok_or_else(|| "A scale action has no parameter.".to_string())?;
                let Some((parameter, driver)) = parameter_of(source).filter(|(_, driver)| *driver != ParameterKind::Point) else {
                    return Err("A scale action needs a Linear, Polar or XY parameter.".into());
                };
                if scale.flags != 0 || scale.connections.len() != 3
                    || scale.connections.iter().zip(["Scale", "XScale", "YScale"]).any(|(c, name)| c.code != source || c.name != name)
                    || scale.action.connections.len() != 2
                    || scale.action.connections.iter().zip(["UpdatedBaseX", "UpdatedBaseY"]).any(|(c, name)| c.code != source || c.name != name)
                    || scale.action.action.parameter_ids.iter().any(|node| parameter_of(*node).is_none())
                {
                    return Err("Scale action connections or flags are not supported in this version.".into());
                }
                if matches!(driver, ParameterKind::XY | ParameterKind::Polar) { planar_actions.insert(action_drafts.len(), driver); }
                ActionDraft {
                    name: scale.action.action.element.name.clone(),
                    parameter,
                    display: scale.action.action.display_location,
                    kind: ActionKind::Scale {
                        base: scale.action.base_point,
                        offset: scale.action.offset,
                        dependent: scale.action.dependent,
                        members: scale.action.action.dependencies.iter().copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h)).collect(),
                    },
                    multiplier: 1.0,
                    parameter_ids: scale.action.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::ArrayAction(array) => {
                let source = array.connections[0].code;
                let Some((parameter, driver)) = parameter_of(source).filter(|(_, driver)| *driver != ParameterKind::Point) else {
                    return Err("An array action needs a Linear, Polar or XY parameter.".into());
                };
                if array.connections.iter().zip(["Base", "End", "UpdatedBase", "UpdatedEnd"]).any(|(c, name)| c.code != source || c.name != name)
                    || array.action.parameter_ids.iter().any(|node| parameter_of(*node).is_none())
                {
                    return Err("Array action connections are not supported in this version.".into());
                }
                if matches!(driver, ParameterKind::XY | ParameterKind::Polar) { planar_actions.insert(action_drafts.len(), driver); }
                ActionDraft {
                    name: array.action.element.name.clone(),
                    parameter,
                    display: array.action.display_location,
                    kind: ActionKind::Array {
                        column_offset: array.column_offset,
                        row_offset: array.row_offset,
                        members: array.action.dependencies.iter().copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h)).collect(),
                    },
                    multiplier: 1.0,
                    parameter_ids: array.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::PolarStretchAction(stretch) => {
                let source = stretch.connections[0].code;
                let Some((parameter, ParameterKind::Polar)) = parameter_of(source) else {
                    return Err("Polar Stretch requires a Polar parameter.".into());
                };
                let base_tied = stretch.connections[0].name == "BaseXDelta";
                let names = if base_tied { ["BaseXDelta", "BaseYDelta"] } else { ["EndXDelta", "EndYDelta"] };
                if stretch.connections.iter().zip([names[0], names[1], "Base", "End", "UpdatedBase", "UpdatedEnd"]).any(|(c, name)| c.code != source || c.name != name)
                    || !stretch.codes.is_empty() || !stretch.extra.is_empty()
                    || stretch.action.parameter_ids.iter().any(|node| parameter_of(*node).is_none())
                {
                    return Err("Polar Stretch connections or parameter bindings are not supported in this version.".into());
                }
                if stretch.points.len() < 2 {
                    return Err("A stretch frame needs two corners or a CPolygon.".into());
                }
                if stretch.points.len() > 2 {
                    let frame: Vec<_> = stretch.points.iter().map(|p| [p.x, p.y]).collect();
                    crate::modules::draw::modify::block_author::check_polygon_frame(&frame)?;
                }
                planar_actions.insert(action_drafts.len(), ParameterKind::Polar);
                ActionDraft {
                    name: stretch.action.element.name.clone(),
                    parameter,
                    display: stretch.action.display_location,
                    kind: ActionKind::PolarStretch {
                        frame: stretch.points.clone(),
                        // Objects erased since the last save drop out, as Move and Stretch do.
                        members: stretch.bindings.iter()
                            .filter(|b| is_member(&b.handle) || parameter_handles.contains_key(&b.handle))
                            .map(|b| (b.handle, b.indexes.clone())).collect(),
                        dependencies: stretch.action.dependencies.iter().copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h)).collect(),
                        rotate: stretch.handles.iter().copied()
                            .filter(|h| is_member(h) || parameter_handles.contains_key(h)).collect(),
                        base_tied,
                        angle_offset: stretch.angle_offset,
                    },
                    multiplier: stretch.distance_multiplier,
                    parameter_ids: stretch.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::FlipAction(flip) => {
                let code = flip.connections[0].code;
                let same_driver = flip.connections.iter().all(|c| c.code == code);
                let Some(parameter) = flip_of(code).filter(|_| same_driver) else {
                    return Err("A flip action is not driven by one flip parameter.".into());
                };
                ActionDraft {
                    name: flip.action.element.name.clone(),
                    parameter,
                    display: flip.action.display_location,
                    kind: ActionKind::Flip {
                        members: flip
                            .action
                            .dependencies
                            .iter()
                            .copied()
                            .filter(is_member)
                            .collect(),
                    },
                    multiplier: 1.0,
                    parameter_ids: flip.action.parameter_ids.clone(),
                }
            }
            DynamicBlockData::RotateAction(rotate) => {
                let Some(source) = rotate.connections.first().map(|c| c.code) else {
                    return Err("A rotate action has no rotation parameter.".into());
                };
                let same_driver = rotate
                    .action
                    .connections
                    .iter()
                    .chain(rotate.connections.iter())
                    .all(|c| c.code == source);
                let Some(parameter) = rotation_of(source).filter(|_| same_driver) else {
                    return Err("A rotate action is not driven by one rotation parameter.".into());
                };
                if !rotate.action.dependent {
                    return Err(format!(
                        "\"{}\" has an independent base this version does not author.",
                        rotate.action.action.element.name
                    ));
                }
                ActionDraft {
                    name: rotate.action.action.element.name.clone(),
                    parameter,
                    display: rotate.action.action.display_location,
                    kind: ActionKind::Rotate {
                        // The point it turns about: the parameter base plus 1011.
                        base: rotations[parameter].1.parameter.definition_base_point
                            + rotate.action.offset,
                        members: rotate
                            .action
                            .action
                            .dependencies
                            .iter()
                            .copied()
                            .filter(is_member)
                            .collect(),
                    },
                    multiplier: 1.0,
                    parameter_ids: rotate.action.action.parameter_ids.clone(),
                }
            }
            _ => unreachable!("only supported actions are collected"),
        };
        action_drafts.push(action);
    }

    Ok(Some(DynamicDraft {
        visibility,
        linear: linear_drafts,
        flips: flip_drafts,
        rotations: rotation_drafts,
        points: point_drafts,
        xy,
        polar,
        alignments,
        base_points,
        chain_parameters,
        planar_actions,
        action_offsets,
        action_connections,
        action_codes,
        action_frames,
        parameter_handles,
        parameter_grips,
        lookups: lookup_drafts,
        lookup_actions: lookup_action_drafts,
        parameter_options,
        point_actions,
        actions: action_drafts,
        committed,
    }))
}

fn v3(p: [f64; 3]) -> Vector3 {
    Vector3::new(p[0], p[1], p[2])
}

fn v2(p: [f64; 2]) -> Vector2 {
    Vector2::new(p[0], p[1])
}

impl OpenCADStudio {
    /// The index of the open Block Editor session, when one is open.
    fn open_session_index(&self, i: usize) -> Result<usize, String> {
        self.tabs[i]
            .active_block_edit
            .filter(|index| *index < self.tabs[i].block_edits.len())
            .ok_or_else(|| "No block editor is open.".to_string())
    }

    /// The index of a parameter of `kind` in the open draft, by name.
    fn parameter_index(&self, i: usize, kind: ParameterKind, name: &str) -> Result<usize, String> {
        let index = self.open_session_index(i)?;
        let draft = &self.tabs[i].block_edits[index].dynamic;
        let (position, what) = match kind {
            ParameterKind::Linear => (
                draft
                    .linear
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name)),
                "linear",
            ),
            ParameterKind::Flip => (
                draft
                    .flips
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name)),
                "flip",
            ),
            ParameterKind::Rotation => (
                draft
                    .rotations
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name)),
                "rotation",
            ),
            ParameterKind::Point => (
                draft
                    .points
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name)),
                "point",
            ),
            ParameterKind::Lookup => (
                draft
                    .lookups
                    .iter()
                    .position(|p| p.name.eq_ignore_ascii_case(name)),
                "lookup",
            ),
            ParameterKind::XY => (
                draft.xy.iter().position(|p| {
                    p.parameter
                        .parameter
                        .element
                        .name
                        .eq_ignore_ascii_case(name)
                }),
                "XY",
            ),
            ParameterKind::Polar => (
                draft.polar.iter().position(|p| {
                    p.parameter
                        .parameter
                        .element
                        .name
                        .eq_ignore_ascii_case(name)
                }),
                "polar",
            ),
            ParameterKind::Alignment => (
                draft.alignments.iter().position(|p| {
                    p.parameter
                        .parameter
                        .element
                        .name
                        .eq_ignore_ascii_case(name)
                }),
                "alignment",
            ),
            ParameterKind::BasePoint => (
                draft.base_points.iter().position(|p| {
                    p.parameter
                        .parameter
                        .element
                        .name
                        .eq_ignore_ascii_case(name)
                }),
                "base point",
            ),
        };
        position.ok_or_else(|| format!("There is no {what} parameter \"{name}\"."))
    }

    fn movement_parameter(&self, i: usize, name: &str) -> Result<(usize, ParameterKind), String> {
        for kind in [
            ParameterKind::Point,
            ParameterKind::XY,
            ParameterKind::Polar,
            ParameterKind::Linear,
        ] {
            if let Ok(index) = self.parameter_index(i, kind, name) {
                return Ok((index, kind));
            }
        }
        for kind in [ParameterKind::Alignment, ParameterKind::BasePoint] {
            if self.parameter_index(i, kind, name).is_ok() {
                return Err(format!("\"{name}\" has no actions."));
            }
        }
        self.parameter_index(i, ParameterKind::Linear, name)
            .map(|index| (index, ParameterKind::Linear))
    }

    /// The stretch members of a frame: each line with its end points inside the
    /// frame, with the indexes of those points. Other objects are refused.
    fn stretch_members(
        &self,
        i: usize,
        members: &[u64],
        frame: &[[f64; 2]],
    ) -> Result<Vec<(Handle, Vec<i32>)>, String> {
        let doc = &self.tabs[i].scene.document;
        let rectangle = match frame { [a, b] => Some([*a, *b]), _ => None };
        let tolerance = kernel::geom2d::Tolerance::default();
        let boundary: Vec<_> = if rectangle.is_none() {
            frame.iter().zip(frame.iter().cycle().skip(1)).map(|(a, b)| {
                kernel::geom2d::Curve::Line(kernel::geom2d::Line { start: *a, end: *b })
            }).collect()
        } else { Vec::new() };
        let inside = |x, y| match rectangle {
            Some(frame) => in_frame(x, y, frame),
            None => kernel::geom2d::contains(&boundary, [x, y], tolerance),
        };
        let circle_inside = |x, y, radius| match rectangle {
            Some(frame) => circle_in_frame(x, y, radius, frame),
            None => inside(x, y) && boundary.iter().all(|edge| {
                kernel::geom2d::distance_to(edge, [x, y]) + tolerance.linear() >= radius
            }),
        };
        let mut moved = Vec::new();
        for id in members {
            let handle = Handle::new(*id);
            match doc.get_entity(handle) {
                Some(EntityType::Line(line)) => {
                    let indexes = if let Some(frame) = rectangle {
                        crate::modules::draw::modify::block_author::stretch_indexes(
                            [line.start.x, line.start.y], [line.end.x, line.end.y], frame,
                        )
                    } else {
                        [(line.start.x, line.start.y), (line.end.x, line.end.y)]
                            .iter().enumerate().filter(|(_, (x, y))| inside(*x, *y))
                            .map(|(index, _)| index as i32).collect::<Vec<_>>()
                    };
                    if !indexes.is_empty() {
                        moved.push((handle, indexes));
                    }
                }
                Some(EntityType::LwPolyline(poly)) => {
                    // Each vertex inside the frame moves; the vertex indexes are the points.
                    let indexes: Vec<i32> = poly
                        .vertices
                        .iter()
                        .enumerate()
                        .filter(|(_, v)| inside(v.location.x, v.location.y))
                        .map(|(k, _)| k as i32)
                        .collect();
                    if !indexes.is_empty() {
                        moved.push((handle, indexes));
                    }
                }
                // A circle or an arc moves as a whole when its bounding box (its circle)
                // lies inside the frame; one that only crosses the frame does not move.
                Some(EntityType::Circle(circle)) => {
                    if circle_inside(circle.center.x, circle.center.y, circle.radius) {
                        moved.push((handle, Vec::new()));
                    }
                }
                Some(EntityType::Arc(arc)) => {
                    if circle_inside(arc.center.x, arc.center.y, arc.radius) {
                        moved.push((handle, Vec::new()));
                    }
                }
                // Text and a block reference move as a whole when their insertion point
                // is inside the frame: TYREX's STRETCH rule for these kinds.
                Some(EntityType::Text(text)) => {
                    if inside(text.insertion_point.x, text.insertion_point.y) {
                        moved.push((handle, Vec::new()));
                    }
                }
                Some(EntityType::MText(text)) => {
                    if inside(text.insertion_point.x, text.insertion_point.y) {
                        moved.push((handle, Vec::new()));
                    }
                }
                Some(EntityType::Insert(reference)) => {
                    if inside(reference.insert_point.x, reference.insert_point.y) {
                        moved.push((handle, Vec::new()));
                    }
                }
                None => {
                    let Some(ObjectType::DynamicBlock(object)) = doc.objects.get(&handle) else {
                        return Err("Member is not in this block.".into());
                    };
                    let positions: Vec<Vector3> = match &object.data {
                        DynamicBlockData::PointParameter(p) => vec![p.parameter.definition_point],
                        DynamicBlockData::BasePointParameter(p) => vec![p.parameter.definition_point],
                        DynamicBlockData::LinearParameter(p) => vec![p.parameter.definition_base_point, p.parameter.definition_end_point],
                        DynamicBlockData::XYParameter(p) => vec![p.parameter.definition_base_point, p.parameter.definition_end_point],
                        DynamicBlockData::PolarParameter(p) => vec![p.parameter.definition_base_point, p.parameter.definition_end_point],
                        _ => return Err("The action needs a parameter of this block.".into()),
                    };
                    let indexes = positions.iter().enumerate().filter(|(_, p)| inside(p.x, p.y)).map(|(index, _)| index as i32).collect::<Vec<_>>();
                    if !indexes.is_empty() { moved.push((handle, indexes)); }
                }
                _ => {
                    return Err(
                        "BACTION: Stretch works on lines, polylines, circles, arcs, text and block references in this version."
                            .into(),
                    )
                }
            }
        }
        if moved.is_empty() {
            return Err(
                "BACTION: no point of the selected objects is in the stretch frame.".into(),
            );
        }
        Ok(moved)
    }

    /// Applies one finished authoring command to the open Block Editor through the
    /// owner. Returns the line the command line shows.
    pub(crate) fn apply_author_request(
        &mut self,
        i: usize,
        request: AuthorRequest,
    ) -> Result<String, String> {
        match request {
            AuthorRequest::Chain {
                request,
                chain_actions,
            } => {
                let mut inner = request.as_ref();
                if let AuthorRequest::Parameter { request, .. } = inner {
                    inner = request.as_ref();
                }
                let name = match inner {
                    AuthorRequest::Linear { name, .. }
                    | AuthorRequest::Point { name, .. }
                    | AuthorRequest::XY { name, .. }
                    | AuthorRequest::Polar { name, .. } => name.trim().to_string(),
                    _ => return Err("The action needs a parameter of this block.".into()),
                };
                let index = self.open_session_index(i)?;
                let message = self.apply_author_request(i, *request)?;
                let draft = &mut self.tabs[i].block_edits[index].dynamic;
                if let Some(point) = draft.points.iter_mut().find(|p| p.name == name) {
                    point.chain_actions = chain_actions;
                } else if let Some(xy) = draft
                    .xy
                    .iter_mut()
                    .find(|p| p.parameter.parameter.element.name == name)
                {
                    xy.parameter.parameter.chain_actions = chain_actions;
                } else if let Some(polar) = draft
                    .polar
                    .iter_mut()
                    .find(|p| p.parameter.parameter.element.name == name)
                {
                    polar.parameter.parameter.chain_actions = chain_actions;
                } else if chain_actions {
                    draft.chain_parameters.push(name);
                }
                Ok(message)
            }
            AuthorRequest::XY {
                name,
                description,
                base,
                end,
                labels,
                values,
                show_properties,
            } => {
                self.author_op(i, |draft, _, _| {
                    draft.ensure_unique_name(name.trim())?;
                    let mut parameter = checked_two_point(&name, base, end, false)?;
                    let [x_set, y_set] = values.map(value_spec);
                    x_set.validate()?;
                    y_set.validate()?;
                    parameter.parameter.show_properties = show_properties;
                    parameter.property_states = [0, 1, 0, 0];
                    parameter.properties = [
                        BlockParameterProperty::default(),
                        BlockParameterProperty::default(),
                        BlockParameterProperty {
                            connections: vec![connection(1, "UpdatedX")],
                        },
                        BlockParameterProperty {
                            connections: vec![connection(1, "UpdatedY")],
                        },
                    ];
                    draft.xy.push(BlockXYParameter {
                        parameter,
                        x_label: non_empty(&labels[0], "A parameter label")?,
                        y_label: non_empty(&labels[1], "A parameter label")?,
                        x_label_description: description.clone(),
                        y_label_description: description,
                        // Like the linear writer's distance field, start the unprompted
                        // annotation distances at the parameter's axis distances.
                        x_value: (end[0] - base[0]).abs(),
                        y_value: (end[1] - base[1]).abs(),
                        x_value_set: value_set(&x_set),
                        y_value_set: value_set(&y_set),
                    });
                    Ok(())
                })?;
                Ok(format!("BPARAMETER: XY parameter \"{name}\" added."))
            }
            AuthorRequest::Polar {
                name,
                description,
                base,
                end,
                label_point,
                labels,
                values,
                show_properties,
            } => {
                self.author_op(i, |draft, _, _| {
                    draft.ensure_unique_name(name.trim())?;
                    let mut parameter = checked_two_point(&name, base, end, true)?;
                    if !label_point.iter().all(|v| v.is_finite()) {
                        return Err("The parameter points must be finite.".into());
                    }
                    let offset = polar_label_offset(v3(base), v3(end), v3(label_point))?;
                    let [distance_set, angle_set] = values.map(value_spec);
                    distance_set.validate()?;
                    angle_set.validate()?;
                    // AutoCAD's Tag polar 946: one end grip driving UpdatedX/UpdatedY,
                    // no base grip, version 33/427.
                    parameter.parameter.show_properties = show_properties;
                    parameter.property_states = [0, 2, 0, 0];
                    parameter.properties = [
                        BlockParameterProperty::default(),
                        BlockParameterProperty::default(),
                        BlockParameterProperty {
                            connections: vec![connection(2, "UpdatedX")],
                        },
                        BlockParameterProperty {
                            connections: vec![connection(2, "UpdatedY")],
                        },
                    ];
                    draft.polar.push(BlockPolarParameter {
                        parameter,
                        distance_name: non_empty(&labels[0], "A parameter label")?,
                        angle_name: non_empty(&labels[1], "A parameter label")?,
                        distance_description: description.clone(),
                        angle_description: description,
                        offset,
                        distance_value_set: polar_value_set(&distance_set),
                        angle_value_set: polar_value_set(&angle_set),
                    });
                    Ok(())
                })?;
                Ok(format!("BPARAMETER: polar parameter \"{name}\" added."))
            }
            AuthorRequest::Alignment {
                name,
                base,
                end,
                perpendicular,
            } => {
                self.author_op(i, |draft, _, _| {
                    draft.ensure_unique_name(name.trim())?;
                    let mut parameter = checked_two_point(&name, base, end, true)?;
                    parameter.property_states = [1, 0, 0, 0];
                    draft.alignments.push(BlockAlignmentParameter {
                        parameter,
                        align_perpendicular: perpendicular,
                    });
                    Ok(())
                })?;
                Ok(format!("BPARAMETER: alignment parameter \"{name}\" added."))
            }
            AuthorRequest::BasePoint { name, location } => {
                self.author_op(i, |draft, _, _| {
                    let name = non_empty(&name, "A parameter name")?;
                    draft.ensure_unique_name(&name)?;
                    if !location.iter().all(|v| v.is_finite()) {
                        return Err("The parameter points must be finite.".into());
                    }
                    draft.base_points.push(BlockBasePointParameter {
                        parameter: BlockOnePointParameter {
                            parameter: BlockParameter {
                                element: element(0, &name),
                                show_properties: true,
                                chain_actions: false,
                            },
                            definition_point: v3(location),
                            ..Default::default()
                        },
                        point: v3(location),
                        base_point: v3(location),
                    });
                    Ok(())
                })?;
                Ok(format!(
                    "BPARAMETER: base point parameter \"{name}\" added."
                ))
            }
            AuthorRequest::Parameter {
                request,
                label,
                show_properties,
            } => {
                let (name, default_label) = match request.as_ref() {
                    AuthorRequest::Linear { name, .. }
                    | AuthorRequest::Flip { name, .. }
                    | AuthorRequest::Rotation { name, .. }
                    | AuthorRequest::Visibility { name, .. }
                    | AuthorRequest::Lookup { name, .. } => {
                        (name.trim().to_string(), name.trim().to_string())
                    }
                    AuthorRequest::Point { name, .. } => {
                        (name.trim().to_string(), "Position".to_string())
                    }
                    _ => return Err("The action needs a parameter of this block.".into()),
                };
                let message = self.apply_author_request(i, *request)?;
                let index = self.open_session_index(i)?;
                self.tabs[i].block_edits[index]
                    .dynamic
                    .parameter_options
                    .insert(
                        name,
                        ParameterOptions {
                            label: label.unwrap_or(default_label),
                            show_properties,
                        },
                    );
                Ok(message)
            }
            AuthorRequest::Point {
                name,
                description,
                location,
                label_point,
            } => {
                self.author_op(i, |draft, _, _| {
                    let name = non_empty(&name, "A parameter name")?;
                    draft.ensure_unique_name(&name)?;
                    if !location
                        .iter()
                        .chain(label_point.iter())
                        .all(|v| v.is_finite())
                    {
                        return Err("The parameter points must be finite.".into());
                    }
                    if !(label_point[0] - location[0])
                        .hypot(label_point[1] - location[1])
                        .hypot(label_point[2] - location[2])
                        .is_finite()
                    {
                        return Err("The parameter points must be finite.".into());
                    }
                    draft.points.push(PointDraft {
                        name,
                        description,
                        location: v3(location),
                        label_point: v3(label_point),
                        grip: true,
                        chain_actions: false,
                    });
                    Ok(())
                })?;
                Ok("BPARAMETER: point added.".into())
            }
            AuthorRequest::Lookup {
                name,
                description,
                location,
                grips,
            } => {
                self.author_op(i, |draft, _, _| {
                    let name = non_empty(&name, "A parameter name")?;
                    draft.ensure_unique_name(&name)?;
                    if !location.iter().all(|v| v.is_finite()) {
                        return Err("The parameter points must be finite.".into());
                    }
                    draft.lookups.push(LookupDraft {
                        name,
                        description,
                        location: v3(location),
                        grips,
                    });
                    Ok(())
                })?;
                Ok("BPARAMETER: lookup added.".into())
            }
            AuthorRequest::LookupAction {
                parameter,
                display,
                inputs,
                rows,
                reverse,
            } => {
                // Cells are checked and stored trimmed, as the command line gives them.
                let rows: Vec<Vec<String>> = rows
                    .iter()
                    .map(|row| row.iter().map(|cell| cell.trim().to_string()).collect())
                    .collect();
                let inputs: Vec<String> = inputs.iter().map(|name| name.trim().to_string()).collect();
                self.author_op(i, |draft, _, _| {
                    let parameter = draft
                        .lookups
                        .iter()
                        .position(|p| p.name.eq_ignore_ascii_case(&parameter))
                        .ok_or_else(|| format!("There is no lookup parameter \"{parameter}\"."))?;
                    if !display.iter().all(|v| v.is_finite()) {
                        return Err("The parameter points must be finite.".into());
                    }
                    if inputs.is_empty() {
                        return Err("A lookup table needs at least one input property.".into());
                    }
                    let available = draft.lookup_inputs();
                    let checked_inputs = inputs
                        .iter()
                        .map(|name| {
                            available
                                .iter()
                                .find(|input| input.name().eq_ignore_ascii_case(name))
                                .cloned()
                                .ok_or_else(|| format!("There is no parameter \"{name}\"."))
                        })
                        .collect::<Result<Vec<_>, String>>()?;
                    if let Some(name) = inputs.iter().enumerate().find_map(|(k, name)| {
                        inputs[..k]
                            .iter()
                            .any(|earlier| earlier.eq_ignore_ascii_case(name))
                            .then_some(name)
                    }) {
                        return Err(format!("\"{name}\" is listed twice as an input property."));
                    }
                    if draft.lookup_actions.iter().any(|a| a.parameter == parameter) {
                        return Err(
                            "This lookup parameter already has a lookup action.".into(),
                        );
                    }
                    if rows.is_empty() {
                        return Err("A lookup table needs at least one row.".into());
                    }
                    for (index, row) in rows.iter().enumerate() {
                        check_lookup_row(&checked_inputs, &rows[..index], row)?;
                    }
                    let name = (1..)
                        .map(|n| format!("Lookup{n}"))
                        .find(|name| {
                            !draft
                                .lookup_actions
                                .iter()
                                .any(|a| a.name.eq_ignore_ascii_case(name))
                        })
                        .unwrap_or_else(|| "Lookup".into());
                    draft.lookup_actions.push(LookupActionDraft {
                        name,
                        parameter,
                        display: v3(display),
                        inputs,
                        rows,
                        reverse,
                    });
                    Ok(())
                })?;
                Ok("BACTION: lookup added.".into())
            }
            AuthorRequest::Linear {
                name,
                description,
                base,
                end,
                values,
            } => {
                self.author_add_linear(
                    i,
                    &name,
                    &description,
                    v3(base),
                    v3(end),
                    value_spec(values),
                )?;
                Ok(format!("BPARAMETER: linear parameter \"{name}\" added."))
            }
            AuthorRequest::Flip {
                name,
                description,
                base,
                end,
                label,
                base_state,
                flipped_state,
            } => {
                self.author_add_flip(
                    i,
                    FlipDraft {
                        name: name.clone(),
                        description,
                        base: v3(base),
                        end: v3(end),
                        label: v3(label),
                        base_state,
                        flipped_state,
                    },
                )?;
                Ok(format!("BPARAMETER: flip parameter \"{name}\" added."))
            }
            AuthorRequest::Rotation {
                name,
                description,
                base,
                angle_point,
                values,
            } => {
                self.author_add_rotation(
                    i,
                    RotationDraft {
                        name: name.clone(),
                        description,
                        base: v3(base),
                        angle_point: v3(angle_point),
                        values: value_spec(values),
                    },
                )?;
                Ok(format!("BPARAMETER: rotation parameter \"{name}\" added."))
            }
            AuthorRequest::FlipAction {
                name,
                parameter,
                display,
                members,
            } => {
                let parameter = self.parameter_index(i, ParameterKind::Flip, &parameter)?;
                let members: Vec<Handle> = members.iter().map(|id| Handle::new(*id)).collect();
                let number = self.open_action_count(i) + 1;
                let label = format!("{name}{number}");
                let action_index = self.author_add_action(
                    i,
                    ActionDraft {
                        name: label.clone(),
                        parameter,
                        display: v3(display),
                        kind: ActionKind::Flip { members },
                        multiplier: 1.0,
                        parameter_ids: Vec::new(),
                    },
                )?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: flip \"{label}\" added."))
            }
            AuthorRequest::RotateAction {
                name,
                parameter,
                display,
                base,
                members,
            } => {
                let parameter = self.parameter_index(i, ParameterKind::Rotation, &parameter)?;
                let members: Vec<Handle> = members.iter().map(|id| Handle::new(*id)).collect();
                let number = self.open_action_count(i) + 1;
                let label = format!("{name}{number}");
                let action_index = self.author_add_action(
                    i,
                    ActionDraft {
                        name: label.clone(),
                        parameter,
                        display: v3(display),
                        kind: ActionKind::Rotate {
                            base: v3(base),
                            members,
                        },
                        multiplier: 1.0,
                        parameter_ids: Vec::new(),
                    },
                )?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: rotate \"{label}\" added."))
            }
            AuthorRequest::Visibility {
                name,
                description,
                grip,
            } => {
                self.author_add_visibility(i, &name, &description, v3(grip))?;
                // AutoCAD starts a new visibility parameter with its first state.
                self.author_add_state(i, "VisibilityState0")?;
                self.author_make_current(i, "VisibilityState0")?;
                Ok(format!(
                    "BPARAMETER: visibility parameter \"{name}\" added."
                ))
            }
            AuthorRequest::Scale { name, parameter, display, base, members } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                if driver == ParameterKind::Point {
                    return Err("Scale action on a Point parameter is not supported in this version.".into());
                }
                let label = format!("{name}{}", self.open_action_count(i) + 1);
                let action_index = self.author_add_driven_action(i, ActionDraft {
                    name: label.clone(), parameter, display: v3(display),
                    // AutoCAD keeps an independent base in group 1011 (the offset
                    // field; ScaleBalla 621) and leaves 1012 at zero.
                    kind: ActionKind::Scale {
                        base: Vector3::ZERO,
                        offset: base.map(v3).unwrap_or(Vector3::ZERO),
                        dependent: base.is_none(),
                        members: members.iter().map(|id| Handle::new(*id)).collect(),
                    },
                    multiplier: 1.0, parameter_ids: Vec::new(),
                }, driver)?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: scale \"{label}\" added."))
            }
            AuthorRequest::Array { name, parameter, display, column_offset, row_offset, members } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                if driver == ParameterKind::Point {
                    return Err("Array action on a Point parameter is not supported in this version.".into());
                }
                let label = format!("{name}{}", self.open_action_count(i) + 1);
                let action_index = self.author_add_driven_action(i, ActionDraft {
                    name: label.clone(), parameter, display: v3(display),
                    kind: ActionKind::Array {
                        column_offset, row_offset,
                        members: members.iter().map(|id| Handle::new(*id)).collect(),
                    },
                    multiplier: 1.0, parameter_ids: Vec::new(),
                }, driver)?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: array \"{label}\" added."))
            }
            AuthorRequest::PolygonStretch { name, parameter, display, frame, members } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                crate::modules::draw::modify::block_author::check_polygon_frame(&frame)?;
                let moved = self.stretch_members(i, &members, &frame)?;
                let session = self.open_session_index(i)?;
                let label = format!("{name}{}", self.open_action_count(i) + 1);
                let action_index = self.author_add_driven_action(i, ActionDraft {
                    name: label.clone(), parameter, display: v3(display),
                    kind: ActionKind::Stretch {
                        frame: (v2(frame[0]), v2(frame[1])),
                        members: moved,
                        dependencies: members.iter().map(|id| Handle::new(*id)).collect(),
                    },
                    multiplier: 1.0, parameter_ids: Vec::new(),
                }, driver)?;
                self.tabs[i].block_edits[session].dynamic.action_frames.insert(
                    action_index, frame.into_iter().map(v2).collect(),
                );
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: stretch \"{label}\" added."))
            }
            AuthorRequest::PolarStretch { name, parameter, display, base_tied, frame, members, rotate } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                if driver != ParameterKind::Polar {
                    return Err("Polar Stretch requires a Polar parameter.".into());
                }
                if !frame.iter().flatten().all(|v| v.is_finite()) {
                    return Err("The parameter points must be finite.".into());
                }
                if frame.len() != 2 {
                    crate::modules::draw::modify::block_author::check_polygon_frame(&frame)?;
                }
                let moved = self.stretch_members(i, &members, &frame)?;
                let label = format!("{name}{}", self.open_action_count(i) + 1);
                let action_index = self.author_add_driven_action(i, ActionDraft {
                    name: label.clone(), parameter, display: v3(display),
                    kind: ActionKind::PolarStretch {
                        frame: frame.into_iter().map(v2).collect(), members: moved,
                        dependencies: members.iter().map(|id| Handle::new(*id)).collect(),
                        rotate: rotate.iter().map(|id| Handle::new(*id)).collect(),
                        base_tied, angle_offset: 0.0,
                    },
                    multiplier: 1.0, parameter_ids: Vec::new(),
                }, driver)?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: polar stretch \"{label}\" added."))
            }
            AuthorRequest::Stretch {
                name,
                parameter,
                display,
                frame,
                members,
            } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                if !frame
                    .iter()
                    .flatten()
                    .chain(display.iter())
                    .all(|v| v.is_finite())
                {
                    return Err("The parameter points must be finite.".into());
                }
                let moved = self.stretch_members(i, &members, &frame)?;
                let dependencies = members.iter().map(|id| Handle::new(*id)).collect();
                let number = self.open_action_count(i) + 1;
                let label = format!("{name}{number}");
                let action_index = self.author_add_driven_action(
                    i,
                    ActionDraft {
                        name: label.clone(),
                        parameter,
                        display: v3(display),
                        kind: ActionKind::Stretch {
                            frame: (v2(frame[0]), v2(frame[1])),
                            members: moved,
                            dependencies,
                        },
                        multiplier: 1.0,
                        parameter_ids: Vec::new(),
                    },
                    driver,
                )?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: stretch \"{label}\" added."))
            }
            AuthorRequest::Move {
                name,
                parameter,
                display,
                members,
            } => {
                let (parameter, driver) = self.movement_parameter(i, &parameter)?;
                let number = self.open_action_count(i) + 1;
                let label = format!("{name}{number}");
                let members: Vec<Handle> = members.iter().map(|id| Handle::new(*id)).collect();
                let action_index = self.author_add_driven_action(
                    i,
                    ActionDraft {
                        name: label.clone(),
                        parameter,
                        display: v3(display),
                        kind: ActionKind::Move { members },
                        multiplier: 1.0,
                        parameter_ids: Vec::new(),
                    },
                    driver,
                )?;
                self.refresh_block_overlay(i, Some(action_index));
                Ok(format!("BACTION: move \"{label}\" added."))
            }
            AuthorRequest::NewState { name } => {
                self.author_add_state(i, &name)?;
                Ok(format!("-BVSTATE: state \"{name}\" added."))
            }
            AuthorRequest::SetState { name } => {
                self.author_make_current(i, &name)?;
                Ok(format!("-BVSTATE: current state \"{name}\"."))
            }
            AuthorRequest::DeleteState { name } => {
                self.author_delete_state(i, &name)?;
                Ok(format!("-BVSTATE: state \"{name}\" deleted."))
            }
            AuthorRequest::RenameState { old, new } => {
                self.author_rename_state(i, &old, &new)?;
                Ok(format!("-BVSTATE: state \"{old}\" renamed \"{new}\"."))
            }
            AuthorRequest::Visible {
                members,
                visible,
                all_states,
            } => {
                let handles: Vec<Handle> = members.iter().map(|id| Handle::new(*id)).collect();
                self.author_set_visibility(i, &handles, visible, all_states)?;
                let verb = if visible { "visible" } else { "hidden" };
                let scope = if all_states {
                    "all states"
                } else {
                    "current state"
                };
                Ok(format!("{} object(s) {verb} in {scope}.", handles.len()))
            }
            AuthorRequest::SaveAs { name } => self.save_block_as(i, &name),
        }
    }

    /// How many dynamic actions the open draft has (for naming a new one).
    fn open_action_count(&self, i: usize) -> usize {
        self.open_session_index(i)
            .map(|index| self.tabs[i].block_edits[index].dynamic.actions.len())
            .unwrap_or(0)
    }

    /// BSAVEAS: the open block is saved, then copied as a new block with the same
    /// members and draft. The Block Editor continues on the new block.
    fn save_block_as(&mut self, i: usize, name: &str) -> Result<String, String> {
        let index = self.open_session_index(i)?;
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err("BSAVEAS: give a block name.".into());
        }
        if self.tabs[i]
            .scene
            .document
            .block_records
            .get(&name)
            .is_some()
        {
            return Err(format!("BSAVEAS: block \"{name}\" already exists."));
        }
        // The open block keeps its saved state; the copy takes the draft as it is now.
        self.author_save_block(i, index)?;
        let source = self.tabs[i].block_edits[index].br_handle;
        let old_members: Vec<Handle> = self.tabs[i]
            .scene
            .document
            .block_records
            .iter()
            .find(|b| b.handle == source)
            .map(|b| b.entity_handles.clone())
            .unwrap_or_default();

        let doc = &mut self.tabs[i].scene.document;
        let new_handle = doc.allocate_handle();
        let block_handle = doc.allocate_handle();
        let end_handle = doc.allocate_handle();
        let mut record = BlockRecord::new(name.clone());
        record.handle = new_handle;
        record.block_entity_handle = block_handle;
        record.block_end_handle = end_handle;
        doc.block_records.add(record).map_err(|e| e.to_string())?;
        let mut block = Block::new(name.clone(), Vector3::new(0.0, 0.0, 0.0));
        block.common.handle = block_handle;
        block.common.owner_handle = new_handle;
        doc.add_entity(EntityType::Block(block))
            .map_err(|e| e.to_string())?;
        let mut block_end = BlockEnd::new();
        block_end.common.handle = end_handle;
        block_end.common.owner_handle = new_handle;
        doc.add_entity(EntityType::BlockEnd(block_end))
            .map_err(|e| e.to_string())?;
        let mut new_members = Vec::with_capacity(old_members.len());
        for handle in &old_members {
            let Some(mut copy) = doc.get_entity(*handle).cloned() else {
                continue;
            };
            copy.common_mut().handle = Handle::NULL;
            copy.common_mut().owner_handle = new_handle;
            new_members.push(doc.add_entity(copy).map_err(|e| e.to_string())?);
        }

        // The draft, with its member handles moved to the copy's members.
        let map: HashMap<Handle, Handle> = old_members
            .iter()
            .copied()
            .zip(new_members.iter().copied())
            .collect();
        let remap = |handle: &Handle| map.get(handle).copied().unwrap_or(*handle);
        let mut draft = self.tabs[i].block_edits[index].dynamic.clone();
        if let Some(vis) = draft.visibility.as_mut() {
            for state in &mut vis.states {
                for handle in &mut state.visible {
                    *handle = remap(handle);
                }
            }
        }
        for action in &mut draft.actions {
            match &mut action.kind {
                ActionKind::Stretch {
                    members,
                    dependencies,
                    ..
                } => {
                    for (handle, _) in members.iter_mut() {
                        *handle = remap(handle);
                    }
                    for handle in dependencies.iter_mut() {
                        *handle = remap(handle);
                    }
                }
                ActionKind::PolarStretch { members, dependencies, rotate, .. } => {
                    for (handle, _) in members.iter_mut() { *handle = remap(handle); }
                    for handle in dependencies.iter_mut().chain(rotate.iter_mut()) { *handle = remap(handle); }
                }
                ActionKind::Move { members }
                | ActionKind::Scale { members, .. }
                | ActionKind::Array { members, .. }
                | ActionKind::Flip { members }
                | ActionKind::Rotate { members, .. } => {
                    for handle in members.iter_mut() {
                        *handle = remap(handle);
                    }
                }
            }
        }
        draft.committed.clear();

        let (members, dependents, attributes) = self.capture_block_definition(i, &name, new_handle);
        let session = &mut self.tabs[i].block_edits[index];
        session.block_name = name.clone();
        session.br_handle = new_handle;
        session.snapshot = members;
        session.dependent_snapshot = dependents;
        session.reference_attributes = attributes;
        session.dynamic = draft;
        session.dynamic_saved = DynamicDraft::default();
        self.tabs[i].scene.block_edit_block = Some(new_handle);
        self.tabs[i].scene.bump_geometry_no_blocks();
        self.tabs[i].refresh_active_ucs();
        // The copy's draft is written as its own objects now.
        self.author_save_block(i, index)?;
        Ok(format!(
            "BSAVEAS: saved as \"{name}\"; editing continues on it."
        ))
    }
}

/// Colours of the Block Editor overlay: parameters and grips blue, actions orange,
/// and the highlighted action's objects yellow.
const OVERLAY_PARAMETER: [f32; 4] = [0.20, 0.55, 1.0, 1.0];
const OVERLAY_ACTION: [f32; 4] = [1.0, 0.55, 0.0, 1.0];
const OVERLAY_HIGHLIGHT: [f32; 4] = [1.0, 0.9, 0.0, 1.0];

/// The Block Editor overlay of a draft, in block coordinates (the editor draws
/// block-local geometry, so these are the world positions too). Each linear
/// parameter is a dimension-like line between its start and end with end ticks
/// and a square grip at its end; the visibility parameter is its grip (a cross);
/// each action is a small diamond at its location. `highlight` names an action
/// whose objects are drawn in the highlight colour. These wires are drawn from
/// the draft only; nothing is added to the document.
pub(crate) fn overlay_wires(
    doc: &CadDocument,
    draft: &DynamicDraft,
    highlight: Option<usize>,
) -> Vec<WireModel> {
    let mut wires = Vec::new();
    let mut push = |points: Vec<[f64; 3]>, color: [f32; 4]| {
        let name = format!("bedit-overlay-{}", wires.len());
        wires.push(WireModel::solid_f64(name, points, color, false));
    };
    // The scale of the markers: a fiftieth of the largest parameter, at least one unit.
    // Every two-point parameter is drawn as an axis: linear from base to end, flip
    // from the axis base to its end, rotation from its base to the default arm end.
    let axes: Vec<(Vector3, Vector3)> = draft
        .linear
        .iter()
        .map(|p| (p.base, p.end))
        .chain(draft.flips.iter().map(|p| (p.base, p.end)))
        .chain(draft.rotations.iter().map(|p| (p.base, p.angle_point)))
        .chain(draft.points.iter().map(|p| (p.location, p.label_point)))
        .chain(draft.xy.iter().map(|p| {
            (
                p.parameter.definition_base_point,
                p.parameter.definition_end_point,
            )
        }))
        .chain(draft.polar.iter().map(|p| {
            (
                p.parameter.definition_base_point,
                p.parameter.definition_end_point,
            )
        }))
        .chain(draft.alignments.iter().map(|p| {
            (
                p.parameter.definition_end_point,
                p.parameter.definition_base_point,
            )
        }))
        .collect();
    let largest = axes
        .iter()
        .map(|(base, end)| (end.x - base.x).hypot(end.y - base.y).hypot(end.z - base.z))
        .fold(0.0_f64, f64::max);
    let size = (largest * 0.02).max(1.0);
    for (base, end) in &axes {
        let (a, b) = ([base.x, base.y, base.z], [end.x, end.y, end.z]);
        push(vec![a, b], OVERLAY_PARAMETER);
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = dx.hypot(dy).max(f64::EPSILON);
        let (px, py) = (-dy / len * size, dx / len * size);
        for end in [a, b] {
            push(
                vec![
                    [end[0] - px, end[1] - py, end[2]],
                    [end[0] + px, end[1] + py, end[2]],
                ],
                OVERLAY_PARAMETER,
            );
        }
        let grip = b;
        push(
            vec![
                [grip[0] - size / 2.0, grip[1] - size / 2.0, grip[2]],
                [grip[0] + size / 2.0, grip[1] - size / 2.0, grip[2]],
                [grip[0] + size / 2.0, grip[1] + size / 2.0, grip[2]],
                [grip[0] - size / 2.0, grip[1] + size / 2.0, grip[2]],
                [grip[0] - size / 2.0, grip[1] - size / 2.0, grip[2]],
            ],
            OVERLAY_PARAMETER,
        );
    }
    for location in draft
        .visibility
        .iter()
        .map(|parameter| parameter.grip)
        .chain(draft.points.iter().map(|parameter| parameter.location))
        .chain(draft.lookups.iter().map(|parameter| parameter.location))
        .chain(
            draft
                .base_points
                .iter()
                .map(|parameter| parameter.parameter.definition_point),
        )
    {
        let g = [location.x, location.y, location.z];
        push(
            vec![[g[0] - size, g[1], g[2]], [g[0] + size, g[1], g[2]]],
            OVERLAY_PARAMETER,
        );
        push(
            vec![[g[0], g[1] - size, g[2]], [g[0], g[1] + size, g[2]]],
            OVERLAY_PARAMETER,
        );
    }
    for polar in &draft.polar {
        let base = polar.parameter.definition_base_point;
        let end = polar.parameter.definition_end_point;
        let dx = end.x - base.x;
        let dy = end.y - base.y;
        let length = dx.hypot(dy);
        if length <= 1e-9 || !length.is_finite() {
            continue;
        }
        let (nx, ny) = (-dy / length, dx / length);
        let a = [
            base.x + nx * polar.offset,
            base.y + ny * polar.offset,
            base.z,
        ];
        let b = [end.x + nx * polar.offset, end.y + ny * polar.offset, end.z];
        if !a.iter().chain(b.iter()).all(|v| v.is_finite()) {
            continue;
        }
        push(vec![a, b], OVERLAY_PARAMETER);
        let label = [a[0] + dx / 2.0, a[1] + dy / 2.0, a[2]];
        push(
            vec![
                [label[0] - nx * size, label[1] - ny * size, label[2]],
                [label[0] + nx * size, label[1] + ny * size, label[2]],
            ],
            OVERLAY_PARAMETER,
        );
    }
    for display in draft
        .actions
        .iter()
        .map(|action| action.display)
        .chain(draft.lookup_actions.iter().map(|action| action.display))
    {
        let p = [display.x, display.y, display.z];
        push(
            vec![
                [p[0], p[1] - size, p[2]],
                [p[0] + size, p[1], p[2]],
                [p[0], p[1] + size, p[2]],
                [p[0] - size, p[1], p[2]],
                [p[0], p[1] - size, p[2]],
            ],
            OVERLAY_ACTION,
        );
    }
    if let Some(index) = highlight {
        if let Some(action) = draft.actions.get(index) {
            let members: Vec<Handle> = match &action.kind {
                ActionKind::Stretch { members, .. } => members.iter().map(|(h, _)| *h).collect(),
                ActionKind::PolarStretch { dependencies, rotate, .. } => dependencies.iter().chain(rotate).copied().collect(),
                ActionKind::Move { members }
                | ActionKind::Scale { members, .. }
                | ActionKind::Array { members, .. }
                | ActionKind::Flip { members }
                | ActionKind::Rotate { members, .. } => members.clone(),
            };
            for handle in members {
                if let Some(EntityType::Line(line)) = doc.get_entity(handle) {
                    push(
                        vec![
                            [line.start.x, line.start.y, line.start.z],
                            [line.end.x, line.end.y, line.end.z],
                        ],
                        OVERLAY_HIGHLIGHT,
                    );
                }
            }
        }
    }
    wires
}

impl OpenCADStudio {
    /// Recomputes the overlay of the open Block Editor into the scene; clears it when
    /// no editor is open. Called after each authoring change.
    pub(crate) fn refresh_block_overlay(&mut self, i: usize, highlight: Option<usize>) {
        let wires = match self.tabs[i]
            .active_block_edit
            .filter(|x| *x < self.tabs[i].block_edits.len())
        {
            Some(index) => overlay_wires(
                &self.tabs[i].scene.document,
                &self.tabs[i].block_edits[index].dynamic,
                highlight,
            ),
            None => Vec::new(),
        };
        self.tabs[i].scene.block_editor_overlay = wires;
    }
}

/// Whether a point lies inside the stretch frame (its corners in any order).
fn in_frame(x: f64, y: f64, frame: [[f64; 2]; 2]) -> bool {
    let (x0, x1) = (frame[0][0].min(frame[1][0]), frame[0][0].max(frame[1][0]));
    let (y0, y1) = (frame[0][1].min(frame[1][1]), frame[0][1].max(frame[1][1]));
    x >= x0 && x <= x1 && y >= y0 && y <= y1
}

/// Whether the whole square around a circle of `radius` lies inside the frame.
fn circle_in_frame(x: f64, y: f64, radius: f64, frame: [[f64; 2]; 2]) -> bool {
    in_frame(x - radius, y - radius, frame) && in_frame(x + radius, y + radius, frame)
}

/// A BTESTBLOCK tab: a copy of the drawing that holds the block being edited, with
/// its unsaved draft committed, and one reference of that block at the origin. Its
/// grips and Custom rows work as on any reference. The tab names the drawing tab
/// and the block it came from; BCLOSE discards the copy and shows that drawing.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct BlockTest {
    /// Id of the drawing tab whose Block Editor the test was made from.
    pub origin_tab: u64,
    pub block_name: String,
}

impl OpenCADStudio {
    /// BTESTBLOCK: opens the copy as a new tab and shows it. The drawing, its open
    /// Block Editor and its draft are not changed. Returns the new tab's index.
    pub(crate) fn open_block_test(&mut self, i: usize) -> Result<usize, String> {
        if self.tabs[i].block_test.is_some() {
            return Err(
                "BTESTBLOCK: this tab is a test block already; BCLOSE returns to the Block Editor."
                    .into(),
            );
        }
        let (index, definition) = self.author_target(i)?;
        let block_name = self.tabs[i].block_edits[index].block_name.clone();
        let mut doc = self.tabs[i].scene.document.clone();
        ensure_member_tags(&mut doc, definition)?;
        commit(
            &mut doc,
            definition,
            &self.tabs[i].block_edits[index].dynamic,
        )?;
        doc.add_entity(EntityType::Insert(Insert::new(
            block_name.clone(),
            Vector3::new(0.0, 0.0, 0.0),
        )))
        .map_err(|e| e.to_string())?;

        let mut tab = crate::app::document::DocumentTab::new_drawing(self.tab_counter + 1);
        self.tab_counter += 1;
        tab.scene.object_data_cache = crate::entities::object_data::build_cache(&doc);
        tab.scene.document = doc;
        tab.scene.bump_geometry();
        tab.block_test = Some(BlockTest {
            origin_tab: self.tabs[i].id,
            block_name,
        });
        self.tabs.push(tab);
        self.active_tab = self.tabs.len() - 1;
        Ok(self.active_tab)
    }

    /// BCLOSE in a test block: removes the copy and shows the drawing it came from.
    /// Returns the line the command line shows.
    pub(crate) fn close_block_test(&mut self, i: usize) -> String {
        let Some(test) = self.tabs[i].block_test.clone() else {
            return String::new();
        };
        self.tabs.remove(i);
        if self.tabs.is_empty() {
            self.tab_counter += 1;
            self.tabs
                .push(crate::app::document::DocumentTab::new_drawing(
                    self.tab_counter,
                ));
        }
        self.active_tab = self
            .tabs
            .iter()
            .position(|tab| tab.id == test.origin_tab)
            .unwrap_or_else(|| i.min(self.tabs.len() - 1));
        format!(
            "BCLOSE: test block \"{}\" closed; back in the Block Editor.",
            test.block_name
        )
    }
}
