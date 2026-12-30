//! Dynamic-block parameter edits on a reference: the one owner that changes a
//! reference's parameter values. It evaluates the whole edit first and writes
//! only when it is valid, so a refused edit leaves the drawing, the selection
//! and the undo history as they were. A written edit is one undo step.
//!
//! The reference's parameter grips live here too. A distance or turn grip is
//! engaged like any grip edit (click, move, click): the press starts it, the
//! cursor moves the parameter live, and the next click places it; a typed
//! number is a distance (or angle) from the base point toward the cursor. A
//! flip grip toggles. A point grip takes an exact point; a lookup grip opens the
//! shared visibility/lookup dropdown.

use codec::types::{Transform, Vector2, Vector3};
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;
use kernel::geom2d::normalize_signed;

use super::dynamic_eval::{self, DynamicModel, LinearParam, ParamValues, PointKind, RotationParam};
use super::dynamic_reference::make_anonymous_copy;
use super::visibility::VIS_GRIP_ID;
use super::OpenCADStudio;
use crate::scene::model::object::{GripDef, GripShape};
use crate::scene::pick::grip::{GripEdit, GripEditMode};
use crate::ui::popup::context_menu::GripMenuCmd;

/// Property-row field names for the dynamic parameters, by index in the
/// definition's own parameter order. The Properties panel's fields are static
/// strings, so a definition may have at most this many of each kind.
pub(crate) const DISTANCE_FIELDS: [&str; 8] = [
    "dyn_distance_0",
    "dyn_distance_1",
    "dyn_distance_2",
    "dyn_distance_3",
    "dyn_distance_4",
    "dyn_distance_5",
    "dyn_distance_6",
    "dyn_distance_7",
];
pub(crate) const TURN_FIELDS: [&str; 8] = [
    "dyn_turn_0",
    "dyn_turn_1",
    "dyn_turn_2",
    "dyn_turn_3",
    "dyn_turn_4",
    "dyn_turn_5",
    "dyn_turn_6",
    "dyn_turn_7",
];
pub(crate) const FLIP_FIELDS: [&str; 8] = [
    "dyn_flip_0",
    "dyn_flip_1",
    "dyn_flip_2",
    "dyn_flip_3",
    "dyn_flip_4",
    "dyn_flip_5",
    "dyn_flip_6",
    "dyn_flip_7",
];
pub(crate) const POINT_X_FIELDS: [&str; 8] = [
    "dyn_point_x_0",
    "dyn_point_x_1",
    "dyn_point_x_2",
    "dyn_point_x_3",
    "dyn_point_x_4",
    "dyn_point_x_5",
    "dyn_point_x_6",
    "dyn_point_x_7",
];
pub(crate) const POINT_Y_FIELDS: [&str; 8] = [
    "dyn_point_y_0",
    "dyn_point_y_1",
    "dyn_point_y_2",
    "dyn_point_y_3",
    "dyn_point_y_4",
    "dyn_point_y_5",
    "dyn_point_y_6",
    "dyn_point_y_7",
];
pub(crate) const LOOKUP_FIELDS: [&str; 8] = [
    "dyn_lookup_0",
    "dyn_lookup_1",
    "dyn_lookup_2",
    "dyn_lookup_3",
    "dyn_lookup_4",
    "dyn_lookup_5",
    "dyn_lookup_6",
    "dyn_lookup_7",
];

/// Grip ids of the parameter grips. They sit far above the entity grip indexes
/// and the visibility sentinel: `DYN_GRIP_BASE + kind * 8 + index`.
pub(crate) const DYN_GRIP_BASE: usize = usize::MAX - 64;

/// The id of the value-set tick marks drawn along an engaged distance grip's
/// parameter. Ticks are never hit, so they share one id.
const TICK_GRIP_ID: usize = DYN_GRIP_BASE + 32;

/// The kinds of parameter grip.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum DynGripKind {
    /// A linear parameter's end: dragged to change its distance.
    Distance,
    /// A flip parameter's axis: a click toggles the flip.
    Flip,
    /// A rotation parameter's grip: dragged to turn.
    Turn,
    Point,
    // Band 4 contains TICK_GRIP_ID (4 * 8 = 32); lookup uses band 5.
    Lookup = 5,
}

fn grip_id(kind: DynGripKind, index: usize) -> usize {
    DYN_GRIP_BASE + (kind as usize) * 8 + index
}

fn decode_grip(id: usize) -> Option<(DynGripKind, usize)> {
    let offset = id.checked_sub(DYN_GRIP_BASE)?;
    let index = offset % 8;
    let kind = match offset / 8 {
        0 => DynGripKind::Distance,
        1 => DynGripKind::Flip,
        2 => DynGripKind::Turn,
        3 => DynGripKind::Point,
        5 => DynGripKind::Lookup,
        _ => return None,
    };
    Some((kind, index))
}

pub(super) fn lookup_grip_index(id: usize) -> Option<usize> {
    decode_grip(id)
        .filter(|(kind, _)| *kind == DynGripKind::Lookup)
        .map(|(_, index)| index)
}

/// Whether a grip id belongs to the visibility grip or to a parameter grip,
/// which the entity grip logic must leave alone.
pub(crate) fn is_reference_grip(id: usize) -> bool {
    id == VIS_GRIP_ID || id >= DYN_GRIP_BASE
}

/// A parameter grip edit in progress: the reference shows the parameter the
/// cursor (or a typed value) sets, and the undo step opened at the press is
/// finished at the placing click. `GripEdit::origin_world` is the base point
/// and `GripEdit::last_world` the cursor point.
#[derive(Clone, Debug)]
pub(crate) struct DynGripDrag {
    pub tab: usize,
    pub insert: Handle,
    pub kind: DynGripKind,
    pub index: usize,
    pub model: DynamicModel,
    /// The values the reference had when the edit began.
    pub start: ParamValues,
    pub current: ParamValues,
    /// Whether this edit created a private anonymous copy for the reference.
    pub copied: bool,
}

/// The evaluator's model of the definition of `insert`, when it is dynamic.
pub(crate) fn reference_model(
    doc: &CadDocument,
    insert: Handle,
) -> Result<Option<DynamicModel>, String> {
    let Some(definition) = doc.dynamic_definition_for_insert(insert) else {
        return Ok(None);
    };
    let model = DynamicModel::build(doc, definition)?;
    let dynamic = !model.linear.is_empty()
        || !model.flips.is_empty()
        || !model.rotations.is_empty()
        || !model.points.is_empty()
        || !model.lookup.parameters.is_empty()
        || !model.actions.is_empty()
        || doc.block_visibility_param_for_def(definition).is_some();
    Ok(dynamic.then_some(model))
}

