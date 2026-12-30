use codec::entities::{
    CenterLineAssociation, CenterLineSourceKind, CenterMarkAssociation, CenterMarkSourceKind,
    PathIdentityRemap, PathRefOutcome, PathSubentityKind, PATH_ID_XDATA_APPLICATION,
    CENTERLINE_XDATA_APPLICATION, CENTERMARK_XDATA_APPLICATION,
};
use codec::objects::{AssociativeData, ObjectType};
use codec::types::Handle;

use super::parametric_constraints::ParametricRef;
use super::Scene;

const DIM_POLYLINE_ARC_CENTER_MARKER: i32 = -4;
const DIM_POLYLINE_ARC_POINT_MARKER_BASE: i32 = -5;
impl Scene {
    /// Apply a path edit's ID remap to the existing consumers before the
    /// caller publishes its geometry/cache change.
    pub(crate) fn remap_path_identity(&mut self, remap: &PathIdentityRemap) {
        self.ensure_path_xdata_app(PATH_ID_XDATA_APPLICATION);
        self.clear_raw_path_xdata(remap.entity, PATH_ID_XDATA_APPLICATION);

        self.remap_dimension_references(remap);
        self.remap_parametric_references(remap);
        self.remap_center_references(remap);
    }

    fn remap_dimension_references(&mut self, remap: &PathIdentityRemap) {
        let targets: Vec<Handle> = self
            .document
            .objects
            .iter()
            .filter_map(|(handle, object)| {
                let ObjectType::Associative(associative) = object else {
                    return None;
                };
                let AssociativeData::DimensionAssociation(association) = &associative.data else {
                    return None;
                };
                association
                    .references
                    .iter()
                    .flatten()
                    .any(|reference| {
                        reference.xrefs.last() == Some(&remap.entity)
                            || reference.intersection_objects.contains(&remap.entity)
                    })
                    .then_some(*handle)
            })
            .collect();

        for object_handle in targets {
            let before = self.document.objects.get(&object_handle).cloned();
            let changed = {
                let Some(ObjectType::Associative(associative)) =
                    self.document.objects.get_mut(&object_handle)
                else {
                    continue;
                };
                let AssociativeData::DimensionAssociation(association) = &mut associative.data
                else {
                    continue;
                };
                let mut changed = false;
                let dimension = association.dimension;
                let mut lost = false;
                for (slot, references) in association.references.iter_mut().enumerate() {
                    if references.is_empty() {
                        continue;
                    }
                    let mut invalidated = false;
                    for reference in references.iter_mut() {
                        if reference.intersection_objects.contains(&remap.entity) {
                            invalidated = true;
                            break;
                        }
                        if reference.xrefs.last() != Some(&remap.entity) {
                            continue;
                        }
                        match remap_dimension_marker(reference, remap) {
                            Some(true) => changed = true,
                            Some(false) => {
                                invalidated = true;
                                break;
                            }
                            None => {}
                        }
                    }
                    if invalidated {
                        references.clear();
                        association.associativity &= !(1i32 << slot);
                        changed = true;
                        lost = true;
                    }
                }
                if lost {
                    self.association_losses.dimensions.insert(dimension);
                }
                changed
            };
            if changed {
                if let Some(before) = before {
                    self.record_undo_object_before(object_handle, Some(before));
                }
            }
        }
    }

    fn remap_parametric_references(&mut self, remap: &PathIdentityRemap) {
        let before: Vec<_> = self
            .parametric_constraints
            .iter()
            .map(|set| (set.scope, set.clone()))
            .collect();
        let mut changed_scopes = Vec::new();
        for set in &mut self.parametric_constraints {
            let mut changed = false;
            for constraint in &mut set.constraints {
                let mut invalidated = false;
                for reference in &mut constraint.refs {
                    match remap_parametric_ref(reference, remap) {
                        Some(true) => changed = true,
                        Some(false) => {
                            reference.invalidate_path_subentity();
                            invalidated = true;
                        }
                        None => {}
                    }
                }
                if invalidated {
                    if constraint.enabled {
                        constraint.enabled = false;
                    }
                    changed = true;
                }
            }
            if changed {
                changed_scopes.push(set.scope);
            }
        }
        for (scope, set) in before {
            if changed_scopes.contains(&scope) {
                self.record_undo_parametric_constraints_before(scope, set);
            }
        }
        if !changed_scopes.is_empty() {
            // The native associative graph is the persistence owner. Its
            // rewrite changes document objects, so a delta-only recording
            // cannot claim to cover it.
            self.poison_undo_recording();
            self.sync_native_parametric_graph();
        }
    }

