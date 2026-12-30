// REFEDIT — in-place block reference editing, with a working set.
//
// Workflow:
//   1. REFEDIT: pick the reference. A typed name is refused ("Reference not
//      found."), and an xref reference is refused.
//   2. Nesting level: Next steps down the nested references under the pick,
//      Ok picks the level. Its block is copied into model space with its
//      placement applied; those copies are the candidates for the working set.
//   3. Object selection method: All puts every copy in the working set, Nested
//      adds the picked copies one at a time. Display attribute definitions
//      Yes adds the block's attribute definitions to the working set.
//   4. Reference content outside the working set, and the reference INSERT
//      itself, are locked while the session is open: they stay visible
//      (faded) and selectable, and edits refuse them.
//   5. REFSET Add takes host objects into the working set, Remove gives
//      working-set objects back to the host drawing. Objects drawn during the
//      session join the working set.
//   6. REFCLOSE Save folds the working set back into the block, in the
//      block's own coordinates. REFCLOSE Discard undoes the session.
//
// The whole session is one undo step: the app opens an UNDO group at REFEDIT
// and closes it at REFCLOSE Save; Discard undoes back to where it began.

use std::collections::{HashMap, HashSet};

use crate::t;
use codec::types::Transform;
use codec::{CadDocument, EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};
use crate::modules::{IconKind, ModuleEvent, ToolDef};

/// Right-edge side-toolbar buttons shown while a REFEDIT session is active:
/// save the in-place block edit, or discard it. (#136)
pub fn refedit_tools() -> Vec<ToolDef> {
    vec![
        ToolDef {
            id: "REFCLOSE_SAVE",
            label: "Save Block Edit",
            icon: IconKind::Svg(include_bytes!("../../../../assets/icons/refclose_save.svg")),
            event: ModuleEvent::Command("REFCLOSE_SAVE".to_string()),
        },
        ToolDef {
            id: "REFCLOSE_DISCARD",
            label: "Discard Block Edit",
            icon: IconKind::Svg(include_bytes!(
                "../../../../assets/icons/refclose_discard.svg"
            )),
            event: ModuleEvent::Command("REFCLOSE_DISCARD".to_string()),
        },
    ]
}

// ── Session state (held in DocumentTab) ───────────────────────────────────

/// Where an object stands with respect to the working set of an open session.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Membership {
    /// In the working set: its edits fold back into the block on Save.
    InSet,
    /// Reference content outside the working set: locked while the session is open.
    Outside,
    /// A host drawing object: editable, and never part of the block.
    Host,
}

/// The objects of an open session, grouped by what Save does with them.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct WorkingObjects {
    /// Working-set objects in model space: block copies, host objects REFSET
    /// Add took, and objects drawn during the session.
    pub in_set: Vec<Handle>,
    /// Block copies outside the working set; Save discards them.
    pub outside: Vec<Handle>,
    /// Block copies REFSET Remove gave to the host drawing; they stay in
    /// model space and leave the block.
    pub leaving: Vec<Handle>,
}

/// Active REFEDIT session.  Lives in `DocumentTab::refedit_session`.
#[derive(Debug, Clone)]
pub struct RefEditSession {
    /// Name of the block being edited (a nested block when the nesting level is below the reference).
    pub block_name: String,
    /// Handle of the block record (owns the block entities).
    pub br_handle: Handle,
    /// Model-space copies of the block's entities, in block order.
    pub temp_handles: Vec<Handle>,
    /// The block entity each copy was made from.
    pub origins: HashMap<Handle, Handle>,
    /// Copies outside the working set (locked).
    pub outside: HashSet<Handle>,
    /// Objects REFSET Remove gave to the host drawing.
    pub removed: HashSet<Handle>,
    /// Host objects REFSET Add took into the working set.
    pub added: HashSet<Handle>,
    /// The INSERT that was picked. It stands for the reference content that is
    /// not in the working set, so it is locked while the session is open.
    pub reference: Handle,
    // ── Placement of the block, as full affine transforms ─────────────
    /// Block-local → world. Covers the block base point, OCS, rotation and
    /// scale of every reference on the path to the edited level.
    pub forward: Transform,
    /// World → block-local, applied on SAVE to bring edits back.
    pub inverse: Transform,
    /// Handle watermark captured before the copies were created. Every entity
    /// allocated at or above it during the session (drawn, pasted, offset, …)
    /// is part of the working set, unless REFSET Remove gave it to the host.
    pub handle_watermark: u64,
    /// The undo stack length when the session began. Discard undoes back to it.
    pub history_start: usize,
    /// Whether this session opened the undo group that Save closes.
    pub owns_undo_group: bool,
    /// The array whose source this session edits (ARRAYEDIT, Source), or `None`
    /// for a block edit. ARRAYCLOSE ends an array session; REFCLOSE does not.
    pub array_insert: Option<codec::Handle>,
    /// Whether the session's undo group is the array's, so ARRAYCLOSE ends it.
    pub array_group: bool,
}