/// The local (block) point under a world point, for a reference transform.
/// The transform is affine; its linear part is inverted from the transformed
/// basis vectors. `None` when the transform flattens the plane.
fn local_point(xf: &Transform, world: DVec3) -> Option<Vector2> {
    let origin = xf.apply(Vector3::new(0.0, 0.0, 0.0));
    let ex = xf.apply(Vector3::new(1.0, 0.0, 0.0));
    let ey = xf.apply(Vector3::new(0.0, 1.0, 0.0));
    let (a, b) = (ex.x - origin.x, ey.x - origin.x);
    let (c, d) = (ex.y - origin.y, ey.y - origin.y);
    let det = a * d - b * c;
    if !det.is_finite() || det.abs() < 1e-12 {
        return None;
    }
    let (dx, dy) = (world.x - origin.x, world.y - origin.y);
    let point = Vector2::new(
        (d * dx - b * dy) / det,
        (-c * dx + a * dy) / det,
    );
    (point.x.is_finite() && point.y.is_finite()).then_some(point)
}

/// The world point of a local point under a reference transform.
fn world_point(xf: &Transform, local: Vector2) -> DVec3 {
    let w = xf.apply(Vector3::new(local.x, local.y, 0.0));
    DVec3::new(w.x, w.y, w.z)
}

/// The position of a point along a distance parameter, in the block's units
/// from the parameter's base. `None` for a parameter with no length.
fn distance_along(param: &LinearParam, point: Vector2) -> Option<f64> {
    let length = param.default_distance();
    if !(length > 1e-12) {
        return None;
    }
    Some(
        ((point.x - param.base.x) * (param.end.x - param.base.x)
            + (point.y - param.base.y) * (param.end.y - param.base.y))
            / length,
    )
}

/// The point a distance parameter's value places its end at.
fn distance_point(param: &LinearParam, value: f64) -> Option<Vector2> {
    let length = param.default_distance();
    if !(length > 1e-12) {
        return None;
    }
    Some(Vector2::new(
        param.base.x + (param.end.x - param.base.x) / length * value,
        param.base.y + (param.end.y - param.base.y) / length * value,
    ))
}

/// The turn of a rotation parameter at a point: the angle of the point about
/// the parameter's base, from the definition's own angle.
fn turn_at(param: &RotationParam, point: Vector2) -> f64 {
    let arm = (point.y - param.base.y).atan2(point.x - param.base.x);
    let default = (param.end.y - param.base.y).atan2(param.end.x - param.base.x);
    normalize_signed(arm - default)
}

/// The point a rotation parameter's turn places its grip at.
fn turn_point(param: &RotationParam, turn: f64) -> Vector2 {
    let radius = (param.end.x - param.base.x).hypot(param.end.y - param.base.y);
    let default = (param.end.y - param.base.y).atan2(param.end.x - param.base.x);
    let angle = default + turn;
    Vector2::new(
        param.base.x + radius * angle.cos(),
        param.base.y + radius * angle.sin(),
    )
}

/// The values a parameter grip at a cursor point sets: a distance follows the
/// point's position along the parameter, snapped to its value set, and a turn
/// follows the point's angle about the base.
fn values_at_point(drag: &DynGripDrag, point: Vector2, snap: bool) -> Result<ParamValues, String> {
    let mut values = drag.current.clone();
    let missing = || "This dynamic block has no such grip.".to_string();
    match drag.kind {
        DynGripKind::Distance => {
            let param = drag.model.linear.get(drag.index).ok_or_else(missing)?;
            let along = distance_along(param, point)
                .ok_or_else(|| "The reference's transform is degenerate.".to_string())?;
            let along = if drag.model.drives_array(param.node) {
                along
            } else {
                along.max(1e-9)
            };
            values.distance.insert(param.node, param.set.snap(along));
        }
        DynGripKind::Turn => {
            let param = drag.model.rotations.get(drag.index).ok_or_else(missing)?;
            values.angle.insert(param.node, turn_at(param, point));
        }
        DynGripKind::Point => {
            let parameter = drag.model.points.get(drag.index).ok_or_else(missing)?;
            values
                .point
                .insert(parameter.node, parameter.checked_point(point, snap)?);
        }
        DynGripKind::Flip | DynGripKind::Lookup => return Err(missing()),
    }
    Ok(values)
}

fn is_direct_reference(doc: &CadDocument, insert: Handle, model: &DynamicModel) -> bool {
    matches!(
        doc.get_entity(insert),
        Some(EntityType::Insert(reference))
            if reference.block_name.eq_ignore_ascii_case(&model.name)
    )
}

/// Checks member identity before writing a copy or creating one from the definition.
fn check_reference_copy(
    doc: &CadDocument,
    insert: Handle,
    model: &DynamicModel,
) -> Result<(), String> {
    if let Some(EntityType::Insert(reference)) = doc.get_entity(insert) {
        if let Some(dictionary) = reference.common.xdictionary_handle {
            if doc.entities().any(|entity| {
                entity.common().handle != insert
                    && entity.common().xdictionary_handle == Some(dictionary)
            }) {
                return Err("The reference's extension dictionary cannot be read.".into());
            }
        }
    }
    match doc.get_entity(insert) {
        Some(EntityType::Insert(reference))
            if !reference.block_name.eq_ignore_ascii_case(&model.name) =>
        {
            dynamic_eval::check_copy_members(doc, model.definition, &reference.block_name)
        }
        Some(EntityType::Insert(_)) => {
            dynamic_eval::check_copy_members(doc, model.definition, &model.name)
        }
        _ => Err("The selected object is not a block reference.".to_string()),
    }
}

fn reference_for_values(
    doc: &CadDocument,
    insert: Handle,
    model: &DynamicModel,
    values: &ParamValues,
) -> Result<codec::entities::Insert, String> {
    let Some(EntityType::Insert(reference)) = doc.get_entity(insert) else {
        return Err("The selected object is not a block reference.".into());
    };
    let previous = ParamValues::read(doc, insert, model);
    let factors = Vector2::new(reference.x_scale(), reference.y_scale());
    let (old_shift, old_angle) = dynamic_eval::reference_adjustment(model, &previous, factors)?;
    let (new_shift, new_angle) = dynamic_eval::reference_adjustment(model, values, factors)?;
    let mut updated = reference.clone();
    let baseline_angle = reference.rotation - old_angle;
    let delta = new_shift - old_shift;
    let (sine, cosine) = baseline_angle.sin_cos();
    // INSERT stores its translation in OCS; the normal's transform is applied
    // by get_transform after this local rotation and scale.
    updated.insert_point.x += cosine * delta.x - sine * delta.y;
    updated.insert_point.y += sine * delta.x + cosine * delta.y;
    updated.rotation = if new_angle == old_angle {
        reference.rotation
    } else {
        kernel::geom2d::normalize_angle(baseline_angle + new_angle)
    };
    if ![
        updated.insert_point.x,
        updated.insert_point.y,
        updated.insert_point.z,
        updated.rotation,
    ]
    .iter()
    .all(|value| value.is_finite())
    {
        return Err("The parameter points must be finite.".into());
    }
    Ok(updated)
}