    fn remap_center_references(&mut self, remap: &PathIdentityRemap) {
        let updates: Vec<_> = self
            .document
            .entities()
            .filter_map(|entity| {
                let codec::EntityType::Line(line) = entity else {
                    return None;
                };
                let centerline = CenterLineAssociation::read(&line.common.extended_data)
                    .filter(|association| association.associated)
                    .map(|mut association| {
                        let changed = remap_centerline(&mut association, remap);
                        changed.then_some(association)
                    })
                    .flatten();
                let centermark = CenterMarkAssociation::read(&line.common.extended_data)
                    .filter(|association| association.associated)
                    .map(|mut association| {
                        let changed = remap_centermark(&mut association, remap);
                        changed.then_some(association)
                    })
                    .flatten();
                (centerline.is_some() || centermark.is_some()).then_some((
                    line.common.handle,
                    centerline,
                    centermark,
                ))
            })
            .collect();

        for (handle, centerline, centermark) in updates {
            if let Some(before) = self.document.get_entity_arc(handle) {
                self.record_undo_before(handle, Some(before));
            }
            if let Some(association) = centerline {
                self.ensure_path_xdata_app(CENTERLINE_XDATA_APPLICATION);
                if let Some(codec::EntityType::Line(line)) = self.document.get_entity_mut(handle) {
                    association.write(&mut line.common.extended_data);
                }
                self.clear_raw_path_xdata(handle, CENTERLINE_XDATA_APPLICATION);
            }
            if let Some(association) = centermark {
                self.ensure_path_xdata_app(CENTERMARK_XDATA_APPLICATION);
                if let Some(codec::EntityType::Line(line)) = self.document.get_entity_mut(handle) {
                    association.write(&mut line.common.extended_data);
                }
                self.clear_raw_path_xdata(handle, CENTERMARK_XDATA_APPLICATION);
            }
        }
    }

    fn ensure_path_xdata_app(&mut self, application: &str) {
        if !self.document.app_ids.contains(application) {
            self.poison_undo_recording();
            self.ensure_app_id(application);
        }
    }

    fn clear_raw_path_xdata(&mut self, entity: Handle, application: &str) {
        let Some(app_handle) = self
            .document
            .app_ids
            .get(application)
            .map(|app| app.handle.value())
        else {
            return;
        };
        if let Some(entity) = self.document.get_entity_mut(entity) {
            entity
                .common_mut()
                .extended_data
                .raw_dwg_eed
                .retain(|(handle, _)| *handle != app_handle);
        }
    }
}

/// `Some(true)` means the reference was mapped, `Some(false)` means the
/// reference targets a removed/ambiguous path feature and must be invalidated,
/// and `None` means the reference does not encode a path subentity.
fn remap_parametric_ref(reference: &mut ParametricRef, remap: &PathIdentityRemap) -> Option<bool> {
    if reference.entity != remap.entity {
        return None;
    }
    let marker = reference.marker?;
    let (kind, old_index, category) = if let Some(index) = reference.segment_index() {
        (PathSubentityKind::Segment, index, 0)
    } else if let Some(index) = reference.segment_midpoint_index() {
        (PathSubentityKind::Segment, index, 1)
    } else if let Some(index) = reference.segment_center_index() {
        (PathSubentityKind::Segment, index, 2)
    } else if marker >= 0 {
        (PathSubentityKind::Vertex, marker as usize, 3)
    } else {
        return None;
    };
    let outcome = match kind {
        PathSubentityKind::Vertex => remap.vertices.get(old_index),
        PathSubentityKind::Segment => remap.segments.get(old_index),
    };
    let Some(outcome) = outcome else {
        return Some(false);
    };
    match outcome {
        PathRefOutcome::Mapped { index, .. } => {
            let updated = match category {
                0 => ParametricRef::segment(reference.entity, *index),
                1 => ParametricRef::segment_midpoint(reference.entity, *index),
                2 => ParametricRef::segment_center(reference.entity, *index),
                _ => ParametricRef::point(reference.entity, i32::try_from(*index).ok()?),
            };
            reference.marker = updated.marker;
            Some(true)
        }
        PathRefOutcome::Removed | PathRefOutcome::Invalidated => Some(false),
    }
}