impl RefEditSession {
    /// Where `handle` stands. The reference INSERT and copies outside the set
    /// are locked. A handle REFSET Remove gave away is host. Copies, objects
    /// REFSET Add took and objects drawn during the session are in the set.
    pub fn membership(&self, handle: Handle) -> Membership {
        if handle == self.reference || self.outside.contains(&handle) {
            Membership::Outside
        } else if self.removed.contains(&handle) {
            Membership::Host
        } else if self.origins.contains_key(&handle)
            || self.added.contains(&handle)
            || handle.value() >= self.handle_watermark
        {
            Membership::InSet
        } else {
            Membership::Host
        }
    }

    /// Whether `handle` is a copy of the block's content made for this session.
    pub fn is_copy(&self, handle: Handle) -> bool {
        self.origins.contains_key(&handle)
    }

    /// The handles the scene locks while the session is open.
    pub fn locked_handles(&self) -> rustc_hash::FxHashSet<Handle> {
        self.outside
            .iter()
            .copied()
            .chain(std::iter::once(self.reference).filter(|h| !h.is_null()))
            .collect()
    }

    /// The session's objects that still exist in `space`, grouped for Save.
    pub fn working_objects(&self, document: &CadDocument, space: Handle) -> WorkingObjects {
        let mut out = WorkingObjects::default();
        for handle in &self.temp_handles {
            if document.get_entity(*handle).is_none() {
                continue;
            }
            match self.membership(*handle) {
                Membership::InSet => out.in_set.push(*handle),
                Membership::Outside => out.outside.push(*handle),
                Membership::Host => out.leaving.push(*handle),
            }
        }
        let mut added: Vec<Handle> = self
            .added
            .iter()
            .copied()
            .filter(|h| {
                document.get_entity(*h).is_some() && self.membership(*h) == Membership::InSet
            })
            .collect();
        added.sort_by_key(|h| h.value());
        out.in_set.extend(added);
        let mut drawn: Vec<Handle> = document
            .entities()
            .filter_map(|entity| {
                let common = entity.common();
                (common.owner_handle == space
                    && common.handle.value() >= self.handle_watermark
                    && common.handle != self.reference
                    && !self.origins.contains_key(&common.handle)
                    && !self.added.contains(&common.handle)
                    && self.membership(common.handle) == Membership::InSet)
                    .then_some(common.handle)
            })
            .collect();
        drawn.sort_by_key(|h| h.value());
        out.in_set.extend(drawn);
        out
    }
}

/// The reference chain under `pt`: the picked reference, then each nested
/// reference that holds the nearest block content to the pick, outermost first.
/// The reference alone when no nested reference holds it.
pub fn reference_chain(scene: &crate::scene::Scene, reference: Handle, pt: DVec3) -> Vec<Handle> {
    match scene.resolve_measurable_entity(reference, pt, None) {
        Some((_, path)) if path.first() == Some(&reference) => path,
        _ => vec![reference],
    }
}

/// The placement of the block at the end of `path`, from the block's own
/// coordinates to model space. `None` when a handle on the path is not an INSERT.
pub fn level_transform(document: &CadDocument, path: &[Handle]) -> Option<Transform> {
    let mut total = Transform::identity();
    for handle in path {
        let Some(EntityType::Insert(insert)) = document.get_entity(*handle) else {
            return None;
        };
        total = crate::scene::render_graph::insert_transform(document, insert).then(&total);
    }
    Some(total)
}

/// The inverse of a placement transform, from model space back to the block's own
/// coordinates. `None` when the placement is singular (a zero scale).
pub fn invert_placement(transform: &Transform) -> Option<Transform> {
    let m = transform.matrix.m;
    // glam is column-major; `Matrix4` is row-major.
    let forward = glam::DMat4::from_cols_array(&[
        m[0][0], m[1][0], m[2][0], m[3][0], m[0][1], m[1][1], m[2][1], m[3][1], m[0][2], m[1][2],
        m[2][2], m[3][2], m[0][3], m[1][3], m[2][3], m[3][3],
    ]);
    if !forward.is_finite() || forward.determinant().abs() < 1e-12 {
        return None;
    }
    let columns = forward.inverse().to_cols_array_2d();
    let mut rows = [[0.0; 4]; 4];
    for (row, values) in rows.iter_mut().enumerate() {
        for (col, value) in values.iter_mut().enumerate() {
            *value = columns[col][row];
        }
    }
    Some(Transform::from_matrix(codec::types::Matrix4 { m: rows }))
}

