use super::{
    document::{
        BlockRecordChange, DeltaSnapshot, HandleListChange, HistorySnapshot, ObjectEntryDelta,
        ObjectVisibilitySnapshot, ParametricConstraintsEntryDelta, PendingHistorySnapshot,
        SavedPoint, StructureDelta, StructureSnapshot, TableChanges, TableEntryDelta,
    },
    OpenCADStudio,
};
use crate::scene::ObjectIsolationState;
use codec::{EntityType, Handle};
use rustc_hash::{FxHashMap, FxHashSet as HashSet};
use std::sync::Arc;

/// Undo history has no step count: like AutoCAD it keeps every step until memory
/// runs out. This memory guard bounds the retained bytes (OCS_HISTORY_MAX_MB; 0
/// removes it).
const DEFAULT_HISTORY_MAX_BYTES: usize = 512 * 1024 * 1024;

fn history_max_bytes() -> usize {
    use std::sync::OnceLock;
    static LIMIT: OnceLock<usize> = OnceLock::new();
    *LIMIT.get_or_init(|| {
        let mib = std::env::var("OCS_HISTORY_MAX_MB")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(DEFAULT_HISTORY_MAX_BYTES / (1024 * 1024));
        if mib == 0 {
            usize::MAX
        } else {
            mib.saturating_mul(1024 * 1024)
        }
    })
}

/// Commands whose placements in one run share a single undo step: LINE (its
/// segments) and COPY (its copies). While the run is open each placement is
/// still its own entry, so the run's own Undo takes back one at a time; the run
/// is merged when it ends.
fn is_grouped_run(label: &str) -> bool {
    matches!(label, "LINE" | "COPY" | "TRIM" | "EXTEND")
}

/// The structure steps of a merged run, oldest first. Layer, text-style,
/// dimension-style and style steps do not merge. A run of object-map steps keeps
/// each object's first before and last after. Any other run is rebuilt from its
/// steps, so the merged step restores exactly what the run changed.
#[derive(Default)]
struct RunStructure<'a> {
    steps: Vec<&'a StructureSnapshot>,
}

impl<'a> RunStructure<'a> {
    fn absorb(&mut self, structure: Option<&'a StructureSnapshot>) -> Option<()> {
        match structure {
            None => {}
            Some(
                StructureSnapshot::Layers(_)
                | StructureSnapshot::TextStyles(_)
                | StructureSnapshot::DimStyles(_)
                | StructureSnapshot::Styles { .. },
            ) => return None,
            Some(step) => self.steps.push(step),
        }
        Some(())
    }

    /// The merged structure. `added` are the handles the run added; their add-side
    /// structure is aligned to `final_structure`, as a single command's is.
    fn into_snapshot(
        self,
        final_structure: &mut codec::CadDocument,
        added: &[Handle],
    ) -> Option<StructureSnapshot> {
        if self.steps.is_empty() {
            return None;
        }
        if self
            .steps
            .iter()
            .all(|step| matches!(step, StructureSnapshot::Objects(_)))
        {
            let mut objects: Vec<ObjectEntryDelta> = Vec::new();
            for step in &self.steps {
                let StructureSnapshot::Objects(entries) = step else {
                    continue;
                };
                for entry in entries {
                    match objects
                        .iter_mut()
                        .find(|known| known.handle == entry.handle)
                    {
                        Some(known) => known.after = entry.after.clone(),
                        None => objects.push(entry.clone()),
                    }
                }
            }
            return (!objects.is_empty()).then_some(StructureSnapshot::Objects(objects));
        }
        let mut before = run_structure_before(&self.steps, final_structure);
        codec::CadDocument::align_added_entity_structure(&mut before, final_structure, added);
        match structure_change(&mut before, final_structure) {
            StructureChange::Unchanged => None,
            StructureChange::Delta(delta) => Some(StructureSnapshot::Delta(delta)),
            StructureChange::Refused => Some(StructureSnapshot::Full(before)),
        }
    }
}

fn merge_line_history_deltas(
    snapshots: &[HistorySnapshot],
    final_structure: &mut codec::CadDocument,
) -> Option<DeltaSnapshot> {
    let HistorySnapshot::Delta(first) = snapshots.first()? else {
        return None;
    };
    if !is_grouped_run(&first.label) {
        return None;
    }

    let mut merged = (**first).clone();
    let mut entities: FxHashMap<Handle, (Option<Arc<EntityType>>, Option<Arc<EntityType>>)> =
        FxHashMap::default();
    let mut entity_order = Vec::new();
    for (handle, before, after) in &first.entities {
        entities.insert(*handle, (before.clone(), after.clone()));
        entity_order.push(*handle);
    }
    let mut structure = RunStructure::default();
    structure.absorb(first.structure.as_ref())?;
    let mut active_layer = first.active_layer.clone();
    let mut parametric_constraints = first.parametric_constraints.clone();
    let mut named_parameters = first.named_parameters.clone();

    for snapshot in snapshots.iter().skip(1) {
        let HistorySnapshot::Delta(delta) = snapshot else {
            return None;
        };
        if delta.label != first.label {
            return None;
        }

        for (handle, before, after) in &delta.entities {
            if let Some((_, previous_after)) = entities.get_mut(handle) {
                *previous_after = after.clone();
            } else {
                entities.insert(*handle, (before.clone(), after.clone()));
                entity_order.push(*handle);
            }
        }
        structure.absorb(delta.structure.as_ref())?;
        if let Some((before, after)) = &delta.active_layer {
            if let Some((_, previous_after)) = active_layer.as_mut() {
                *previous_after = after.clone();
            } else {
                active_layer = Some((before.clone(), after.clone()));
            }
        }
        for incoming in &delta.parametric_constraints {
            if let Some(existing) = parametric_constraints
                .iter_mut()
                .find(|entry| entry.scope == incoming.scope)
            {
                existing.after = incoming.after.clone();
            } else {
                parametric_constraints.push(incoming.clone());
            }
        }
        if let Some((before, after)) = &delta.named_parameters {
            if let Some((_, previous_after)) = named_parameters.as_mut() {
                *previous_after = after.clone();
            } else {
                named_parameters = Some((before.clone(), after.clone()));
            }
        }
        merged.current_layout_after = delta.current_layout_after.clone();
        merged.selected_after = delta.selected_after.clone();
        merged.dirty_after = delta.dirty_after;
    }

    if active_layer
        .as_ref()
        .is_some_and(|(before, after)| before == after)
    {
        active_layer = None;
    }
    let mut merged_entities = entities;
    merged.entities = entity_order
        .into_iter()
        .filter_map(|handle| {
            merged_entities
                .remove(&handle)
                .map(|(before, after)| (handle, before, after))
        })
        .collect();
    let added_handles: Vec<Handle> = merged
        .entities
        .iter()
        .filter_map(|(handle, before, after)| {
            (before.is_none() && after.is_some()).then_some(*handle)
        })
        .collect();
    merged.structure = structure.into_snapshot(final_structure, &added_handles);
    merged.active_layer = active_layer;
    merged.parametric_constraints = parametric_constraints;
    merged.named_parameters = named_parameters;
    Some(merged)
}

/// The keyed parts of a structure image: the tables and the object map that a
/// [`StructureDelta`] records entry by entry. They are moved out of a document
/// while the delta is diffed or applied, so the rest of the document compares
/// without them.
struct KeyedParts {
    layers: codec::tables::Table<codec::tables::Layer>,
    line_types: codec::tables::Table<codec::tables::LineType>,
    text_styles: codec::tables::Table<codec::tables::TextStyle>,
    dim_styles: codec::tables::Table<codec::tables::DimStyle>,
    app_ids: codec::tables::Table<codec::tables::AppId>,
    block_records: codec::tables::Table<codec::tables::BlockRecord>,
    objects: codec::ObjectTable,
}

fn take_keyed(doc: &mut codec::CadDocument) -> KeyedParts {
    use codec::tables::Table;
    KeyedParts {
        layers: std::mem::replace(&mut doc.layers, Table::new()),
        line_types: std::mem::replace(&mut doc.line_types, Table::new()),
        text_styles: std::mem::replace(&mut doc.text_styles, Table::new()),
        dim_styles: std::mem::replace(&mut doc.dim_styles, Table::new()),
        app_ids: std::mem::replace(&mut doc.app_ids, Table::new()),
        block_records: std::mem::replace(&mut doc.block_records, Table::new()),
        objects: std::mem::take(&mut doc.objects),
    }
}

fn put_keyed(doc: &mut codec::CadDocument, parts: KeyedParts) {
    doc.layers = parts.layers;
    doc.line_types = parts.line_types;
    doc.text_styles = parts.text_styles;
    doc.dim_styles = parts.dim_styles;
    doc.app_ids = parts.app_ids;
    doc.block_records = parts.block_records;
    doc.objects = parts.objects;
}

/// What a structure diff found.
enum StructureChange {
    /// The structure is the same on both sides.
    Unchanged,
    /// Only keyed records differ, and the delta restores them exactly.
    Delta(Box<StructureDelta>),
    /// Something outside the keyed records differs, so only a full image keeps it.
    Refused,
}

/// Diffs the live structure `after` against `before`, the structure as it was
/// before the step. `before` may be aligned in place for the add-side fields, and
/// both documents are left as they were.
fn structure_change(
    before: &mut codec::CadDocument,
    after: &mut codec::CadDocument,
) -> StructureChange {
    let mut old = take_keyed(before);
    let mut new = take_keyed(after);
    let (old_next, new_next) = (before.next_handle(), after.next_handle());
    let (old_seed, new_seed) = (before.header.handle_seed, after.header.handle_seed);
    // The counters are recorded as their own part of the delta, so the rest of
    // the document is compared with them aligned.
    before.set_next_handle(new_next);
    before.header.handle_seed = new_seed;
    let rest_same = after.structure_matches(before);
    before.set_next_handle(old_next);
    before.header.handle_seed = old_seed;
    let change = if rest_same {
        let delta = StructureDelta {
            next_handle: (old_next != new_next).then_some((old_next, new_next)),
            handle_seed: (old_seed != new_seed).then_some((old_seed, new_seed)),
            layers: table_changes(&old.layers, &new.layers),
            line_types: table_changes(&old.line_types, &new.line_types),
            text_styles: table_changes(&old.text_styles, &new.text_styles),
            dim_styles: table_changes(&old.dim_styles, &new.dim_styles),
            app_ids: table_changes(&old.app_ids, &new.app_ids),
            block_records: block_record_changes(&mut old.block_records, &mut new.block_records),
            objects: object_changes(&old.objects, &new.objects),
        };
        if delta.is_unchanged() {
            StructureChange::Unchanged
        } else {
            StructureChange::Delta(Box::new(delta))
        }
    } else {
        StructureChange::Refused
    };
    put_keyed(before, old);
    put_keyed(after, new);
    change
}

impl StructureDelta {
    fn is_unchanged(&self) -> bool {
        self.next_handle.is_none()
            && self.handle_seed.is_none()
            && self.layers.is_unchanged()
            && self.line_types.is_unchanged()
            && self.text_styles.is_unchanged()
            && self.dim_styles.is_unchanged()
            && self.app_ids.is_unchanged()
            && self.block_records.is_unchanged()
            && self.objects.is_empty()
    }
}

impl<E> TableChanges<E> {
    fn is_unchanged(&self) -> bool {
        self.entries.is_empty() && self.order.is_none()
    }
}

/// The entries of a table that differ, by name, and its order when the names
/// differ in sequence.
fn table_changes<T>(
    old: &codec::tables::Table<T>,
    new: &codec::tables::Table<T>,
) -> TableChanges<TableEntryDelta<T>>
where
    T: codec::tables::TableEntry + PartialEq + Clone,
{
    let old_names: Vec<String> = old.names().map(str::to_string).collect();
    let new_names: Vec<String> = new.names().map(str::to_string).collect();
    let mut entries = Vec::new();
    for name in &new_names {
        let (before, after) = (old.get(name), new.get(name));
        if before != after {
            entries.push(TableEntryDelta {
                name: name.clone(),
                before: before.cloned(),
                after: after.cloned(),
            });
        }
    }
    for name in &old_names {
        if !new.contains(name) {
            entries.push(TableEntryDelta {
                name: name.clone(),
                before: old.get(name).cloned(),
                after: None,
            });
        }
    }
    let order = (old_names != new_names).then_some((old_names, new_names));
    TableChanges { entries, order }
}

/// A block record with both handle lists emptied, as stored in a change.
fn without_lists(record: &codec::tables::BlockRecord) -> codec::tables::BlockRecord {
    let mut bare = record.clone();
    bare.entity_handles.clear();
    bare.insert_handles.clear();
    bare
}

/// The block records that differ. Both handle lists of a record that exists on both
/// sides are compared in place: only the slice that changed is kept.
fn block_record_changes(
    old: &mut codec::tables::Table<codec::tables::BlockRecord>,
    new: &mut codec::tables::Table<codec::tables::BlockRecord>,
) -> TableChanges<BlockRecordChange> {
    let old_names: Vec<String> = old.names().map(str::to_string).collect();
    let new_names: Vec<String> = new.names().map(str::to_string).collect();
    let mut entries = Vec::new();
    for name in &new_names {
        let Some(new_record) = new.get_mut(name) else {
            continue;
        };
        match old.get_mut(name) {
            Some(old_record) => {
                let old_entities = std::mem::take(&mut old_record.entity_handles);
                let old_inserts = std::mem::take(&mut old_record.insert_handles);
                let new_entities = std::mem::take(&mut new_record.entity_handles);
                let new_inserts = std::mem::take(&mut new_record.insert_handles);
                let entities = list_change(&old_entities, &new_entities);
                let inserts = list_change(&old_inserts, &new_inserts);
                if old_record != new_record
                    || !matches!(entities, HandleListChange::Same)
                    || !matches!(inserts, HandleListChange::Same)
                {
                    entries.push(BlockRecordChange {
                        name: name.clone(),
                        before: Some(old_record.clone()),
                        after: Some(new_record.clone()),
                        entities,
                        inserts,
                    });
                }
                old_record.entity_handles = old_entities;
                old_record.insert_handles = old_inserts;
                new_record.entity_handles = new_entities;
                new_record.insert_handles = new_inserts;
            }
            None => entries.push(BlockRecordChange {
                name: name.clone(),
                before: None,
                after: Some(without_lists(new_record)),
                entities: HandleListChange::Whole {
                    before: Vec::new(),
                    after: new_record.entity_handles.clone(),
                },
                inserts: HandleListChange::Whole {
                    before: Vec::new(),
                    after: new_record.insert_handles.clone(),
                },
            }),
        }
    }
    for name in &old_names {
        if new.contains(name) {
            continue;
        }
        if let Some(old_record) = old.get(name) {
            entries.push(BlockRecordChange {
                name: name.clone(),
                before: Some(without_lists(old_record)),
                after: None,
                entities: HandleListChange::Whole {
                    before: old_record.entity_handles.clone(),
                    after: Vec::new(),
                },
                inserts: HandleListChange::Whole {
                    before: old_record.insert_handles.clone(),
                    after: Vec::new(),
                },
            });
        }
    }
    let order = (old_names != new_names).then_some((old_names, new_names));
    TableChanges { entries, order }
}

/// The slice of a handle list that differs: the common prefix and suffix are left out.
fn list_change(before: &[Handle], after: &[Handle]) -> HandleListChange {
    if before == after {
        return HandleListChange::Same;
    }
    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let longest_suffix = before.len().min(after.len()) - prefix;
    let suffix = before[prefix..]
        .iter()
        .rev()
        .zip(after[prefix..].iter().rev())
        .take(longest_suffix)
        .take_while(|(a, b)| a == b)
        .count();
    HandleListChange::Splice {
        start: prefix,
        before: before[prefix..before.len() - suffix].to_vec(),
        after: after[prefix..after.len() - suffix].to_vec(),
    }
}

fn object_changes(
    old: &std::collections::HashMap<Handle, codec::objects::ObjectType>,
    new: &std::collections::HashMap<Handle, codec::objects::ObjectType>,
) -> Vec<ObjectEntryDelta> {
    let mut entries = Vec::new();
    for (handle, object) in new {
        if old.get(handle) != Some(object) {
            entries.push(ObjectEntryDelta {
                handle: *handle,
                before: old.get(handle).cloned(),
                after: Some(object.clone()),
            });
        }
    }
    for (handle, object) in old {
        if !new.contains_key(handle) {
            entries.push(ObjectEntryDelta {
                handle: *handle,
                before: Some(object.clone()),
                after: None,
            });
        }
    }
    entries
}

/// Installs one side of a structure delta: `undo` installs the before side.
fn apply_structure_delta(doc: &mut codec::CadDocument, delta: &StructureDelta, undo: bool) {
    if let Some((before, after)) = delta.next_handle {
        doc.set_next_handle(if undo { before } else { after });
    }
    if let Some((before, after)) = delta.handle_seed {
        doc.header.handle_seed = if undo { before } else { after };
    }
    apply_table_changes(&mut doc.layers, &delta.layers, undo);
    apply_table_changes(&mut doc.line_types, &delta.line_types, undo);
    apply_table_changes(&mut doc.text_styles, &delta.text_styles, undo);
    apply_table_changes(&mut doc.dim_styles, &delta.dim_styles, undo);
    apply_table_changes(&mut doc.app_ids, &delta.app_ids, undo);
    apply_block_record_changes(&mut doc.block_records, &delta.block_records, undo);
    apply_object_entries(doc, &delta.objects, undo);
}

fn apply_object_entries(doc: &mut codec::CadDocument, entries: &[ObjectEntryDelta], undo: bool) {
    for entry in entries {
        let side = if undo { &entry.before } else { &entry.after };
        match side {
            Some(object) => {
                doc.objects.insert(entry.handle, object.clone());
            }
            None => {
                doc.objects.remove(&entry.handle);
            }
        }
    }
}

fn apply_table_changes<T>(
    table: &mut codec::tables::Table<T>,
    changes: &TableChanges<TableEntryDelta<T>>,
    undo: bool,
) where
    T: codec::tables::TableEntry + Clone,
{
    for entry in &changes.entries {
        let side = if undo { &entry.before } else { &entry.after };
        match side {
            Some(value) => table.add_or_replace(value.clone()),
            None => {
                table.remove(&entry.name);
            }
        }
    }
    if let Some((before, after)) = &changes.order {
        reorder_table(table, if undo { before } else { after });
    }
}

fn apply_block_record_changes(
    table: &mut codec::tables::Table<codec::tables::BlockRecord>,
    changes: &TableChanges<BlockRecordChange>,
    undo: bool,
) {
    for change in &changes.entries {
        let side = if undo { &change.before } else { &change.after };
        let Some(side) = side else {
            table.remove(&change.name);
            continue;
        };
        // The live lists move into the record, so each splice edits them in place.
        let (entities, inserts) = match table.get_mut(&change.name) {
            Some(live) => (
                std::mem::take(&mut live.entity_handles),
                std::mem::take(&mut live.insert_handles),
            ),
            None => (Vec::new(), Vec::new()),
        };
        let mut record = side.clone();
        record.entity_handles = list_for_side(&change.entities, entities, undo);
        record.insert_handles = list_for_side(&change.inserts, inserts, undo);
        table.add_or_replace(record);
    }
    if let Some((before, after)) = &changes.order {
        reorder_table(table, if undo { before } else { after });
    }
}

/// `current` with the change applied to reach the requested side.
fn list_for_side(change: &HandleListChange, mut current: Vec<Handle>, undo: bool) -> Vec<Handle> {
    match change {
        HandleListChange::Same => current,
        HandleListChange::Whole { before, after } => {
            if undo {
                before.clone()
            } else {
                after.clone()
            }
        }
        HandleListChange::Splice {
            start,
            before,
            after,
        } => {
            let (now, target) = if undo {
                (after, before)
            } else {
                (before, after)
            };
            current.splice(*start..*start + now.len(), target.iter().copied());
            current
        }
    }
}

/// Puts a table's entries back in the order `order` names them.
fn reorder_table<T: codec::tables::TableEntry>(
    table: &mut codec::tables::Table<T>,
    order: &[String],
) {
    let current: Vec<String> = table.names().map(str::to_string).collect();
    if current == order {
        return;
    }
    let mut taken: FxHashMap<String, T> = FxHashMap::default();
    for name in &current {
        if let Some(entry) = table.remove(name) {
            taken.insert(name.clone(), entry);
        }
    }
    for name in order.iter().chain(current.iter()) {
        if let Some(entry) = taken.remove(name) {
            table
                .add(entry)
                .expect("a reordered entry keeps its unique name");
        }
    }
}

/// The structure a run of merged steps started from. It is the first full image
/// in the run with the steps before it reverted, or, when the run holds no full
/// image, the final structure with every step reverted.
fn run_structure_before(
    steps: &[&StructureSnapshot],
    final_structure: &codec::CadDocument,
) -> codec::CadDocument {
    let first_full = steps
        .iter()
        .enumerate()
        .find_map(|(index, step)| match step {
            StructureSnapshot::Full(before) => Some((index, before)),
            _ => None,
        });
    let (mut doc, reverted) = match first_full {
        Some((index, before)) => (before.clone(), index),
        None => (final_structure.clone(), steps.len()),
    };
    for step in steps[..reverted].iter().rev() {
        match step {
            StructureSnapshot::Delta(delta) => apply_structure_delta(&mut doc, delta, true),
            StructureSnapshot::Objects(entries) => apply_object_entries(&mut doc, entries, true),
            _ => {}
        }
    }
    doc
}

/// How the saved position moves when the undo stack is reshaped. A position is
/// an undo-stack length, so a change below it moves it and a change that removes
/// the state it names makes it unreachable.
impl SavedPoint {
    /// After one entry is pushed onto a stack of `len` entries. The push clears
    /// the redo entries, so a saved position above `len` is gone.
    fn after_push(self, len: usize) -> Self {
        match self {
            SavedPoint::At(position) if position > len => SavedPoint::Unreachable,
            other => other,
        }
    }

    /// After the `removed` oldest undo entries were dropped by the memory guard.
    fn after_trim(self, removed: usize) -> Self {
        match self {
            SavedPoint::At(position) if position >= removed => SavedPoint::At(position - removed),
            SavedPoint::At(_) => SavedPoint::Unreachable,
            other => other,
        }
    }