impl OpenCADStudio {
    /// Applies `values` to the dynamic reference `insert` as one undo step.
    /// Everything that can be refused is checked before anything is written.
    pub(crate) fn apply_dynamic_values(
        &mut self,
        i: usize,
        insert: Handle,
        values: ParamValues,
    ) -> Result<(), String> {
        if self.reject_locked_edit(i, insert) {
            return Err("The layer of this reference is locked.".to_string());
        }
        let doc = &self.tabs[i].scene.document;
        let model = reference_model(doc, insert)?
            .ok_or_else(|| "The selected block reference is not a dynamic block.".to_string())?;
        // Evaluate and check the copy before opening the undo step.
        dynamic_eval::evaluate(doc, &model, &values)?;
        reference_for_values(doc, insert, &model, &values)?;
        check_reference_copy(doc, insert, &model)?;

        self.push_undo_snapshot(i, "Dynamic Block");
        if let Err(message) = self.write_reference_state(i, insert, &model, &values) {
            // The write may have created the anonymous copy and rewritten geometry.
            self.rollback_pending_history(i);
            return Err(message);
        }
        self.tabs[i].scene.bump_geometry();
        self.tabs[i].dirty = true;
        self.refresh_selected_grips();
        Ok(())
    }

    /// Writes the evaluated geometry and the stored values of `values` into
    /// the reference, creating its anonymous copy when it has none. Does not
    /// touch the undo history: callers own the step.
    fn write_reference_state(
        &mut self,
        i: usize,
        insert: Handle,
        model: &DynamicModel,
        values: &ParamValues,
    ) -> Result<(), String> {
        let doc = &self.tabs[i].scene.document;
        let eval = dynamic_eval::evaluate(doc, model, values)?;
        let adjusted = reference_for_values(doc, insert, model, values)?;
        let block_name = match doc.get_entity(insert) {
            Some(EntityType::Insert(reference)) => reference.block_name.clone(),
            _ => return Err("The selected object is not a block reference.".to_string()),
        };
        let private_copy = block_name.eq_ignore_ascii_case(&model.name)
            || super::dynamic_reference::copy_is_shared(doc, insert, &block_name);
        let doc = &mut self.tabs[i].scene.document;
        let anon = if private_copy {
            make_anonymous_copy(doc, insert)?
        } else {
            block_name
        };
        dynamic_eval::write_geometry(doc, &anon, model.definition, &eval)?;
        if let Some(EntityType::Insert(reference)) = doc.get_entity_mut(insert) {
            reference.insert_point = adjusted.insert_point;
            reference.rotation = adjusted.rotation;
        }
        if let Some(parameter) = doc
            .block_visibility_param_for_def(model.definition)
            .cloned()
        {
            if let Some(state) = values.visibility.get(&parameter.eval_node_id) {
                let index = parameter
                    .states
                    .iter()
                    .position(|candidate| &candidate.name == state)
                    .ok_or_else(|| format!("There is no visibility state \"{state}\"."))?;
                let masks = super::dynamic_reference::visibility_masks(
                    doc,
                    model.definition,
                    &anon,
                    &parameter,
                )?;
                for (handle, visible) in masks.anon_handles.iter().zip(&masks.states[index]) {
                    if let Some(entity) = doc.get_entity_mut(*handle) {
                        entity.common_mut().invisible = !visible;
                    }
                }
            }
        }
        dynamic_eval::write_stored_values(doc, insert, model, values, &eval)
    }

    /// Sets one linear parameter's distance to a typed value, validated against
    /// the parameter's value rules.
    pub(crate) fn set_dynamic_distance(
        &mut self,
        i: usize,
        insert: Handle,
        index: usize,
        typed: f64,
    ) -> Result<(), String> {
        let (model, mut values) = self.reference_values(i, insert)?;
        let param = model
            .linear
            .get(index)
            .ok_or_else(|| "This dynamic block has no such distance.".to_string())?;
        if !typed.is_finite() || typed <= 0.0 && !model.drives_array(param.node) {
            return Err(format!("{} must be a positive distance.", param.name));
        }
        let value = param.set.check(&param.name, typed)?;
        values.distance.insert(param.node, value);
        self.apply_dynamic_values(i, insert, values)
    }

    /// Sets one flip parameter's state.
    pub(crate) fn set_dynamic_flip(
        &mut self,
        i: usize,
        insert: Handle,
        index: usize,
        flipped: bool,
    ) -> Result<(), String> {
        let (model, mut values) = self.reference_values(i, insert)?;
        let param = model
            .flips
            .get(index)
            .ok_or_else(|| "This dynamic block has no such flip.".to_string())?;
        values.flipped.insert(param.node, flipped);
        self.apply_dynamic_values(i, insert, values)
    }

    /// Turns one rotation parameter to a typed angle, in radians from the
    /// definition's own angle.
    pub(crate) fn set_dynamic_turn(
        &mut self,
        i: usize,
        insert: Handle,
        index: usize,
        radians: f64,
    ) -> Result<(), String> {
        let (model, mut values) = self.reference_values(i, insert)?;
        let param = model
            .rotations
            .get(index)
            .ok_or_else(|| "This dynamic block has no such angle.".to_string())?;
        if !radians.is_finite() {
            return Err(format!("{} must be a finite angle.", param.name));
        }
        // The same canonical turn the grip path and the readback store, so a
        // typed 270 degrees and a dragged one compare equal.
        values.angle.insert(param.node, normalize_signed(radians));
        self.apply_dynamic_values(i, insert, values)
    }

    /// The model and the values a reference shows now.
    fn reference_values(
        &self,
        i: usize,
        insert: Handle,
    ) -> Result<(DynamicModel, ParamValues), String> {
        let doc = &self.tabs[i].scene.document;
        let model = reference_model(doc, insert)?
            .ok_or_else(|| "The selected block reference is not a dynamic block.".to_string())?;
        let values = ParamValues::read(doc, insert, &model);
        Ok((model, values))
    }