/// Encodes a picked reference and its pick point for a dispatch string.
pub fn encode_pick(handle: Handle, pt: DVec3) -> String {
    format!("{}:{:?}:{:?}:{:?}", handle.value(), pt.x, pt.y, pt.z)
}

/// Reads `encode_pick`'s output, plus an optional trailing nesting level.
pub fn decode_pick(text: &str) -> Option<(Handle, DVec3, Option<usize>)> {
    let parts: Vec<&str> = text.split(':').collect();
    let handle = Handle::new(parts.first()?.parse().ok()?);
    let x: f64 = parts.get(1)?.parse().ok()?;
    let y: f64 = parts.get(2)?.parse().ok()?;
    let z: f64 = parts.get(3)?.parse().ok()?;
    let level = match parts.get(4) {
        Some(text) => Some(text.parse().ok()?),
        None => None,
    };
    Some((handle, DVec3::new(x, y, z), level))
}

/// The placement of `insert` as full affine transforms: block-local to world, and
/// its inverse. Handles OCS, rotation and non-uniform / mirrored scale in one matrix.
pub fn insert_placement(
    insert: &codec::entities::Insert,
) -> (codec::types::Transform, codec::types::Transform) {
    use codec::types::{Matrix3, Matrix4, Transform};
    let sx = insert.x_scale();
    let sy = insert.y_scale();
    let sz = insert.z_scale();
    let forward = insert.get_transform();
    let ocs_t = Matrix4::from_matrix3(Matrix3::arbitrary_axis(insert.normal).transpose());
    let t_inv = Matrix4::translation(
        -insert.insert_point.x,
        -insert.insert_point.y,
        -insert.insert_point.z,
    );
    let r_inv = Matrix4::rotation_z(-insert.rotation);
    let s_inv = Matrix4::scaling(1.0 / sx, 1.0 / sy, 1.0 / sz);
    // inverse(OCS·T·R·S) = S⁻¹·R⁻¹·T⁻¹·OCSᵀ
    (
        forward,
        Transform::from_matrix(s_inv * r_inv * t_inv * ocs_t),
    )
}

// ── REFEDIT pick command ───────────────────────────────────────────────────

/// Step 1: wait for the user to pick the reference.
pub struct RefEditPickCommand;

impl RefEditPickCommand {
    pub fn new() -> Self {
        Self
    }
}

impl CadCommand for RefEditPickCommand {
    fn name(&self) -> &'static str {
        "REFEDIT"
    }
    fn prompt(&self) -> String {
        t!("Select reference:").into_owned()
    }

    fn needs_entity_pick(&self) -> bool {
        true
    }

    fn on_entity_pick(&mut self, handle: Handle, pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        CmdResult::Dispatch(format!("REFEDIT_REFERENCE:{}", encode_pick(handle, pt)))
    }

    /// A typed name is not a pick on the reference's geometry.
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, _text: &str) -> Option<CmdResult> {
        Some(CmdResult::Dispatch("REFEDIT_NOT_FOUND".to_string()))
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Cancel
    }
}

// ── Nesting level, selection method and attribute prompts ─────────────────

/// Chooses the nesting level under the pick: Ok picks it, Next steps deeper.
pub struct RefEditNestingCommand {
    pub reference: Handle,
    pub pt: DVec3,
    pub level: usize,
}