    /// After the undo entries from `start` to `old_len` were replaced by
    /// `new_len` entries (a merged run or a closed group). Positions inside the
    /// replaced entries no longer exist; positions above them move with the
    /// stack.
    fn after_splice(self, start: usize, old_len: usize, new_len: usize) -> Self {
        match self {
            SavedPoint::At(position) if position <= start => SavedPoint::At(position),
            SavedPoint::At(position) if position == old_len => SavedPoint::At(new_len),
            SavedPoint::At(position) if position > old_len => {
                SavedPoint::At(position - old_len + new_len)
            }
            SavedPoint::At(_) => SavedPoint::Unreachable,
            other => other,
        }
    }

    /// After the top entry of a stack of `len` entries was discarded. The state
    /// it led to is gone, so a saved position at or above `len` is unreachable.
    fn after_discard(self, len: usize) -> Self {
        match self {
            SavedPoint::At(position) if position < len => SavedPoint::At(position),
            SavedPoint::At(_) => SavedPoint::Unreachable,
            other => other,
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
fn defer_history_drop(entries: Vec<HistorySnapshot>) {
    if entries.is_empty() {
        return;
    }
    use std::sync::{mpsc, OnceLock};
    static TX: OnceLock<mpsc::Sender<Vec<HistorySnapshot>>> = OnceLock::new();
    let tx = TX.get_or_init(|| {
        let (tx, rx) = mpsc::channel::<Vec<HistorySnapshot>>();
        let _ = std::thread::Builder::new()
            .name("ocs-history-drop".to_string())
            .spawn(move || {
                while let Ok(entries) = rx.recv() {
                    drop(entries);
                }
            });
        tx
    });
    if let Err(err) = tx.send(entries) {
        drop(err.0);
    }
}

#[cfg(target_arch = "wasm32")]
fn defer_history_drop(entries: Vec<HistorySnapshot>) {
    drop(entries);
}

/// Pre-command state captured by [`OpenCADStudio::begin_undo`] and handed back to
/// [`OpenCADStudio::commit_undo_delta`] to close a delta entry. Lives on the
/// stack across the (synchronous) command body — no per-tab field needed.
pub(super) struct PendingDelta {
    label: String,
    current_layout: String,
    /// The selection the command began with. A command that selects as feedback
    /// before its step opens (STRETCH's crossing window) sets it to the selection
    /// it started from.
    pub(super) selected_before: Vec<Handle>,
    dirty_before: bool,
    structure_before: Option<codec::CadDocument>,
}

struct PathHistoryImages {
    index: usize,
    before: Option<Arc<EntityType>>,
    after: Option<Arc<EntityType>>,
}

pub(super) struct PendingLayerDelta {
    label: String,
    current_layout: String,
    selected_before: Vec<Handle>,
    dirty_before: bool,
    before: Vec<(String, Option<codec::tables::Layer>)>,
}

pub(super) struct PendingTextStyleDelta {
    label: String,
    current_layout: String,
    selected_before: Vec<Handle>,
    dirty_before: bool,
    before: Vec<(String, Option<codec::tables::TextStyle>)>,
}

pub(super) struct PendingDimStyleDelta {
    label: String,
    current_layout: String,
    selected_before: Vec<Handle>,
    dirty_before: bool,
    before: Vec<(String, Option<codec::tables::DimStyle>)>,
}

pub(super) struct PendingObjectDelta {
    label: String,
    current_layout: String,
    selected_before: Vec<Handle>,
    dirty_before: bool,
    before: FxHashMap<Handle, codec::objects::ObjectType>,
}

impl OpenCADStudio {
    pub(super) fn history_label_from_active_cmd(&self, i: usize, fallback: &'static str) -> String {
        self.tabs[i]
            .active_cmd
            .as_ref()
            .map(|cmd| cmd.name().to_string())
            .unwrap_or_else(|| fallback.to_string())
    }

    fn active_line_history_command_key(&self, i: usize) -> Option<usize> {
        let command = self.tabs.get(i)?.active_cmd.as_ref()?;
        if !is_grouped_run(command.name()) {
            return None;
        }
        let command_ptr: *const dyn crate::command::CadCommand = command.as_ref();
        Some(command_ptr as *const () as usize)
    }

    pub(super) fn begin_line_history_group(&mut self, i: usize) {
        let Some(command_key) = self.active_line_history_command_key(i) else {
            return;
        };
        if self.tabs[i]
            .history
            .line_group
            .as_ref()
            .is_some_and(|group| group.command_key == command_key)
        {
            return;
        }
        if let Some(previous) = self.tabs[i].history.line_group.take() {
            self.merge_line_history_group(i, previous.start_undo_index);
            self.trim_history(i);
        }
        let start_undo_index = self.tabs[i].history.undo_stack.len();
        self.tabs[i].history.line_group = Some(super::document::LineHistoryGroup {
            command_key,
            start_undo_index,
        });
    }

    pub(super) fn finish_line_history_group(&mut self, i: usize, command_key: Option<usize>) {
        let Some(command_key) = command_key else {
            return;
        };
        let Some(group) = self.tabs[i]
            .history
            .line_group
            .take_if(|group| group.command_key == command_key)
        else {
            return;
        };
        self.merge_line_history_group(i, group.start_undo_index);
        self.trim_history(i);
    }

    pub(super) fn finish_active_line_history_group(&mut self, i: usize) {
        let command_key = self.active_line_history_group_key(i);
        self.finish_line_history_group(i, command_key);
    }

    pub(super) fn active_line_history_group_key(&self, i: usize) -> Option<usize> {
        self.active_line_history_command_key(i)
    }

    fn merge_line_history_group(&mut self, i: usize, start: usize) {
        let stack_len = self.tabs[i].history.undo_stack.len();
        if start >= stack_len || stack_len - start < 2 {
            return;
        }
        let mut final_structure = self.tabs[i].scene.document.snapshot_structure();
        let merged = {
            let stack = &self.tabs[i].history.undo_stack;
            merge_line_history_deltas(&stack[start..], &mut final_structure)
        };
        let Some(merged) = merged else {
            return;
        };
        let discarded = self.tabs[i].history.undo_stack.drain(start..).collect();
        self.tabs[i]
            .history
            .undo_stack
            .push(HistorySnapshot::Delta(Box::new(merged)));
        let history = &mut self.tabs[i].history;
        history.saved = history.saved.after_splice(start, stack_len, start + 1);
        self.clamp_history_marks(i);
        defer_history_drop(discarded);
    }

    fn line_history_group_is_open(&self, i: usize) -> bool {
        self.tabs[i].history.line_group.is_some()
    }

    fn clear_redo_history(&mut self, i: usize) {
        let discarded = std::mem::take(&mut self.tabs[i].history.redo_stack);
        defer_history_drop(discarded);
    }

    fn trim_history(&mut self, i: usize) {
        self.trim_history_within(i, history_max_bytes());
    }

    /// Drop the oldest steps until the retained history fits `max_bytes`. The
    /// first time this drops anything, the command line says so; the notice is
    /// given once per drawing.
    fn trim_history_within(&mut self, i: usize, max_bytes: usize) {
        let history = &mut self.tabs[i].history;
        let mut bytes = history
            .undo_stack
            .iter()
            .chain(history.redo_stack.iter())
            .fold(0usize, |sum, item| {
                sum.saturating_add(item.estimated_bytes())
            });
        let mut discarded = Vec::new();
        let mut removed_from_undo = 0usize;
        while bytes > max_bytes {
            let item = if !history.undo_stack.is_empty() {
                removed_from_undo += 1;
                history.undo_stack.remove(0)
            } else if !history.redo_stack.is_empty() {
                history.redo_stack.remove(0)
            } else {
                break;
            };
            bytes = bytes.saturating_sub(item.estimated_bytes());
            discarded.push(item);
        }
        // Entries dropped from the bottom move the Mark and an open BEgin down.
        history.mark = history.mark.and_then(|mark| mark.checked_sub(removed_from_undo));
        history.group_open = history
            .group_open
            .and_then(|start| start.checked_sub(removed_from_undo));
        history.saved = history.saved.after_trim(removed_from_undo);
        // Dropping the oldest redo entries removes the farthest positions.
        let reachable = history.undo_stack.len() + history.redo_stack.len();
        if matches!(history.saved, SavedPoint::At(position) if position > reachable) {
            history.saved = SavedPoint::Unreachable;
        }
        let trimmed = !discarded.is_empty();
        defer_history_drop(discarded);
        if trimmed && !self.tabs[i].history.memory_notice_given {
            self.tabs[i].history.memory_notice_given = true;
            let mib = max_bytes / (1024 * 1024);
            let message = crate::tf!(
                "Undo history reached its {mib} MB memory limit; the oldest steps are no longer kept.", mib = mib
            )
            .into_owned();
            self.command_line.push_info(&message);
        }
    }

    fn push_undo_entry(&mut self, i: usize, snapshot: HistorySnapshot) {
        let history = &mut self.tabs[i].history;
        history.saved = history.saved.after_push(history.undo_stack.len());
        history.undo_stack.push(snapshot);
        self.tabs[i].edit_revision = self.tabs[i].edit_revision.wrapping_add(1);
        self.clear_redo_history(i);
        if !self.line_history_group_is_open(i) {
            self.trim_history(i);
        }
    }

    pub(super) fn push_object_visibility_history(
        &mut self,
        i: usize,
        label: impl Into<String>,
        before: ObjectIsolationState,
        selected_before: Vec<Handle>,
    ) {
        self.finish_pending_history(i);
        let after = self.tabs[i].scene.object_isolation.clone();
        let selected_after: Vec<Handle> = self.tabs[i].scene.selected.iter().copied().collect();
        if before == after && selected_before == selected_after {
            return;
        }
        self.push_undo_entry(
            i,
            HistorySnapshot::ObjectVisibility(ObjectVisibilitySnapshot {
                before,
                after,
                selected_before,
                selected_after,
                label: label.into(),
            }),
        );
    }

    pub(super) fn push_entity_group_history(
        &mut self,
        i: usize,
        label: impl Into<String>,
        before: Vec<(Handle, Arc<EntityType>)>,
        object_before: Vec<(Handle, codec::objects::ObjectType)>,
        dirty_before: bool,
    ) {
        self.finish_pending_history(i);
        let before = before.into_iter()
            .filter(|(handle, _)| self.tabs[i].scene.document.get_entity(*handle).is_some())
            .map(|(handle, entity)| (handle, Some(entity))).collect();
        self.push_entity_group_history_changes(i, label, before,
            object_before, dirty_before, None, None);
    }

    pub(super) fn push_entity_group_history_changes(
        &mut self,
        i: usize,
        label: impl Into<String>,
        before: Vec<(Handle, Option<Arc<EntityType>>)>,
        object_before: Vec<(Handle, codec::objects::ObjectType)>,
        dirty_before: bool,
        mut structure_before: Option<codec::CadDocument>,
        selected_before: Option<Vec<Handle>>,
    ) {
        self.finish_pending_history(i);
        let entities: Vec<_> = before
            .into_iter()
            .filter_map(|(handle, original)| {
                let after = self.tabs[i].scene.document.get_entity_arc(handle);
                (original.is_some() || after.is_some()).then_some((handle, original, after))
            })
            .collect();
        if let Some(structure) = structure_before.as_mut() {
            for (handle, object) in &object_before {
                structure.objects.insert(*handle, object.clone());
            }
        }
        let objects: Vec<_> = object_before
            .into_iter()
            .filter_map(|(handle, before)| {
                let after = self.tabs[i].scene.document.objects.get(&handle).cloned();
                (Some(before.clone()) != after).then_some(ObjectEntryDelta {
                    handle,
                    before: Some(before),
                    after,
                })
            })
            .collect();
        if entities.is_empty() && objects.is_empty() {
            return;
        }
        let structure = match structure_before {
            Some(mut before) => match structure_change(&mut before, &mut self.tabs[i].scene.document) {
                StructureChange::Unchanged => None,
                StructureChange::Delta(delta) => Some(StructureSnapshot::Delta(delta)),
                StructureChange::Refused => Some(StructureSnapshot::Full(before)),
            },
            None => (!objects.is_empty()).then_some(StructureSnapshot::Objects(objects)),
        };
        let selected: Vec<Handle> = self.tabs[i].scene.selected.iter().copied().collect();
        let delta = DeltaSnapshot {
            entities,
            current_layout_before: self.tabs[i].scene.current_layout.clone(),
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: selected_before.unwrap_or_else(|| selected.clone()),
            selected_after: selected,
            dirty_before,
            dirty_after: true,
            active_layer: None,
            structure,
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: label.into(),
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    pub(super) fn defer_live_entity_history_after(&mut self, i: usize, handle: Handle) {
        let Some(HistorySnapshot::Delta(delta)) = self.tabs[i].history.undo_stack.last_mut() else {
            return;
        };
        if let Some((_, _, after)) = delta
            .entities
            .iter_mut()
            .find(|(entry_handle, _, _)| *entry_handle == handle)
        {
            *after = None;
        }
    }

    pub(super) fn finish_live_entity_history(&mut self, i: usize, handle: Handle) {
        let Some(after) = self.tabs[i].scene.document.get_entity_arc(handle) else {
            return;
        };
        let selected_after = self.tabs[i].scene.selected.iter().copied().collect();
        let current_layout_after = self.tabs[i].scene.current_layout.clone();
        let dirty_after = self.tabs[i].dirty;
        let Some(HistorySnapshot::Delta(delta)) = self.tabs[i].history.undo_stack.last_mut() else {
            return;
        };
        let Some((_, _, entry_after)) = delta
            .entities
            .iter_mut()
            .find(|(entry_handle, _, _)| *entry_handle == handle)
        else {
            return;
        };
        *entry_after = Some(after);
        delta.selected_after = selected_after;
        delta.current_layout_after = current_layout_after;
        delta.dirty_after = dirty_after;
    }

    /// Records that the drawing was saved in its current state. The save path
    /// calls this with the modified flag it clears, so that UNDO and REDO can
    /// tell whether they have reached the saved state again.
    pub(crate) fn record_save_point(&mut self, i: usize) {
        let history = &mut self.tabs[i].history;
        history.saved = if history.pending.is_some() {
            // The saved state includes a step that is not on the stack yet, so
            // no stack position names it. Treat it as unreachable: modified after
            // any undo, until the next save.
            SavedPoint::Unreachable
        } else {
            SavedPoint::At(history.undo_stack.len())
        };
    }

    /// The modified flag after an UNDO or REDO that moved the stack: modified
    /// exactly when the position differs from the saved one. With no save
    /// recorded since the drawing opened, the flags the steps carry stand.
    fn sync_dirty_with_saved_point(&mut self, i: usize) {
        let history = &self.tabs[i].history;
        let dirty = match history.saved {
            SavedPoint::Open => return,
            SavedPoint::At(position) => position != history.undo_stack.len(),
            SavedPoint::Unreachable => true,
        };
        self.tabs[i].dirty = dirty;
    }

    /// Drops the undo step a command opened before it failed. Only a pending
    /// step is dropped: a step that was never opened (an undo group is open) is
    /// left alone, and no earlier step is popped.
    pub(super) fn cancel_pending_undo(&mut self, i: usize) {
        if self.tabs[i].history.pending.take().is_some() {
            self.tabs[i].scene.document.end_entity_change_recording();
        }
    }

    /// Takes back a step that failed after it had already changed the drawing.
    /// The pending step's undo side is applied, so the model, the selection and
    /// the modified flag return to what they were before the step, and nothing
    /// is pushed onto the undo stack. Use this, not [`Self::cancel_pending_undo`],
    /// once any write of the step has happened.
    pub(super) fn rollback_pending_history(&mut self, i: usize) {
        if self.tabs[i].history.pending.is_none() {
            return;
        }
        let prepared = self.prepare_pending_history_entry(i);
        self.tabs[i].history.pending.take();
        self.tabs[i].scene.document.end_entity_change_recording();
        let Some(HistorySnapshot::Delta(mut delta)) = prepared else {
            return;
        };
        let had_full = delta.structure.as_ref().is_some_and(StructureSnapshot::is_full);
        let changes = self.apply_delta_state(i, &mut delta, true);
        self.finish_history_apply(i, had_full, true, &changes);
    }

    pub(super) fn discard_last_undo_entry(&mut self, i: usize) {
        if self.tabs[i].history.pending.take().is_some() {
            self.tabs[i].scene.document.end_entity_change_recording();
            return;
        }
        let history = &mut self.tabs[i].history;
        let len = history.undo_stack.len();
        if let Some(discarded) = history.undo_stack.pop() {
            history.saved = history.saved.after_discard(len);
            defer_history_drop(vec![discarded]);
        }
    }

    pub(super) fn finish_pending_history(&mut self, i: usize) {
        // A refusal is owned by the delta transaction that is open, if any; it
        // is taken here only when no delta recording is open (K5-001).
        let owned_by_delta = self.tabs[i].scene.is_recording_undo();
        if self.tabs[i].history.pending.is_none() {
            if !owned_by_delta {
                // A refusal that no transaction took is reported, not dropped.
                let parametric = self.tabs[i].scene.take_parametric_solve_refusal();
                let structural = self.tabs[i].scene.take_structural_follow_refusal();
                let notices = self.tabs[i].scene.take_structural_follow_notices();
                if let Some(message) = parametric.or(structural) {
                    let _ = self.tabs[i].scene.take_parametric_solve_notice();
                    self.command_line.push_error(&message);
                } else {
                    for notice in notices {
                        self.command_line.push_error(&notice);
                    }
                }
            }
            return;
        }
        // The constraints can refuse an edit made under a full snapshot as
        // well: it is rolled back here, as a delta edit is (K5-001).
        let refused = if owned_by_delta {
            None
        } else {
            let parametric = self.tabs[i].scene.take_parametric_solve_refusal();
            let structural = self.tabs[i].scene.take_structural_follow_refusal();
            parametric.or(structural)
        };
        if !owned_by_delta {
            let parametric_notice = self.tabs[i].scene.take_parametric_solve_notice();
            let structural_notices = self.tabs[i].scene.take_structural_follow_notices();
            if refused.is_none() {
                if let Some(notice) = parametric_notice {
                    self.command_line.push_error(&notice);
                }
                for notice in structural_notices {
                    self.command_line.push_error(&notice);
                }
            }
        }
        let prepared = self.prepare_pending_history_entry(i);
        drop(self.tabs[i].history.pending.take());
        self.tabs[i].scene.document.end_entity_change_recording();
        match (refused, prepared) {
            (Some(message), Some(HistorySnapshot::Delta(mut delta))) => {
                self.roll_back_refused_edit(i, &mut delta, &message);
            }
            (Some(message), _) => self.command_line.push_error(&message),
            (None, Some(snapshot)) => self.push_undo_entry(i, snapshot),
            (None, None) => {}
        }
    }

    fn prepare_pending_history_entry(&mut self, i: usize) -> Option<HistorySnapshot> {
        let tab = self.tabs.get_mut(i)?;
        let pending = tab.history.pending.as_mut()?;
        let before_images = pending.recorder.snapshot_before_images();
        let added_handles: Vec<Handle> = before_images
            .iter()
            .filter_map(|(handle, before)| {
                (before.is_none() && tab.scene.document.get_entity(*handle).is_some())
                    .then_some(*handle)
            })
            .collect();
        // Entities added since the push join their block record and advance the
        // handle seed; those add-side fields are aligned in the pending image,
        // which is not used again once this entry is taken.
        if !added_handles.is_empty() {
            codec::CadDocument::align_added_entity_structure(
                &mut pending.structure_before,
                &tab.scene.document,
                &added_handles,
            );
        }
        let structure =
            match structure_change(&mut pending.structure_before, &mut tab.scene.document) {
                StructureChange::Unchanged => None,
                StructureChange::Delta(delta) => Some(StructureSnapshot::Delta(delta)),
                StructureChange::Refused => Some(StructureSnapshot::Full(std::mem::replace(
                    &mut pending.structure_before,
                    codec::CadDocument::new(),
                ))),
            };
        let structure_changed = structure.is_some();
        let entities: Vec<_> = before_images
            .into_iter()
            .map(|(handle, before)| {
                let after = tab.scene.document.get_entity_arc(handle);
                (handle, before, after)
            })
            .filter(|(_, before, after)| match (before, after) {
                (Some(before), Some(after)) => !Arc::ptr_eq(before, after),
                (None, None) => false,
                _ => true,
            })
            .collect();
        let selected_after: Vec<Handle> = tab.scene.selected.iter().copied().collect();
        let dirty_after = tab.dirty;
        let active_layer_after = tab.active_layer.clone();
        if !pending.keep_empty
            && entities.is_empty()
            && !structure_changed
            && pending.selected_before == selected_after
            && pending.dirty_before == dirty_after
            && pending.active_layer == active_layer_after
        {
            return None;
        }
        Some(HistorySnapshot::Delta(Box::new(DeltaSnapshot {
            entities,
            current_layout_before: pending.current_layout.clone(),
            current_layout_after: tab.scene.current_layout.clone(),
            selected_before: pending.selected_before.clone(),
            selected_after,
            dirty_before: pending.dirty_before,
            dirty_after,
            active_layer: (pending.active_layer != active_layer_after)
                .then_some((pending.active_layer.clone(), active_layer_after)),
            structure,
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: pending.label.clone(),
        })))
    }

    fn checked_entity_updates_are_delta_safe(&self, i: usize, updates: &[EntityType]) -> bool {
        let document = &self.tabs[i].scene.document;
        updates.iter().all(|entity| {
            let handle = entity.common().handle;
            let before = document.get_entity(handle);
            let affects_blocks = before.is_some_and(|before| {
                matches!(before, EntityType::Block(_) | EntityType::BlockEnd(_))
            }) || matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_));
            let creates_layer = !entity.common().layer.trim().is_empty()
                && !document.layers.contains(&entity.common().layer);
            let changes_path_identity = before.is_some_and(|before| {
                matches!(before, EntityType::LwPolyline(_) | EntityType::Polyline2D(_))
            }) || matches!(entity, EntityType::LwPolyline(_) | EntityType::Polyline2D(_));
            let registers_path_app_id = changes_path_identity
                && !document
                    .app_ids
                    .contains(codec::entities::PATH_ID_XDATA_APPLICATION);
            // Path remapping can update dependent dimensions/constraints, and
            // the first identity-bearing replacement can add its XData APPID.
            // Keep both effects on the full structure snapshot path.
            let path_structure_change = registers_path_app_id || changes_path_identity;
            before.is_some() && !affects_blocks && !creates_layer && !path_structure_change
        })
    }

    /// Apply a checked multi-entity replacement as one app undo entry. A pending
    /// history recorder is suspended without consuming it, so an ordinary
    /// write failure can restore the same pending state and recorder exactly.
    pub(super) fn apply_checked_entity_updates(
        &mut self,
        i: usize,
        label: impl Into<String>,
        updates: Vec<EntityType>,
    ) -> Result<(), String> {
        self.apply_checked_entity_updates_with_before_images(i, label, updates, Vec::new())
    }

    /// A provisional grip or legacy path bootstrap supplies the accepted
    /// identity baseline for history. Live slots remain the rollback images;
    /// an ordinary error therefore preserves the current interaction exactly.
    pub(super) fn apply_checked_entity_updates_with_before_images(
        &mut self,
        i: usize,
        label: impl Into<String>,
        updates: Vec<EntityType>,
        identity_before_images: Vec<(Handle, Arc<EntityType>)>,
    ) -> Result<(), String> {
        self.apply_checked_entity_updates_and_additions_with_before_images(
            i, label, updates, identity_before_images, Vec::new(),
        )
    }

    /// A path split replaces its source and adds prepared children in the same
    /// capture, including the source's dependent sets outside the codec store.
    pub(super) fn apply_checked_entity_updates_and_additions_with_before_images(
        &mut self,
        i: usize,
        label: impl Into<String>,
        updates: Vec<EntityType>,
        identity_before_images: Vec<(Handle, Arc<EntityType>)>,
        added_entities: Vec<EntityType>,
    ) -> Result<(), String> {
        if i >= self.tabs.len() {
            return Err("document tab does not exist".to_string());
        }
        if updates.is_empty() && added_entities.is_empty() {
            return Ok(());
        }
        for entity in &added_entities {
            if !entity.common().handle.is_null() {
                return Err("an added entity must have a fresh handle".into());
            }
            if matches!(entity, EntityType::LwPolyline(_) | EntityType::Polyline2D(_))
                && codec::entities::read_path_identity(entity).is_none()
            {
                return Err("added path identity is malformed".into());
            }
        }
        if self.tabs[i].scene.is_recording_undo() {
            return Err("another scene history recording is active".to_string());
        }
        let mut normalized_before = Vec::with_capacity(identity_before_images.len());
        for (handle, image) in identity_before_images {
            if handle != image.common().handle || !updates.iter().any(|entity| entity.common().handle == handle) {
                return Err("identity baseline does not match an edited entity".into());
            }
            let mut image = (*image).clone();
            if matches!(image, EntityType::LwPolyline(_) | EntityType::Polyline2D(_)) {
                codec::entities::ensure_path_identity(&mut image)
                    .ok_or_else(|| "identity baseline is malformed".to_string())?;
            }
            normalized_before.push((handle, Arc::new(image)));
        }
        let line_group_key = self.tabs[i]
            .history
            .line_group
            .as_ref()
            .map(|group| group.command_key);

        let pending_recorder = self.tabs[i]
            .history
            .pending
            .as_ref()
            .map(|pending| Arc::clone(&pending.recorder));
        let prepared_pending = self.prepare_pending_history_entry(i);
        let suspended_recorder = self.tabs[i]
            .scene
            .document
            .swap_entity_change_recording(None);
        let recorder_matches = match (&pending_recorder, &suspended_recorder) {
            (None, None) => true,
            (Some(expected), Some(actual)) => Arc::ptr_eq(expected, actual),
            _ => false,
        };
        if !recorder_matches {
            let _ = self.tabs[i]
                .scene
                .document
                .swap_entity_change_recording(suspended_recorder);
            return Err("pending history recorder is unavailable".to_string());
        }

        let delta_safe = added_entities.is_empty()
            && self.checked_entity_updates_are_delta_safe(i, &updates);
        let pending_delta = PendingDelta {
            label: label.into(),
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            structure_before: (!delta_safe || self.tabs[i].scene.has_structural_records())
                .then(|| self.tabs[i].scene.document.snapshot_structure()),
        };
        self.tabs[i].scene.begin_undo_recording();
        for (handle, before) in &normalized_before {
            self.tabs[i].scene.record_undo_before(*handle, Some(Arc::clone(before)));
        }
        match self.tabs[i].scene.update_entities_checked_with_before_images(updates, &normalized_before) {
            Err(error) => {
                drop(self.tabs[i].scene.take_undo_recording());
                let _ = self.tabs[i]
                    .scene
                    .document
                    .swap_entity_change_recording(suspended_recorder);
                Err(error)
            }
            Ok(0) if added_entities.is_empty() => {
                drop(self.tabs[i].scene.take_undo_recording());
                let _ = self.tabs[i]
                    .scene
                    .document
                    .swap_entity_change_recording(suspended_recorder);
                Ok(())
            }
            Ok(_) => {
                for entity in added_entities {
                    self.tabs[i].scene.add_entity(entity);
                }
                self.finish_line_history_group(i, line_group_key);
                if pending_recorder.is_some() {
                    drop(self.tabs[i].history.pending.take());
                    if let Some(snapshot) = prepared_pending {
                        self.push_undo_entry(i, snapshot);
                    }
                }
                self.tabs[i].dirty = true;
                self.commit_undo_delta(i, pending_delta);
                Ok(())
            }
        }
    }

    /// Finish the pending history step, dropping it when it changed nothing
    /// even if it was opened as a mark ([`Self::push_undo_mark`]).
    pub(super) fn drop_unchanged_pending_history(&mut self, i: usize) {
        if let Some(pending) = self.tabs[i].history.pending.as_mut() {
            pending.keep_empty = false;
        }
        self.finish_pending_history(i);
    }

    pub(super) fn finish_all_pending_history(&mut self) {
        for i in 0..self.tabs.len() {
            self.finish_pending_history(i);
        }
    }

    /// Closes the undo steps this message opened. A HATCHEDIT run that is still taking loops keeps
    /// its step open across messages: the whole run is one undo step, closed when the run ends.
    pub(super) fn finish_message_history(&mut self) {
        for i in 0..self.tabs.len() {
            let taking_loops = self.tabs[i].active_cmd.as_ref().is_some_and(|command| {
                matches!(
                    command.hatchedit_input(),
                    Some(Some("add-point" | "remove-point"))
                )
            });
            // An engaged parameter grip of a dynamic reference keeps its step open
            // until it is placed.
            let dragging_reference = self
                .dyn_grip_drag
                .as_ref()
                .is_some_and(|drag| drag.tab == i)
                && self.tabs[i].active_grip.is_some();
            if !taking_loops && !dragging_reference {
                self.finish_pending_history(i);
            }
        }
    }

    pub(super) fn push_undo_snapshot(&mut self, i: usize, label: impl Into<String>) {
        if self.graph_undo_open {
            return;
        }
        self.finish_pending_history(i);
        let label = label.into();
        let current_layout = self.tabs[i].scene.current_layout.clone();
        let selected_before = self.tabs[i].scene.selected.iter().copied().collect();
        let dirty_before = self.tabs[i].dirty;
        let structure_before = self.tabs[i].scene.document.snapshot_structure();
        let recorder = self.tabs[i].scene.document.begin_entity_change_recording();
        self.tabs[i].history.pending = Some(PendingHistorySnapshot {
            label,
            current_layout,
            active_layer: self.tabs[i].active_layer.clone(),
            selected_before,
            dirty_before,
            structure_before,
            recorder,
            keep_empty: false,
        });
    }

    /// [`Self::push_undo_snapshot`] for a command that is an undo step even
    /// when it changes nothing (UNDO and U then name it and undo nothing).
    pub(super) fn push_undo_mark(&mut self, i: usize, label: impl Into<String>) {
        self.push_undo_snapshot(i, label);
        if let Some(pending) = self.tabs[i].history.pending.as_mut() {
            pending.keep_empty = true;
        }
    }

    /// Begin undo capture for an entity edit that will touch `touched` entities.
    /// Starts a cheap Scene delta recording and returns the pre-command state to
    /// pass to [`OpenCADStudio::commit_undo_delta`] after the mutation. A command
    /// that may touch layers/objects/block records also retains a structure-only
    /// document image; the O(N) entity store is excluded.
    pub(super) fn begin_undo(
        &mut self,
        i: usize,
        label: impl Into<String>,
        _touched: usize,
        delta_safe: bool,
    ) -> Option<PendingDelta> {
        self.finish_pending_history(i);
        let label = label.into();
        // Following a structural object can recreate a missing piece layer.
        // Keep that structure in the same undo step as its entity images.
        let structure_before =
            (!delta_safe || self.tabs[i].scene.has_structural_records())
                .then(|| self.tabs[i].scene.document.snapshot_structure());
        self.tabs[i].scene.begin_undo_recording();
        Some(PendingDelta {
            label,
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            structure_before,
        })
    }

    pub(super) fn begin_layer_undo(
        &mut self,
        i: usize,
        label: impl Into<String>,
        names: &[String],
    ) -> PendingLayerDelta {
        self.finish_pending_history(i);
        PendingLayerDelta {
            label: label.into(),
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            before: names
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        self.tabs[i].scene.document.layers.get(name).cloned(),
                    )
                })
                .collect(),
        }
    }