    pub(crate) fn set_dynamic_lookup(
        &mut self,
        i: usize,
        insert: Handle,
        index: usize,
        name: &str,
    ) -> Result<(), String> {
        let (model, mut values) = self.reference_values(i, insert)?;
        let parameter = model
            .lookup
            .parameters
            .get(index)
            .ok_or_else(|| "The action needs a lookup parameter of this block.".to_string())?;
        let table = model
            .lookup
            .table(parameter.node)
            .ok_or_else(|| "A lookup table needs at least one row.".to_string())?;
        table.choose(name, &mut values)?;
        self.apply_dynamic_values(i, insert, values)
    }

    fn set_dynamic_point_component(
        &mut self,
        i: usize,
        insert: Handle,
        index: usize,
        y: bool,
        typed: f64,
    ) -> Result<(), String> {
        let (model, mut values) = self.reference_values(i, insert)?;
        let parameter = model
            .points
            .get(index)
            .ok_or_else(|| "The action needs a point parameter of this block.".to_string())?;
        if !typed.is_finite() {
            return Err(format!("{} must be a finite number.", parameter.name));
        }
        if let PointKind::Polar { distance_name, .. } = &parameter.kind {
            if !y && typed <= 0.0 {
                return Err(format!("{distance_name} must be a positive distance."));
            }
        }
        let point = values
            .point
            .get(&parameter.node)
            .copied()
            .unwrap_or(parameter.position);
        let (x_value, y_value) = parameter.components(point);
        let point = parameter.point_from_components(
            if y { x_value } else { typed },
            if y { typed } else { y_value },
        );
        parameter.checked_point(point, false)?;
        values.point.insert(parameter.node, point);
        self.apply_dynamic_values(i, insert, values)
    }

    /// A typed Properties entry for a distance or turn row. Returns false, doing
    /// nothing, when `field` is not one of those rows.
    pub(crate) fn on_dynamic_block_text_commit(&mut self, field: &'static str) -> bool {
        use crate::ui::properties::FieldKey;
        let distance = DISTANCE_FIELDS.iter().position(|f| *f == field);
        let turn = TURN_FIELDS.iter().position(|f| *f == field);
        let point_x = POINT_X_FIELDS.iter().position(|f| *f == field);
        let point_y = POINT_Y_FIELDS.iter().position(|f| *f == field);
        if distance.is_none() && turn.is_none() && point_x.is_none() && point_y.is_none() {
            return false;
        }
        let i = self.active_tab;
        self.tabs[i].properties.active_field = None;
        let Some(typed) = self.tabs[i]
            .properties
            .edit_buf
            .remove(&FieldKey::Geom(field))
        else {
            return true;
        };
        if let Some(handle) = self.tabs[i].selected_handle {
            let text = typed.trim().to_string();
            // A turn is read in the drawing's angle format, as the row shows it.
            let result = match (distance, turn) {
                (Some(index), _) => text
                    .parse::<f64>()
                    .map_err(|_| format!("\"{text}\" is not a number."))
                    .and_then(|value| self.set_dynamic_distance(i, handle, index, value)),
                (_, Some(index)) => match crate::entities::common::parse_angle(&text) {
                    Some(radians) => self.set_dynamic_turn(i, handle, index, radians),
                    None => Err(format!("\"{text}\" is not an angle.")),
                },
                _ => match point_x.or(point_y) {
                    Some(index) => {
                        let angle = point_y.is_some()
                            && reference_model(&self.tabs[i].scene.document, handle)
                                .ok()
                                .flatten()
                                .and_then(|model| model.points.get(index).cloned())
                                .is_some_and(|parameter| {
                                    matches!(parameter.kind, PointKind::Polar { .. })
                                });
                        let parsed = if angle {
                            crate::entities::common::parse_angle(&text)
                                .ok_or_else(|| format!("\"{text}\" is not an angle."))
                        } else {
                            text.parse::<f64>()
                                .map_err(|_| format!("\"{text}\" is not a number."))
                        };
                        parsed.and_then(|value| {
                            self.set_dynamic_point_component(
                                i,
                                handle,
                                index,
                                point_y.is_some(),
                                value,
                            )
                        })
                    }
                    None => Ok(()),
                },
            };
            if let Err(message) = result {
                self.command_line.push_error(&message);
            }
        }
        self.refresh_properties();
        true
    }

    /// A chosen flip state in the Properties panel. Returns false, doing
    /// nothing, when `field` is not a flip row.
    pub(crate) fn on_dynamic_block_choice(&mut self, field: &'static str, value: &str) -> bool {
        if let Some(index) = LOOKUP_FIELDS
            .iter()
            .position(|candidate| *candidate == field)
        {
            let i = self.active_tab;
            if let Some(handle) = self.tabs[i].selected_handle {
                if let Err(message) = self.set_dynamic_lookup(i, handle, index, value) {
                    self.command_line.push_error(&message);
                }
            }
            self.refresh_properties();
            return true;
        }
        // A listed distance is chosen from its value set; the owner checks it again.
        if let Some(index) = DISTANCE_FIELDS.iter().position(|f| *f == field) {
            let i = self.active_tab;
            if let Some(handle) = self.tabs[i].selected_handle {
                let result = value
                    .trim()
                    .parse::<f64>()
                    .map_err(|_| format!("\"{}\" is not a number.", value.trim()))
                    .and_then(|typed| self.set_dynamic_distance(i, handle, index, typed));
                if let Err(message) = result {
                    self.command_line.push_error(&message);
                }
            }
            self.refresh_properties();
            return true;
        }
        let Some(index) = FLIP_FIELDS.iter().position(|f| *f == field) else {
            return false;
        };
        let i = self.active_tab;
        if let Some(handle) = self.tabs[i].selected_handle {
            let flipped = match reference_model(&self.tabs[i].scene.document, handle) {
                Ok(Some(model)) => model
                    .flips
                    .get(index)
                    .map(|param| value == param.flipped_label),
                Ok(None) => None,
                Err(message) => {
                    self.command_line.push_error(&message);
                    None
                }
            };
            if let Some(flipped) = flipped {
                if let Err(message) = self.set_dynamic_flip(i, handle, index, flipped) {
                    self.command_line.push_error(&message);
                }
            }
        }
        self.refresh_properties();
        true
    }

