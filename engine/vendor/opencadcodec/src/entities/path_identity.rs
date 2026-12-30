//! Durable identity for vertices and segments of editable 2D polylines.
//!
//! Vertex IDs use the native LWPOLYLINE / 2D POLYLINE fields when available.
//! The entity XDATA record also stores both ID sequences so older save formats
//! that omit native vertex IDs can retain them. Segment IDs are always stored
//! in that entity-owned record because the CAD formats have no matching native
//! segment-ID field.

use super::EntityType;
use crate::types::Handle;
use crate::xdata::{ExtendedData, ExtendedDataRecord, XDataValue};
use std::collections::HashSet;

pub const PATH_ID_XDATA_APPLICATION: &str = "TYREX_PATH_IDS";
const PATH_ID_SIGNATURE: &str = "TYREX_PATH_IDENTITY";
const PATH_ID_VERSION: i16 = 2;
const BINARY_CHUNK_BYTES: usize = 120;

/// Identifies a vertex or a segment within one owning entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PathSubentityKind {
    Vertex,
    Segment,
}

/// Durable subentity reference. The handle scopes the ID to its entity.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PathSubentityRef {
    pub entity: Handle,
    pub kind: PathSubentityKind,
    pub id: i32,
}

/// Result for one old subentity after a topology edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathRefOutcome {
    /// The same subentity remains and now has this ID and ordinal.
    Mapped { id: i32, index: usize },
    /// The subentity was deleted by the edit.
    Removed,
    /// The edit split or ambiguously changed the old subentity.
    Invalidated,
}

/// Identity data carried by one 2D polyline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathIdentity {
    pub vertex_ids: Vec<i32>,
    pub segment_ids: Vec<i32>,
    /// First ID that has never been allocated on this entity. Zero means the
    /// signed 32-bit ID space is exhausted. Gaps below this value are implicit
    /// tombstones and are never recycled.
    pub next_id: i32,
    /// Ordered geometry signature used to reject stale XDATA fallback after
    /// an external topology replacement in formats without native vertex IDs.
    pub geometry_fingerprint: u64,
}

/// Index remap emitted by one path edit. Entries are in old vertex/segment
/// order, which lets existing consumers migrate without changing their stored
/// native marker format.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathIdentityRemap {
    pub entity: Handle,
    pub vertices: Vec<PathRefOutcome>,
    pub segments: Vec<PathRefOutcome>,
}

/// Resolve a durable path reference against the current entity image.
pub fn resolve_path_reference(
    entity: &EntityType,
    reference: PathSubentityRef,
) -> Option<usize> {
    if entity.common().handle != reference.entity {
        return None;
    }
    let identity = read_path_identity(entity)?;
    let values = match reference.kind {
        PathSubentityKind::Vertex => &identity.vertex_ids,
        PathSubentityKind::Segment => &identity.segment_ids,
    };
    let mut matches = values
        .iter()
        .enumerate()
        .filter_map(|(index, id)| (*id == reference.id).then_some(index));
    let index = matches.next()?;
    matches.next().is_none().then_some(index)
}

/// Read IDs that are already complete and unambiguous on this entity.
pub fn read_path_identity(entity: &EntityType) -> Option<PathIdentity> {
    let native_vertex_ids = native_vertex_ids(entity)?;
    let max_parts = native_vertex_ids.len().max(segment_count(entity)?);
    let stored = read_xdata_identity(&entity.common().extended_data, max_parts)?;
    if stored.vertex_ids.len() != native_vertex_ids.len()
        || stored.segment_ids.len() != segment_count(entity)?
        || !valid_ids(&stored.vertex_ids)
        || !valid_ids(&stored.segment_ids)
        || !fallback_matches_entity(&stored, entity, &native_vertex_ids)
    {
        return None;
    }
    Some(stored)
}

/// Ensure usable identity on a polyline, preserving valid existing IDs.
/// Returns `None` for an unsupported entity or an exhausted ID space.
pub fn ensure_path_identity(entity: &mut EntityType) -> Option<PathIdentity> {
    let mut candidate = entity.clone();
    let identity = ensure_path_identity_inner(&mut candidate)?;
    *entity = candidate;
    Some(identity)
}

/// Preserve the allocator high-water from the currently installed entity when
/// history restores an earlier image. This keeps IDs retired by an undone
/// edit from being assigned to a later vertex or segment.
pub fn preserve_path_allocation(
    live: &EntityType,
    target: &mut EntityType,
) -> Result<(), String> {
    if !is_path_entity(target) {
        return Ok(());
    }
    let live_identity = if is_path_entity(live) {
        let mut live_image = live.clone();
        Some(ensure_path_identity(&mut live_image).ok_or_else(|| {
            "live polyline allocator metadata is malformed".to_string()
        })?)
    } else {
        None
    };
    let mut candidate = target.clone();
    let target_identity = ensure_path_identity(&mut candidate)
        .ok_or_else(|| "history polyline identity metadata is malformed".to_string())?;
    let next_id = match live_identity.map(|identity| identity.next_id) {
        Some(0) => 0,
        Some(_) if target_identity.next_id == 0 => 0,
        Some(live_next) => live_next.max(target_identity.next_id),
        None => target_identity.next_id,
    };
    write_xdata_identity(
        &mut candidate,
        &target_identity.vertex_ids,
        &target_identity.segment_ids,
        next_id,
    )
    .ok_or_else(|| "cannot preserve polyline allocator high-water".to_string())?;
    *target = candidate;
    Ok(())
}