    pub(super) fn commit_layer_undo(&mut self, i: usize, pending: PendingLayerDelta) {
        let entries: Vec<_> = pending
            .before
            .into_iter()
            .filter_map(|(name, before)| {
                let after = self.tabs[i].scene.document.layers.get(&name).cloned();
                (before != after).then_some(TableEntryDelta {
                    name,
                    before,
                    after,
                })
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let selected_after = self.tabs[i].scene.selected.iter().copied().collect();
        let delta = DeltaSnapshot {
            entities: Vec::new(),
            current_layout_before: pending.current_layout,
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: pending.selected_before,
            selected_after,
            dirty_before: pending.dirty_before,
            dirty_after: self.tabs[i].dirty,
            active_layer: None,
            structure: Some(StructureSnapshot::Layers(entries)),
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: pending.label,
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    pub(super) fn begin_text_style_undo(
        &mut self,
        i: usize,
        label: impl Into<String>,
        names: &[String],
    ) -> PendingTextStyleDelta {
        self.finish_pending_history(i);
        PendingTextStyleDelta {
            label: label.into(),
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            before: names
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        self.tabs[i].scene.document.text_styles.get(name).cloned(),
                    )
                })
                .collect(),
        }
    }

    pub(super) fn commit_text_style_undo(&mut self, i: usize, pending: PendingTextStyleDelta) {
        let entries: Vec<_> = pending
            .before
            .into_iter()
            .filter_map(|(name, before)| {
                let after = self.tabs[i].scene.document.text_styles.get(&name).cloned();
                (before != after).then_some(TableEntryDelta {
                    name,
                    before,
                    after,
                })
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let delta = DeltaSnapshot {
            entities: Vec::new(),
            current_layout_before: pending.current_layout,
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: pending.selected_before,
            selected_after: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: pending.dirty_before,
            dirty_after: self.tabs[i].dirty,
            active_layer: None,
            structure: Some(StructureSnapshot::TextStyles(entries)),
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: pending.label,
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    pub(super) fn begin_dim_style_undo(
        &mut self,
        i: usize,
        label: impl Into<String>,
        names: &[String],
    ) -> PendingDimStyleDelta {
        self.finish_pending_history(i);
        PendingDimStyleDelta {
            label: label.into(),
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            before: names
                .iter()
                .map(|name| {
                    (
                        name.clone(),
                        self.tabs[i].scene.document.dim_styles.get(name).cloned(),
                    )
                })
                .collect(),
        }
    }

    pub(super) fn commit_dim_style_undo(&mut self, i: usize, pending: PendingDimStyleDelta) {
        let entries: Vec<_> = pending
            .before
            .into_iter()
            .filter_map(|(name, before)| {
                let after = self.tabs[i].scene.document.dim_styles.get(&name).cloned();
                (before != after).then_some(TableEntryDelta {
                    name,
                    before,
                    after,
                })
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let delta = DeltaSnapshot {
            entities: Vec::new(),
            current_layout_before: pending.current_layout,
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: pending.selected_before,
            selected_after: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: pending.dirty_before,
            dirty_after: self.tabs[i].dirty,
            active_layer: None,
            structure: Some(StructureSnapshot::DimStyles(entries)),
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: pending.label,
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    /// Opens an undo step over the layout objects (their page setups and
    /// limits). Pair with [`Self::commit_layout_undo`].
    pub(super) fn begin_layout_undo(
        &mut self,
        i: usize,
        label: impl Into<String>,
    ) -> PendingObjectDelta {
        self.finish_pending_history(i);
        PendingObjectDelta {
            label: label.into(),
            current_layout: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: self.tabs[i].dirty,
            before: self.layout_object_state(i),
        }
    }

    /// Closes the step opened by [`Self::begin_layout_undo`]: one undo entry for
    /// every layout object that changed.
    pub(super) fn commit_layout_undo(&mut self, i: usize, pending: PendingObjectDelta) {
        let after = self.layout_object_state(i);
        self.commit_object_entries(i, pending, after);
    }

    fn layout_object_state(
        &self,
        i: usize,
    ) -> FxHashMap<Handle, codec::objects::ObjectType> {
        use codec::objects::ObjectType;
        self.tabs[i]
            .scene
            .document
            .objects
            .iter()
            .filter(|(_, object)| matches!(object, ObjectType::Layout(_)))
            .map(|(handle, object)| (*handle, object.clone()))
            .collect()
    }

    /// One undo step for the object changes from `pending.before` to `after`.
    fn commit_object_entries(
        &mut self,
        i: usize,
        pending: PendingObjectDelta,
        after: FxHashMap<Handle, codec::objects::ObjectType>,
    ) {
        let mut handles: HashSet<Handle> = pending.before.keys().copied().collect();
        handles.extend(after.keys().copied());
        let entries: Vec<_> = handles
            .into_iter()
            .filter_map(|handle| {
                let before = pending.before.get(&handle).cloned();
                let after = after.get(&handle).cloned();
                (before != after).then_some(ObjectEntryDelta {
                    handle,
                    before,
                    after,
                })
            })
            .collect();
        if entries.is_empty() {
            return;
        }
        let delta = DeltaSnapshot {
            entities: Vec::new(),
            current_layout_before: pending.current_layout,
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: pending.selected_before,
            selected_after: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before: pending.dirty_before,
            dirty_after: self.tabs[i].dirty,
            active_layer: None,
            structure: Some(StructureSnapshot::Objects(entries)),
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: pending.label,
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    pub(super) fn commit_style_undo(
        &mut self,
        i: usize,
        before: super::style_ops::StyleStateSnapshot,
        after: super::style_ops::StyleStateSnapshot,
        dirty_before: bool,
        // Entities a rename renamed: (handle, image before, image after).
        entities: Vec<(Handle, Option<Arc<EntityType>>, Option<Arc<EntityType>>)>,
    ) {
        if before == after {
            return;
        }
        self.finish_pending_history(i);
        let (text_names, dim_names, object_handles) = after.changed_keys(&before);
        let delta = DeltaSnapshot {
            entities,
            current_layout_before: self.tabs[i].scene.current_layout.clone(),
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: self.tabs[i].scene.selected.iter().copied().collect(),
            selected_after: self.tabs[i].scene.selected.iter().copied().collect(),
            dirty_before,
            dirty_after: true,
            active_layer: None,
            structure: Some(StructureSnapshot::Styles {
                before,
                after,
                text_names,
                dim_names,
                object_handles,
            }),
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: "STYLE".to_string(),
        };
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    /// Dimension copies still need a full snapshot because they clone a fresh
    /// anonymous `*D` block record. Complete group copies record their exact
    /// Group/dictionary object entries and remain delta-safe.
    ///
    /// A copy of an annotative object also adds its own annotation contexts
    /// (dictionaries and per-scale leaves) outside the entity delta, so those
    /// copies take the structure image too. The check covers the entities a
    /// copy takes, including a leader's annotation.
    pub(super) fn delta_copy_safe(&self, i: usize, handles: &[Handle]) -> bool {
        let scene = &self.tabs[i].scene;
        let doc = &scene.document;
        scene
            .handles_expanded_for_viewport_boundaries(handles)
            .iter()
            .all(|h| {
                !matches!(doc.get_entity(*h), Some(EntityType::Dimension(_)))
                    && crate::scene::annotative::annotation_scale_handles_for_entity(doc, *h)
                        .is_empty()
            })
    }

    /// Erase records any affected Group/object dictionary entries alongside the
    /// entity before-images, so it needs no whole-structure snapshot. A
    /// dimension with an anonymous `*D` block also takes that block record with
    /// it, which only a structure image can restore.
    pub(super) fn delta_erase_safe(&self, i: usize, handles: &[Handle]) -> bool {
        let doc = &self.tabs[i].scene.document;
        !handles.iter().any(|h| {
            matches!(
                doc.get_entity(*h),
                Some(EntityType::Dimension(dimension))
                    if crate::modules::draw::modify::explode::is_anonymous_dimension_block(
                        &dimension.base().block_name
                    )
            )
        })
    }

    /// Add is delta-safe when its layer and XData application IDs already exist
    /// and it creates no block records.
    pub(super) fn delta_add_safe(&self, i: usize, entity: &EntityType) -> bool {
        if matches!(entity, EntityType::Block(_) | EntityType::BlockEnd(_))
            || matches!(
                entity,
                EntityType::Extended(extended) if matches!(
                    extended.data,
                    codec::entities::ExtendedEntityData::SectionObject(_)
                )
            )
        {
            return false;
        }
        let layer = entity.common().layer.clone();
        let doc = &self.tabs[i].scene.document;
        let layer_exists = layer.trim().is_empty() || doc.layers.contains(&layer);
        let app_ids_exist = entity
            .common()
            .extended_data
            .records()
            .iter()
            .all(|record| {
                record.application_name.trim().is_empty()
                    || doc.app_ids.contains(&record.application_name)
            });
        layer_exists && app_ids_exist
    }

    /// Close the delta transaction opened by [`OpenCADStudio::begin_undo`]:
    /// harvests the recorded before-images, pairs each with the entity's current
    /// (after) state, and pushes a symmetric [`DeltaSnapshot`] onto the undo
    /// stack. Called after the command's mutations (and after `dirty`/selection
    /// reach their final values).
    pub(super) fn commit_undo_delta(&mut self, i: usize, pending: PendingDelta) {
        self.close_undo_delta(i, pending, false);
    }

    /// Closes the delta transaction opened by [`OpenCADStudio::begin_undo`] by taking
    /// back everything it recorded, keeping no step on either stack. For a command
    /// that failed after it had already changed the drawing; the caller reports why.
    pub(super) fn rollback_undo_delta(&mut self, i: usize, pending: PendingDelta) {
        self.close_undo_delta(i, pending, true);
    }

    fn close_undo_delta(&mut self, i: usize, pending: PendingDelta, rollback: bool) {
        // Constraints that cannot hold the edit refuse it (K5-001): the whole
        // recorded edit is rolled back below and no undo step is kept.
        let parametric = self.tabs[i].scene.take_parametric_solve_refusal();
        let structural = self.tabs[i].scene.take_structural_follow_refusal();
        let refused = parametric.or(structural);
        // A dimension left out for want of a value is reported; the edit stands.
        let parametric_notice = self.tabs[i].scene.take_parametric_solve_notice();
        let structural_notices = self.tabs[i].scene.take_structural_follow_notices();
        if refused.is_none() && !rollback {
            if let Some(notice) = parametric_notice {
                self.command_line.push_error(&notice);
            }
            for notice in structural_notices {
                self.command_line.push_error(&notice);
            }
        }
        let Some(rec) = self.tabs[i].scene.take_undo_recording() else {
            if let Some(message) = refused.as_deref() {
                self.command_line.push_error(message);
            }
            return;
        };
        if rec.is_empty()
            && pending.structure_before.as_ref().is_none_or(|before| {
                self.tabs[i].scene.document.structure_matches(before)
            })
        {
            // Nothing actually changed (e.g. every target was on a locked
            // layer). Leave the undo/redo stacks untouched.
            if let Some(message) = refused.as_deref() {
                self.command_line.push_error(message);
            }
            return;
        }
        // The predicate should have kept the command entity-only. If a primitive
        // still poisoned the recording, the step is recorded as it is in every
        // build (its entity part stays exact; a leaked layer, group or block
        // record will not revert), and the command line says so.
        if rec.is_poisoned() && pending.structure_before.is_none() {
            let message = crate::tf!(
                "{} changed drawing data that its undo does not restore; UNDO may be incomplete.",
                pending.label
            );
            self.command_line.push_error(&message);
        }
        let (entity_before, object_before, parametric_constraints_before, named_parameters_before) =
            rec.into_recorded_images();
        let entities: Vec<(Handle, Option<Arc<EntityType>>, Option<Arc<EntityType>>)> =
            entity_before
                .into_iter()
                .map(|(h, before)| {
                    let after = self.tabs[i].scene.document.get_entity_arc(h);
                    (h, before, after)
                })
                .collect();
        let objects: Vec<ObjectEntryDelta> = object_before
            .into_iter()
            .filter_map(|(handle, before)| {
                let after = self.tabs[i].scene.document.objects.get(&handle).cloned();
                (before != after).then_some(ObjectEntryDelta {
                    handle,
                    before,
                    after,
                })
            })
            .collect();
        let parametric_constraints: Vec<ParametricConstraintsEntryDelta> =
            parametric_constraints_before
                .into_iter()
                .filter_map(|(scope, before)| {
                    let after = self.tabs[i]
                        .scene
                        .parametric_constraint_set(scope)
                        .cloned()
                        .unwrap_or_else(|| {
                            crate::scene::parametric_constraints::ParametricConstraintSet::new(
                                scope,
                            )
                        });
                    (before.constraints != after.constraints).then_some(
                        ParametricConstraintsEntryDelta {
                            scope,
                            before,
                            after,
                        },
                    )
                })
                .collect();
        let named_parameters = named_parameters_before.and_then(|before| {
            let after = self.tabs[i].scene.named_parameters().clone();
            (before != after).then_some((before, after))
        });
        let selected_after = self.tabs[i].scene.selected.iter().copied().collect();
        let dirty_after = self.tabs[i].dirty;
        let mut structure = match pending.structure_before {
            None => None,
            Some(mut before_structure) => {
                let added_handles: Vec<Handle> = entities
                    .iter()
                    .filter_map(|(handle, before, after)| {
                        (before.is_none() && after.is_some()).then_some(*handle)
                    })
                    .collect();
                let document = &mut self.tabs[i].scene.document;
                codec::CadDocument::align_added_entity_structure(
                    &mut before_structure,
                    document,
                    &added_handles,
                );
                match structure_change(&mut before_structure, document) {
                    StructureChange::Unchanged => None,
                    StructureChange::Delta(delta) => Some(StructureSnapshot::Delta(delta)),
                    StructureChange::Refused => Some(StructureSnapshot::Full(before_structure)),
                }
            }
        };
        if structure.is_none() && !objects.is_empty() {
            structure = Some(StructureSnapshot::Objects(objects));
        }
        let mut delta = DeltaSnapshot {
            entities,
            current_layout_before: pending.current_layout,
            current_layout_after: self.tabs[i].scene.current_layout.clone(),
            selected_before: pending.selected_before,
            selected_after,
            dirty_before: pending.dirty_before,
            dirty_after,
            active_layer: None,
            structure,
            parametric_constraints,
            named_parameters,
            label: pending.label,
        };
        if let Some(message) = refused {
            self.roll_back_refused_edit(i, &mut delta, &message);
            return;
        }
        if rollback {
            self.roll_back_edit(i, &mut delta);
            return;
        }
        self.push_undo_entry(i, HistorySnapshot::Delta(Box::new(delta)));
    }

    /// Rolls a refused edit back to its before-images, keeping no step on
    /// either stack, and tells the user why (K5-001).
    fn roll_back_refused_edit(&mut self, i: usize, delta: &mut DeltaSnapshot, message: &str) {
        self.roll_back_edit(i, delta);
        self.command_line.push_error(message);
    }

    /// Rolls an edit back to its before-images, keeping no step on either stack.
    fn roll_back_edit(&mut self, i: usize, delta: &mut DeltaSnapshot) {
        let had_full = delta
            .structure
            .as_ref()
            .is_some_and(StructureSnapshot::is_full);
        let changes = self.apply_delta_state(i, delta, true);
        if had_full {
            self.restore_annotation_scale_from_header(i);
        }
        self.finish_history_apply(i, had_full, false, &changes);
    }

    /// Closes the step of an ERASE and keeps the object images it took out
    /// with its entities (solid history, section managers, settings), so OOPS
    /// can put them back with the entities. A step that kept a full structure
    /// image (an erased dimension with an anonymous block) keeps none, and OOPS
    /// restores the entities alone.
    pub(super) fn commit_erase_undo(&mut self, i: usize, pending: PendingDelta) {
        let revision = self.tabs[i].edit_revision;
        self.commit_undo_delta(i, pending);
        let pushed = self.tabs[i].edit_revision != revision;
        self.tabs[i].oops_objects = match self.tabs[i].history.undo_stack.last() {
            Some(HistorySnapshot::Delta(delta)) if pushed => match &delta.structure {
                Some(StructureSnapshot::Objects(entries)) => entries
                    .iter()
                    .filter_map(|entry| Some((entry.handle, entry.before.clone()?)))
                    .collect(),
                _ => Vec::new(),
            },
            _ => Vec::new(),
        };
    }

    /// Commit a grip drag that edited dimensions with baked `*D` blocks. A live
    /// grip step only clears each dimension's block reference, so the block
    /// records and their sub-entities are still in the drawing here. They are
    /// removed now, inside the same undo step, so one undo brings the whole
    /// block back.
    pub(in crate::app) fn commit_grip_dim_block_history(
        &mut self,
        i: usize,
        before: Vec<(Handle, EntityType)>,
        dim_blocks: Vec<(Handle, String)>,
        dirty_before: bool,
        object_before: Vec<(Handle, codec::objects::ObjectType)>,
    ) {
        // The drag already wrote these objects (a dimension's annotation leaves).
        // The structure image must hold their pre-drag state, so it is taken with
        // the originals in place and the dragged state is put back afterwards.
        let dragged: Vec<(Handle, Option<codec::objects::ObjectType>)> = object_before
            .iter()
            .map(|(handle, _)| (*handle, self.tabs[i].scene.document.objects.get(handle).cloned()))
            .collect();
        for (handle, original) in &object_before {
            self.tabs[i].scene.document.objects.insert(*handle, original.clone());
        }
        let pending = self.begin_undo(i, "GRIP", before.len(), false);
        for (handle, object) in dragged {
            match object {
                Some(object) => {
                    self.tabs[i].scene.document.objects.insert(handle, object);
                }
                None => {
                    self.tabs[i].scene.document.objects.remove(&handle);
                }
            }
        }
        let Some(mut pending) = pending else {
            return;
        };
        pending.dirty_before = dirty_before;
        for (handle, original) in before {
            self.tabs[i]
                .scene
                .record_undo_before(handle, Some(Arc::new(original)));
        }
        for (handle, block_name) in dim_blocks {
            if let Some(EntityType::Dimension(dimension)) =
                self.tabs[i].scene.document.get_entity_mut(handle)
            {
                dimension.base_mut().block_name = block_name;
            }
            self.tabs[i].scene.invalidate_dim_block_recorded(handle);
        }
        self.commit_undo_delta(i, pending);
    }

    /// Validate all requested path replays before changing the model or stacks.
    /// Both images carry the allocator high-water, including an image retained
    /// while the entity is absent, so deletion/redo cannot revive retired IDs.
    fn prepare_history_path_images(
        &mut self,
        i: usize,
        steps: usize,
        undo: bool,
    ) -> Result<Vec<Vec<PathHistoryImages>>, String> {
        let pending = self.prepare_pending_history_entry(i);
        let entries: Vec<&HistorySnapshot> = if undo {
            pending.iter().chain(self.tabs[i].history.undo_stack.iter().rev()).take(steps).collect()
        } else if pending.is_some() {
            Vec::new() // committing a changed pending edit clears redo
        } else {
            self.tabs[i].history.redo_stack.iter().rev().take(steps).collect()
        };
        let mut prepared = Vec::with_capacity(entries.len());
        for entry in entries {
            let mut rows = Vec::new();
            if let HistorySnapshot::Delta(delta) = entry {
                for (index, (handle, before, after)) in delta.entities.iter().enumerate() {
                    let live = self.tabs[i].scene.document.get_entity_arc(*handle);
                    let images = [live.as_deref(), before.as_deref(), after.as_deref()];
                    let owns_identity = images.iter().flatten().any(|image| image.common().extended_data
                        .get_record(codec::entities::PATH_ID_XDATA_APPLICATION).is_some());
                    if !owns_identity { continue; }
                    let is_path = |image: &&EntityType| matches!(image,
                        EntityType::LwPolyline(_) | EntityType::Polyline2D(_));
                    let Some(first) = images.iter().flatten().copied().find(is_path) else { continue; };
                    let mut floor = first.clone();
                    for image in images.iter().flatten().copied().filter(is_path) {
                        codec::entities::preserve_path_allocation(image, &mut floor)
                            .map_err(|error| format!("Path {handle:?}: {error}"))?;
                    }
                    let normalize = |image: &Option<Arc<EntityType>>| -> Result<Option<Arc<EntityType>>, String> {
                        let Some(image) = image else { return Ok(None); };
                        if !matches!(image.as_ref(), EntityType::LwPolyline(_) | EntityType::Polyline2D(_)) {
                            return Ok(Some(Arc::clone(image)));
                        }
                        let mut target = image.as_ref().clone();
                        codec::entities::preserve_path_allocation(&floor, &mut target)?;
                        if let Some(app) = self.tabs[i].scene.document.app_ids.get(codec::entities::PATH_ID_XDATA_APPLICATION) {
                            target.common_mut().extended_data.raw_dwg_eed.retain(|(owner, _)| *owner != app.handle.value());
                        }
                        Ok(Some(Arc::new(target)))
                    };
                    rows.push(PathHistoryImages { index, before: normalize(before)?, after: normalize(after)? });
                }
            }
            prepared.push(rows);
        }
        Ok(prepared)
    }

    /// Apply one side of a delta entry in place: `undo` restores each entity's
    /// before-image, `!undo` (redo) its after-image. `None` on the chosen side
    /// means the entity is absent there (erase it). Reports the exact touched
    /// handles through `bump_entities` so the incremental caches patch per-handle
    /// — no full re-tessellation, no `populate_*` document walk.
    fn apply_delta_state(
        &mut self,
        i: usize,
        d: &mut DeltaSnapshot,
        undo: bool,
    ) -> Vec<(Handle, crate::scene::ChangeKind)> {
        let handle_floor = self.tabs[i].scene.document.header.handle_seed
            .max(self.tabs[i].scene.document.next_handle());
        let path_app = self.tabs[i].scene.document.app_ids
            .get(codec::entities::PATH_ID_XDATA_APPLICATION).cloned();
        let mut layer_visibility = Vec::new();
        // Install the chosen side of every entity image. Derived-cache, geometry
        // and UI invalidation are deferred until every requested undo/redo step
        // has been applied.
        if let Some(structure) = d.structure.as_mut() {
            match structure {
                StructureSnapshot::Full(stored) => {
                    let inverse = self.tabs[i]
                        .scene
                        .document
                        .swap_structure(std::mem::replace(stored, codec::CadDocument::new()));
                    *stored = inverse;
                    self.tabs[i].scene.invalidate_dependency_index();
                    self.tabs[i].scene.bump_layout_epoch();
                    self.tabs[i].scene.bump_scale_epoch();
                    self.tabs[i].scene.bump_ucs_epoch();
                }
                StructureSnapshot::Layers(entries) => {
                    let mut restyled = Vec::new();
                    for entry in entries {
                        if entry
                            .before
                            .as_ref()
                            .zip(entry.after.as_ref())
                            .is_some_and(|(before, after)| {
                                Self::layer_change_is_visibility_only(before, after)
                            })
                        {
                            layer_visibility.push(entry.name.clone());
                        } else {
                            restyled.push(entry.name.clone());
                        }
                        let value = if undo {
                            entry.before.clone()
                        } else {
                            entry.after.clone()
                        };
                        if let Some(layer) = value {
                            self.tabs[i].scene.document.layers.add_or_replace(layer);
                        } else {
                            self.tabs[i].scene.document.layers.remove(&entry.name);
                        }
                    }
                    if !restyled.is_empty() {
                        self.tabs[i].scene.invalidate_layer_dependencies(&restyled);
                    }
                }
                StructureSnapshot::TextStyles(entries) => {
                    let names: Vec<String> =
                        entries.iter().map(|entry| entry.name.clone()).collect();
                    for entry in entries {
                        let value = if undo {
                            entry.before.clone()
                        } else {
                            entry.after.clone()
                        };
                        if let Some(style) = value {
                            self.tabs[i]
                                .scene
                                .document
                                .text_styles
                                .add_or_replace(style);
                        } else {
                            self.tabs[i].scene.document.text_styles.remove(&entry.name);
                        }
                    }
                    for name in names {
                        self.tabs[i].scene.invalidate_text_style_dependencies(&name);
                    }
                }
                StructureSnapshot::DimStyles(entries) => {
                    let names: Vec<String> =
                        entries.iter().map(|entry| entry.name.clone()).collect();
                    for entry in entries {
                        let value = if undo {
                            entry.before.clone()
                        } else {
                            entry.after.clone()
                        };
                        if let Some(style) = value {
                            self.tabs[i].scene.document.dim_styles.add_or_replace(style);
                        } else {
                            self.tabs[i].scene.document.dim_styles.remove(&entry.name);
                        }
                    }
                    for name in names {
                        self.tabs[i].scene.invalidate_dim_style_dependencies(&name);
                    }
                }
                StructureSnapshot::Objects(entries) => {
                    let mut layout_touched = false;
                    let mut scale_touched = false;
                    for entry in entries {
                        if matches!(entry.before, Some(codec::objects::ObjectType::Group(_)))
                            || matches!(entry.after, Some(codec::objects::ObjectType::Group(_)))
                        {
                            self.tabs[i].scene.invalidate_group_expansion();
                        }
                        let value = if undo {
                            entry.before.clone()
                        } else {
                            entry.after.clone()
                        };
                        // Either direction can add/remove a layout: undoing
                        // an insert removes it (`before` is `None`), redoing
                        // re-inserts it — so both sides must be inspected.
                        layout_touched |= matches!(
                            entry.before,
                            Some(codec::objects::ObjectType::Layout(_))
                        ) || matches!(
                            entry.after,
                            Some(codec::objects::ObjectType::Layout(_))
                        );
                        scale_touched |= matches!(
                            entry.before,
                            Some(codec::objects::ObjectType::Scale(_))
                        ) || matches!(
                            entry.after,
                            Some(codec::objects::ObjectType::Scale(_))
                        );
                        if let Some(object) = value {
                            self.tabs[i]
                                .scene
                                .document
                                .objects
                                .insert(entry.handle, object);
                        } else {
                            self.tabs[i].scene.document.objects.remove(&entry.handle);
                        }
                    }
                    if layout_touched {
                        self.tabs[i].scene.bump_layout_epoch();
                    }
                    if scale_touched {
                        self.tabs[i].scene.bump_scale_epoch();
                    }
                }
                StructureSnapshot::Delta(delta) => {
                    // The same invalidations a full image gets: the records it
                    // restores are only reachable through the rebuilt caches.
                    apply_structure_delta(&mut self.tabs[i].scene.document, &**delta, undo);
                    self.tabs[i].scene.invalidate_dependency_index();
                    self.tabs[i].scene.bump_layout_epoch();
                    self.tabs[i].scene.bump_scale_epoch();
                    self.tabs[i].scene.bump_ucs_epoch();
                }
                StructureSnapshot::Styles {
                    before,
                    after,
                    text_names,
                    dim_names,
                    object_handles,
                } => {
                    let snapshot = if undo { before } else { after };
                    self.restore_style_state(i, snapshot);
                    self.tabs[i]
                        .scene
                        .invalidate_text_style_dependencies_many(text_names);
                    self.tabs[i]
                        .scene
                        .invalidate_dim_style_dependencies_many(dim_names);
                    self.tabs[i]
                        .scene
                        .invalidate_object_style_dependencies(object_handles);
                }
            }
        }
        // Undo restores geometry and relationships, while retired identities
        // stay reserved. A later edit must not acquire an abandoned ref's ID.
        self.tabs[i].scene.document.header.handle_seed = self.tabs[i]
            .scene.document.header.handle_seed.max(handle_floor);
        if let Some(app) = path_app {
            if !self.tabs[i].scene.document.app_ids.contains(&app.name) {
                self.tabs[i].scene.document.app_ids.add_or_replace(app);
            }
        }
        for (_, before, after) in &mut d.entities {
            for image in [before, after].into_iter().flatten() {
                if !matches!(image.as_ref(), EntityType::LwPolyline(_) | EntityType::Polyline2D(_)) {
                    continue;
                }
                if image.common().extended_data.get_record(codec::entities::PATH_ID_XDATA_APPLICATION).is_none() {
                    continue;
                }
                self.tabs[i].scene.ensure_app_id(codec::entities::PATH_ID_XDATA_APPLICATION);
                if let Some(app) = self.tabs[i].scene.document.app_ids.get(codec::entities::PATH_ID_XDATA_APPLICATION) {
                    Arc::make_mut(image).common_mut().extended_data.raw_dwg_eed.retain(|(owner, _)| *owner != app.handle.value());
                }
            }
        }
        let changes = self.tabs[i].scene.apply_entity_delta(&d.entities, undo);
        let scene = &mut self.tabs[i].scene;
        if !d.parametric_constraints.is_empty() {
            scene.bump_constraints_epoch();
        }
        for entry in &d.parametric_constraints {
            let value = if undo { &entry.before } else { &entry.after };
            *scene.parametric_constraint_set_mut(entry.scope) = value.clone();
        }
        if let Some((before, after)) = &d.named_parameters {
            scene.named_parameters = if undo { before } else { after }.clone();
        }
        let (sel, dirty) = if undo {
            (&d.selected_before, d.dirty_before)
        } else {
            (&d.selected_after, d.dirty_after)
        };
        let restored: HashSet<Handle> = sel
            .iter()
            .copied()
            .filter(|h| scene.document.get_entity(*h).is_some())
            .collect();
        scene.replace_selection(restored);
        if scene
            .hover_highlight
            .is_some_and(|handle| scene.document.get_entity(handle).is_none())
        {
            scene.set_hover_highlight(None);
        }
        // Entity deltas currently preserve the layout; direct assignment avoids
        // clearing layout render caches between steps and keeps future widened
        // deltas batchable.
        scene.current_layout = if undo {
            d.current_layout_before.clone()
        } else {
            d.current_layout_after.clone()
        };
        if !layer_visibility.is_empty() {
            scene.invalidate_layer_visibility(&layer_visibility);
        }
        if let Some((before, after)) = &d.active_layer {
            self.tabs[i].active_layer = if undo { before } else { after }.clone();
        }
        self.tabs[i].dirty = dirty;
        changes
    }

    fn apply_object_visibility_state(
        &mut self,
        i: usize,
        snapshot: &ObjectVisibilitySnapshot,
        undo: bool,
    ) {
        let (state, selected) = if undo {
            (&snapshot.before, &snapshot.selected_before)
        } else {
            (&snapshot.after, &snapshot.selected_after)
        };
        let scene = &mut self.tabs[i].scene;
        let mut affected = scene.object_isolation.hidden.clone();
        affected.extend(state.hidden.iter().copied());
        scene.object_isolation = state.clone();
        scene.replace_selection(
            selected
                .iter()
                .copied()
                .filter(|handle| scene.document.get_entity(*handle).is_some())
                .collect(),
        );
        let changes: Vec<_> = affected
            .into_iter()
            .map(|handle| (handle, crate::scene::ChangeKind::Modified))
            .collect();
        if !changes.is_empty() {
            scene.bump_entities(&changes);
        }
    }

    /// Perform the one expensive cache/UI synchronization required after a
    /// batch of history steps. Intermediate states are never rendered, so
    /// rebuilding them only multiplies latency.
    fn finish_history_apply(
        &mut self,
        i: usize,
        had_full: bool,
        layer_panel_changed: bool,
        changes: &[(Handle, crate::scene::ChangeKind)],
    ) {
        {
            let scene = &mut self.tabs[i].scene;
            if had_full {
                // One document walk per derived category and one geometry bump
                // for the final state. Unlike the old path, decoded images stay
                // cached instead of being immediately cleared.
                scene.rebuild_derived_caches();
            } else if !changes.is_empty() {
                use crate::scene::ChangeKind::{Added, Modified, Removed};
                let mut net: FxHashMap<Handle, crate::scene::ChangeKind> = FxHashMap::default();
                for &(handle, kind) in changes {
                    match (net.get(&handle).copied(), kind) {
                        (None, kind) => {
                            net.insert(handle, kind);
                        }
                        (Some(Added), Removed) => {
                            net.remove(&handle);
                        }
                        (Some(Added), _) => {}
                        (Some(Removed), Added) => {
                            net.insert(handle, Modified);
                        }
                        (Some(Modified), Removed) => {
                            net.insert(handle, Removed);
                        }
                        (Some(Removed), _) | (Some(Modified), _) => {}
                    }
                }
                let final_changes: Vec<_> = net.into_iter().collect();
                for &(handle, _) in &final_changes {
                    scene.reseed_derived_caches(handle);
                }
                if !final_changes.is_empty() {
                    if scene.changes_touch_block_definition(&final_changes) {
                        // A block-local delta changes the assembled definition
                        // consumed by every INSERT (including nested blocks).
                        // Replaying only the child handle leaves those cached
                        // references visually stale after BEDIT closes.
                        scene.bump_geometry();
                    } else {
                        scene.bump_entities_after_parametric_solve(&final_changes);
                    }
                }
            }
            scene.sync_native_parametric_graph();
            scene.clear_preview_wire();
        }
        // UCS state is cached separately from its persisted header/viewport
        // fields. History may just have restored those fields, so adopt them
        // before drawing the icon/grid or accepting the next coordinate.
        self.tabs[i].refresh_active_ucs();
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
        self.tabs[i].active_grip = None;
        if layer_panel_changed {
            let doc_layers = self.tabs[i].scene.document.layers.clone();
            let vp_info = self.tabs[i].scene.viewport_list();
            self.tabs[i]
                .layers
                .sync_with_viewports(&doc_layers, vp_info);
            self.sync_ribbon_layers();
        }
        self.refresh_properties();
    }

    /// Undo `steps` operations of the active tab (a closed group counts as one)
    /// for Ctrl+Z and the internal callers. Reports what was undone; a group is
    /// named GROUP followed by its entries, as the typed UNDO does.
    pub(super) fn undo_steps(&mut self, steps: usize) {
        let i = self.active_tab;
        let (labels, stop) = self.undo_units(i, steps, 0);
        match labels.as_slice() {
            [] => {}
            [only] => self
                .command_line
                .push_output(crate::tf!("Undo: {only}", only = only).as_ref()),
            many => self.command_line.push_output(&many.join(" ")),
        }
        match stop {
            UndoStop::Empty => self
                .command_line
                .push_info(crate::t!("Nothing to undo.").as_ref()),
            UndoStop::Barrier => self.push_group_barrier(),
            UndoStop::Floor if self.tabs[i].history.xref_floor > 0 => self.command_line.push_info(
                crate::t!(
                    "Undo stops at the REFEDIT Save that wrote an xref's file; undo cannot restore that file."
                )
                .as_ref(),
            ),
            UndoStop::Done | UndoStop::Floor => {}
        }
    }

    /// Redo `steps` operations of the active tab (a group counts as one).
    pub(super) fn redo_steps(&mut self, steps: usize) {
        let i = self.active_tab;
        if self.tabs[i].history.redo_stack.is_empty() {
            self.command_line
                .push_info(crate::t!("Nothing to redo.").as_ref());
            return;
        }
        let labels = self.redo_units(i, steps);
        if let Some(last) = labels.last() {
            self.command_line
                .push_output(crate::tf!("Redo: {last}", last = last).as_ref());
        }
    }

    pub(super) fn undo_active_tab(&mut self) {
        self.undo_steps(1);
    }

    pub(super) fn redo_active_tab(&mut self) {
        self.redo_steps(1);
    }

    /// Undo `steps` raw entries from the top of the undo stack in one pass. A
    /// group is never taken here (see [`Self::undo_units`]). Returns the labels
    /// of the entries undone, oldest undo first; empty when none were.
    fn undo_raw(&mut self, i: usize, steps: usize) -> Vec<String> {
        let pending_path_add = self.tabs[i]
            .active_grip
            .as_ref()
            .is_some_and(|grip| self.active_grip_is_pending_path_add(grip));
        if pending_path_add {
            self.cancel_active_grip_edit();
        }
        let prepared = match self.prepare_history_path_images(i, steps, true) {
            Ok(prepared) => prepared,
            Err(error) => { self.command_line.push_error(&format!("Undo: {error}")); return Vec::new(); }
        };
        self.finish_pending_history(i);
        let available = self.tabs[i].history.undo_stack.len();
        let steps = steps.min(available);
        if steps == 0 {
            return Vec::new();
        }

        let mut labels = Vec::new();
        let mut had_full = false;
        let mut layer_panel_changed = false;
        let mut changes = Vec::new();
        for step in 0..steps {
            let snapshot_index = self.tabs[i].history.undo_stack.len().saturating_sub(1);
            let consumed_local_line_delta = self.tabs[i]
                .history
                .line_group
                .as_ref()
                .is_some_and(|group| {
                    snapshot_index >= group.start_undo_index
                        && self.tabs[i]
                            .history
                            .undo_stack
                            .get(snapshot_index)
                            .is_some_and(|snapshot| is_grouped_run(snapshot.label()))
                });
            if matches!(self.tabs[i].history.undo_stack.last(), Some(HistorySnapshot::Group(_))) {
                break;
            }
            let Some(mut snapshot) = self.tabs[i].history.undo_stack.pop() else {
                break;
            };
            if let HistorySnapshot::Delta(delta) = &mut snapshot {
                if let Some(rows) = prepared.get(step) {
                    for row in rows {
                        if let Some((_, before, after)) = delta.entities.get_mut(row.index) {
                            *before = row.before.clone(); *after = row.after.clone();
                        }
                    }
                }
            }
            labels.push(snapshot.label().to_string());
            match snapshot {
                HistorySnapshot::Group(members) => {
                    // A group is taken by undo_units; a raw pass never pops one.
                    self.tabs[i].history.undo_stack.push(HistorySnapshot::Group(members));
                }
                HistorySnapshot::Delta(mut d) => {
                    // Symmetric: undo applies the before side, then the same
                    // delta rides to the redo stack (it still holds the after
                    // side) — no current-state capture needed.
                    layer_panel_changed |= d.structure.as_ref().is_some_and(|structure| {
                        matches!(
                            structure,
                            StructureSnapshot::Full(_)
                                | StructureSnapshot::Delta(_)
                                | StructureSnapshot::Layers(_)
                        )
                    }) || d.active_layer.is_some()
                        || d.entities.iter().any(|(_, before, after)| {
                            before
                                .as_deref()
                                .is_some_and(|entity| matches!(entity, EntityType::Viewport(_)))
                                || after
                                    .as_deref()
                                    .is_some_and(|entity| matches!(entity, EntityType::Viewport(_)))
                        });
                    had_full |= d.structure.as_ref().is_some_and(StructureSnapshot::is_full);
                    changes.extend(self.apply_delta_state(i, &mut d, true));
                    if !consumed_local_line_delta {
                        self.tabs[i]
                            .history
                            .redo_stack
                            .push(HistorySnapshot::Delta(d));
                    }
                }
                HistorySnapshot::ObjectVisibility(v) => {
                    self.apply_object_visibility_state(i, &v, true);
                    if !consumed_local_line_delta {
                        self.tabs[i]
                            .history
                            .redo_stack
                            .push(HistorySnapshot::ObjectVisibility(v));
                    }
                }
            }
        }
        if had_full {
            self.restore_annotation_scale_from_header(i);
        }
        self.sync_dirty_with_saved_point(i);
        self.tabs[i].edit_revision = self.tabs[i].edit_revision.wrapping_add(1);
        self.finish_history_apply(i, had_full, layer_panel_changed, &changes);
        labels
    }

    /// Redo `steps` raw entries from the top of the redo stack in one pass. A
    /// group is never taken here (see [`Self::redo_units`]). Returns the labels
    /// of the entries redone, in redo order; empty when none were.
    fn redo_raw(&mut self, i: usize, steps: usize) -> Vec<String> {
        let prepared = match self.prepare_history_path_images(i, steps, false) {
            Ok(prepared) => prepared,
            Err(error) => { self.command_line.push_error(&format!("Redo: {error}")); return Vec::new(); }
        };
        self.finish_pending_history(i);
        let available = self.tabs[i].history.redo_stack.len();
        let steps = steps.min(available);
        if steps == 0 {
            return Vec::new();
        }

        let mut labels = Vec::new();
        let mut had_full = false;
        let mut layer_panel_changed = false;
        let mut changes = Vec::new();
        for step in 0..steps {
            if matches!(self.tabs[i].history.redo_stack.last(), Some(HistorySnapshot::Group(_))) {
                break;
            }
            let Some(mut snapshot) = self.tabs[i].history.redo_stack.pop() else {
                break;
            };
            if let HistorySnapshot::Delta(delta) = &mut snapshot {
                if let Some(rows) = prepared.get(step) {
                    for row in rows {
                        if let Some((_, before, after)) = delta.entities.get_mut(row.index) {
                            *before = row.before.clone(); *after = row.after.clone();
                        }
                    }
                }
            }
            labels.push(snapshot.label().to_string());
            match snapshot {
                HistorySnapshot::Group(members) => {
                    // A group is taken by redo_units; a raw pass never pops one.
                    self.tabs[i].history.redo_stack.push(HistorySnapshot::Group(members));
                }
                HistorySnapshot::Delta(mut d) => {
                    layer_panel_changed |= d.structure.as_ref().is_some_and(|structure| {
                        matches!(
                            structure,
                            StructureSnapshot::Full(_)
                                | StructureSnapshot::Delta(_)
                                | StructureSnapshot::Layers(_)
                        )
                    }) || d.active_layer.is_some()
                        || d.entities.iter().any(|(_, before, after)| {
                            before
                                .as_deref()
                                .is_some_and(|entity| matches!(entity, EntityType::Viewport(_)))
                                || after
                                    .as_deref()
                                    .is_some_and(|entity| matches!(entity, EntityType::Viewport(_)))
                        });
                    had_full |= d.structure.as_ref().is_some_and(StructureSnapshot::is_full);
                    changes.extend(self.apply_delta_state(i, &mut d, false));
                    self.tabs[i]
                        .history
                        .undo_stack
                        .push(HistorySnapshot::Delta(d));
                }
                HistorySnapshot::ObjectVisibility(v) => {
                    self.apply_object_visibility_state(i, &v, false);
                    self.tabs[i]
                        .history
                        .undo_stack
                        .push(HistorySnapshot::ObjectVisibility(v));
                }
            }
        }
        if had_full {
            self.restore_annotation_scale_from_header(i);
        }
        self.sync_dirty_with_saved_point(i);
        self.tabs[i].edit_revision = self.tabs[i].edit_revision.wrapping_add(1);
        self.finish_history_apply(i, had_full, layer_panel_changed, &changes);
        labels
    }

    /// The model-space annotation scale comes from CANNOSCALEVALUE and the
    /// drawing units, by the rule the open path applies. A restored structure
    /// image brings those header values back, so the scale is derived from them
    /// again. This also undoes DWGUNITS, which converts the scale in the scene.
    fn restore_annotation_scale_from_header(&mut self, i: usize) {
        let scene = &mut self.tabs[i].scene;
        let cannoscale_value = scene.document.header.annotation_scale_value;
        let unit_factor = scene.annotation_scale_unit_factor();
        let scale = if cannoscale_value > 1e-9 {
            ((1.0 / cannoscale_value) / unit_factor) as f32
        } else {
            (1.0 / unit_factor) as f32
        };
        if scale != scene.annotation_scale {
            scene.annotation_scale = scale;
            scene.invalidate_annotation_dependencies();
        }
    }

    /// Undo up to `steps` operations from the top of the undo stack, a closed
    /// group counting as one. Stops at `floor` (the Mark), or at the start of a
    /// BEgin group that is still open, which UNDO does not go past. Returns the
    /// labels undone and why the pass stopped.
    pub(super) fn undo_units(&mut self, i: usize, steps: usize, floor: usize) -> (Vec<String>, UndoStop) {
        // A re-armed Add Vertex copy ends with its session, which closes the
        // session's undo group; close it before the top entry is classified.
        let pending_path_add = self.tabs[i]
            .active_grip
            .as_ref()
            .is_some_and(|grip| self.active_grip_is_pending_path_add(grip));
        if pending_path_add {
            self.cancel_active_grip_edit();
        }
        self.finish_pending_history(i);
        if self.tabs[i].history.undo_stack.is_empty() {
            return (Vec::new(), UndoStop::Empty);
        }
        // A REFEDIT Save that wrote an xref's file is a floor no undo passes.
        let floor = floor.max(self.tabs[i].history.xref_floor);
        let mut labels = Vec::new();
        let mut stop = UndoStop::Done;
        let mut remaining = steps;
        while remaining > 0 {
            let len = self.tabs[i].history.undo_stack.len();
            if self.tabs[i].history.group_open.is_some_and(|start| len <= start) {
                stop = UndoStop::Barrier;
                break;
            }
            if len <= floor {
                stop = UndoStop::Floor;
                break;
            }
            let grouped = matches!(
                self.tabs[i].history.undo_stack.last(),
                Some(HistorySnapshot::Group(_))
            );
            let undone = if grouped {
                self.undo_group_unit(i)
            } else {
                self.undo_raw(i, 1)
            };
            if undone.is_empty() {
                break;
            }
            labels.extend(undone);
            remaining -= 1;
        }
        self.clamp_history_marks(i);
        // An Undo that takes back a LAYISO leaves no isolation for LAYUNISO to restore.
        self.prune_layer_isolation(i);
        (labels, stop)
    }

    /// Undo one closed group as a unit, with Auto on or off (AutoCAD undoes a
    /// closed BEgin/End group as one operation: GUI with Auto on, headless with
    /// Auto off). Its entries are undone together and kept on the redo stack as
    /// one group. Returns "GROUP" and the labels of its entries, or nothing when
    /// it could not be undone.
    fn undo_group_unit(&mut self, i: usize) -> Vec<String> {
        let Some(HistorySnapshot::Group(members)) = self.tabs[i].history.undo_stack.pop() else {
            return Vec::new();
        };
        let count = members.len();
        self.tabs[i].history.undo_stack.extend(members);
        let undone = self.undo_raw(i, count);
        let history = &mut self.tabs[i].history;
        if undone.len() == count {
            // The redo stack holds the members now, the first one on top.
            let members: Vec<HistorySnapshot> =
                (0..count).filter_map(|_| history.redo_stack.pop()).collect();
            history.redo_stack.push(HistorySnapshot::Group(members));
            let mut labels = vec!["GROUP".to_string()];
            labels.extend(undone);
            labels
        } else {
            // Nothing moved: the members are still on the undo stack, the last on top.
            let mut members: Vec<HistorySnapshot> =
                (0..count).filter_map(|_| history.undo_stack.pop()).collect();
            members.reverse();
            history.undo_stack.push(HistorySnapshot::Group(members));
            Vec::new()
        }
    }

    /// Redo up to `steps` operations from the top of the redo stack, a group
    /// counting as one. Returns the labels redone.
    pub(super) fn redo_units(&mut self, i: usize, steps: usize) -> Vec<String> {
        self.finish_pending_history(i);
        let mut labels = Vec::new();
        let mut remaining = steps;
        while remaining > 0 && !self.tabs[i].history.redo_stack.is_empty() {
            let grouped = matches!(
                self.tabs[i].history.redo_stack.last(),
                Some(HistorySnapshot::Group(_))
            );
            let redone = if grouped {
                self.redo_group_unit(i)
            } else {
                self.redo_raw(i, 1)
            };
            if redone.is_empty() {
                break;
            }
            labels.extend(redone);
            remaining -= 1;
        }
        labels
    }

    /// Redo one group as a unit, kept on the undo stack as one group again.
    fn redo_group_unit(&mut self, i: usize) -> Vec<String> {
        let Some(HistorySnapshot::Group(members)) = self.tabs[i].history.redo_stack.pop() else {
            return Vec::new();
        };
        let count = members.len();
        // The first member goes on top, so the redo pass takes it first.
        self.tabs[i]
            .history
            .redo_stack
            .extend(members.into_iter().rev());
        let redone = self.redo_raw(i, count);
        let history = &mut self.tabs[i].history;
        if redone.len() == count {
            // The undo stack holds the members now, the last one on top.
            let mut members: Vec<HistorySnapshot> =
                (0..count).filter_map(|_| history.undo_stack.pop()).collect();
            members.reverse();
            history.undo_stack.push(HistorySnapshot::Group(members));
            let mut labels = vec!["GROUP".to_string()];
            labels.extend(redone);
            labels
        } else {
            // Nothing moved: the members are still on the redo stack, the first on top.
            let members: Vec<HistorySnapshot> =
                (0..count).filter_map(|_| history.redo_stack.pop()).collect();
            history.redo_stack.push(HistorySnapshot::Group(members));
            Vec::new()
        }
    }

    /// Drop the Mark or an open BEgin when the undo stack no longer reaches it.
    fn clamp_history_marks(&mut self, i: usize) {
        let history = &mut self.tabs[i].history;
        let len = history.undo_stack.len();
        if history.mark.is_some_and(|mark| mark > len) {
            history.mark = None;
        }
        if history.group_open.is_some_and(|start| start > len) {
            history.group_open = None;
        }
    }

    /// The message AutoCAD gives when UNDO reaches the start of a group it may
    /// not undo through.
    pub(super) fn push_group_barrier(&mut self) {
        self.command_line.push_info("Start of Group encountered.");
        self.command_line
            .push_info("Must enter UNDO END to go back further.");
    }

    /// UNDO Mark: remember the top of the undo stack for Back.
    pub(super) fn set_undo_mark(&mut self, i: usize) {
        self.finish_pending_history(i);
        self.tabs[i].history.mark = Some(self.tabs[i].history.undo_stack.len());
    }

    /// UNDO Back: undo back to the Mark, which it then removes. With no Mark the
    /// whole undo history is undone.
    pub(super) fn undo_back_to_mark(&mut self, i: usize) {
        let mark = self.tabs[i].history.mark;
        let (labels, stop) = self.undo_units(i, usize::MAX, mark.unwrap_or(0));
        if !labels.is_empty() {
            self.command_line.push_output(&labels.join(" "));
        }
        match (mark, stop) {
            (_, UndoStop::Barrier) => self.push_group_barrier(),
            (Some(_), _) => {
                self.tabs[i].history.mark = None;
                self.command_line.push_info("Mark encountered");
            }
            (None, _) => self.push_group_barrier(),
        }
    }

    /// UNDO BEgin: start a group of the operations that follow it.
    pub(super) fn begin_undo_group(&mut self, i: usize) {
        self.finish_pending_history(i);
        if self.tabs[i].history.group_open.is_none() {
            self.tabs[i].history.group_open = Some(self.tabs[i].history.undo_stack.len());
        }
    }

    /// Whether an UNDO BEgin group is open on tab `i`.
    pub(super) fn undo_group_open(&self, i: usize) -> bool {
        self.tabs[i].history.group_open.is_some()
    }

    /// UNDO End: close the open group into one entry. Nothing happens when no
    /// group is open or it holds no operation.
    pub(super) fn end_undo_group(&mut self, i: usize) {
        self.finish_pending_history(i);
        let Some(start) = self.tabs[i].history.group_open.take() else {
            return;
        };
        let old_len = self.tabs[i].history.undo_stack.len();
        if start >= old_len {
            return;
        }
        let members: Vec<HistorySnapshot> =
            self.tabs[i].history.undo_stack.drain(start..).collect();
        let history = &mut self.tabs[i].history;
        history.undo_stack.push(HistorySnapshot::Group(members));
        history.saved = history.saved.after_splice(start, old_len, start + 1);
    }
}

/// Why an undo pass stopped short of its count.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) enum UndoStop {
    /// The undo stack was empty to begin with.
    Empty,
    /// The count was used up.
    Done,
    /// The start of a BEgin group that is still open (no UNDO END yet): UNDO
    /// stops there and asks for UNDO END.
    Barrier,
    /// The Mark was reached.
    Floor,
}

pub(super) fn history_dropdown_labels(stack: &[HistorySnapshot]) -> Vec<String> {
    stack
        .iter()
        .rev()
        .map(|snapshot| snapshot.label().to_string())
        .collect()
}

#[cfg(test)]
mod path_replay_safety_tests {
    use super::*;

    #[test]
    fn malformed_path_history_refuses_undo_without_changing_model_or_history() {
        let mut app = OpenCADStudio::new_for_test();
        app.tabs[0].is_start = false;
        let handle = app.tabs[0].scene.add_entity(EntityType::LwPolyline(
            codec::entities::LwPolyline::from_points(vec![codec::types::Vector2::new(0.0,0.0), codec::types::Vector2::new(2.0,0.0)])));
        let mut updated = app.tabs[0].scene.document.get_entity(handle).unwrap().clone();
        if let EntityType::LwPolyline(path) = &mut updated { path.vertices[1].location.y = 3.0; }
        app.apply_checked_entity_updates(0, "Path edit", vec![updated]).unwrap();
        let HistorySnapshot::Delta(delta) = app.tabs[0].history.undo_stack.last_mut().unwrap() else { unreachable!() };
        let image = delta.entities[0].2.as_mut().unwrap();
        Arc::make_mut(image).common_mut().extended_data.upsert_record(
            codec::xdata::ExtendedDataRecord::new(codec::entities::PATH_ID_XDATA_APPLICATION));
        let before = app.tabs[0].scene.document.clone();
        let state = (app.tabs[0].dirty, app.tabs[0].edit_revision,
            app.tabs[0].scene.geometry_epoch, app.tabs[0].scene.selection_generation,
            app.tabs[0].history.undo_stack.len(), app.tabs[0].history.redo_stack.len());
        app.undo_steps(1);
        assert!(app.tabs[0].scene.document == before);
        assert_eq!((app.tabs[0].dirty, app.tabs[0].edit_revision,
            app.tabs[0].scene.geometry_epoch, app.tabs[0].scene.selection_generation,
            app.tabs[0].history.undo_stack.len(), app.tabs[0].history.redo_stack.len()), state);
    }
}

/// T5-A item 3: UNDO and MREDO answer as AutoCAD does at their prompts, with
/// Mark and Back, and refuse what the history cannot yet do. Drawings are made
/// by LINE through its own point steps, so each is a real undo entry.
#[cfg(test)]
mod undo_command_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::{Message, OpenCADStudio};
    use crate::command::StepInput;
    use codec::{EntityType, Handle};
    use glam::DVec3;

    const PROMPT: &str =
        "Enter the number of operations to undo or [Auto/Control/BEgin/End/Mark/Back] <1>:";
    const REDO_PROMPT: &str = "Enter number of actions or [All/Last]:";

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    fn line_handles(app: &OpenCADStudio) -> Vec<Handle> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|e| matches!(e, EntityType::Line(_)))
            .map(|e| e.common().handle)
            .collect()
    }

    /// Draws one LINE with its own point steps and returns its handle.
    fn draw_line(app: &mut OpenCADStudio, from: (f64, f64), to: (f64, f64)) -> Handle {
        let before = line_handles(app);
        succeeds(app, |a| a.run_command_line("LINE"));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(from.0, from.1, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Point(DVec3::new(to.0, to.1, 0.0))));
        succeeds(app, |a| a.feed_command(StepInput::Escape));
        let after = line_handles(app);
        *after
            .iter()
            .find(|h| !before.contains(h))
            .expect("LINE drew one line")
    }

    fn live(app: &OpenCADStudio, handle: Handle) -> bool {
        let i = app.active_tab;
        app.tabs[i].scene.document.get_entity(handle).is_some()
    }

    fn type_text(app: &mut OpenCADStudio, text: &str) {
        succeeds(app, |a| a.feed_command(StepInput::Text(text.to_string())));
    }

    fn prompt(app: &OpenCADStudio) -> Option<String> {
        let i = app.active_tab;
        app.tabs[i].active_cmd.as_ref().map(|c| c.prompt())
    }

    fn messages(app: &OpenCADStudio) -> String {
        app.command_line.history_plain_text()
    }

    #[test]
    fn undo_asks_for_a_count_with_autocads_settings_and_prompt() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        assert!(
            messages(&app).contains("Current settings: Auto = On, Control = All"),
            "{}",
            messages(&app)
        );
        assert!(
            !messages(&app).contains("Combine = Yes") && !messages(&app).contains("Layer = Yes"),
            "the settings line claims options the history refuses: {}",
            messages(&app)
        );
        assert_eq!(prompt(&app).as_deref(), Some(PROMPT));
    }

    #[test]
    fn a_count_undoes_that_many_operations_and_names_each() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        let b = draw_line(&mut app, (0.0, 5.0), (10.0, 5.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "2");
        assert!(!live(&app, a) && !live(&app, b), "UNDO 2 left a line: {}", messages(&app));
        assert!(messages(&app).contains("LINE LINE"), "{}", messages(&app));
        assert!(prompt(&app).is_none(), "UNDO did not end after its count");
    }

    #[test]
    fn enter_undoes_one_operation() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        let b = draw_line(&mut app, (0.0, 5.0), (10.0, 5.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        assert!(live(&app, a), "Enter undid more than one operation: {}", messages(&app));
        assert!(!live(&app, b), "Enter did not undo the last operation: {}", messages(&app));
    }

    #[test]
    fn a_word_that_is_no_option_is_refused_and_the_prompt_stays() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        refused(
            &mut app,
            "Requires an integer between 1 and 32767, or option keyword.",
            |a| a.feed_command(StepInput::Text("LINE".to_string())),
        );
        assert!(live(&app, a), "a refused word undid an operation");
        assert_eq!(prompt(&app).as_deref(), Some(PROMPT));
    }

    #[test]
    fn mark_then_back_returns_to_the_mark_and_says_so() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "M");
        assert!(prompt(&app).is_none(), "Mark did not end UNDO");
        let b = draw_line(&mut app, (0.0, 5.0), (10.0, 5.0));
        let c = draw_line(&mut app, (0.0, 10.0), (10.0, 10.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "B");
        assert!(live(&app, a), "Back went past the mark");
        assert!(!live(&app, b) && !live(&app, c), "Back did not undo to the mark");
        assert!(messages(&app).contains("Mark encountered"), "{}", messages(&app));
    }

    #[test]
    fn back_without_a_mark_undoes_all_and_reports_the_start_of_the_history() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "B");
        assert!(!live(&app, a), "Back without a mark kept the line");
        assert!(
            messages(&app).contains("Start of Group encountered.")
                && messages(&app).contains("Must enter UNDO END to go back further."),
            "{}",
            messages(&app)
        );
    }

    /// Draws a group of two lines after a line `a` drawn before it: BEgin, two
    /// LINEs, END. Returns (a, b, c).
    fn closed_group_of_two(app: &mut OpenCADStudio) -> (Handle, Handle, Handle) {
        let a = draw_line(app, (0.0, 0.0), (10.0, 0.0));
        succeeds(app, |a| a.run_command_line("UNDO"));
        type_text(app, "BE");
        assert!(prompt(app).is_none(), "BEgin did not end UNDO");
        let b = draw_line(app, (0.0, 5.0), (10.0, 5.0));
        let c = draw_line(app, (0.0, 10.0), (10.0, 10.0));
        succeeds(app, |a| a.run_command_line("UNDO"));
        type_text(app, "E");
        assert!(prompt(app).is_none(), "End did not end UNDO");
        (a, b, c)
    }

    #[test]
    fn a_closed_begin_end_group_is_one_operation_with_auto_on() {
        // GUI (AutoCAD 2027, Auto On): UNDO 1 prints "GROUP LINE LINE".
        let mut app = fresh();
        let (a, b, c) = closed_group_of_two(&mut app);
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "1");
        assert!(!live(&app, b) && !live(&app, c), "UNDO 1 did not undo the closed group");
        assert!(live(&app, a), "the group undid an operation outside it");
        assert!(messages(&app).contains("GROUP LINE LINE"), "{}", messages(&app));
        assert!(
            !messages(&app).contains("Start of Group encountered."),
            "a closed group is not a barrier: {}",
            messages(&app)
        );
        // MREDO brings the group back as one step.
        succeeds(&mut app, |a| a.run_command_line("MREDO"));
        type_text(&mut app, "1");
        assert!(live(&app, b) && live(&app, c), "MREDO did not restore the group");
        assert!(live(&app, a));
    }

    #[test]
    fn a_closed_group_is_one_operation_with_auto_off_too() {
        let mut app = fresh();
        let (a, b, c) = closed_group_of_two(&mut app);
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "A");
        type_text(&mut app, "OFF");
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "1");
        assert!(!live(&app, b) && !live(&app, c), "Auto off did not undo the group");
        assert!(live(&app, a), "the group undid an operation outside it");
        assert!(messages(&app).contains("GROUP LINE LINE"), "{}", messages(&app));
    }