    /// Adds the parameter grips of the lone selected dynamic reference to the
    /// selected grips: a distance grip at each linear parameter's end, a flip
    /// grip at each flip axis, a turn grip at each rotation grip. While a
    /// distance grip is engaged, its parameter's value set is marked with a
    /// tick at each listed value. `wo` is the world offset already subtracted
    /// from the other grips.
    pub(super) fn refresh_dynamic_grips(&mut self, wo: [f64; 3]) {
        let i = self.active_tab;
        let Some(handle) = self.tabs[i].selected_handle else {
            return;
        };
        let engaged_distance = self.tabs[i]
            .active_grip
            .as_ref()
            .filter(|grip| grip.mode == GripEditMode::DynamicDistance)
            .and_then(|grip| decode_grip(grip.grip_id))
            .filter(|(kind, _)| *kind == DynGripKind::Distance)
            .map(|(_, index)| index);
        let doc = &self.tabs[i].scene.document;
        let Ok(Some(model)) = reference_model(doc, handle) else {
            return;
        };
        let mut limits = Vec::new();
        if model.points.len() > POINT_X_FIELDS.len() {
            limits.push("too many points to edit here");
        }
        if model.lookup.parameters.len() > LOOKUP_FIELDS.len() {
            limits.push("too many lookups to edit here");
        }
        if !limits.is_empty() && self.dyn_limit_notice != Some(handle) {
            self.dyn_limit_notice = Some(handle);
            self.command_line.push_output(&limits.join("; "));
        }
        let doc = &self.tabs[i].scene.document;
        let values = ParamValues::read(doc, handle, &model);
        let Ok(eval) = dynamic_eval::evaluate(doc, &model, &values) else {
            return;
        };
        let Some(EntityType::Insert(reference)) = doc.get_entity(handle) else {
            return;
        };
        let xf = reference.get_transform();
        let world = |p: Vector2| {
            let w = xf.apply(Vector3::new(p.x, p.y, 0.0));
            DVec3::new(w.x - wo[0], w.y - wo[1], w.z - wo[2])
        };
        let direction = |a: Vector2, b: Vector2| {
            let wa = xf.apply(Vector3::new(a.x, a.y, 0.0));
            let wb = xf.apply(Vector3::new(b.x, b.y, 0.0));
            DVec3::new(wb.x - wa.x, wb.y - wa.y, 0.0)
        };
        let mut grips = Vec::new();
        for (index, param) in model.linear.iter().enumerate().take(DISTANCE_FIELDS.len()) {
            if let Some((base, end)) = eval.linear.get(&param.node).copied() {
                grips.push(GripDef {
                    id: grip_id(DynGripKind::Distance, index),
                    world: world(end),
                    is_midpoint: false,
                    shape: GripShape::Triangle,
                    dir: Some(direction(base, end)),
                    axis: None,
                });
                if engaged_distance == Some(index) {
                    for value in &param.set.values {
                        if let Some(point) = distance_point(param, *value) {
                            grips.push(GripDef {
                                id: TICK_GRIP_ID,
                                world: world(point),
                                is_midpoint: false,
                                shape: GripShape::Tick,
                                dir: Some(direction(param.base, param.end)),
                                axis: None,
                            });
                        }
                    }
                }
            }
        }
        for (index, param) in model.flips.iter().enumerate().take(FLIP_FIELDS.len()) {
            if let Some((base, end)) = eval.flip_axes.get(&param.node).copied() {
                grips.push(GripDef {
                    id: grip_id(DynGripKind::Flip, index),
                    world: world(base),
                    is_midpoint: false,
                    shape: GripShape::Triangle,
                    dir: Some(direction(base, end)),
                    axis: None,
                });
            }
        }
        for (index, param) in model.rotations.iter().enumerate().take(TURN_FIELDS.len()) {
            if let Some((_, grip)) = eval.rotation.get(&param.node).copied() {
                grips.push(GripDef {
                    id: grip_id(DynGripKind::Turn, index),
                    world: world(grip),
                    is_midpoint: false,
                    shape: GripShape::Circle,
                    dir: None,
                    axis: None,
                });
            }
        }
        for (index, parameter) in model.points.iter().enumerate().take(POINT_X_FIELDS.len()) {
            if !parameter.grip {
                continue;
            }
            if let Some(position) = eval.point.get(&parameter.node) {
                grips.push(GripDef {
                    id: grip_id(DynGripKind::Point, index),
                    world: world(*position),
                    is_midpoint: false,
                    shape: GripShape::Square,
                    dir: None,
                    axis: None,
                });
            }
        }
        for (index, parameter) in model
            .lookup
            .parameters
            .iter()
            .enumerate()
            .take(LOOKUP_FIELDS.len())
        {
            if !parameter.grip || model.lookup.table(parameter.node).is_none() {
                continue;
            }
            grips.push(GripDef {
                id: grip_id(DynGripKind::Lookup, index),
                world: world(
                    eval.markers
                        .get(&parameter.handle)
                        .copied()
                        .unwrap_or(parameter.position),
                ),
                is_midpoint: false,
                shape: GripShape::Triangle,
                dir: None,
                axis: None,
            });
        }
        let mut parameter_front = 0;
        for grip in grips {
            // A point or lookup at the insertion point must remain pickable.
            if matches!(
                decode_grip(grip.id),
                Some((DynGripKind::Point | DynGripKind::Lookup, _))
            ) {
                self.tabs[i].selected_grips.insert(parameter_front, grip);
                self.tabs[i]
                    .selected_grip_handles
                    .insert(parameter_front, handle);
                parameter_front += 1;
            } else {
                self.tabs[i].selected_grips.push(grip);
                self.tabs[i].selected_grip_handles.push(handle);
            }
        }
    }

    /// A press on a parameter grip. A flip grip toggles its flip at once. A
    /// distance or turn grip engages a grip edit at `world`, the grip's point:
    /// the cursor moves it live and the next click places it. While an edit is
    /// engaged, a press here does nothing: its release places the grip. Returns
    /// false when `id` is not a parameter grip.
    pub(super) fn press_reference_grip(
        &mut self,
        i: usize,
        handle: Handle,
        id: usize,
        world: DVec3,
    ) -> bool {
        let Some((kind, index)) = decode_grip(id) else {
            return false;
        };
        if self.dyn_grip_drag.is_some() {
            return true;
        }
        let result = match kind {
            DynGripKind::Flip => match self.reference_values(i, handle) {
                Ok((model, values)) => match model.flips.get(index) {
                    Some(param) => {
                        let current = values.flipped.get(&param.node).copied().unwrap_or(false);
                        self.set_dynamic_flip(i, handle, index, !current)
                    }
                    None => Err("This dynamic block has no such flip.".to_string()),
                },
                Err(message) => Err(message),
            },
            DynGripKind::Distance | DynGripKind::Turn | DynGripKind::Point => {
                self.engage_reference_grip(i, handle, kind, index, world)
            }
            DynGripKind::Lookup => return false,
        };
        if let Err(message) = result {
            self.command_line.push_error(&message);
        }
        self.refresh_selected_grips();
        true
    }