fn ensure_path_identity_inner(entity: &mut EntityType) -> Option<PathIdentity> {
    let current = native_vertex_ids(entity)?;
    let expected_segments = segment_count(entity)?;
    let has_reserved_record = entity
        .common()
        .extended_data
        .get_record(PATH_ID_XDATA_APPLICATION)
        .is_some();
    let max_parts = current.len().max(expected_segments);
    let parsed_stored = read_xdata_identity(&entity.common().extended_data, max_parts);
    if has_reserved_record && parsed_stored.is_none() {
        return None;
    }
    let stored = parsed_stored.filter(|identity| fallback_matches_entity(identity, entity, &current));
    if has_reserved_record && stored.is_none() {
        return None;
    }

    let mut used = HashSet::new();
    let mut next_id = stored.as_ref().map_or(1, |identity| identity.next_id);
    let mut vertex_ids = Vec::with_capacity(current.len());
    for (index, id) in current.iter().copied().enumerate() {
        let fallback = stored
            .as_ref()
            .filter(|identity| {
                identity.vertex_ids.len() == current.len()
                    && identity.segment_ids.len() == expected_segments
                    && valid_ids(&identity.vertex_ids)
                    && valid_ids(&identity.segment_ids)
            })
            .map(|identity| identity.vertex_ids[index]);
        let candidate = if id > 0 && used.insert(id) {
            advance_id_counter(&mut next_id, id);
            id
        } else if id == 0 && fallback.is_some_and(|value| used.insert(value)) {
            let value = fallback.unwrap();
            advance_id_counter(&mut next_id, value);
            value
        } else {
            allocate_id(&mut used, &mut next_id)?
        };
        vertex_ids.push(candidate);
    }

    let mut segment_ids = match stored.filter(|identity| {
        identity.vertex_ids.len() == current.len()
            && identity.segment_ids.len() == expected_segments
            && valid_ids(&identity.segment_ids)
            && identity
                .vertex_ids
                .iter()
                .zip(&vertex_ids)
                .all(|(stored, current)| stored == current)
    }) {
        Some(identity) if identity.segment_ids.iter().all(|id| !used.contains(id)) => {
            for id in &identity.segment_ids {
                used.insert(*id);
                advance_id_counter(&mut next_id, *id);
            }
            identity.segment_ids
        }
        _ => Vec::new(),
    };
    if segment_ids.is_empty() && expected_segments > 0 {
        segment_ids.reserve(expected_segments);
        for _ in 0..expected_segments {
            segment_ids.push(allocate_id(&mut used, &mut next_id)?);
        }
    }

    set_native_vertex_ids(entity, &vertex_ids)?;
    let geometry_fingerprint = write_xdata_identity(entity, &vertex_ids, &segment_ids, next_id)?;
    Some(PathIdentity {
        vertex_ids,
        segment_ids,
        next_id,
        geometry_fingerprint,
    })
}

/// Prepare identity for a known PEDIT Insert operation and return exact
/// outcomes for every old vertex and segment. The segment being split is
/// invalidated; untouched segments retain their IDs even when their ordinals
/// shift.
pub fn insert_vertex_identity_remap(
    before: &EntityType,
    after: &mut EntityType,
    index: usize,
) -> Result<PathIdentityRemap, String> {
    let mut candidate = after.clone();
    let remap = insert_vertex_identity_remap_inner(before, &mut candidate, index)
        .ok_or_else(|| "cannot assign durable IDs for this polyline insertion".to_string())?;
    *after = candidate;
    Ok(remap)
}

fn insert_vertex_identity_remap_inner(
    before: &EntityType,
    after: &mut EntityType,
    index: usize,
) -> Option<PathIdentityRemap> {
    if !same_path_kind(before, after) {
        return None;
    }
    let mut before_image = before.clone();
    let old = ensure_path_identity(&mut before_image)?;
    let old_count = old.vertex_ids.len();
    let old_segments = old.segment_ids.len();
    if index >= old_count || native_vertex_ids(after)?.len() != old_count.checked_add(1)? {
        return None;
    }
    if is_closed(before) != is_closed(after) {
        return None;
    }

    let new_count = old_count + 1;
    let inserted_index = index + 1;
    let mut used: HashSet<i32> = old
        .vertex_ids
        .iter()
        .chain(old.segment_ids.iter())
        .copied()
        .collect();
    let mut next_id = old.next_id;
    let mut vertex_ids = Vec::with_capacity(new_count);
    for new_index in 0..new_count {
        if new_index == inserted_index {
            vertex_ids.push(allocate_id(&mut used, &mut next_id)?);
        } else {
            let old_index = if new_index < inserted_index {
                new_index
            } else {
                new_index - 1
            };
            vertex_ids.push(old.vertex_ids[old_index]);
        }
    }

    let split = index < old_segments;
    let expected_new_segments = segment_count(after)?;
    if expected_new_segments != old_segments + 1 {
        return None;
    }
    let mut segment_ids = vec![0; expected_new_segments];
    let mut segment_outcomes = Vec::with_capacity(old_segments);
    for (old_index, old_id) in old.segment_ids.iter().copied().enumerate() {
        if split && old_index == index {
            segment_outcomes.push(PathRefOutcome::Invalidated);
            continue;
        }
        let new_index = old_index + usize::from(split && old_index > index);
        segment_ids[new_index] = old_id;
        segment_outcomes.push(PathRefOutcome::Mapped {
            id: old_id,
            index: new_index,
        });
    }
    for value in &mut segment_ids {
        if *value == 0 {
            *value = allocate_id(&mut used, &mut next_id)?;
        }
    }

    set_native_vertex_ids(after, &vertex_ids)?;
    write_xdata_identity(after, &vertex_ids, &segment_ids, next_id)?;
    let vertices = old
        .vertex_ids
        .iter()
        .enumerate()
        .map(|(old_index, id)| PathRefOutcome::Mapped {
            id: *id,
            index: old_index + usize::from(old_index > index),
        })
        .collect();
    Some(PathIdentityRemap {
        entity: before.common().handle,
        vertices,
        segments: segment_outcomes,
    })
}