    #[test]
    fn ctrl_z_undoes_a_closed_group_as_one_and_names_it() {
        let mut app = fresh();
        let (a, b, c) = closed_group_of_two(&mut app);
        let _ = app.update(Message::Undo);
        assert!(!live(&app, b) && !live(&app, c), "Ctrl+Z did not undo the closed group");
        assert!(live(&app, a));
        assert!(messages(&app).contains("GROUP LINE LINE"), "{}", messages(&app));
    }

    #[test]
    fn an_open_begin_group_stops_undo_at_its_start() {
        // Headless AutoCAD 2027: BEgin without END, UNDO 3 undoes the two
        // LINEs of the open group, then "Start of Group encountered."
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "BE");
        let b = draw_line(&mut app, (0.0, 5.0), (10.0, 5.0));
        let c = draw_line(&mut app, (0.0, 10.0), (10.0, 10.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "3");
        assert!(!live(&app, b) && !live(&app, c), "UNDO 3 did not undo the open group");
        assert!(live(&app, a), "UNDO went past the start of the open group");
        assert!(
            messages(&app).contains("LINE LINE")
                && messages(&app).contains("Start of Group encountered.")
                && messages(&app).contains("Must enter UNDO END to go back further."),
            "{}",
            messages(&app)
        );
        assert!(prompt(&app).is_none(), "UNDO did not end after its count");
    }