    /// Engages a distance or turn grip edit. The edit's undo step opens here
    /// and is kept only if the reference changes; a click without a move
    /// changes nothing.
    fn engage_reference_grip(
        &mut self,
        i: usize,
        handle: Handle,
        kind: DynGripKind,
        index: usize,
        world: DVec3,
    ) -> Result<(), String> {
        if self.reject_locked_edit(i, handle) {
            return Err("The layer of this reference is locked.".to_string());
        }
        let (model, values) = self.reference_values(i, handle)?;
        let mode = match kind {
            DynGripKind::Distance if index < model.linear.len() => GripEditMode::DynamicDistance,
            DynGripKind::Turn if index < model.rotations.len() => GripEditMode::DynamicTurn,
            DynGripKind::Point if index < model.points.len() => GripEditMode::DynamicPoint,
            _ => return Err("This dynamic block has no such grip.".to_string()),
        };
        check_reference_copy(&self.tabs[i].scene.document, handle, &model)?;
        self.push_undo_snapshot(i, "Dynamic Block");
        let mut edit = GripEdit::single(handle, grip_id(kind, index), false, world);
        edit.mode = mode;
        self.tabs[i].active_grip = Some(edit);
        self.tabs[i].grip_base_pending = false;
        self.dyn_grip_drag = Some(DynGripDrag {
            tab: i,
            insert: handle,
            kind,
            index,
            model,
            start: values.clone(),
            current: values,
            copied: false,
        });
        self.tabs[i]
            .scene
            .selection
            .borrow_mut()
            .clear_left_selection_gesture();
        self.sync_dyn_fields();
        Ok(())
    }

    /// One cursor move of an engaged parameter grip. `exact` is the point a
    /// typed or scripted move names; otherwise the cursor's model point under
    /// the pointer `p`.
    pub(super) fn drag_reference_grip(&mut self, i: usize, p: iced::Point, exact: Option<DVec3>) {
        if self.dyn_grip_drag.is_none() {
            return;
        }
        if let Some(world) = exact {
            if let Err(message) = self.check_dynamic_grip_point(i, world) {
                self.command_line.push_error(&message);
                return;
            }
            self.move_dynamic_grip_point(i, world, false);
            return;
        }
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        if vw <= 1.0 || vh <= 1.0 {
            return;
        }
        let edit_frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        let tile = match &edit_frame {
            Some((_, full)) => *full,
            None => self.tabs[i].scene.active_model_tile_bounds(vw, vh),
        };
        let edit_cam = edit_frame.map(|(cam, _)| cam);
        let local = iced::Point::new(p.x - tile.x, p.y - tile.y);
        let bounds = iced::Rectangle {
            x: 0.0,
            y: 0.0,
            width: tile.width,
            height: tile.height,
        };
        let mut world = self.cursor_model_point(i, &edit_cam, local, bounds);
        // A point grip snaps like any grip drag, through the shared snapper; the
        // reference's own geometry follows the drag, so it is left out.
        if let Some(insert) = self
            .dyn_grip_drag
            .as_ref()
            .filter(|drag| drag.kind == DynGripKind::Point)
            .map(|drag| drag.insert)
        {
            let from = self.tabs[i]
                .active_grip
                .as_ref()
                .map(|grip| grip.origin_world);
            world =
                self.free_drag_snap(i, &edit_cam, local, world, bounds, tile, from, Some(insert));
        }
        self.drag_dynamic_grip_to(i, world);
    }

    /// Moves an engaged parameter grip's cursor point to a model-space point:
    /// the parameter follows the point, and the reference is written for it.
    /// The point is kept as the edit's cursor point, so the placing click and
    /// a typed point see exactly where the cursor was.
    pub(crate) fn drag_dynamic_grip_to(&mut self, i: usize, world: DVec3) {
        self.move_dynamic_grip_point(i, world, true);
    }

    fn move_dynamic_grip_point(&mut self, i: usize, world: DVec3, snap: bool) {
        if !world.is_finite() {
            self.command_line
                .push_error("The parameter points must be finite.");
            return;
        }
        let Some(drag) = self.dyn_grip_drag.clone() else {
            return;
        };
        if drag.tab != i {
            return;
        }
        let result = self
            .dynamic_values_at_world(i, &drag, world, snap)
            .and_then(|values| self.write_dynamic_values(i, values));
        match result {
            Ok(()) => {
                if let Some(active) = self.tabs[i].active_grip.as_mut() {
                    active.last_world = world;
                }
            }
            Err(message) => self.command_line.push_error(&message),
        }
    }

    fn dynamic_values_at_world(
        &self,
        i: usize,
        drag: &DynGripDrag,
        world: DVec3,
        snap: bool,
    ) -> Result<ParamValues, String> {
        let xf = self
            .reference_transform(i, drag.insert)
            .ok_or_else(|| "The reference's transform is degenerate.".to_string())?;
        let point = local_point(&xf, world)
            .ok_or_else(|| "The reference's transform is degenerate.".to_string())?;
        let mut values = values_at_point(drag, point, snap)?;
        if let Some(parameter) = drag
            .model
            .points
            .get(drag.index)
            .filter(|_| drag.kind == DynGripKind::Point)
        {
            if let PointKind::Alignment { end, perpendicular } = &parameter.kind {
                let original = *end - parameter.position;
                let start = drag.start.angle.get(&parameter.node).copied().unwrap_or(0.0);
                let angle =
                    self.alignment_angle_at(i, drag.insert, world, &xf, original, *perpendicular)?;
                values.angle.insert(parameter.node, angle.unwrap_or(start));
            }
        }
        Ok(values)
    }

