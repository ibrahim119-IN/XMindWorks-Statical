//! COLGROUP: selected column INSERTs in one block per column state (Continuous, Stopped, Planted, Rotated).

use codec::entities::{Block, BlockEnd, Insert};
use codec::tables::BlockRecord;
use codec::types::Vector3;
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};
use crate::scene::{ChangeKind, Scene};
use crate::structural::{ColumnState, StructKind, StructRecord};

#[derive(Default)]
pub(crate) struct ColgroupCommand {
    selected: Vec<Handle>,
}

impl CadCommand for ColgroupCommand {
    fn name(&self) -> &'static str {
        "COLGROUP"
    }

    fn prompt(&self) -> String {
        "Select columns:".to_owned()
    }

    fn is_selection_gathering(&self) -> bool {
        true
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected = handles;
        CmdResult::NeedPoint
    }

    fn on_point(&mut self, _point: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Relaunch("COLGROUP_APPLY".to_owned(), self.selected.clone())
    }
}

pub(crate) struct Group {
    name: String,
    columns: Vec<EntityType>,
    /// Whether any of the columns had its label: the new group then has the labels of its
    /// members, in model space outside the block (see [`super::labels`]).
    labelled: bool,
}

pub(crate) struct Plan {
    pub(crate) groups: Vec<Group>,
    pub(crate) other: usize,
    pub(crate) already: usize,
}

pub(crate) fn plan(scene: &Scene, selected: &[Handle]) -> Result<Plan, String> {
    let doc = &scene.document;
    let model = doc
        .model_space_entities()
        .map(|e| e.common().handle)
        .collect::<std::collections::HashSet<_>>();
    let mut families = [Vec::new(), Vec::new(), Vec::new(), Vec::new()];
    let mut plan = Plan {
        groups: Vec::new(),
        other: 0,
        already: 0,
    };
    for &handle in selected {
        let Some(entity) = doc.get_entity(handle) else {
            continue;
        };
        let record = StructRecord::from_xdata(&entity.common().extended_data)
            .ok()
            .flatten();
        if matches!(entity, EntityType::Insert(_))
            && matches!(record, Some(StructRecord::Object(StructKind::ColumnGroup)))
        {
            plan.already += 1;
            continue;
        }
        let Some(StructRecord::Object(StructKind::Column { state, .. })) = record else {
            plan.other += 1;
            continue;
        };
        if !model.contains(&handle) || !matches!(entity, EntityType::Insert(_)) {
            plan.other += 1;
            continue;
        }
        if scene.is_layer_locked(handle) {
            return Err(format!("Layer \"{}\" is locked.", entity.common().layer));
        }
        super::column::instances_of(doc, entity, false).map_err(|error| error.to_string())?;
        // A group holds plan columns only, as ETABSOUT reads them.
        if let EntityType::Insert(insert) = entity {
            if insert.insert_point.z != 0.0 {
                return Err(format!(
                    "Column {} is not at plan level (its insertion point has a Z value); nothing was grouped.",
                    crate::structural::model::tag(handle)
                ));
            }
        }
        let family = match state {
            ColumnState::Continuous => 0,
            ColumnState::Stopped => 1,
            ColumnState::Planted => 2,
            ColumnState::Rotated => 3,
        };
        families[family].push(entity.clone());
    }
    if families.iter().any(|family| !family.is_empty())
        && doc
            .layers
            .get("STR COL")
            .is_some_and(|layer| layer.flags.locked)
    {
        return Err("Layer \"STR COL\" is locked.".to_owned());
    }
    for (family, columns) in ["CONTINUOUS", "STOPPED", "PLANTED", "ROTATED"]
        .into_iter()
        .zip(families)
    {
        if columns.is_empty() {
            continue;
        }
        let mut n = 1_u64;
        let name = loop {
            let name = format!("STR COLGROUP {family} {n}");
            if !doc.block_records.contains(&name) {
                break name;
            }
            n = n
                .checked_add(1)
                .ok_or_else(|| "No free column group block name.".to_owned())?;
        };
        let members: Vec<Handle> = columns.iter().map(|column| column.common().handle).collect();
        let labelled = super::labels::labelled_among(scene, &members) != 0;
        plan.groups.push(Group {
            name,
            columns,
            labelled,
        });
    }
    // Each definition needs its record, BLOCK and ENDBLK handles, followed
    // by one handle per member and one for the model-space group INSERT.
    let mut probe = doc.clone();
    for group in &plan.groups {
        for _ in 0..3 {
            allocate_document(&mut probe)?;
        }
        for _ in &group.columns {
            allocate_document(&mut probe)?;
        }
        allocate_document(&mut probe)?;
    }
    Ok(plan)
}