    #[test]
    fn auto_asks_on_or_off_and_control_asks_for_its_option() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "A");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("Enter UNDO Auto mode [ON/OFF] <On>:")
        );
        type_text(&mut app, "OFF");
        assert!(prompt(&app).is_none(), "Auto did not end UNDO");
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        assert!(messages(&app).contains("Auto = Off"), "{}", messages(&app));
        type_text(&mut app, "C");
        assert_eq!(
            prompt(&app).as_deref(),
            Some("Enter an UNDO control option [All/None/One/Combine/Layer] <All>:")
        );
        type_text(&mut app, "ALL");
        assert!(prompt(&app).is_none(), "Control did not end UNDO");
    }

    #[test]
    fn a_control_option_the_history_cannot_do_is_refused_by_name() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "C");
        refused(&mut app, "UNDO control option None is not supported", |a| {
            a.feed_command(StepInput::Text("NONE".to_string()))
        });
    }

    #[test]
    fn mredo_redoes_by_count_and_says_when_everything_is_redone() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("UNDO"));
        type_text(&mut app, "1");
        assert!(!live(&app, a));
        succeeds(&mut app, |a| a.run_command_line("MREDO"));
        assert_eq!(prompt(&app).as_deref(), Some(REDO_PROMPT));
        type_text(&mut app, "1");
        assert!(live(&app, a), "MREDO 1 did not redo the line");
        assert!(
            messages(&app).contains("Everything has been redone"),
            "{}",
            messages(&app)
        );
    }

    #[test]
    fn mredo_with_nothing_undone_says_so() {
        let mut app = fresh();
        succeeds(&mut app, |a| a.run_command_line("MREDO"));
        assert_eq!(prompt(&app).as_deref(), Some(REDO_PROMPT), "MREDO reported before asking");
        type_text(&mut app, "L");
        assert!(messages(&app).contains("Nothing to redo"), "{}", messages(&app));
    }

    #[test]
    fn the_u_alias_undoes_one_at_once_without_asking() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        succeeds(&mut app, |a| a.run_command_line("U"));
        assert!(!live(&app, a), "U did not undo the line: {}", messages(&app));
        assert!(prompt(&app).is_none(), "U asked for a count");
    }

    #[test]
    fn the_undo_shortcut_still_undoes_one_at_once() {
        let mut app = fresh();
        let a = draw_line(&mut app, (0.0, 0.0), (10.0, 0.0));
        let _ = app.update(Message::Undo);
        assert!(!live(&app, a));
    }
}