    fn alignment_angle_at(
        &self,
        i: usize,
        insert: Handle,
        world: DVec3,
        reference: &Transform,
        original: Vector2,
        perpendicular: bool,
    ) -> Result<Option<f64>, String> {
        let (vw, vh) = self.tabs[i].scene.selection.borrow().view.vp_size;
        if vw <= 1.0 || vh <= 1.0 {
            return Ok(None);
        }
        let frame = self.tabs[i].scene.viewport_edit_frame((vw, vh));
        let tile = frame
            .as_ref()
            .map(|(_, bounds)| *bounds)
            .unwrap_or_else(|| self.tabs[i].scene.active_model_tile_bounds(vw, vh));
        let bounds = iced::Rectangle::with_size(iced::Size::new(tile.width, tile.height));
        let edit_camera = frame.map(|(camera, _)| camera);
        let projected = match &edit_camera {
            Some(camera) => camera.project(world, bounds),
            None => self.tabs[i].scene.camera.borrow().project(world, bounds),
        };
        let Some(projected) = projected else {
            return Ok(None);
        };
        let cursor = iced::Point::new(projected.x, projected.y);
        let (view, eye, wires) = self.pick_view(i, &edit_camera, bounds);
        let aperture = crate::ui::overlay::pick_box_aperture_px(self.pick_box);
        let candidates = self.tabs[i].scene.interaction_pick_candidates_near(
            wires,
            world,
            view,
            eye,
            bounds,
            aperture * 2.0,
        );
        let mut nearest: Option<(f64, f64)> = None;
        for wire in candidates.iter() {
            let Some(handle) = crate::scene::Scene::handle_from_wire_name(wire.source_name())
            else {
                continue;
            };
            if handle == insert {
                continue;
            }
            let Some((point, tangent)) = crate::snap::exact_curve_tangent_at(&wire, world) else {
                continue;
            };
            let projected = match &edit_camera {
                Some(camera) => camera.project(point, bounds),
                None => self.tabs[i].scene.camera.borrow().project(point, bounds),
            };
            let Some(projected) = projected else { continue };
            let distance =
                (projected.x as f64 - cursor.x as f64).hypot(projected.y as f64 - cursor.y as f64);
            if !distance.is_finite() || distance > aperture as f64 {
                continue;
            }
            if nearest.is_some_and(|(best, _)| distance >= best) {
                continue;
            }
            let original_world =
                reference.apply_rotation(Vector3::new(original.x, original.y, 0.0));
            let Some(EntityType::Insert(reference_entity)) =
                self.tabs[i].scene.document.get_entity(insert)
            else {
                continue;
            };
            let unit = |vector: [f64; 3]| -> Result<kernel::space::Vec3, String> {
                let vector = kernel::space::Vec3::from(vector);
                if !vector.length().is_finite() {
                    return Err("The parameter points must be finite.".into());
                }
                vector
                    .normalize()
                    .ok_or_else(|| "The reference's transform is degenerate.".to_string())
            };
            let direction = unit([original_world.x, original_world.y, original_world.z])?;
            let tangent = unit(tangent.to_array())?;
            let normal = unit([
                reference_entity.normal.x,
                reference_entity.normal.y,
                reference_entity.normal.z,
            ])?;
            if !kernel::geom2d::Tolerance::default().are_equal(normal.dot(tangent), 0.0) {
                return Err(format!("\"{}\" has a Alignment that dynamic-block evaluation does not support yet; the reference is unchanged.", reference_entity.block_name));
            }
            let angle = normalize_signed(
                normal
                    .dot(direction.cross(tangent))
                    .atan2(direction.dot(tangent))
                    + if perpendicular {
                        std::f64::consts::FRAC_PI_2
                    } else {
                        0.0
                    },
            );
            nearest = Some((distance, angle));
        }
        Ok(nearest.map(|(_, angle)| angle))
    }

    /// A typed number for an engaged parameter grip. A distance is measured
    /// from the base point toward the cursor and snapped to the parameter's
    /// value set; an angle is in degrees, measured from the base point's angle
    /// toward the cursor's. Changes nothing and returns an error when no edit
    /// is engaged or the value is refused.
    pub(crate) fn typed_dynamic_grip_value(&mut self, i: usize, typed: f64) -> Result<(), String> {
        let Some(drag) = self.dyn_grip_drag.clone().filter(|drag| drag.tab == i) else {
            return Err("No parameter grip is being edited.".to_string());
        };
        let Some(active) = self.tabs[i].active_grip.as_ref() else {
            return Err("No parameter grip is being edited.".to_string());
        };
        let (origin, cursor) = (active.origin_world, active.last_world);
        let xf = self
            .reference_transform(i, drag.insert)
            .ok_or_else(|| "The selected object is not a block reference.".to_string())?;
        let degenerate = || "The reference's transform is degenerate.".to_string();
        let base = local_point(&xf, origin).ok_or_else(degenerate)?;
        let toward = local_point(&xf, cursor).ok_or_else(degenerate)?;
        let (values, grip) = match drag.kind {
            DynGripKind::Distance => {
                if !typed.is_finite() || typed <= 0.0 {
                    return Err("The distance must be a positive number.".to_string());
                }
                let param = drag
                    .model
                    .linear
                    .get(drag.index)
                    .ok_or_else(|| "This dynamic block has no such distance.".to_string())?;
                let from = distance_along(param, base).ok_or_else(degenerate)?;
                let to = distance_along(param, toward).ok_or_else(degenerate)?;
                let sign = if to < from { -1.0 } else { 1.0 };
                let value = from + sign * typed;
                let value = param.set.snap(if drag.model.drives_array(param.node) {
                    value
                } else {
                    value.max(1e-9)
                });
                let mut values = drag.current.clone();
                values.distance.insert(param.node, value);
                let grip = distance_point(param, value).ok_or_else(degenerate)?;
                (values, grip)
            }
            DynGripKind::Turn => {
                if !typed.is_finite() {
                    return Err("The angle must be a finite number.".to_string());
                }
                let param = drag
                    .model
                    .rotations
                    .get(drag.index)
                    .ok_or_else(|| "This dynamic block has no such angle.".to_string())?;
                let from = turn_at(param, base);
                let to = turn_at(param, toward);
                let sign = if normalize_signed(to - from) < 0.0 {
                    -1.0
                } else {
                    1.0
                };
                let turn = normalize_signed(from + sign * typed.to_radians());
                let mut values = drag.current.clone();
                values.angle.insert(param.node, turn);
                (values, turn_point(param, turn))
            }
            DynGripKind::Point | DynGripKind::Lookup => {
                return Err("A point parameter needs a point.".to_string())
            }
            DynGripKind::Flip => return Err("A flip has no typed value.".to_string()),
        };
        if let Some(active) = self.tabs[i].active_grip.as_mut() {
            active.last_world = world_point(&xf, grip);
        }
        self.write_dynamic_values(i, values)
    }