fn remap_dimension_marker(
    reference: &mut codec::objects::AssocDimensionReference,
    remap: &PathIdentityRemap,
) -> Option<bool> {
    if reference.main_subent_type == 2 {
        let Some(marker) = reference.main_gs_marker.checked_sub(1) else {
            return Some(false);
        };
        let Ok(old_index) = usize::try_from(marker) else {
            return Some(false);
        };
        return remap_segment_marker(
            &mut reference.main_gs_marker,
            old_index,
            remap,
            true,
        );
    }
    match reference.osnap_type {
        // Polyline midpoint references encode the addressed segment ordinal.
        2 if reference.main_gs_marker >= 0 => {
            let index = reference.main_gs_marker as usize;
            remap_segment_marker(
                &mut reference.main_gs_marker,
                index,
                remap,
                false,
            )
        }
        // Curved-segment centre markers use either the segment ordinal in the
        // distance field or a private negative marker range.
        3 if reference.main_gs_marker == DIM_POLYLINE_ARC_CENTER_MARKER => {
            let value = reference.osnap_distance;
            if !value.is_finite() || value < 0.0 || value.fract().abs() > 1.0e-9 {
                return Some(false);
            }
            remap_segment_distance(&mut reference.osnap_distance, value as usize, remap)
        }
        3 if reference.main_gs_marker <= DIM_POLYLINE_ARC_POINT_MARKER_BASE => {
            let old_index = usize::try_from(
                i64::from(DIM_POLYLINE_ARC_POINT_MARKER_BASE)
                    - i64::from(reference.main_gs_marker),
            )
            .ok()?;
            let Some(outcome) = remap.segments.get(old_index) else {
                return Some(false);
            };
            match outcome {
                PathRefOutcome::Mapped { index, .. } => {
                    let encoded = i64::try_from(*index).ok()?;
                    reference.main_gs_marker = i32::try_from(
                        i64::from(DIM_POLYLINE_ARC_POINT_MARKER_BASE) - encoded,
                    )
                    .ok()?;
                    Some(true)
                }
                PathRefOutcome::Removed | PathRefOutcome::Invalidated => Some(false),
            }
        }
        // Endpoint and legacy point markers address a vertex when the source
        // is a polyline. Snap modes whose parameter is curve-wide cannot be
        // proven stable through a topology change, so detach them explicitly.
        0 | 1 | 13 if reference.main_gs_marker >= 0 => {
            remap_vertex_marker(&mut reference.main_gs_marker, remap)
        }
        6 | 8 | 9 | 10 | 11 | 12 => Some(false),
        _ => None,
    }
}

fn remap_segment_marker(
    marker: &mut i32,
    old_index: usize,
    remap: &PathIdentityRemap,
    one_based: bool,
) -> Option<bool> {
    let Some(outcome) = remap.segments.get(old_index) else {
        return Some(false);
    };
    match outcome {
        PathRefOutcome::Mapped { index, .. } => {
            let index = index.checked_add(usize::from(one_based))?;
            *marker = i32::try_from(index).ok()?;
            Some(true)
        }
        PathRefOutcome::Removed | PathRefOutcome::Invalidated => Some(false),
    }
}

fn remap_segment_distance(
    distance: &mut f64,
    old_index: usize,
    remap: &PathIdentityRemap,
) -> Option<bool> {
    let Some(outcome) = remap.segments.get(old_index) else {
        return Some(false);
    };
    match outcome {
        PathRefOutcome::Mapped { index, .. } => {
            *distance = *index as f64;
            Some(true)
        }
        PathRefOutcome::Removed | PathRefOutcome::Invalidated => Some(false),
    }
}

fn remap_vertex_marker(marker: &mut i32, remap: &PathIdentityRemap) -> Option<bool> {
    let Ok(old_index) = usize::try_from(*marker) else {
        return Some(false);
    };
    let Some(outcome) = remap.vertices.get(old_index) else {
        return Some(false);
    };
    match outcome {
        PathRefOutcome::Mapped { index, .. } => {
            *marker = i32::try_from(*index).ok()?;
            Some(true)
        }
        PathRefOutcome::Removed | PathRefOutcome::Invalidated => Some(false),
    }
}

fn remap_centerline(
    association: &mut CenterLineAssociation,
    remap: &PathIdentityRemap,
) -> bool {
    let mut changed = false;
    for source in [&mut association.first, &mut association.second] {
        if source.handle != remap.entity
            || !matches!(
                source.kind,
                CenterLineSourceKind::LwPolylineSegment
                    | CenterLineSourceKind::Polyline2DSegment
            )
        {
            continue;
        }
        let Ok(index) = usize::try_from(source.segment_index) else {
            association.associated = false;
            changed = true;
            continue;
        };
        match remap.segments.get(index) {
            Some(PathRefOutcome::Mapped { index, .. }) => {
                if let Ok(index) = i32::try_from(*index) {
                    source.segment_index = index;
                } else {
                    association.associated = false;
                }
                changed = true;
            }
            Some(PathRefOutcome::Removed | PathRefOutcome::Invalidated) | None => {
                association.associated = false;
                changed = true;
            }
        }
    }
    changed
}

fn remap_centermark(
    association: &mut CenterMarkAssociation,
    remap: &PathIdentityRemap,
) -> bool {
    if association.source.handle != remap.entity
        || !matches!(
            association.source.kind,
            CenterMarkSourceKind::LwPolylineArcSegment
                | CenterMarkSourceKind::Polyline2DArcSegment
        )
    {
        return false;
    }
    let Ok(index) = usize::try_from(association.source.segment_index) else {
        association.associated = false;
        return true;
    };
    match remap.segments.get(index) {
        Some(PathRefOutcome::Mapped { index, .. }) => {
            if let Ok(index) = i32::try_from(*index) {
                association.source.segment_index = index;
            } else {
                association.associated = false;
            }
        }
        Some(PathRefOutcome::Removed | PathRefOutcome::Invalidated) | None => {
            association.associated = false;
        }
    }
    true
}