#[cfg(test)]
mod undo_limit_tests {
    use super::OpenCADStudio;

    fn undo_len(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab].history.undo_stack.len()
    }

    fn memory_notices(app: &OpenCADStudio) -> usize {
        app.command_line
            .history
            .iter()
            .filter(|entry| entry.text.contains("memory limit"))
            .count()
    }

    #[test]
    fn undo_keeps_every_step_past_the_old_256_step_cap() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        for k in 0..300 {
            app.automation_op(&format!(r#"{{"op":"run","cmd":"CIRCLE {k},0 1"}}"#));
        }
        assert!(
            undo_len(&app) >= 300,
            "every step is kept: {}",
            undo_len(&app)
        );
        assert_eq!(
            memory_notices(&app),
            0,
            "the guard does not trim this history"
        );
    }

    #[test]
    fn the_memory_guard_drops_the_oldest_steps_and_says_so_once() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        for k in 0..4 {
            app.automation_op(&format!(r#"{{"op":"run","cmd":"CIRCLE {k},0 1"}}"#));
        }
        let keep = {
            let steps = &app.tabs[i].history.undo_stack;
            let n = steps.len();
            steps[n - 2].estimated_bytes() + steps[n - 1].estimated_bytes()
        };
        app.trim_history_within(i, keep);
        assert_eq!(undo_len(&app), 2, "the two newest steps fit the guard");
        assert_eq!(memory_notices(&app), 1, "the user is told once");

        app.trim_history_within(i, keep);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 9,0 1"}"#);
        app.trim_history_within(i, keep);
        assert_eq!(memory_notices(&app), 1, "later trims stay silent");
    }
}

/// Undo-safety proofs: the saved position of the drawing, copies of annotative
/// objects, OOPS of a solid with history, and the memory estimate of a full
/// structure image. Each drives the real owner (`automation_op`, the command
/// driver, `undo_steps`).
#[cfg(test)]
mod undo_safety_tests {
    use crate::app::test_outcome::succeeds;
    use super::OpenCADStudio;
    use crate::scene::annotative;
    use codec::entities::{Solid3D, Text};
    use codec::objects::{ObjectType, SolidHistoryBox, SolidHistoryOperation};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    fn fresh() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app
    }

    /// A real save through the automation route (the synchronous save path).
    fn save(app: &mut OpenCADStudio) {
        let path = std::env::temp_dir().join(format!(
            "ocs_save_point_{}_{}.dxf",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let p = path.to_string_lossy().replace('\\', "\\\\");
        let reply = app.automation_op(&format!(r#"{{"op":"save","path":"{p}"}}"#));
        assert_eq!(reply["ok"], true, "save failed: {reply}");
        assert!(!app.tabs[app.active_tab].dirty, "a save leaves the drawing clean");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn undo_past_the_save_point_marks_the_drawing_modified() {
        let mut app = fresh();
        let i = app.active_tab;
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 1"}"#);
        save(&mut app);
        app.undo_steps(1);
        assert!(app.tabs[i].dirty, "UNDO past the saved state leaves a modified drawing");
        app.redo_steps(1);
        assert!(!app.tabs[i].dirty, "REDO back to the saved state is clean again");
        app.undo_steps(1);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 5,0 1"}"#);
        assert!(app.tabs[i].history.redo_stack.is_empty(), "a new edit clears redo");
        assert!(
            app.tabs[i].dirty,
            "the saved state is unreachable now, so the drawing is modified"
        );
    }

    #[test]
    fn undo_back_to_an_unsaved_clean_drawing_is_clean() {
        let mut app = fresh();
        let i = app.active_tab;
        app.tabs[i].dirty = false;
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 1"}"#);
        assert!(app.tabs[i].dirty);
        app.undo_steps(1);
        assert!(!app.tabs[i].dirty, "undo to the opened state keeps the drawing clean");
    }

    /// An edit committed under a full snapshot, which its constraints cannot
    /// hold, is rolled back to the pre-edit geometry, keeps no undo step and
    /// says why (K5-001). The two Distance constraints on one line disagree,
    /// so no position of its end satisfies both.
    #[test]
    fn an_edit_under_a_full_snapshot_that_constraints_refuse_is_rolled_back() {
        use crate::scene::parametric_constraints::{ConstraintKind, ParametricRef, ParametricScope};
        use crate::scene::named_parameters::DrivingValue;
        use crate::scene::ChangeKind;
        let mut app = fresh();
        let i = app.active_tab;
        let line = app.tabs[i].scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        )));
        {
            let set = app.tabs[i]
                .scene
                .parametric_constraint_set_mut(ParametricScope::ModelSpace);
            for value in [10.0, 20.0] {
                set.add(
                    ConstraintKind::Distance,
                    vec![ParametricRef::point(line, 0), ParametricRef::point(line, 1)],
                    Some(DrivingValue::Literal(value)),
                );
            }
        }
        let steps_before = app.tabs[i].history.undo_stack.len();

        app.push_undo_snapshot(i, "EDIT");
        if let Some(EntityType::Line(edited)) = app.tabs[i].scene.document.get_entity_mut(line) {
            edited.end = Vector3::new(5.0, 0.0, 0.0);
        }
        app.tabs[i].scene.bump_entities(&[(line, ChangeKind::Modified)]);
        app.finish_pending_history(i);

        let Some(EntityType::Line(restored)) = app.tabs[i].scene.document.get_entity(line) else {
            panic!("the line is still in the drawing");
        };
        assert_eq!(restored.end.x, 10.0, "the refused edit is rolled back");
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            steps_before,
            "a refused edit keeps no undo step"
        );
        assert!(
            app.command_line.history_plain_text().contains("cannot be satisfied"),
            "the refusal is reported: {}",
            app.command_line.history_plain_text()
        );
    }

    /// An annotative text with a context for each of two scales.
    fn annotative_text(app: &mut OpenCADStudio) -> Handle {
        let i = app.active_tab;
        let scene = &mut app.tabs[i].scene;
        let mut text = Text::new();
        text.value = "A".into();
        text.height = 10.0;
        text.insertion_point = Vector3::new(10.0, 10.0, 0.0);
        let handle = scene.add_entity(EntityType::Text(text));
        for name in ["1:1", "1:2"] {
            let scale = scene.scale_handle_ensuring(name).expect("scale");
            assert!(annotative::create_annotation_context(
                &mut scene.document,
                handle,
                scale
            ));
        }
        handle
    }

    /// (objects, entities, object-context leaves) of the active drawing.
    fn counts(app: &OpenCADStudio) -> (usize, usize, usize) {
        let doc = &app.tabs[app.active_tab].scene.document;
        let contexts = doc
            .objects
            .values()
            .filter(|object| matches!(object, ObjectType::ObjectContextData(_)))
            .count();
        (doc.objects.len(), doc.entities().count(), contexts)
    }

    #[test]
    fn copy_of_an_annotative_text_undoes_its_annotation_contexts() {
        let mut app = fresh();
        let handle = annotative_text(&mut app);
        let i = app.active_tab;
        app.tabs[i].scene.select_entities(&[handle]);
        let before = counts(&app);
        let task = app.dispatch_command("COPY");
        app.drive_headless_task(task).unwrap();
        for token in ["0,0", "5,0", ""] {
            let task = app.feed_active_cmd(token);
            app.drive_headless_task(task).unwrap();
        }
        let copied = counts(&app);
        assert!(copied.1 > before.1, "COPY placed a copy");
        assert!(copied.2 > before.2, "the copy has its own annotation contexts");
        app.undo_steps(1);
        assert_eq!(
            counts(&app),
            before,
            "one UNDO removes the copy and every context it added"
        );
    }

    /// Delta commands over an annotative object: nothing the undo cannot restore
    /// (the command line would say so), and one UNDO brings back the objects and
    /// contexts exactly as they were before the command.
    #[test]
    fn delta_commands_over_an_annotative_text_leave_nothing_unrestored() {
        let cases: [(&str, &[&str]); 3] = [
            ("MOVE", &["0,0", "5,0"]),
            ("ERASE", &[]),
            ("COPY", &["0,0", "5,0", ""]),
        ];
        for (command, tokens) in cases {
            let mut app = fresh();
            let handle = annotative_text(&mut app);
            let i = app.active_tab;
            app.tabs[i].scene.select_entities(&[handle]);
            let before = counts(&app);
            let task = app.dispatch_command(command);
            app.drive_headless_task(task).unwrap();
            for token in tokens {
                let task = app.feed_active_cmd(token);
                app.drive_headless_task(task).unwrap();
            }
            assert!(
                !app.command_line.history_plain_text().contains("UNDO may be incomplete"),
                "{command} left state its undo does not restore"
            );
            app.undo_steps(1);
            assert_eq!(
                counts(&app),
                before,
                "{command}: one UNDO restores every object and context"
            );
        }
    }

    #[test]
    fn a_step_that_leaves_unrecorded_state_says_so_and_is_still_recorded() {
        let mut app = fresh();
        let i = app.active_tab;
        let pending = app
            .begin_undo(i, "TEST", 1, true)
            .expect("the step opens");
        app.tabs[i]
            .scene
            .add_entity(EntityType::Text(Text::new()));
        app.tabs[i].scene.poison_undo_recording();
        app.commit_undo_delta(i, pending);
        assert!(
            app.command_line
                .history_plain_text()
                .contains("UNDO may be incomplete"),
            "{}",
            app.command_line.history_plain_text()
        );
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            1,
            "the step is recorded in every build"
        );
    }

    #[test]
    fn oops_brings_back_a_solid_with_its_history() {
        let mut app = fresh();
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Solid3D(Solid3D::new()));
        assert!(app.tabs[i].scene.create_solid_history(
            handle,
            SolidHistoryOperation::Box(SolidHistoryBox::default())
        ));
        let history_of = |app: &OpenCADStudio| match app.tabs[i].scene.document.get_entity(handle) {
            Some(EntityType::Solid3D(solid)) => solid.history_handle,
            _ => None,
        };
        let history = history_of(&app).expect("the solid has a history object");
        assert!(app.tabs[i].scene.document.objects.contains_key(&history));
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        succeeds(&mut app, |a| a.run_command_line("OOPS"));
        assert!(
            app.tabs[i].scene.document.get_entity(handle).is_some(),
            "OOPS restored the solid"
        );
        let restored = history_of(&app).expect("the restored solid keeps its history link");
        assert!(
            app.tabs[i].scene.document.objects.contains_key(&restored),
            "the history link of the restored solid names an object in the drawing"
        );
    }

    /// A section object's settings object and its place in the section manager
    /// are objects ERASE takes out with the section. OOPS must put all of them
    /// back, or the section names a settings object that is not in the drawing.
    #[test]
    fn oops_brings_back_a_section_object_with_its_settings_and_manager_link() {
        use codec::entities::{
            EntityCommon, ExtendedEntity, ExtendedEntityData, SectionObjectData,
        };
        use codec::objects::{ClassObjectData, ObjectType};
        let mut app = fresh();
        let i = app.active_tab;
        let section = ExtendedEntity {
            common: EntityCommon::new(),
            data: ExtendedEntityData::SectionObject(SectionObjectData {
                state: 1,
                flags: 5,
                name: "Section 1".to_string(),
                vertical_direction: codec::types::Vector3::UNIT_Z,
                top_height: 1.0,
                bottom_height: 1.0,
                indicator_alpha: 70,
                indicator_color: codec::types::Color::from_index(9),
                back_line_vertices: Vec::new(),
                vertices: vec![
                    codec::types::Vector3::ZERO,
                    codec::types::Vector3::new(60.0, 0.0, 0.0),
                ],
                settings_handle: codec::Handle::NULL,
            }),
        };
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Extended(Box::new(section)));
        let settings_of = |app: &OpenCADStudio| match app.tabs[i].scene.document.get_entity(handle) {
            Some(EntityType::Extended(extended)) => match &extended.data {
                ExtendedEntityData::SectionObject(data) => data.settings_handle,
                _ => codec::Handle::NULL,
            },
            _ => codec::Handle::NULL,
        };
        let manager_lists_section = |app: &OpenCADStudio| {
            app.tabs[i].scene.document.objects.values().any(|object| {
                matches!(
                    object,
                    ObjectType::ClassObject(class)
                        if matches!(&class.data, ClassObjectData::SectionManager(manager)
                            if manager.sections.contains(&handle))
                )
            })
        };
        let settings = settings_of(&app);
        assert!(
            app.tabs[i].scene.document.objects.contains_key(&settings),
            "precondition: the section has a settings object"
        );
        assert!(manager_lists_section(&app), "precondition: the manager lists the section");
        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        assert!(app.tabs[i].scene.document.get_entity(handle).is_none());
        succeeds(&mut app, |a| a.run_command_line("OOPS"));
        assert!(
            app.tabs[i].scene.document.get_entity(handle).is_some(),
            "OOPS restored the section"
        );
        let restored = settings_of(&app);
        assert_eq!(restored, settings, "the restored section keeps its settings link");
        assert!(
            app.tabs[i].scene.document.objects.contains_key(&restored),
            "the settings object of the restored section is back in the drawing"
        );
        assert!(
            manager_lists_section(&app),
            "the section manager lists the restored section again"
        );
    }

    /// The extension dictionary of an entity and the XRECORDs it holds belong to
    /// the entity. ERASE takes them out with it, so the saved drawing holds no
    /// owned object whose owner is gone; UNDO and OOPS bring them back.
    #[test]
    fn erase_takes_the_extension_dictionary_and_its_records_and_undo_restores_them() {
        use codec::objects::{ObjectType, XRecord};
        let mut app = fresh();
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .add_entity(EntityType::Solid3D(Solid3D::new()));
        let document = &mut app.tabs[i].scene.document;
        let dictionary = document.ensure_extension_dictionary(handle);
        let record = document.allocate_handle();
        let mut xrecord = XRecord::new();
        xrecord.handle = record;
        xrecord.owner = dictionary;
        document.objects.insert(record, ObjectType::XRecord(xrecord));
        if let Some(ObjectType::Dictionary(owned)) = document.objects.get_mut(&dictionary) {
            owned.add_entry("TYREX_TEST", record);
        }
        let owned_present = |app: &OpenCADStudio| {
            let document = &app.tabs[i].scene.document;
            document.objects.contains_key(&dictionary) && document.objects.contains_key(&record)
        };
        assert!(owned_present(&app), "precondition: the entity owns a dictionary and a record");

        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        assert!(
            !owned_present(&app),
            "ERASE takes the dictionary and its record out with the entity"
        );

        succeeds(&mut app, |a| a.run_command_line("OOPS"));
        assert!(app.tabs[i].scene.document.get_entity(handle).is_some());
        assert!(owned_present(&app), "OOPS restores the dictionary and its record");

        app.tabs[i].scene.select_entities(&[handle]);
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        assert!(!owned_present(&app));
        app.automation_op(r#"{"op":"undo"}"#);
        assert!(app.tabs[i].scene.document.get_entity(handle).is_some());
        assert!(owned_present(&app), "UNDO restores the dictionary and its record");
    }

    /// BLOCK in Delete mode takes a line that holds an extension dictionary with an
    /// XRECORD. The block member keeps that dictionary and record, and the member
    /// owns the dictionary. UNDO puts the line back with its dictionary and record,
    /// and takes the block out.
    #[test]
    fn block_delete_keeps_the_extension_dictionary_on_the_member_and_undo_restores_it() {
        use crate::scene::CreateBlockOptions;
        use crate::ui::window::block_definition::BlockObjectMode;
        use codec::objects::{ObjectType, XRecord};
        use codec::types::{Transform, Vector3};
        let mut app = fresh();
        let i = app.active_tab;
        let seg = codec::entities::Line::from_points(Vector3::ZERO, Vector3::new(10.0, 0.0, 0.0));
        let line = app.tabs[i].scene.add_entity(EntityType::Line(seg));
        let document = &mut app.tabs[i].scene.document;
        let dictionary = document.ensure_extension_dictionary(line);
        let record = document.allocate_handle();
        let mut xrecord = XRecord::new();
        xrecord.handle = record;
        xrecord.owner = dictionary;
        let record_object = ObjectType::XRecord(xrecord);
        document.objects.insert(record, record_object);
        if let Some(ObjectType::Dictionary(owned)) = document.objects.get_mut(&dictionary) {
            owned.add_entry("TYREX_TEST", record);
        }

        // BLOCK pushes its undo step before the scene changes, as the command does.
        app.push_undo_snapshot(i, "BLOCK");
        let options = CreateBlockOptions {
            name: "DELMEMBER".to_string(),
            handles: vec![line],
            base_point: glam::DVec3::ZERO,
            world_to_block: Transform::from_translation(Vector3::ZERO),
            block_to_world: Transform::from_translation(Vector3::ZERO),
            mode: BlockObjectMode::Delete,
            annotative: false,
            match_orientation: false,
            scale_uniformly: false,
            allow_exploding: true,
            unit: 0,
            description: String::new(),
            hyperlink_url: String::new(),
            hyperlink_desc: String::new(),
            redefine: false,
        };
        app.tabs[i]
            .scene
            .create_block_with_options(options)
            .expect("the block is defined");

        let owner_of_dictionary = |app: &OpenCADStudio| {
            let objects = &app.tabs[i].scene.document.objects;
            match objects.get(&dictionary) {
                Some(ObjectType::Dictionary(dictionary)) => Some(dictionary.owner),
                _ => None,
            }
        };
        let document = &app.tabs[i].scene.document;
        let block_record = document
            .block_records
            .get("DELMEMBER")
            .expect("the block record exists")
            .handle;
        let member = document
            .entities()
            .find(|entity| {
                entity.common().owner_handle == block_record
                    && matches!(entity, EntityType::Line(_))
            })
            .expect("the block has its line")
            .common()
            .handle;
        assert!(
            document.get_entity(line).is_none(),
            "Delete mode erases the source line"
        );
        assert_eq!(
            document
                .get_entity(member)
                .and_then(|entity| entity.common().xdictionary_handle),
            Some(dictionary),
            "the block member keeps its extension dictionary"
        );
        assert!(
            document.objects.contains_key(&record),
            "the XRECORD of the dictionary is kept"
        );
        assert_eq!(
            owner_of_dictionary(&app),
            Some(member),
            "the dictionary is owned by the block member"
        );

        app.automation_op(r#"{"op":"undo"}"#);
        assert!(
            app.tabs[i].scene.document.get_entity(line).is_some(),
            "UNDO restores the source line"
        );
        assert_eq!(
            owner_of_dictionary(&app),
            Some(line),
            "UNDO gives the dictionary back to the line"
        );
        assert!(
            app.tabs[i].scene.document.objects.contains_key(&record),
            "UNDO keeps the XRECORD of the dictionary"
        );
        assert!(
            app.tabs[i]
                .scene
                .document
                .block_records
                .get("DELMEMBER")
                .is_none(),
            "UNDO takes the block out"
        );
    }

    /// Ends of every line in the active drawing.
    fn line_ends(app: &OpenCADStudio) -> Vec<((f64, f64), (f64, f64))> {
        app.tabs[app.active_tab]
            .scene
            .document
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(line) => {
                    Some(((line.start.x, line.start.y), (line.end.x, line.end.y)))
                }
                _ => None,
            })
            .collect()
    }

    /// A viewport click on the world point `world`, as the viewport receives it.
    fn click(app: &mut OpenCADStudio, world: (f64, f64)) {
        let i = app.active_tab;
        let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
        let at = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(glam::DVec3::new(world.0, world.1, 0.0), bounds)
            .expect("the point is on screen");
        let _ = app.update(crate::app::Message::ViewportMove(iced::Point::new(at.x, at.y)));
        let _ = app.update(crate::app::Message::ViewportLeftPress);
        let _ = app.update(crate::app::Message::ViewportLeftRelease);
    }

    #[test]
    fn one_undo_takes_back_every_pick_of_a_trim_session() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        for (from, to) in [
            ((0.0, 0.0), (10.0, 0.0)),
            ((5.0, -5.0), (5.0, 5.0)),
            ((2.0, -5.0), (2.0, 5.0)),
        ] {
            app.tabs[i].scene.add_entity(EntityType::Line(
                codec::entities::Line::from_points(
                    Vector3::new(from.0, from.1, 0.0),
                    Vector3::new(to.0, to.1, 0.0),
                ),
            ));
        }
        succeeds(&mut app, |a| a.run_command_line("TRIM"));
        click(&mut app, (7.0, 0.0));
        click(&mut app, (3.0, 0.0));
        succeeds(&mut app, |a| a.feed_command(crate::command::StepInput::Enter));
        assert!(
            line_ends(&app).contains(&((0.0, 0.0), (2.0, 0.0))),
            "two picks trimmed the segment: {:?}",
            line_ends(&app)
        );
        app.undo_steps(1);
        assert!(
            line_ends(&app).contains(&((0.0, 0.0), (10.0, 0.0))),
            "one UNDO takes back the whole TRIM with Auto on: {:?}",
            line_ends(&app)
        );

        // AutoCAD 2027 (accoreconsole, two fences in one TRIM, then U) restores
        // both trims with UNDO Auto Off as well: Auto groups menu macros, not
        // the picks of one command.
        app.tabs[i].history.undo_auto_off = true;
        succeeds(&mut app, |a| a.run_command_line("TRIM"));
        click(&mut app, (7.0, 0.0));
        click(&mut app, (3.0, 0.0));
        succeeds(&mut app, |a| a.feed_command(crate::command::StepInput::Enter));
        app.undo_steps(1);
        assert!(
            line_ends(&app).contains(&((0.0, 0.0), (10.0, 0.0))),
            "one UNDO takes back the whole TRIM with Auto off too: {:?}",
            line_ends(&app)
        );
    }

    #[test]
    fn undo_of_dwgunits_restores_the_annotation_scale() {
        let mut app = fresh();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = 4;
        let _ = app.tabs[i].scene.set_annotation_scale_named("1:2");
        let before = app.tabs[i].scene.annotation_scale;
        succeeds(&mut app, |a| a.run_command_line("DWGUNITS Meters"));
        assert!(
            (app.tabs[i].scene.annotation_scale - before).abs() > 1e-6,
            "DWGUNITS converts the annotation scale"
        );
        app.undo_steps(1);
        assert_eq!(
            app.tabs[i].scene.annotation_scale, before,
            "UNDO of DWGUNITS restores the annotation scale"
        );
    }

    /// DWGUNITS rescales the drawing, so the drawing-unit multiplier follows the
    /// geometry while the named scale stays 1:1 and model linetypes keep factor 1.
    #[test]
    fn dwgunits_keeps_the_named_scale_and_the_model_linetype_factor() {
        let mut app = fresh();
        let i = app.active_tab;
        app.tabs[i].scene.document.header.insertion_units = 4;
        app.tabs[i].scene.document.header.model_space_linetype_scaling = true;
        assert!(app.tabs[i].scene.set_annotation_scale_named("1:1").is_some());
        succeeds(&mut app, |a| a.run_command_line("DWGUNITS Meters"));
        let scene = &app.tabs[i].scene;
        assert_eq!(scene.document.header.insertion_units, 6);
        assert_eq!(scene.document.header.annotation_scale_value, 1.0);
        assert!((scene.annotation_scale - 0.001).abs() < 1e-9);
        assert_eq!(scene.model_linetype_factor(), 1.0);
        app.undo_steps(1);
        assert_eq!(app.tabs[i].scene.annotation_scale, 1.0);
    }

    #[test]
    fn a_failed_step_that_already_wrote_leaves_no_trace() {
        let mut app = fresh();
        let i = app.active_tab;
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 1"}"#);
        let kept = app.tabs[i]
            .scene
            .document
            .entities()
            .map(|entity| entity.common().handle)
            .next()
            .expect("the circle");
        app.tabs[i].dirty = false;
        let undo_before = app.tabs[i].history.undo_stack.len();
        let objects_before = app.tabs[i].scene.document.objects.len();

        app.push_undo_snapshot(i, "FAILING");
        let added = app.tabs[i].scene.add_entity(EntityType::Line(
            codec::entities::Line::from_points(
                Vector3::new(0.0, 0.0, 0.0),
                Vector3::new(5.0, 0.0, 0.0),
            ),
        ));
        app.tabs[i].scene.erase_entities(&[kept]);
        app.tabs[i].dirty = true;
        app.rollback_pending_history(i);

        let scene = &app.tabs[i].scene;
        assert!(scene.document.get_entity(added).is_none(), "the step's new object is gone");
        assert!(scene.document.get_entity(kept).is_some(), "the step's erase is undone");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "no undo entry is pushed");
        assert_eq!(scene.document.objects.len(), objects_before);
        assert!(!app.tabs[i].dirty, "the modified flag returns to its value before the step");
        assert!(app.tabs[i].history.pending.is_none());
    }

    #[test]
    fn a_full_structure_image_is_estimated_by_its_block_membership() {
        let mut doc = codec::CadDocument::new();
        let mut block = codec::tables::BlockRecord::new("BIG");
        block.entity_handles = (1..=100_000u64).map(Handle::new).collect();
        doc.block_records.add(block).expect("block record");
        let snapshot = super::StructureSnapshot::Full(doc);
        assert!(
            snapshot.estimated_bytes() >= 800_000,
            "100k block members are at least 800 KB: {}",
            snapshot.estimated_bytes()
        );
    }
}