fn allocate_document(doc: &mut codec::CadDocument) -> Result<Handle, String> {
    let handle = doc.allocate_handle();
    if handle.is_null() || handle.value() == u64::MAX {
        return Err(
            "no free handle: the handle space is exhausted; the entity was not added".to_owned(),
        );
    }
    Ok(handle)
}

fn add_member(scene: &mut Scene, entity: EntityType) -> Result<Handle, String> {
    let handle = scene
        .document
        .add_entity(entity)
        .map_err(|error| error.to_string())?;
    scene.record_undo_before(handle, None);
    Ok(handle)
}

/// Called inside the app's undo transaction, with follow deferred until every
/// family exists and the original model-space columns have gone.
pub(crate) fn apply(scene: &mut Scene, plan: Plan) -> Result<Vec<Handle>, String> {
    let active = scene.structural_follow_active;
    scene.structural_follow_active = true;
    let result = (|| {
        let mut selected = Vec::new();
        let mut labelled = Vec::new();
        let mut erased = Vec::new();
        let model_owner = scene
            .document
            .block_records
            .get("*Model_Space")
            .map_or(Handle::NULL, |record| record.handle);
        scene.poison_undo_recording();
        for group in plan.groups {
            let owner = allocate_document(&mut scene.document)?;
            let block_handle = allocate_document(&mut scene.document)?;
            let end_handle = allocate_document(&mut scene.document)?;
            let mut record = BlockRecord::new(&group.name);
            record.handle = owner;
            record.block_entity_handle = block_handle;
            record.block_end_handle = end_handle;
            scene
                .document
                .block_records
                .add(record)
                .map_err(|error| error.to_string())?;
            let mut block = Block::new(&group.name, Vector3::ZERO);
            block.common.handle = block_handle;
            block.common.owner_handle = owner;
            add_member(scene, EntityType::Block(block))?;
            let mut end = BlockEnd::new();
            end.common.handle = end_handle;
            end.common.owner_handle = owner;
            add_member(scene, EntityType::BlockEnd(end))?;
            for mut column in group.columns {
                erased.push(column.common().handle);
                column.common_mut().handle = Handle::NULL;
                column.common_mut().owner_handle = owner;
                add_member(scene, column)?;
            }
            let mut insert = Insert::new(&group.name, Vector3::ZERO);
            insert.common.layer = "STR COL".to_owned();
            StructRecord::Object(StructKind::ColumnGroup)
                .write_xdata(&mut insert.common.extended_data)
                .map_err(|error| error.to_string())?;
            let handle = scene.add_entity_for_owner(EntityType::Insert(insert), model_owner);
            if handle.is_null() {
                return Err(
                    "no free handle: the handle space is exhausted; the entity was not added"
                        .to_owned(),
                );
            }
            selected.push(handle);
            if group.labelled {
                labelled.push(handle);
            }
        }
        scene.erase_entities(&erased);
        if erased
            .iter()
            .any(|handle| scene.document.get_entity(*handle).is_some())
        {
            return Err("Selected columns could not be erased.".to_owned());
        }
        scene.bump_geometry();
        if !active {
            let changes = selected
                .iter()
                .map(|handle| (*handle, ChangeKind::Added))
                .chain(erased.iter().map(|handle| (*handle, ChangeKind::Removed)))
                .collect::<Vec<_>>();
            scene.structural_follow_active = active;
            scene.refresh_structural_dependents_after_pieces(&changes);
            if let Some(message) = scene.take_structural_follow_refusal() {
                return Err(message);
            }
            // The follow leaves the new groups' own pieces to this command: a group whose
            // columns were labelled gets each member's label here, one per column at the
            // group's pose, in model space outside the block; any other is only numbered.
            let plain: Vec<Handle> = selected
                .iter()
                .copied()
                .filter(|handle| !labelled.contains(handle))
                .collect();
            let mut plans =
                super::labels::plan_objects(scene, &plain).map_err(|error| error.to_string())?;
            plans.extend(
                super::labels::plan_objects_on(scene, &labelled)
                    .map_err(|error| error.to_string())?,
            );
            let mut notices = crate::structural::apply_labels(scene, plans)
                .map_err(|error| error.to_string())?
                .notices;
            notices.retain(|notice| !scene.structural_follow_notices.contains(notice));
            scene.structural_follow_notices.extend(notices);
        }
        Ok(selected)
    })();
    scene.structural_follow_active = active;
    result
}