/// Reconcile a replacement made outside a typed path operation. Unique carried
/// IDs or an exact unchanged vertex sequence establish vertex identity; segment
/// IDs survive only when their directed endpoint pair still exists. Ambiguous
/// references are invalidated, and absent vertices/edges are reported removed.
pub fn reconcile_path_replacement(
    before: &EntityType,
    after: &mut EntityType,
) -> Result<Option<PathIdentityRemap>, String> {
    if !is_path_entity(before) && !is_path_entity(after) {
        return Ok(None);
    }
    let mut candidate = after.clone();
    let remap = reconcile_path_replacement_inner(before, &mut candidate)
        .ok_or_else(|| "cannot reconcile durable IDs for this path replacement".to_string())?;
    *after = candidate;
    Ok(Some(remap))
}

fn reconcile_path_replacement_inner(
    before: &EntityType,
    after: &mut EntityType,
) -> Option<PathIdentityRemap> {
    if !is_path_entity(before) {
        ensure_path_identity(after)?;
        return Some(PathIdentityRemap {
            entity: before.common().handle,
            vertices: Vec::new(),
            segments: Vec::new(),
        });
    }
    let mut before_image = before.clone();
    let old = ensure_path_identity(&mut before_image)?;
    let entity_handle = before.common().handle;

    if !is_path_entity(after) {
        return Some(PathIdentityRemap {
            entity: entity_handle,
            vertices: vec![PathRefOutcome::Invalidated; old.vertex_ids.len()],
            segments: vec![PathRefOutcome::Invalidated; old.segment_ids.len()],
        });
    }
    let old_vertex_count = old.vertex_ids.len();
    let old_segment_count = old.segment_ids.len();
    let mut after_ids = native_vertex_ids(after)?;
    let after_segment_count = segment_count(after)?;
    let record_present = after
        .common()
        .extended_data
        .get_record(PATH_ID_XDATA_APPLICATION)
        .is_some();
    let max_parts = old_vertex_count
        .max(old_segment_count)
        .max(after_ids.len())
        .max(after_segment_count);
    let after_record = read_xdata_identity(&after.common().extended_data, max_parts);
    if record_present && after_record.is_none() {
        return None;
    }
    let counter_regressed = after_record.as_ref().is_some_and(|identity| {
        (old.next_id == 0 && identity.next_id != 0)
            || (old.next_id > 0
                && identity.next_id > 0
                && identity.next_id < old.next_id)
            || (old.next_id > 0
                && identity.next_id == 0
                && identity
                    .vertex_ids
                    .iter()
                    .chain(identity.segment_ids.iter())
                    .all(|id| *id != i32::MAX))
    });
    if counter_regressed {
        return None;
    }
    let mut next_id = match &after_record {
        Some(identity) if old.next_id == 0 || identity.next_id == 0 => 0,
        Some(identity) => identity.next_id.max(old.next_id),
        None => old.next_id,
    };
    let stored_identity = after_record.filter(|identity| {
        fallback_matches_entity(identity, after, &after_ids)
            && identity.segment_ids.len() == after_segment_count
    });
    let geometry_unchanged = same_path_geometry_sequence(before, after);
    let input_vertex_ids = if after_ids.iter().any(|id| *id > 0) {
        Some(after_ids.clone())
    } else {
        stored_identity
            .as_ref()
            .map(|identity| identity.vertex_ids.clone())
            .or_else(|| geometry_unchanged.then(|| old.vertex_ids.clone()))
    };
    let mut input_was_exact = input_vertex_ids.is_some();
    let mut used: HashSet<i32> = old
        .vertex_ids
        .iter()
        .chain(old.segment_ids.iter())
        .copied()
        .collect();
    let mut candidate_ids = input_vertex_ids.unwrap_or_else(|| vec![0; after_ids.len()]);
    let mut candidate_counts = std::collections::HashMap::<i32, usize>::new();
    for id in &candidate_ids {
        if *id > 0 {
            *candidate_counts.entry(*id).or_default() += 1;
        }
    }
    let mut seen_candidate = HashSet::new();
    for id in &mut candidate_ids {
        let unique = *id > 0
            && candidate_counts.get(id) == Some(&1)
            && seen_candidate.insert(*id);
        if !unique {
            input_was_exact = false;
            *id = allocate_id(&mut used, &mut next_id)?;
        } else if old.vertex_ids.contains(id) {
            // Exact carried identity; keep it.
        } else if old.next_id > 0 && *id >= old.next_id {
            used.insert(*id);
            advance_id_counter(&mut next_id, *id);
        } else {
            // An ID below the high-water mark that is not live is a tombstone.
            // Treat it as a new vertex with a fresh ID, never as a resurrection.
            input_was_exact = false;
            *id = allocate_id(&mut used, &mut next_id)?;
        }
    }
    let mut vertex_outcomes = Vec::with_capacity(old_vertex_count);
    for old_id in &old.vertex_ids {
        let matches: Vec<_> = candidate_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| (id == old_id).then_some(index))
            .collect();
        let outcome = match matches.as_slice() {
            [index] => PathRefOutcome::Mapped { id: *old_id, index: *index },
            [] if input_was_exact && candidate_ids.len() < old_vertex_count => PathRefOutcome::Removed,
            [] => PathRefOutcome::Invalidated,
            _ => PathRefOutcome::Invalidated,
        };
        vertex_outcomes.push(outcome);
    }

    let mut segment_ids = vec![0; after_segment_count];
    let trusted_segment_ids = stored_identity
        .as_ref()
        .filter(|identity| identity.vertex_ids == candidate_ids);
    if let Some(identity) = trusted_segment_ids {
        segment_ids.clone_from(&identity.segment_ids);
    }
    let mut segment_seen = HashSet::new();
    for (new_index, id) in segment_ids.iter_mut().enumerate() {
        let endpoints = segment_endpoints(&candidate_ids, is_closed(after), new_index)?;
        if *id == 0 {
            let matches: Vec<_> = old.segment_ids
                .iter()
                .enumerate()
                .filter_map(|(index, old_id)| {
                    (segment_endpoints(&old.vertex_ids, is_closed(before), index) == Some(endpoints))
                        .then_some(*old_id)
                })
                .collect();
            if let [old_id] = matches.as_slice() {
                *id = *old_id;
            }
        }
        let old_index = old.segment_ids.iter().enumerate().find_map(|(index, old_id)| {
            let old_endpoints = segment_endpoints(&old.vertex_ids, is_closed(before), index)?;
            (old_endpoints == endpoints && *id == *old_id).then_some(index)
        });
        if old_index.is_some() {
            if !segment_seen.insert(*id) {
                *id = allocate_id(&mut used, &mut next_id)?;
            }
            continue;
        }
        if *id > 0 && !old.segment_ids.contains(id) && !segment_seen.contains(id) {
            if old.next_id > 0 && *id >= old.next_id {
                used.insert(*id);
                advance_id_counter(&mut next_id, *id);
                segment_seen.insert(*id);
                continue;
            }
        }
        *id = allocate_id(&mut used, &mut next_id)?;
        segment_seen.insert(*id);
    }

    let mut segment_outcomes = Vec::with_capacity(old_segment_count);
    for (old_index, old_id) in old.segment_ids.iter().enumerate() {
        let old_endpoints = segment_endpoints(&old.vertex_ids, is_closed(before), old_index)?;
        let matches: Vec<_> = segment_ids
            .iter()
            .enumerate()
            .filter_map(|(index, id)| {
                (id == old_id
                    && segment_endpoints(&candidate_ids, is_closed(after), index)
                        == Some(old_endpoints))
                .then_some(index)
            })
            .collect();
        let outcome = match matches.as_slice() {
            [index] => PathRefOutcome::Mapped { id: *old_id, index: *index },
            [] => {
                let endpoints_remain = candidate_ids.contains(&old_endpoints.0)
                    && candidate_ids.contains(&old_endpoints.1);
                if !input_was_exact {
                    PathRefOutcome::Invalidated
                } else if !endpoints_remain {
                    PathRefOutcome::Removed
                } else if is_closed(before)
                    && !is_closed(after)
                    && old_index + 1 == old_segment_count
                {
                    PathRefOutcome::Removed
                } else {
                    PathRefOutcome::Invalidated
                }
            }
            _ => PathRefOutcome::Invalidated,
        };
        segment_outcomes.push(outcome);
    }

    // All validation, ID allocation, and remap calculation precede writes.
    after_ids.clone_from(&candidate_ids);
    set_native_vertex_ids(after, &after_ids)?;
    write_xdata_identity(after, &after_ids, &segment_ids, next_id)?;
    Some(PathIdentityRemap {
        entity: entity_handle,
        vertices: vertex_outcomes,
        segments: segment_outcomes,
    })
}