/// PF1-009 timing: what an undoable command pays at 200,000 model-space lines
/// and 2,000 object-table entries. Release timing only:
/// `cargo test --release -- --ignored --nocapture w20k_commit_cost`.
#[cfg(test)]
mod w20k_commit_cost_tests {
    use super::OpenCADStudio;
    use crate::command::EntityTransform;
    use codec::entities::Line;
    use codec::objects::{Dictionary, ObjectType};
    use codec::tables::Layer;
    use codec::types::Vector3;
    use codec::{EntityType, Handle};
    use glam::DVec3;
    use std::time::{Duration, Instant};

    fn large_drawing() -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let doc = &mut app.tabs[i].scene.document;
        let mut first = None;
        for k in 0..200_000u32 {
            let x = f64::from(k);
            let handle = doc
                .add_entity(EntityType::Line(Line::from_points(
                    Vector3::new(x, 0.0, 0.0),
                    Vector3::new(x, 1.0, 0.0),
                )))
                .expect("line added");
            first.get_or_insert(handle);
        }
        for _ in 0..2_000 {
            let handle = doc.allocate_handle();
            let mut dictionary = Dictionary::new();
            dictionary.handle = handle;
            doc.objects.insert(handle, ObjectType::Dictionary(dictionary));
        }
        (app, first.expect("a line"))
    }

    fn median(mut times: Vec<Duration>) -> Duration {
        times.sort();
        times[times.len() / 2]
    }

    #[test]
    #[ignore = "PF1-009 timing: run in release with --ignored --nocapture"]
    fn w20k_commit_cost_at_200k_entities() {
        let (mut app, line) = large_drawing();
        let i = app.active_tab;

        app.tabs[i].scene.select_entities(&[line]);
        let started = Instant::now();
        app.automation_op(r#"{"op":"run","cmd":"MOVE 0,0 5,0"}"#);
        eprintln!("PF1-009 one MOVE through the command: {:?}", started.elapsed());

        let mut move_commit = Vec::new();
        for _ in 0..3 {
            let pending = app.begin_undo(i, "MOVE", 1, true).expect("step opens");
            app.tabs[i].scene.transform_entities(
                &[line],
                &EntityTransform::Translate(DVec3::new(5.0, 0.0, 0.0)),
            );
            let started = Instant::now();
            app.commit_undo_delta(i, pending);
            move_commit.push(started.elapsed());
        }
        eprintln!("PF1-009 MOVE commit, median of 3: {:?}", median(move_commit));

        let mut entity_push = Vec::new();
        let mut entity_commit = Vec::new();
        for _ in 0..3 {
            let started = Instant::now();
            app.push_undo_snapshot(i, "EDIT");
            entity_push.push(started.elapsed());
            if let Some(EntityType::Line(l)) = app.tabs[i].scene.document.get_entity_mut(line) {
                l.end.y += 1.0;
            }
            let started = Instant::now();
            app.finish_pending_history(i);
            entity_commit.push(started.elapsed());
        }
        eprintln!(
            "PF1-009 push_undo_snapshot, one entity: push median {:?}, commit median {:?}",
            median(entity_push),
            median(entity_commit)
        );

        let mut layer_push = Vec::new();
        let mut layer_commit = Vec::new();
        for n in 0..3 {
            let started = Instant::now();
            app.push_undo_snapshot(i, "LAYER");
            layer_push.push(started.elapsed());
            app.tabs[i]
                .scene
                .document
                .layers
                .add(Layer::new(format!("W20K{n}")))
                .expect("layer added");
            let started = Instant::now();
            app.finish_pending_history(i);
            layer_commit.push(started.elapsed());
        }
        eprintln!(
            "PF1-009 push_undo_snapshot, one layer: push median {:?}, commit median {:?}",
            median(layer_push),
            median(layer_commit)
        );

        for _ in 0..2 {
            app.tabs[i].scene.select_entities(&[line]);
            let started = Instant::now();
            app.automation_op(r#"{"op":"run","cmd":"MOVE 0,0 5,0"}"#);
            eprintln!("PF1-009 one MOVE again: {:?}", started.elapsed());
        }
    }
}

/// PF1-009 owner tests: a step that changes one entity keeps no structure image,
/// and a step that changes a layer keeps one that undoes exactly.
#[cfg(test)]
mod w20k_structure_undo_tests {
    use super::{DeltaSnapshot, HistorySnapshot, OpenCADStudio, StructureSnapshot};
    use codec::tables::Layer;
    use codec::{EntityType, Handle};

    fn fresh_with_circle() -> (OpenCADStudio, Handle) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 1"}"#);
        let i = app.active_tab;
        let handle = app.tabs[i]
            .scene
            .document
            .entities()
            .map(|entity| entity.common().handle)
            .next()
            .expect("the circle");
        (app, handle)
    }

    fn last_delta(app: &OpenCADStudio) -> &DeltaSnapshot {
        let i = app.active_tab;
        match app.tabs[i].history.undo_stack.last() {
            Some(HistorySnapshot::Delta(delta)) => delta,
            _ => panic!("the last step is a delta"),
        }
    }

    #[test]
    fn a_step_that_changes_one_entity_keeps_no_structure_image() {
        let (mut app, handle) = fresh_with_circle();
        let i = app.active_tab;
        app.push_undo_snapshot(i, "EDIT");
        if let Some(EntityType::Circle(circle)) = app.tabs[i].scene.document.get_entity_mut(handle) {
            circle.radius += 1.0;
        }
        app.finish_pending_history(i);

        let delta = last_delta(&app);
        assert!(delta.structure.is_none(), "no structure changed, so none is kept");
        assert_eq!(delta.entities.len(), 1);

        app.undo_steps(1);
        match app.tabs[i].scene.document.get_entity(handle) {
            Some(EntityType::Circle(circle)) => assert_eq!(circle.radius, 1.0),
            _ => panic!("the circle is still there"),
        }
    }

    #[test]
    fn a_step_that_changes_a_layer_keeps_a_structure_image_that_undoes_exactly() {
        let (mut app, _) = fresh_with_circle();
        let i = app.active_tab;
        let before = app.tabs[i].scene.document.snapshot_structure();
        app.push_undo_snapshot(i, "LAYER");
        app.tabs[i]
            .scene
            .document
            .layers
            .add(Layer::new("W20KL"))
            .expect("layer added");
        app.finish_pending_history(i);

        let delta = last_delta(&app);
        assert!(
            matches!(delta.structure, Some(StructureSnapshot::Delta(_))),
            "a layer change keeps the layer record it changed, not the whole structure"
        );

        app.undo_steps(1);
        assert!(app.tabs[i].scene.document.layers.get("W20KL").is_none());
        assert!(
            app.tabs[i].scene.document.structure_matches(&before),
            "undo restores the structure exactly"
        );
    }

    /// 300 structure-changing steps, each a layer added through the push and
    /// commit path, are trimmed to a limit after every step. The retained estimate
    /// never exceeds the limit, and the steps dropped are the oldest: the kept
    /// layer steps are the newest ones, contiguous, ending at the last layer.
    #[test]
    fn three_hundred_structure_steps_stay_within_the_limit_and_the_oldest_go_first() {
        let (mut app, _) = fresh_with_circle();
        let i = app.active_tab;
        let mut limit = 0;
        for k in 0..300 {
            app.push_undo_snapshot(i, format!("LAYER {k}"));
            app.tabs[i]
                .scene
                .document
                .layers
                .add(Layer::new(format!("W20K{k}")))
                .expect("layer added");
            app.finish_pending_history(i);
            if k == 0 {
                let first = app.tabs[i].history.undo_stack.last().map_or(0, |step| step.estimated_bytes());
                limit = 40 * first;
            }
            app.trim_history_within(i, limit);

            let history = &app.tabs[i].history;
            let retained = history
                .undo_stack
                .iter()
                .chain(history.redo_stack.iter())
                .fold(0usize, |sum, step| sum.saturating_add(step.estimated_bytes()));
            assert!(retained <= limit, "after step {k} the retained {retained} exceeds {limit}");
        }

        // Each layer step records the one layer it added, named after its number.
        let layer_numbers: Vec<usize> = app.tabs[i]
            .history
            .undo_stack
            .iter()
            .filter(|step| step.label().starts_with("LAYER"))
            .filter_map(|step| match step {
                HistorySnapshot::Delta(delta) => match &delta.structure {
                    Some(StructureSnapshot::Delta(change)) => change
                        .layers
                        .entries
                        .first()
                        .and_then(|entry| entry.name.strip_prefix("W20K")?.parse().ok()),
                    _ => None,
                },
                _ => None,
            })
            .collect();
        let (oldest, newest) = (
            *layer_numbers.first().expect("a layer step is kept"),
            *layer_numbers.last().expect("a layer step is kept"),
        );
        assert_eq!(newest, 299, "the newest step is kept");
        assert_eq!(
            oldest,
            300 - layer_numbers.len(),
            "the kept steps are the newest, contiguous ones"
        );
        assert!(layer_numbers.len() < 300, "the oldest steps were dropped");
    }
}

/// PF1-009: an undo step keeps the structure it changed, entry by entry, and
/// restoring it gives the same document the full image gave.
#[cfg(test)]
mod pf1_009_structure_delta_tests {
    use crate::app::test_outcome::succeeds;
    use super::{HandleListChange, HistorySnapshot, OpenCADStudio, StructureSnapshot};
    use codec::entities::Line;
    use codec::tables::{BlockRecord, Layer};
    use codec::types::Vector3;
    use codec::{CadDocument, EntityType, Handle};