impl CadCommand for RefEditNestingCommand {
    fn name(&self) -> &'static str {
        "REFEDIT"
    }
    fn prompt(&self) -> String {
        t!("Select nesting level [Ok/Next] <Next>:").into_owned()
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "O" | "OK" => Some(self.dispatch("REFEDIT_OPEN")),
            "" | "N" | "NEXT" => Some(self.dispatch("REFEDIT_NEXT")),
            _ => Some(CmdResult::NeedPoint),
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        self.dispatch("REFEDIT_NEXT")
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

impl RefEditNestingCommand {
    fn dispatch(&self, verb: &str) -> CmdResult {
        CmdResult::Dispatch(format!(
            "{verb}:{}:{}",
            encode_pick(self.reference, self.pt),
            self.level
        ))
    }
}

/// Chooses how the working set starts: All, or Nested (picks follow).
pub struct RefEditMethodCommand;

impl CadCommand for RefEditMethodCommand {
    fn name(&self) -> &'static str {
        "REFEDIT"
    }
    fn prompt(&self) -> String {
        t!("Enter object selection method [All/Nested] <All>:").into_owned()
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "" | "A" | "ALL" => Some(CmdResult::Dispatch("REFEDIT_METHOD ALL".to_string())),
            "N" | "NESTED" => Some(CmdResult::Dispatch("REFEDIT_METHOD NESTED".to_string())),
            _ => Some(CmdResult::NeedPoint),
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("REFEDIT_METHOD ALL".to_string())
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

/// Adds picked block copies to the working set, one at a time.
pub struct RefEditNestedCommand;

impl CadCommand for RefEditNestedCommand {
    fn name(&self) -> &'static str {
        "REFEDIT"
    }
    fn prompt(&self) -> String {
        t!("Select nested objects:").into_owned()
    }
    fn needs_entity_pick(&self) -> bool {
        true
    }
    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        CmdResult::Dispatch(format!("REFEDIT_NESTED_PICK {}", handle.value()))
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("REFEDIT_NESTED_DONE".to_string())
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

/// Whether the block's attribute definitions join the working set.
pub struct RefEditAttdefCommand;

impl CadCommand for RefEditAttdefCommand {
    fn name(&self) -> &'static str {
        "REFEDIT"
    }
    fn prompt(&self) -> String {
        t!("Display attribute definitions [Yes/No] <No>:").into_owned()
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "Y" | "YES" => Some(CmdResult::Dispatch("REFEDIT_ATTDEFS YES".to_string())),
            "" | "N" | "NO" => Some(CmdResult::Dispatch("REFEDIT_ATTDEFS NO".to_string())),
            _ => Some(CmdResult::NeedPoint),
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("REFEDIT_ATTDEFS NO".to_string())
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

// ── REFSET ────────────────────────────────────────────────────────────────

/// REFSET: chooses Add or Remove.
pub struct RefSetModeCommand;

impl CadCommand for RefSetModeCommand {
    fn name(&self) -> &'static str {
        "REFSET"
    }
    fn prompt(&self) -> String {
        t!("Enter an option [Add/Remove] <Add>:").into_owned()
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        match text.trim().to_ascii_uppercase().as_str() {
            "" | "A" | "ADD" => Some(CmdResult::Dispatch("REFSET_MODE ADD".to_string())),
            "R" | "REMOVE" => Some(CmdResult::Dispatch("REFSET_MODE REMOVE".to_string())),
            _ => Some(CmdResult::NeedPoint),
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("REFSET_MODE ADD".to_string())
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

/// REFSET: picks objects to move, until Enter.
pub struct RefSetSelectCommand {
    pub add: bool,
}

impl CadCommand for RefSetSelectCommand {
    fn name(&self) -> &'static str {
        "REFSET"
    }
    fn prompt(&self) -> String {
        t!("Select objects:").into_owned()
    }
    fn needs_entity_pick(&self) -> bool {
        true
    }
    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if handle.is_null() {
            return CmdResult::NeedPoint;
        }
        let mode = if self.add { "ADD" } else { "REMOVE" };
        CmdResult::Dispatch(format!("REFSET_PICK {mode} {}", handle.value()))
    }
    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Finish
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

// ── REFCLOSE command ───────────────────────────────────────────────────────

/// Step 4: prompt for SAVE or DISCARD.
pub struct RefCloseCommand;

impl RefCloseCommand {
    pub fn new() -> Self {
        Self
    }
}

impl CadCommand for RefCloseCommand {
    fn name(&self) -> &'static str {
        "REFCLOSE"
    }
    fn prompt(&self) -> String {
        t!("Enter option [Save/Discard reference changes] <Save>:").into_owned()
    }
    fn wants_text_input(&self) -> bool {
        true
    }
    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let t = text.trim().to_uppercase();
        let save = t.is_empty() || t == "S" || t == "SAVE";
        let discard = t == "D" || t == "DISCARD";
        if save {
            Some(CmdResult::Relaunch("REFCLOSE_SAVE".into(), vec![]))
        } else if discard {
            Some(CmdResult::Relaunch("REFCLOSE_DISCARD".into(), vec![]))
        } else {
            Some(CmdResult::NeedPoint) // re-prompt
        }
    }
    fn on_enter(&mut self) -> CmdResult {
        // Default: SAVE
        CmdResult::Relaunch("REFCLOSE_SAVE".into(), vec![])
    }
    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }
}

// ── Geometry helpers ───────────────────────────────────────────────────────

/// Apply the session's inverse transform to a world-space entity to bring it
/// back to block-local coordinates.
pub fn apply_insert_inverse_transform(entity: &mut EntityType, session: &RefEditSession) {
    entity.as_entity_mut().apply_transform(&session.inverse);
}

// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration {
    names: &["REFCLOSE"]
}); // RefCloseCommand
inventory::submit!(crate::command::CommandRegistration {
    names: &["REFEDIT"]
}); // RefEditPickCommand
inventory::submit!(crate::command::CommandRegistration { names: &["REFSET"] }); // RefSetModeCommand