/// Build a durable reference from the current ordinal.
pub fn path_reference(
    entity: &EntityType,
    kind: PathSubentityKind,
    index: usize,
) -> Option<PathSubentityRef> {
    let identity = read_path_identity(entity)?;
    let ids = match kind {
        PathSubentityKind::Vertex => &identity.vertex_ids,
        PathSubentityKind::Segment => &identity.segment_ids,
    };
    Some(PathSubentityRef {
        entity: entity.common().handle,
        kind,
        id: *ids.get(index)?,
    })
}

fn read_xdata_identity(data: &ExtendedData, maximum_parts: usize) -> Option<PathIdentity> {
    let values = &data.get_record(PATH_ID_XDATA_APPLICATION)?.values;
    let [XDataValue::String(signature), XDataValue::Integer16(version), XDataValue::Integer32(vertex_count), rest @ ..] =
        values.as_slice()
    else {
        return None;
    };
    if signature != PATH_ID_SIGNATURE
        || *version != PATH_ID_VERSION
        || *vertex_count < 0
        || usize::try_from(*vertex_count).ok()? > maximum_parts
    {
        return None;
    }
    let mut cursor = 0;
    let vertex_ids = read_id_stream(rest, &mut cursor, *vertex_count as usize)?;
    let XDataValue::Integer32(segment_count) = rest.get(cursor)? else {
        return None;
    };
    cursor += 1;
    if *segment_count < 0 || usize::try_from(*segment_count).ok()? > maximum_parts {
        return None;
    }
    let segment_ids = read_id_stream(rest, &mut cursor, *segment_count as usize)?;
    let XDataValue::Integer32(next_id) = rest.get(cursor)? else {
        return None;
    };
    cursor += 1;
    let Some(XDataValue::BinaryData(fingerprint_bytes)) = rest.get(cursor) else {
        return None;
    };
    cursor += 1;
    if fingerprint_bytes.len() != 8 || *next_id < 0 {
        return None;
    }
    let geometry_fingerprint = u64::from_le_bytes(fingerprint_bytes.as_slice().try_into().ok()?);
    let max_id = vertex_ids
        .iter()
        .chain(segment_ids.iter())
        .copied()
        .max()
        .unwrap_or(0);
    if *next_id > 0 && *next_id <= max_id {
        return None;
    }
    (cursor == rest.len()).then_some(PathIdentity {
        vertex_ids,
        segment_ids,
        next_id: *next_id,
        geometry_fingerprint,
    })
}