    fn fresh_with_lines(count: usize) -> (OpenCADStudio, Vec<Handle>) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut lines = Vec::with_capacity(count);
        for k in 0..count {
            let mut line = Line::new();
            line.start = Vector3::new(k as f64, 0.0, 0.0);
            line.end = Vector3::new(k as f64, 1.0, 0.0);
            lines.push(app.tabs[i].scene.add_entity(EntityType::Line(line)));
        }
        (app, lines)
    }

    fn document(app: &OpenCADStudio) -> CadDocument {
        app.tabs[app.active_tab].scene.document.clone()
    }

    /// The parts of two documents that differ, by name. Empty when they are equal.
    fn differing_parts(a: &CadDocument, b: &CadDocument) -> Vec<&'static str> {
        let mut parts = Vec::new();
        if a.layers != b.layers {
            parts.push("layers");
        }
        if a.block_records != b.block_records {
            parts.push("block_records");
        }
        if a.objects != b.objects {
            parts.push("objects");
        }
        // Undo keeps the handle seed at or above the value it had: identities a
        // step retired stay reserved. Everything else in the header is restored.
        let mut header = a.header.clone();
        header.handle_seed = b.header.handle_seed;
        if header != b.header {
            parts.push("header");
        }
        if a.next_handle() != b.next_handle() {
            parts.push("next_handle");
        }
        if !same_entities(a, b) {
            parts.push("entities");
        }
        parts
    }

    /// Checks that the live document is the snapshot taken at `state`: the same
    /// entities, the same structure, and a handle seed that has not gone back.
    fn check_restored(
        app: &mut OpenCADStudio,
        i: usize,
        state: &CadDocument,
        structure: &CadDocument,
        direction: &str,
        state_index: usize,
    ) {
        let live = &app.tabs[i].scene.document;
        let parts = differing_parts(live, state);
        assert!(
            parts.is_empty(),
            "{direction} restores state {state_index}: differs in {parts:?}"
        );
        assert!(
            live.header.handle_seed >= structure.header.handle_seed,
            "{direction} keeps the handle seed at or above state {state_index}"
        );
        let mut expected = structure.clone();
        expected.header.handle_seed = live.header.handle_seed;
        assert!(
            app.tabs[i].scene.document.structure_matches(&expected),
            "{direction} restores the whole structure of state {state_index}"
        );
    }

    /// Whether both documents hold the same entities under the same handles. The
    /// entity store's order is not compared: an undone erase appends its entity
    /// back, as it did before the structure delta.
    fn same_entities(a: &CadDocument, b: &CadDocument) -> bool {
        a.entities().count() == b.entities().count()
            && a.entities()
                .all(|entity| b.get_entity(entity.common().handle) == Some(entity))
    }

    /// The structure of the last step, which must have kept one.
    fn last_structure(app: &OpenCADStudio) -> &StructureSnapshot {
        match app.tabs[app.active_tab].history.undo_stack.last() {
            Some(HistorySnapshot::Delta(delta)) => delta
                .structure
                .as_ref()
                .expect("the step kept a structure change"),
            _ => panic!("the last step is a delta"),
        }
    }

    #[test]
    fn undo_and_redo_without_constraints_make_no_object_table_pass() {
        use crate::app::Message;
        use crate::scene::OBJECT_TABLE_WALKS;
        use codec::objects::{Dictionary, ObjectType, XRecord};

        let (mut app, lines) = fresh_with_lines(1);
        let i = app.active_tab;
        {
            let doc = &mut app.tabs[i].scene.document;
            for k in 0..1_000 {
                let mut record = BlockRecord::new(format!("U4A{k}"));
                record.handle = doc.allocate_handle();
                let owner = record.handle;
                doc.block_records.add(record).expect("block record");
                let mut dictionary = Dictionary::new();
                dictionary.handle = doc.allocate_handle();
                dictionary.owner = owner;
                doc.objects
                    .insert(dictionary.handle, ObjectType::Dictionary(dictionary));
                let mut object = XRecord::new();
                object.handle = doc.allocate_handle();
                object.owner = owner;
                doc.objects
                    .insert(object.handle, ObjectType::XRecord(object));
            }
        }
        app.tabs[i].scene.select_entities(&lines);
        let before = document(&app);
        let selection = app.tabs[i].scene.selected_handles_in_order();
        succeeds(&mut app, |a| a.run_command_line("ERASE"));
        let after = document(&app);
        assert!(app.tabs[i].scene.document.get_entity(lines[0]).is_none());
        let _ = app.tabs[i].scene.document.objects.links();
        let builds = app.tabs[i].scene.document.objects.full_builds();

        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let _ = app.update(Message::Undo);
        let undo_walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());
        assert!(differing_parts(&document(&app), &before).is_empty());
        assert_eq!(app.tabs[i].scene.selected_handles_in_order(), selection);
        // The one pass left is the associative-dimension refresh of the restored
        // entities; the parametric sync no longer walks the table per block record.
        assert!(undo_walks <= 1, "unconstrained undo walks the object table {undo_walks} times");
        assert_eq!(app.tabs[i].scene.document.objects.full_builds(), builds);

        OBJECT_TABLE_WALKS.with(|walks| walks.set(0));
        let _ = app.update(Message::Redo);
        let redo_walks = OBJECT_TABLE_WALKS.with(|walks| walks.get());
        assert!(differing_parts(&document(&app), &after).is_empty());
        assert!(app.tabs[i].scene.selected_handles_in_order().is_empty());
        assert!(redo_walks <= 1, "unconstrained redo walks the object table {redo_walks} times");
        assert_eq!(app.tabs[i].scene.document.objects.full_builds(), builds);
    }

    #[test]
    fn a_mixed_sequence_undoes_and_redoes_to_the_same_document_at_every_step() {
        let (mut app, lines) = fresh_with_lines(5);
        let i = app.active_tab;
        let mut states = vec![document(&app)];
        let mut structures = vec![app.tabs[i].scene.document.snapshot_structure()];

        app.push_undo_snapshot(i, "LAYER");
        app.tabs[i]
            .scene
            .document
            .layers
            .add(Layer::new("PF1009"))
            .expect("layer added");
        app.finish_pending_history(i);
        states.push(document(&app));
        structures.push(app.tabs[i].scene.document.snapshot_structure());

        app.push_undo_snapshot(i, "BLOCK");
        let handle = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new("PF1009BLK");
        record.handle = handle;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .expect("block defined");
        app.finish_pending_history(i);
        states.push(document(&app));
        structures.push(app.tabs[i].scene.document.snapshot_structure());

        succeeds(&mut app, |a| a.run_command_line("PURGE ALL"));
        assert!(
            app.tabs[i].scene.document.layers.get("PF1009").is_none(),
            "PURGE ALL removed the unused layer"
        );
        states.push(document(&app));
        structures.push(app.tabs[i].scene.document.snapshot_structure());

        app.tabs[i].scene.select_entities(&[lines[1]]);
        app.automation_op(r#"{"op":"run","cmd":"ERASE"}"#);
        assert!(
            app.tabs[i].scene.document.get_entity(lines[1]).is_none(),
            "ERASE removed the line"
        );
        states.push(document(&app));
        structures.push(app.tabs[i].scene.document.snapshot_structure());
        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            4,
            "one step per command"
        );

        for step in (0..4).rev() {
            app.undo_steps(1);
            check_restored(&mut app, i, &states[step], &structures[step], "UNDO", step);
        }
        for step in 0..4 {
            app.redo_steps(1);
            check_restored(
                &mut app,
                i,
                &states[step + 1],
                &structures[step + 1],
                "REDO",
                step + 1,
            );
        }
    }

    /// A block of 2,000 members loses one member. The step keeps that member and
    /// its position, not the 2,000-handle list, and undoing it restores the list.
    #[test]
    fn a_removed_block_member_is_kept_as_one_splice_of_the_list() {
        let (mut app, _) = fresh_with_lines(1);
        let i = app.active_tab;
        let members: Vec<Handle> = (0..2_000).map(|k| Handle::new(0x10_000 + k)).collect();
        let block = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new("PF1009MEMBERS");
        record.handle = block;
        record.entity_handles = members.clone();
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .expect("block defined");
        app.finish_pending_history(i);

        app.push_undo_snapshot(i, "PF1009 member");
        let removed = app.tabs[i]
            .scene
            .document
            .block_records
            .get_mut("PF1009MEMBERS")
            .expect("the block")
            .entity_handles
            .remove(10);
        app.finish_pending_history(i);

        let structure = last_structure(&app);
        let StructureSnapshot::Delta(change) = structure else {
            panic!("a member removal keeps a delta, not a full image");
        };
        assert_eq!(
            change.block_records.entries.len(),
            1,
            "one block record changed"
        );
        match &change.block_records.entries[0].entities {
            HandleListChange::Splice {
                start,
                before,
                after,
            } => {
                assert_eq!(*start, 10, "the member keeps its position");
                assert_eq!(before, &vec![removed]);
                assert!(after.is_empty());
            }
            _ => panic!("the member list is kept as one splice"),
        }
        assert!(
            structure.estimated_bytes() < 1024,
            "one removed member costs a few hundred bytes, not the list"
        );

        app.undo_steps(1);
        let restored = app.tabs[i]
            .scene
            .document
            .block_records
            .get("PF1009MEMBERS")
            .expect("the block is back");
        assert_eq!(
            restored.entity_handles, members,
            "undo restores the whole list in order"
        );
    }

    /// Defining a block keeps the new record, not the structure around it.
    #[test]
    fn a_block_define_keeps_the_new_record_only() {
        let (mut app, _) = fresh_with_lines(3);
        let i = app.active_tab;
        app.push_undo_snapshot(i, "BLOCK");
        let handle = app.tabs[i].scene.document.allocate_handle();
        let mut record = BlockRecord::new("PF1009ONE");
        record.handle = handle;
        app.tabs[i]
            .scene
            .document
            .block_records
            .add(record)
            .expect("block defined");
        app.finish_pending_history(i);

        let structure = last_structure(&app);
        let StructureSnapshot::Delta(change) = structure else {
            panic!("a block define keeps a delta, not a full image");
        };
        assert_eq!(
            change.block_records.entries.len(),
            1,
            "only the new record is kept"
        );
        assert!(
            change.block_records.entries[0].before.is_none(),
            "the record is new"
        );
        assert!(
            structure.estimated_bytes() < 1024,
            "the new record is a few hundred bytes"
        );

        app.undo_steps(1);
        assert!(app.tabs[i]
            .scene
            .document
            .block_records
            .get("PF1009ONE")
            .is_none());
    }
}

/// The retained estimate of a step: a step holding a long polyline is charged its
/// vertices, and a step holding one line stays small.
#[cfg(test)]
mod w20k_estimate_tests {
    use super::{DeltaSnapshot, HistorySnapshot};
    use codec::entities::{Line, LwPolyline, LwVertex};
    use codec::types::{Vector2, Vector3};
    use codec::{EntityType, Handle};
    use std::sync::Arc;

    fn step(before: Option<EntityType>, after: Option<EntityType>) -> HistorySnapshot {
        HistorySnapshot::Delta(Box::new(DeltaSnapshot {
            entities: vec![(Handle::new(1), before.map(Arc::new), after.map(Arc::new))],
            current_layout_before: String::new(),
            current_layout_after: String::new(),
            selected_before: Vec::new(),
            selected_after: Vec::new(),
            dirty_before: false,
            dirty_after: false,
            active_layer: None,
            structure: None,
            parametric_constraints: Vec::new(),
            named_parameters: None,
            label: String::new(),
        }))
    }

    #[test]
    fn a_step_holding_a_100k_vertex_polyline_is_estimated_at_least_1_6_mb() {
        let mut polyline = LwPolyline::new();
        polyline.vertices = (0..100_000u32)
            .map(|k| LwVertex::new(Vector2::new(f64::from(k), 0.0)))
            .collect();
        let estimate = step(Some(EntityType::LwPolyline(polyline)), None).estimated_bytes();
        assert!(estimate >= 1_600_000, "the estimate is {estimate} bytes");
    }

    #[test]
    fn a_step_holding_one_line_stays_small() {
        let line = EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        ));
        let estimate = step(Some(line.clone()), Some(line)).estimated_bytes();
        assert!(estimate < 4_096, "the estimate is {estimate} bytes");
    }
}

#[cfg(test)]
mod w20k_recording_identity_tests {
    use crate::app::OpenCADStudio;

    fn entity_count(app: &OpenCADStudio) -> usize {
        app.tabs[app.active_tab].scene.document.entity_count()
    }

    /// C5-005: the undo recorder follows the drawing. A pending capture is opened
    /// the way a HATCHEDIT loop or an engaged grip holds one open
    /// ([`OpenCADStudio::push_undo_snapshot`]), and an edit then goes into it. The
    /// drawing's tab moves in the tab array while the capture is open, so the
    /// drawing's document moves in memory. The edit made after the move must still
    /// be recorded, so UNDO removes exactly that line. The tab array is moved
    /// directly: `update` closes an open capture at each message boundary, so a
    /// `TabReorder` message cannot carry one across the move.
    #[test]
    fn an_edit_into_a_pending_capture_after_a_tab_move_is_undone() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 1"}"#);
        let drawing = app.tabs[app.active_tab].id;
        app.push_undo_snapshot(app.active_tab, "W20K pending capture");
        app.push_test_document();
        app.tabs.swap(0, 1);
        let i = app
            .tabs
            .iter()
            .position(|tab| tab.id == drawing)
            .expect("the drawing is still open");
        app.active_tab = i;
        assert!(app.tabs[i].history.pending.is_some(), "the capture is still open after the move");
        let before = entity_count(&app);
        let line = app.tabs[i]
            .scene
            .document
            .add_entity(codec::entities::EntityType::Line(codec::entities::Line::from_coords(
                5.0, 5.0, 0.0, 6.0, 5.0, 0.0,
            )))
            .expect("LINE is added");
        assert_eq!(entity_count(&app), before + 1, "the line is drawn");
        app.automation_op(r#"{"op":"undo"}"#);
        assert!(
            app.tabs[i].scene.document.get_entity(line).is_none(),
            "UNDO removes the line drawn after the move"
        );
        assert_eq!(entity_count(&app), before, "the circle drawn before the capture stays");
    }
}

#[cfg(test)]
mod w20k_stretch_selection_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use crate::command::StepInput;
    use codec::entities::{EntityType, Line};
    use codec::types::Vector3;
    use glam::DVec3;

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        app
    }

    fn point(x: f64, y: f64) -> StepInput {
        StepInput::Point(DVec3::new(x, y, 0.0))
    }

    /// STRETCH's crossing window selects the objects it crosses, as feedback, before
    /// its undo step opens. An undone STRETCH must restore the selection the user
    /// had when it started (here none), not that feedback selection.
    #[test]
    fn an_undone_stretch_restores_the_selection_it_started_with() {
        let mut app = fresh_app();
        let i = app.active_tab;
        let line = app.tabs[i].scene.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(10.0, 0.0, 0.0),
        )));
        assert!(app.tabs[i].scene.selected.is_empty(), "nothing is selected before STRETCH");
        succeeds(&mut app, |a| a.run_command_line("STRETCH"));
        succeeds(&mut app, |a| a.feed_command(StepInput::Text("CP".to_string())));
        for (x, y) in [(-1.0, -2.0), (5.0, -2.0), (5.0, 2.0), (-1.0, 2.0)] {
            succeeds(&mut app, |a| a.feed_command(point(x, y)));
        }
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
        succeeds(&mut app, |a| a.feed_command(point(0.0, 0.0)));
        succeeds(&mut app, |a| a.feed_command(point(3.0, 0.0)));
        let start_x = match app.tabs[i].scene.document.get_entity(line) {
            Some(EntityType::Line(moved)) => moved.start.x,
            other => panic!("expected the line, got {other:?}"),
        };
        assert_eq!(start_x, 3.0, "STRETCH moved the crossed end of the line");
        app.automation_op(r#"{"op":"undo"}"#);
        assert!(
            app.tabs[i].scene.selected.is_empty(),
            "UNDO restores the empty selection STRETCH started with"
        );
    }
}

/// PF1-017 `history_bytes_after_100_commands`. Benches cannot construct the app
/// (`OpenCADStudio::new` is crate-private), so the metric is measured here, in
/// the owner's own tests: 100 steps of a mixed sequence (layer add, block define,
/// erase, line add) on a 200k-line model space, then the retained estimate of
/// the undo stack. Run with `--ignored --nocapture`.
#[cfg(test)]
mod pf1_017_history_bytes {
    use crate::app::test_outcome::succeeds;
    use super::{HistorySnapshot, OpenCADStudio};
    use codec::entities::Line;
    use codec::tables::{BlockRecord, Layer};
    use codec::types::Vector3;
    use codec::{EntityType, Handle};

    const MODEL_LINES: usize = 200_000;
    const STEPS: usize = 100;

    #[test]
    #[ignore = "measurement: prints history_bytes_after_100_commands"]
    fn history_bytes_after_100_commands() {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        let mut lines: Vec<Handle> = Vec::with_capacity(MODEL_LINES);
        for k in 0..MODEL_LINES {
            let mut line = Line::new();
            line.start = Vector3::new(k as f64, 0.0, 0.0);
            line.end = Vector3::new(k as f64, 1.0, 0.0);
            lines.push(app.tabs[i].scene.add_entity(EntityType::Line(line)));
        }
        for step in 0..STEPS {
            app.push_undo_snapshot(i, format!("PF1017 {step}"));
            match step % 4 {
                0 => {
                    app.tabs[i]
                        .scene
                        .document
                        .layers
                        .add(Layer::new(format!("PF1017L{step}")))
                        .expect("layer added");
                }
                1 => {
                    let handle = app.tabs[i].scene.document.allocate_handle();
                    let mut record = BlockRecord::new(format!("PF1017B{step}"));
                    record.handle = handle;
                    app.tabs[i]
                        .scene
                        .document
                        .block_records
                        .add(record)
                        .expect("block defined");
                }
                2 => app.tabs[i].scene.erase_entities(&[lines[step]]),
                _ => {
                    let mut line = Line::new();
                    line.start = Vector3::new(-(step as f64), 0.0, 0.0);
                    line.end = Vector3::new(-(step as f64), 1.0, 0.0);
                    app.tabs[i].scene.add_entity(EntityType::Line(line));
                }
            }
            app.finish_pending_history(i);
        }
        let steps = app.tabs[i].history.undo_stack.len();
        let bytes: usize = app.tabs[i]
            .history
            .undo_stack
            .iter()
            .map(HistorySnapshot::estimated_bytes)
            .sum();
        println!("history_bytes_after_100_commands: {bytes} bytes over {steps} steps");
        assert_eq!(steps, STEPS);
        // About four times the measured 40,890 bytes.
        const BYTES_BOUND: usize = 160_000;
        assert!(
            bytes <= BYTES_BOUND,
            "history holds {bytes} bytes, over {BYTES_BOUND}"
        );
    }

    /// Clicks a world point through the viewport messages, as the trim session
    /// test does.
    fn click(app: &mut OpenCADStudio, world: (f64, f64)) {
        let i = app.active_tab;
        let bounds = iced::Rectangle::with_size(iced::Size::new(800.0, 600.0));
        let at = app.tabs[i]
            .scene
            .camera
            .borrow()
            .project(glam::DVec3::new(world.0, world.1, 0.0), bounds)
            .expect("the point is on screen");
        let _ = app.update(crate::app::Message::ViewportMove(iced::Point::new(
            at.x, at.y,
        )));
        let _ = app.update(crate::app::Message::ViewportLeftPress);
        let _ = app.update(crate::app::Message::ViewportLeftRelease);
    }

    fn fresh_drawing() -> (OpenCADStudio, usize) {
        let mut app = OpenCADStudio::new_for_test();
        app.automation_op(r#"{"op":"new"}"#);
        let i = app.active_tab;
        app.tabs[i].scene.selection.borrow_mut().view.vp_size = (800.0, 600.0);
        app.snapper.snap_enabled = false;
        app.snapper.grid_snap_on = false;
        app.snapper.otrack_enabled = false;
        app.ortho_mode = false;
        app.polar_mode = false;
        (app, i)
    }

    /// PF1-017 `trim_fence_50k`: a Standard-mode TRIM over 50,000 fenced lines and
    /// 50,000 short cutting edges (each crosses one line), all selected with Enter,
    /// timed from the fence keyword to Enter, through the app's input path. Quick mode refuses the fence, so the
    /// harness runs Standard, the way the TRIM session tests do, and restores the
    /// process-wide defaults afterwards. Each sample builds its own drawing. Run
    /// in release: `--release --ignored --nocapture`.
    #[test]
    #[ignore = "measurement: prints trim_fence_50k"]
    fn trim_fence_50k() {
        use crate::command::StepInput;
        use crate::modules::draw::defaults::{self, EditMode, ProjectMode};
        use std::time::Instant;

        const LINES: usize = 50_000;
        const SAMPLES: usize = 3;
        let saved = (
            defaults::get_trim_extend_mode(),
            defaults::get_project_mode(),
            defaults::get_implied_edges(),
        );
        defaults::set_trim_extend_mode(EditMode::Standard);
        defaults::set_project_mode(ProjectMode::Ucs);
        defaults::set_implied_edges(false);
        let mut times = Vec::with_capacity(SAMPLES);
        let mut trimmed_lines = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let (mut app, i) = fresh_drawing();
            for k in 0..LINES {
                let y = k as f64 * 0.00002;
                app.tabs[i]
                    .scene
                    .add_entity(EntityType::Line(codec::entities::Line::from_points(
                        Vector3::new(0.0, y, 0.0),
                        Vector3::new(10.0, y, 0.0),
                    )));
            }
            // One short cutting edge at x = 7 for each line: it reaches its own line
            // and no other, so the drawing has 50,000 cutting edges.
            for k in 0..LINES {
                let y = k as f64 * 0.00002;
                app.tabs[i]
                    .scene
                    .add_entity(EntityType::Line(codec::entities::Line::from_points(
                        Vector3::new(7.0, y - 0.00001, 0.0),
                        Vector3::new(7.0, y + 0.00001, 0.0),
                    )));
            }
            succeeds(&mut app, |a| a.run_command_line("TRIM"));
            // Enter selects every object as a cutting edge; the fence at x = 5 then
            // crosses each of the 50,000 lines and its trim stops at the edge at x = 7.
            succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
            let started = Instant::now();
            succeeds(&mut app, |a| a.feed_command(StepInput::Text("F".to_string())));
            click(&mut app, (5.0, 0.0));
            click(&mut app, (5.0, 1.0));
            succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
            times.push(started.elapsed().as_micros() as f64);
            // A line trimmed at the fence keeps only the part past the edge, [7, 10].
            let trimmed = app.tabs[i]
                .scene
                .document
                .entities()
                .filter(|e| match e {
                    EntityType::Line(line) => {
                        let lo = line.start.x.min(line.end.x);
                        let hi = line.start.x.max(line.end.x);
                        (lo - 7.0).abs() < 1e-6 && (hi - 10.0).abs() < 1e-6
                    }
                    _ => false,
                })
                .count();
            trimmed_lines.push(trimmed);
        }
        defaults::set_trim_extend_mode(saved.0);
        defaults::set_project_mode(saved.1);
        defaults::set_implied_edges(saved.2);
        for trimmed in &trimmed_lines {
            assert_eq!(*trimmed, LINES, "the fence trims every line it crosses");
        }
        times.sort_by(|a, b| a.total_cmp(b));
        // About four times the first measured release median after the broad
        // phase (6.44 s), with the machine under other sessions' load. Before the
        // broad phase each cut read every boundary, so the cost grew with the square
        // of the object count.
        const BOUND_US: f64 = 25_000_000.0;
        let median = times[SAMPLES / 2];
        println!(
            "trim_fence_50k: median {median:.2} us over {SAMPLES} samples, {} lines trimmed",
            trimmed_lines[0]
        );
        assert!(
            median <= BOUND_US,
            "trim_fence_50k median {median:.0} us is over {BOUND_US:.0} us"
        );
    }

    /// PF1-017 `overkill_10k`: OVERKILL over 10,000 selected lines of which half
    /// are duplicates, timed from the selection to the end of the command, through
    /// the app's input path. Run in release: `--release --ignored --nocapture`.
    #[test]
    #[ignore = "measurement: prints overkill_10k"]
    fn overkill_10k() {
        use crate::command::StepInput;
        use std::time::Instant;

        const UNIQUE: usize = 5_000;
        const SAMPLES: usize = 3;
        let mut times = Vec::with_capacity(SAMPLES);
        for _ in 0..SAMPLES {
            let (mut app, i) = fresh_drawing();
            let mut handles = Vec::with_capacity(2 * UNIQUE);
            for _copy in 0..2 {
                for k in 0..UNIQUE {
                    let x = k as f64;
                    handles.push(app.tabs[i].scene.add_entity(EntityType::Line(
                        codec::entities::Line::from_points(
                            Vector3::new(x, 0.0, 0.0),
                            Vector3::new(x + 0.5, 0.0, 0.0),
                        ),
                    )));
                }
            }
            app.tabs[i].scene.select_entities(&handles);
            let started = Instant::now();
            succeeds(&mut app, |a| a.run_command_line("OVERKILL"));
            succeeds(&mut app, |a| a.feed_command(StepInput::Enter));
            times.push(started.elapsed().as_micros() as f64);
            assert_eq!(
                app.tabs[i].scene.document.entities().count(),
                UNIQUE,
                "one of each duplicate pair is left"
            );
        }
        times.sort_by(|a, b| a.total_cmp(b));
        // About four times the first release medians (1.9 s to 2.0 s), measured
        // while other sessions held the machine near full CPU.
        const BOUND_US: f64 = 8_000_000.0;
        let median = times[SAMPLES / 2];
        println!("overkill_10k: median {median:.2} us over {SAMPLES} samples");
        assert!(
            median <= BOUND_US,
            "overkill_10k median {median:.0} us is over {BOUND_US:.0} us"
        );
    }
}