    /// The transform of the engaged reference, when it is a block reference.
    fn reference_transform(&self, i: usize, insert: Handle) -> Option<Transform> {
        if let Some(drag) = self
            .dyn_grip_drag
            .as_ref()
            .filter(|drag| drag.tab == i && drag.insert == insert)
        {
            let doc = &self.tabs[i].scene.document;
            let mut values = ParamValues::read(doc, insert, &drag.model);
            let alignment = drag.kind == DynGripKind::Point
                && drag.model.points.get(drag.index).is_some_and(|parameter| {
                    matches!(&parameter.kind, PointKind::Alignment { .. })
                });
            for parameter in &drag.model.points {
                if matches!(&parameter.kind, PointKind::BasePoint)
                    || alignment && matches!(&parameter.kind, PointKind::Alignment { .. })
                {
                    values.point.insert(parameter.node, parameter.position);
                    if alignment {
                        values.angle.insert(parameter.node, 0.0);
                    }
                }
            }
            return reference_for_values(doc, insert, &drag.model, &values)
                .ok()
                .map(|reference| reference.get_transform());
        }
        match self.tabs[i].scene.document.get_entity(insert) {
            Some(EntityType::Insert(reference)) => Some(reference.get_transform()),
            _ => None,
        }
    }

    pub(in crate::app) fn check_dynamic_grip_point(
        &self,
        i: usize,
        world: DVec3,
    ) -> Result<(), String> {
        let Some(drag) = self
            .dyn_grip_drag
            .as_ref()
            .filter(|drag| drag.tab == i && drag.kind == DynGripKind::Point)
        else {
            return Ok(());
        };
        let values = self.dynamic_values_at_world(i, drag, world, false)?;
        let doc = &self.tabs[i].scene.document;
        dynamic_eval::evaluate(doc, &drag.model, &values)?;
        check_reference_copy(doc, drag.insert, &drag.model)?;
        reference_for_values(doc, drag.insert, &drag.model, &values).map(|_| ())
    }

    /// Writes `values` to the engaged reference when they differ from what it
    /// shows, and records them as its current values. The first write to a
    /// definition's own reference gives it its anonymous copy, which the edit
    /// records.
    fn write_dynamic_values(&mut self, i: usize, values: ParamValues) -> Result<(), String> {
        let Some(drag) = self.dyn_grip_drag.as_ref() else {
            return Ok(());
        };
        if drag.tab != i || values == drag.current {
            return Ok(());
        }
        let (insert, model) = (drag.insert, drag.model.clone());
        dynamic_eval::evaluate(&self.tabs[i].scene.document, &model, &values)?;
        check_reference_copy(&self.tabs[i].scene.document, insert, &model)?;
        reference_for_values(&self.tabs[i].scene.document, insert, &model, &values)?;
        let direct = is_direct_reference(&self.tabs[i].scene.document, insert, &model)
            || matches!(self.tabs[i].scene.document.get_entity(insert), Some(EntityType::Insert(reference))
                if super::dynamic_reference::copy_is_shared(&self.tabs[i].scene.document, insert, &reference.block_name));
        if let Err(message) = self.write_reference_state(i, insert, &model, &values) {
            self.take_back_drag_writes(i);
            return Err(message);
        }
        if let Some(drag) = self.dyn_grip_drag.as_mut() {
            drag.current = values;
            drag.copied |= direct;
        }
        self.tabs[i].scene.bump_geometry();
        self.refresh_selected_grips();
        Ok(())
    }

    /// A write of the engaged drag failed, possibly after it made the anonymous
    /// copy and rewrote geometry (H1-005). The drag's writes are taken back to where
    /// it began, and its undo step is reopened there, so the rest of the drag still
    /// records one step and nothing partial stays in the drawing.
    fn take_back_drag_writes(&mut self, i: usize) {
        self.rollback_pending_history(i);
        self.push_undo_snapshot(i, "Dynamic Block");
        if let Some(drag) = self.dyn_grip_drag.as_mut() {
            drag.current = drag.start.clone();
            drag.copied = false;
        }
        self.tabs[i].scene.bump_geometry();
    }

    /// Undo of an engaged parameter grip: the reference goes back to the values
    /// the edit began with, and the grip stays engaged at its base point.
    fn reset_dynamic_grip(&mut self, i: usize) {
        let Some(start) = self
            .dyn_grip_drag
            .as_ref()
            .filter(|drag| drag.tab == i)
            .map(|drag| drag.start.clone())
        else {
            return;
        };
        self.tabs[i].grip_base_pending = false;
        if let Err(message) = self.write_dynamic_values(i, start) {
            self.command_line.push_error(&message);
        }
        if let Some(active) = self.tabs[i].active_grip.as_mut() {
            active.last_world = active.origin_world;
        }
    }

    /// The grip-menu commands an engaged parameter grip takes, which are the
    /// prompt's keywords: Base point, Undo and eXit.
    pub(crate) fn dynamic_grip_command(&mut self, cmd: GripMenuCmd) {
        let i = self.active_tab;
        match cmd {
            GripMenuCmd::BasePoint => self.tabs[i].grip_base_pending = true,
            GripMenuCmd::Undo => self.reset_dynamic_grip(i),
            GripMenuCmd::Exit => {
                self.cancel_active_grip_edit();
            }
            _ => {}
        }
    }

    /// Places the engaged parameter grip: one undo step when the reference
    /// changed, nothing otherwise. The grip is no longer engaged afterwards.
    pub(crate) fn finish_reference_grip_edit(&mut self, i: usize) {
        let Some(drag) = self.dyn_grip_drag.take() else {
            return;
        };
        if drag.tab != i {
            self.dyn_grip_drag = Some(drag);
            return;
        }
        self.tabs[i].active_grip = None;
        self.tabs[i].grip_base_pending = false;
        if drag.current != drag.start || drag.copied {
            self.tabs[i].dirty = true;
            self.finish_pending_history(i);
        } else {
            self.cancel_pending_undo(i);
        }
        self.refresh_selected_grips();
        self.sync_dyn_fields();
        self.refresh_properties();
    }

    /// Ends an engaged parameter grip and puts the reference back to what it
    /// was before the edit began. Returns false when no such edit is running.
    pub(crate) fn cancel_reference_grip_drag(&mut self) -> bool {
        let Some(drag) = self.dyn_grip_drag.take() else {
            return false;
        };
        let i = drag.tab;
        self.tabs[i].active_grip = None;
        self.tabs[i].grip_base_pending = false;
        let restored = if drag.copied {
            // The snapshot restores the copy, insertion and alignment together.
            self.rollback_pending_history(i);
            Ok(())
        } else if drag.current != drag.start {
            self.write_reference_state(i, drag.insert, &drag.model, &drag.start)
        } else {
            Ok(())
        };
        match restored {
            Ok(()) => {
                self.tabs[i].scene.bump_geometry();
                self.cancel_pending_undo(i);
            }
            Err(message) => {
                // The restoring write failed part way: the whole drag goes back to
                // the state it began in, and nothing partial is left (H1-005).
                self.command_line.push_error(&message);
                self.rollback_pending_history(i);
            }
        }
        self.refresh_selected_grips();
        self.sync_dyn_fields();
        true
    }
}