fn read_id_stream(values: &[XDataValue], cursor: &mut usize, count: usize) -> Option<Vec<i32>> {
    if count == 0 {
        return Some(Vec::new());
    }
    let mut bytes = Vec::new();
    while let Some(XDataValue::BinaryData(chunk)) = values.get(*cursor) {
        if chunk.is_empty() {
            return None;
        }
        bytes.extend_from_slice(chunk);
        *cursor += 1;
    }
    decode_id_runs(&bytes, count)
}

fn write_xdata_identity(
    entity: &mut EntityType,
    vertex_ids: &[i32],
    segment_ids: &[i32],
    next_id: i32,
) -> Option<u64> {
    if !valid_ids(vertex_ids)
        || !valid_ids(segment_ids)
        || next_id < 0
        || (next_id > 0
            && vertex_ids
                .iter()
                .chain(segment_ids.iter())
                .any(|id| *id >= next_id))
    {
        return None;
    }
    let geometry_fingerprint = path_fingerprint(entity)?;
    let mut record = ExtendedDataRecord::new(PATH_ID_XDATA_APPLICATION);
    record.values.push(XDataValue::String(PATH_ID_SIGNATURE.to_string()));
    record.values.push(XDataValue::Integer16(PATH_ID_VERSION));
    record.values.push(XDataValue::Integer32(vertex_ids.len() as i32));
    append_id_stream(&mut record.values, vertex_ids);
    record.values.push(XDataValue::Integer32(segment_ids.len() as i32));
    append_id_stream(&mut record.values, segment_ids);
    record.values.push(XDataValue::Integer32(next_id));
    record
        .values
        .push(XDataValue::BinaryData(geometry_fingerprint.to_le_bytes().to_vec()));
    let common = entity.common_mut();
    common.raw_record = None;
    common.extended_data.upsert_record(record);
    Some(geometry_fingerprint)
}

fn append_id_stream(values: &mut Vec<XDataValue>, ids: &[i32]) {
    let bytes = encode_id_runs(ids);
    values.extend(
        bytes
            .chunks(BINARY_CHUNK_BYTES)
            .map(|chunk| XDataValue::BinaryData(chunk.to_vec())),
    );
}

/// Run-length encoding keeps long polylines well below XDATA's per-entity
/// payload ceiling. IDs allocated in path order form long consecutive runs;
/// signed deltas also encode the small backward jumps after insertion.
fn encode_id_runs(ids: &[i32]) -> Vec<u8> {
    let mut bytes = Vec::new();
    let mut index = 0;
    let mut previous_end = 0i32;
    while index < ids.len() {
        let start_index = index;
        while index + 1 < ids.len()
            && ids[index].checked_add(1) == Some(ids[index + 1])
        {
            index += 1;
        }
        let start = ids[start_index];
        let end = ids[index];
        let delta = start - previous_end;
        let zigzag = ((delta << 1) ^ (delta >> 31)) as u32;
        encode_varint(zigzag, &mut bytes);
        encode_varint((index - start_index + 1) as u32, &mut bytes);
        previous_end = end;
        index += 1;
    }
    bytes
}

fn decode_id_runs(bytes: &[u8], count: usize) -> Option<Vec<i32>> {
    let mut cursor = 0;
    let mut previous_end = 0i32;
    let mut ids = Vec::with_capacity(count);
    while ids.len() < count {
        let delta = decode_varint(bytes, &mut cursor)?;
        let length = usize::try_from(decode_varint(bytes, &mut cursor)?).ok()?;
        if length == 0 || ids.len().checked_add(length)? > count {
            return None;
        }
        let delta = ((delta >> 1) as i32) ^ (-((delta & 1) as i32));
        let start = previous_end.checked_add(delta)?;
        if start <= 0 {
            return None;
        }
        for offset in 0..length {
            let id = start.checked_add(i32::try_from(offset).ok()?)?;
            if id <= 0 {
                return None;
            }
            ids.push(id);
        }
        previous_end = *ids.last()?;
    }
    (cursor == bytes.len()).then_some(ids)
}

fn encode_varint(mut value: u32, output: &mut Vec<u8>) {
    while value >= 0x80 {
        output.push((value as u8 & 0x7f) | 0x80);
        value >>= 7;
    }
    output.push(value as u8);
}

fn decode_varint(bytes: &[u8], cursor: &mut usize) -> Option<u32> {
    let mut value = 0u32;
    let mut shift = 0;
    loop {
        let byte = *bytes.get(*cursor)?;
        *cursor += 1;
        if shift == 28 && byte & 0x7f > 0x0f {
            return None;
        }
        value |= u32::from(byte & 0x7f).checked_shl(shift)?;
        if byte & 0x80 == 0 {
            return Some(value);
        }
        shift += 7;
        if shift >= 35 {
            return None;
        }
    }
}

fn native_vertex_ids(entity: &EntityType) -> Option<Vec<i32>> {
    match entity {
        EntityType::LwPolyline(polyline) => {
            Some(polyline.vertices.iter().map(|vertex| vertex.vertex_id).collect())
        }
        EntityType::Polyline2D(polyline) => {
            Some(polyline.vertices.iter().map(|vertex| vertex.id).collect())
        }
        _ => None,
    }
}

fn set_native_vertex_ids(entity: &mut EntityType, ids: &[i32]) -> Option<()> {
    match entity {
        EntityType::LwPolyline(polyline) if polyline.vertices.len() == ids.len() => {
            for (vertex, id) in polyline.vertices.iter_mut().zip(ids) {
                vertex.vertex_id = *id;
            }
            Some(())
        }
        EntityType::Polyline2D(polyline) if polyline.vertices.len() == ids.len() => {
            for (vertex, id) in polyline.vertices.iter_mut().zip(ids) {
                vertex.id = *id;
            }
            Some(())
        }
        _ => None,
    }
}

fn segment_count(entity: &EntityType) -> Option<usize> {
    let vertices = native_vertex_ids(entity)?.len();
    if vertices < 2 {
        Some(0)
    } else if is_closed(entity) {
        Some(vertices)
    } else {
        Some(vertices - 1)
    }
}

fn segment_endpoints(
    vertex_ids: &[i32],
    closed: bool,
    index: usize,
) -> Option<(i32, i32)> {
    let count = if vertex_ids.len() < 2 {
        0
    } else if closed {
        vertex_ids.len()
    } else {
        vertex_ids.len() - 1
    };
    if index >= count {
        return None;
    }
    let next = if index + 1 == vertex_ids.len() {
        0
    } else {
        index + 1
    };
    Some((*vertex_ids.get(index)?, *vertex_ids.get(next)?))
}

fn same_path_geometry_sequence(before: &EntityType, after: &EntityType) -> bool {
    match (before, after) {
        (EntityType::LwPolyline(first), EntityType::LwPolyline(second)) => {
            first.is_closed == second.is_closed
                && first.vertices.len() == second.vertices.len()
                && first
                    .vertices
                    .iter()
                    .zip(&second.vertices)
                    .all(|(a, b)| a.location == b.location)
                && unique_lw_vertex_positions(&first.vertices)
        }
        (EntityType::Polyline2D(first), EntityType::Polyline2D(second)) => {
            first.flags.is_closed() == second.flags.is_closed()
                && first.vertices.len() == second.vertices.len()
                && first
                    .vertices
                    .iter()
                    .zip(&second.vertices)
                    .all(|(a, b)| a.location == b.location)
                && unique_poly2d_vertex_positions(&first.vertices)
        }
        _ => false,
    }
}

fn unique_lw_vertex_positions(vertices: &[super::LwVertex]) -> bool {
    let mut seen = HashSet::with_capacity(vertices.len());
    vertices.iter().all(|vertex| {
        seen.insert((vertex.location.x.to_bits(), vertex.location.y.to_bits()))
    })
}

fn unique_poly2d_vertex_positions(vertices: &[crate::entities::polyline::Vertex2D]) -> bool {
    let mut seen = HashSet::with_capacity(vertices.len());
    vertices.iter().all(|vertex| {
        seen.insert((
            vertex.location.x.to_bits(),
            vertex.location.y.to_bits(),
            vertex.location.z.to_bits(),
        ))
    })
}

fn is_closed(entity: &EntityType) -> bool {
    match entity {
        EntityType::LwPolyline(polyline) => polyline.is_closed,
        EntityType::Polyline2D(polyline) => polyline.flags.is_closed(),
        _ => false,
    }
}

fn is_path_entity(entity: &EntityType) -> bool {
    matches!(entity, EntityType::LwPolyline(_) | EntityType::Polyline2D(_))
}

fn same_path_kind(first: &EntityType, second: &EntityType) -> bool {
    matches!(
        (first, second),
        (EntityType::LwPolyline(_), EntityType::LwPolyline(_))
            | (EntityType::Polyline2D(_), EntityType::Polyline2D(_))
    )
}

fn valid_ids(ids: &[i32]) -> bool {
    let mut seen = HashSet::with_capacity(ids.len());
    ids.iter().all(|id| *id > 0 && seen.insert(*id))
}

fn fallback_matches_entity(
    identity: &PathIdentity,
    entity: &EntityType,
    native_ids: &[i32],
) -> bool {
    if identity.vertex_ids.len() != native_ids.len()
        || identity.segment_ids.len() != segment_count(entity).unwrap_or(usize::MAX)
        || !valid_ids(&identity.vertex_ids)
        || !valid_ids(&identity.segment_ids)
    {
        return false;
    }
    if native_ids
        .iter()
        .zip(&identity.vertex_ids)
        .any(|(native, fallback)| *native > 0 && native != fallback)
    {
        return false;
    }
    if native_ids.iter().any(|id| *id <= 0) {
        return path_fingerprint(entity) == Some(identity.geometry_fingerprint);
    }
    true
}

fn allocate_id(used: &mut HashSet<i32>, next_id: &mut i32) -> Option<i32> {
    if *next_id <= 0 {
        return None;
    }
    let mut candidate = *next_id;
    while used.contains(&candidate) {
        candidate = candidate.checked_add(1)?;
    }
    used.insert(candidate);
    *next_id = candidate.checked_add(1).unwrap_or(0);
    Some(candidate)
}

fn advance_id_counter(next_id: &mut i32, used_id: i32) {
    if *next_id > 0 && used_id >= *next_id {
        *next_id = used_id.checked_add(1).unwrap_or(0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::entities::{LwPolyline, LwVertex};
    use crate::types::Vector2;

    fn polyline() -> EntityType {
        let mut polyline = LwPolyline::new();
        polyline.vertices = (0..5)
            .map(|index| LwVertex::new(Vector2::new(index as f64, 0.0)))
            .collect();
        EntityType::LwPolyline(polyline)
    }

    #[test]
    fn ambiguous_same_count_replacement_invalidates_refs_and_reverse_maps_only_vertices() {
        let mut before = polyline();
        let identity = ensure_path_identity(&mut before).unwrap();
        let old_vertex = path_reference(&before, PathSubentityKind::Vertex, 1).unwrap();
        let old_segment = path_reference(&before, PathSubentityKind::Segment, 1).unwrap();

        let mut missing_ids = before.clone();
        let EntityType::LwPolyline(path) = &mut missing_ids else { unreachable!() };
        path.vertices.reverse();
        for vertex in &mut path.vertices {
            vertex.vertex_id = 0;
        }
        path.common
            .extended_data
            .remove_record(PATH_ID_XDATA_APPLICATION);
        let remap = reconcile_path_replacement(&before, &mut missing_ids)
            .unwrap()
            .unwrap();
        assert!(remap.vertices.iter().all(|outcome| *outcome == PathRefOutcome::Invalidated));
        assert!(remap.segments.iter().all(|outcome| *outcome == PathRefOutcome::Invalidated));
        assert_eq!(resolve_path_reference(&missing_ids, old_vertex), None);
        assert_eq!(resolve_path_reference(&missing_ids, old_segment), None);
        let new_identity = read_path_identity(&missing_ids).unwrap();
        assert!(new_identity.next_id >= identity.next_id);
        assert!(!new_identity.vertex_ids.contains(&old_vertex.id));

        let mut reversed = before.clone();
        let EntityType::LwPolyline(path) = &mut reversed else { unreachable!() };
        path.vertices.reverse();
        let remap = reconcile_path_replacement(&before, &mut reversed)
            .unwrap()
            .unwrap();
        assert!(matches!(
            remap.vertices[1],
            PathRefOutcome::Mapped { id, index: 3 } if id == old_vertex.id
        ));
        assert!(remap.segments.iter().all(|outcome| *outcome == PathRefOutcome::Invalidated));
        assert_eq!(resolve_path_reference(&reversed, old_vertex), Some(3));
        assert_eq!(resolve_path_reference(&reversed, old_segment), None);
    }

    #[test]
    fn unchanged_legacy_geometry_can_be_seeded_without_guessing_by_count() {
        let before = polyline();
        let mut after = before.clone();
        if let EntityType::LwPolyline(path) = &mut after {
            path.common.layer = "NOTES".to_string();
        }
        let remap = reconcile_path_replacement(&before, &mut after)
            .unwrap()
            .unwrap();
        assert!(remap.vertices.iter().all(|outcome| matches!(outcome, PathRefOutcome::Mapped { .. })));
        assert!(remap.segments.iter().all(|outcome| matches!(outcome, PathRefOutcome::Mapped { .. })));
        let identity = read_path_identity(&after).unwrap();
        assert!(valid_ids(&identity.vertex_ids));
        assert!(valid_ids(&identity.segment_ids));
    }

    #[test]
    fn retired_split_and_deleted_segment_ids_are_never_reallocated() {
        let mut before = polyline();
        ensure_path_identity(&mut before).unwrap();
        let retired_split = path_reference(&before, PathSubentityKind::Segment, 1).unwrap();
        let next_before = read_path_identity(&before).unwrap().next_id;

        let mut inserted = before.clone();
        let EntityType::LwPolyline(path) = &mut inserted else { unreachable!() };
        path.vertices.insert(2, LwVertex::from_coords(1.5, 0.0));
        let first_remap = insert_vertex_identity_remap(&before, &mut inserted, 1).unwrap();
        assert_eq!(first_remap.segments[1], PathRefOutcome::Invalidated);
        assert_eq!(resolve_path_reference(&inserted, retired_split), None);
        let first = read_path_identity(&inserted).unwrap();
        assert!(first.next_id > next_before);

        let mut deleted = inserted.clone();
        let EntityType::LwPolyline(path) = &mut deleted else { unreachable!() };
        path.vertices.remove(2);
        let delete_remap = reconcile_path_replacement(&inserted, &mut deleted)
            .unwrap()
            .unwrap();
        assert!(delete_remap.segments.iter().any(|outcome| matches!(
            outcome,
            PathRefOutcome::Removed | PathRefOutcome::Invalidated
        )));
        let before_second = read_path_identity(&deleted).unwrap();

        let mut inserted_again = deleted.clone();
        let EntityType::LwPolyline(path) = &mut inserted_again else { unreachable!() };
        path.vertices.insert(1, LwVertex::from_coords(0.5, 0.0));
        insert_vertex_identity_remap(&deleted, &mut inserted_again, 0).unwrap();
        let second = read_path_identity(&inserted_again).unwrap();
        assert!(second.next_id > before_second.next_id);
        assert_eq!(resolve_path_reference(&inserted_again, retired_split), None);
    }

    #[test]
    fn undo_target_keeps_live_allocator_high_water() {
        let mut before = polyline();
        ensure_path_identity(&mut before).unwrap();
        let mut live = before.clone();
        let EntityType::LwPolyline(path) = &mut live else { unreachable!() };
        path.vertices.insert(1, LwVertex::from_coords(0.5, 0.0));
        insert_vertex_identity_remap(&before, &mut live, 0).unwrap();
        let abandoned = path_reference(&live, PathSubentityKind::Vertex, 1).unwrap();
        let live_high_water = read_path_identity(&live).unwrap().next_id;

        let mut undo_target = before.clone();
        preserve_path_allocation(&live, &mut undo_target).unwrap();
        let restored = read_path_identity(&undo_target).unwrap();
        assert!(restored.next_id >= live_high_water);
        assert_eq!(resolve_path_reference(&undo_target, abandoned), None);

        let mut next_edit = undo_target.clone();
        let EntityType::LwPolyline(path) = &mut next_edit else { unreachable!() };
        path.vertices.insert(1, LwVertex::from_coords(0.25, 0.0));
        insert_vertex_identity_remap(&undo_target, &mut next_edit, 0).unwrap();
        let new_reference = path_reference(&next_edit, PathSubentityKind::Vertex, 1).unwrap();
        assert_ne!(new_reference.id, abandoned.id);
        assert_eq!(resolve_path_reference(&next_edit, abandoned), None);
    }

    #[test]
    fn malformed_xdata_counts_are_bounded_by_the_actual_path_size() {
        let mut entity = polyline();
        let mut record = ExtendedDataRecord::new(PATH_ID_XDATA_APPLICATION);
        record.values = vec![
            XDataValue::String(PATH_ID_SIGNATURE.to_string()),
            XDataValue::Integer16(PATH_ID_VERSION),
            XDataValue::Integer32(i32::MAX),
        ];
        let EntityType::LwPolyline(path) = &mut entity else { unreachable!() };
        path.common.extended_data.upsert_record(record);

        assert!(read_path_identity(&entity).is_none());
        assert!(ensure_path_identity(&mut entity).is_none());
    }
}

fn path_fingerprint(entity: &EntityType) -> Option<u64> {
    let mut hash = 0xcbf29ce484222325u64;
    let mut add_u64 = |value: u64| {
        for byte in value.to_le_bytes() {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x100000001b3);
        }
    };
    match entity {
        EntityType::LwPolyline(polyline) => {
            add_u64(1);
            add_u64(polyline.is_closed as u64);
            add_u64(polyline.vertices.len() as u64);
            add_u64(polyline.elevation.to_bits());
            for value in [polyline.normal.x, polyline.normal.y, polyline.normal.z] {
                add_u64(value.to_bits());
            }
            for vertex in &polyline.vertices {
                for value in [vertex.location.x, vertex.location.y, vertex.bulge, vertex.start_width, vertex.end_width] {
                    add_u64(value.to_bits());
                }
            }
        }
        EntityType::Polyline2D(polyline) => {
            add_u64(2);
            add_u64(polyline.flags.is_closed() as u64);
            add_u64(polyline.vertices.len() as u64);
            add_u64(polyline.elevation.to_bits());
            for value in [polyline.normal.x, polyline.normal.y, polyline.normal.z] {
                add_u64(value.to_bits());
            }
            for vertex in &polyline.vertices {
                for value in [
                    vertex.location.x,
                    vertex.location.y,
                    vertex.location.z,
                    vertex.bulge,
                    vertex.start_width,
                    vertex.end_width,
                ] {
                    add_u64(value.to_bits());
                }
            }
        }
        _ => return None,
    }
    Some(hash)
}
