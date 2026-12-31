//! Structural dependents are written inside their object's undo transaction.

use std::collections::HashSet;
use std::sync::Arc;

use codec::{EntityType, Handle};
use glam::{DVec2, DVec3};

use crate::modules::structure::attach::{self, AttachTargets, Centreline, Outline};
use crate::modules::structure::{beam, column, slab};
use crate::scene::{ChangeKind, Scene};

use super::units::cm_to_drawing_for;
use super::{RecordSource, StructError, StructKind, StructRecord};

#[cfg(test)]
thread_local! {
    pub(crate) static STRUCTURAL_FOLLOW_WORK: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Default)]
struct FollowOptions {
    own_pieces_done: HashSet<Handle>,
    old_bounds: Vec<(Handle, SupportBounds)>,
}

/// A support or opening's source bounds before a grip writes its live geometry.
#[derive(Clone)]
pub struct SupportBounds {
    owner: Handle,
    bounds: [f64; 4],
    half_width_cm: f64,
    opening: Option<Vec<DVec2>>,
    column_outline: Option<Vec<DVec2>>,
    beam_centreline: Option<Vec<DVec2>>,
    /// A wall's mitred segment quads in plan, which cut the faces of the beams
    /// crossing them.
    wall_quads: Option<Vec<Vec<DVec2>>>,
}

pub struct GripFollowReport {
    pub before: Vec<(Handle, Option<Arc<EntityType>>)>,
    pub structure_before: codec::CadDocument,
    pub selected_before: Vec<Handle>,
}

fn bounds(entity: &EntityType) -> Result<[f64; 4], StructError> {
    let bound = entity.as_entity().bounding_box();
    let result = [bound.min.x, bound.min.y, bound.max.x, bound.max.y];
    if result.iter().all(|value| value.is_finite()) {
        Ok(result)
    } else {
        Err(StructError::Malformed)
    }
}

/// The width and bounds come from the same image, including on a size change.
pub fn support_bounds(
    doc: &codec::CadDocument,
    entity: &EntityType,
) -> Result<Vec<SupportBounds>, StructError> {
    support_bounds_at(doc, entity, false)
}

/// A before-image's bounds: a column is read from its record at its pose
/// ([`column::nominal_outline`]), so a damaged shared definition does not block
/// erasing or moving the columns that use it.
fn before_support_bounds(
    doc: &codec::CadDocument,
    entity: &EntityType,
) -> Result<Vec<SupportBounds>, StructError> {
    support_bounds_at(doc, entity, true)
}

fn support_bounds_at(
    doc: &codec::CadDocument,
    entity: &EntityType,
    nominal: bool,
) -> Result<Vec<SupportBounds>, StructError> {
    let columns = column::instances_of(doc, entity, nominal)?;
    if !columns.is_empty() {
        return Ok(columns
            .into_iter()
            .map(|column| SupportBounds {
                owner: entity.common().owner_handle,
                bounds: column::outline_bounds(&column.corners),
                half_width_cm: column.width_cm / 2.0,
                opening: None,
                column_outline: Some(column.corners.to_vec()),
                beam_centreline: None,
                wall_quads: None,
            })
            .collect());
    }
    Ok(support_bounds_from(entity, None, doc.header.insertion_units)?
        .into_iter()
        .collect())
}

fn support_bounds_from(
    entity: &EntityType,
    column_corners: Option<[DVec2; 4]>,
    insunits: i16,
) -> Result<Option<SupportBounds>, StructError> {
    let (width_cm, opening, wall) =
        match StructRecord::from_xdata(&entity.common().extended_data)? {
            Some(StructRecord::Object(StructKind::Column { width_cm, .. }))
            | Some(StructRecord::Object(StructKind::Beam { width_cm, .. })) => {
                (width_cm, false, false)
            }
            Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. })) => {
                (thickness_cm, false, true)
            }
            Some(StructRecord::Object(StructKind::Opening)) => (0.0, true, false),
            _ => return Ok(None),
        };
    // A wall cuts beams at its segment quads. In a drawing with no length unit
    // it has none, as the follow cuts nothing there.
    let wall_quads = match entity {
        EntityType::LwPolyline(polyline) if wall => {
            cm_to_drawing_for(insunits, width_cm).ok().map(|width| {
                attach::wall_centrelines(polyline)
                    .into_iter()
                    .flat_map(|(points, closed)| {
                        attach::wall_quads(
                            &Centreline {
                                handle: entity.common().handle,
                                points,
                                half_width: width / 2.0,
                            },
                            closed,
                        )
                    })
                    .map(|quad| {
                        quad.vertices
                            .iter()
                            .map(|point| DVec2::new(point.x, point.y))
                            .collect()
                    })
                    .collect()
            })
        }
        _ => None,
    };
    let bounds = match column_corners
        .as_ref()
        .map(column::outline_bounds)
        .map(Ok)
        .unwrap_or_else(|| bounds(entity))
    {
        Ok(bounds) => bounds,
        Err(_) if opening => return Ok(None),
        Err(error) => return Err(error),
    };
    Ok(Some(SupportBounds {
        owner: entity.common().owner_handle,
        bounds,
        half_width_cm: width_cm / 2.0,
        column_outline: column_corners.map(|corners| corners.to_vec()),
        wall_quads,
        beam_centreline: match entity {
            EntityType::MLine(mline)
                if matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
                ) =>
            {
                Some(
                    mline
                        .vertices
                        .iter()
                        .map(|v| DVec2::new(v.position.x, v.position.y))
                        .collect(),
                )
            }
            _ => None,
        },
        opening: if opening {
            let corners = match entity {
                EntityType::LwPolyline(poly) => column::read_rectangle(poly)
                    .ok()
                    .map(|rectangle| rectangle.corners.to_vec()),
                _ => None,
            };
            Some(corners.unwrap_or_else(|| {
                vec![
                    DVec2::new(bounds[0], bounds[1]),
                    DVec2::new(bounds[2], bounds[1]),
                    DVec2::new(bounds[2], bounds[3]),
                    DVec2::new(bounds[0], bounds[3]),
                ]
            }))
        } else {
            None
        },
    }))
}

impl Scene {
    pub(crate) fn has_structural_records(&mut self) -> bool {
        self.refresh_structural_record_index(&[]);
        !self.structural_record_handles.is_empty()
    }

    pub(crate) fn refresh_structural_record_index(&mut self, changes: &[(Handle, ChangeKind)]) {
        if !self.structural_records_known || self.structural_records_block != self.block_edit_block
        {
            self.structural_record_handles = self
                .structural_entities()
                .filter_map(|entity| {
                    super::carries_record(entity.common(), &self.document)
                        .then_some(entity.common().handle)
                })
                .collect();
            self.structural_records_known = true;
            self.structural_records_block = self.block_edit_block;
        }
        for &(handle, _) in changes {
            if self.document.get_entity(handle).is_some_and(|entity| {
                let owner = beam::space_of(&self.document, entity.common().owner_handle);
                super::carries_record(entity.common(), &self.document)
                    && (self.block_edit_block == Some(owner)
                        || self.document.block_records.iter().any(|block| {
                            block.handle == owner
                                && (block.is_model_space() || block.is_paper_space())
                        }))
            }) {
                self.structural_record_handles.insert(handle);
            } else {
                self.structural_record_handles.remove(&handle);
            }
        }
    }

    pub fn refresh_structural_dependents(
        &mut self,
        changes: &[(Handle, ChangeKind)],
    ) -> Vec<(Handle, ChangeKind)> {
        self.refresh_structural_record_index(changes);
        self.follow_structural(changes, FollowOptions::default())
    }

    pub(crate) fn refresh_structural_dependents_after_pieces(
        &mut self,
        changes: &[(Handle, ChangeKind)],
    ) -> Vec<(Handle, ChangeKind)> {
        self.refresh_structural_record_index(changes);
        self.follow_structural(
            changes,
            FollowOptions {
                own_pieces_done: changes.iter().map(|(handle, _)| *handle).collect(),
                ..Default::default()
            },
        )
    }

    pub(crate) fn take_structural_follow_refusal(&mut self) -> Option<String> {
        self.structural_follow_refusal.take()
    }

    pub(crate) fn take_structural_follow_notices(&mut self) -> Vec<String> {
        std::mem::take(&mut self.structural_follow_notices)
    }

    fn follow_structural(
        &mut self,
        changes: &[(Handle, ChangeKind)],
        options: FollowOptions,
    ) -> Vec<(Handle, ChangeKind)> {
        if self.structural_follow_active
            || self.structural_follow_refusal.is_some()
            || !(self.is_recording_undo() || self.document.is_recording_entity_changes())
            || self.structural_record_handles.is_empty()
        {
            return Vec::new();
        }
        self.structural_follow_active = true;
        let mut result = Vec::new();
        let followed = self.begin_structural_style_pass().and_then(|started| {
            let followed = self.follow_structural_inner(changes, options, &mut result);
            self.end_structural_style_pass(started);
            followed
        });
        if let Err(message) = followed {
            self.structural_follow_refusal = Some(message);
        }
        self.structural_follow_active = false;
        result
    }

    fn follow_structural_inner(
        &mut self,
        changes: &[(Handle, ChangeKind)],
        options: FollowOptions,
        result: &mut Vec<(Handle, ChangeKind)>,
    ) -> Result<(), String> {
        let mut order = Vec::new();
        let mut kinds = std::collections::HashMap::new();
        for &(handle, kind) in changes {
            match (kinds.get(&handle).copied(), kind) {
                (None, kind) => {
                    order.push(handle);
                    kinds.insert(handle, kind);
                }
                (Some(ChangeKind::Added), ChangeKind::Removed) => {
                    kinds.remove(&handle);
                }
                (Some(ChangeKind::Added), _) => {}
                (Some(ChangeKind::Removed), ChangeKind::Added) => {
                    kinds.insert(handle, ChangeKind::Modified);
                }
                (Some(ChangeKind::Modified), ChangeKind::Removed) => {
                    kinds.insert(handle, ChangeKind::Removed);
                }
                _ => {}
            }
        }
        let mut seen = HashSet::new();
        let mut net = order
            .into_iter()
            .filter(|handle| seen.insert(*handle))
            .filter_map(|handle| kinds.get(&handle).map(|kind| (handle, *kind)))
            .filter(|(handle, _)| {
                let is_piece = |entity: &EntityType| {
                    matches!(
                        StructRecord::from_xdata(&entity.common().extended_data),
                        Ok(Some(StructRecord::Piece { .. }))
                    )
                };
                // Capture membership before a slab regeneration erases its old
                // pieces, including pieces selected alongside their object.
                !self
                    .document
                    .get_entity(*handle)
                    .map(is_piece)
                    .unwrap_or_else(|| {
                        self.recorded_entity_before(*handle)
                            .flatten()
                            .as_deref()
                            .is_some_and(is_piece)
                    })
            })
            .collect::<Vec<_>>();
        if !net.iter().any(|(handle, _)| {
            self.document
                .get_entity(*handle)
                .is_some_and(|entity| super::carries_record(entity.common(), &self.document))
                || self
                    .recorded_entity_before(*handle)
                    .flatten()
                    .is_some_and(|before| super::carries_record(before.common(), &self.document))
        }) {
            return Ok(());
        }
        structural_work();
        let removed = net
            .iter()
            .filter_map(|(handle, kind)| {
                (*kind == ChangeKind::Removed
                    && self.document.get_entity(*handle).is_none()
                    && self
                        .recorded_entity_before(*handle)
                        .flatten()
                        .is_some_and(|before| {
                            matches!(
                                StructRecord::from_xdata(&before.common().extended_data),
                                Ok(Some(StructRecord::Object(_)))
                            )
                        }))
                .then_some(*handle)
            })
            .collect::<HashSet<_>>();
        let mut orphans = Vec::new();
        let mut held = Vec::new();
        if !removed.is_empty() {
            let mut handles = self
                .structural_record_handles
                .iter()
                .copied()
                .collect::<Vec<_>>();
            handles.sort_unstable_by_key(|handle| handle.value());
            for handle in handles {
                let Some(entity) = self.document.get_entity(handle) else {
                    continue;
                };
                if let Ok(Some(StructRecord::Piece { parent, .. })) =
                    StructRecord::read(&self.document, handle)
                {
                    if removed.contains(&parent)
                        && self
                            .recorded_entity_before(parent)
                            .flatten()
                            .is_some_and(|before| {
                                before.common().owner_handle == entity.common().owner_handle
                            })
                    {
                        if column::piece_is_held(self, handle) {
                            held.push(entity.common().layer.clone());
                        } else {
                            orphans.push(handle);
                        }
                    }
                }
            }
        }
        if !orphans.is_empty() {
            result.extend(
                self.erase_regenerated_pieces(&orphans)
                    .into_iter()
                    .map(|handle| (handle, ChangeKind::Removed)),
            );
        }
        self.structural_follow_notices
            .extend(super::held_piece_notices(held));

        let mut regenerated = options.own_pieces_done;
        net.sort_by_key(|(handle, _)| {
            matches!(
                StructRecord::read(&self.document, *handle),
                Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
            )
        });
        for &(handle, kind) in &net {
            if regenerated.contains(&handle) || kind == ChangeKind::Removed {
                continue;
            }
            let Some(record @ StructRecord::Object(_)) =
                StructRecord::read(&self.document, handle).map_err(|error| error.to_string())?
            else {
                continue;
            };
            // The label of a column, a column group or a wall alone is not "its pieces": the rest
            // were regenerated (see the session's paste), so the element is regenerated as any
            // other and its label, which it keeps, is rewritten with it.
            let pieces = column::pieces_of(self, handle);
            let labels_only = pieces.iter().all(|piece| {
                matches!(
                    StructRecord::read(&self.document, *piece),
                    Ok(Some(StructRecord::Piece {
                        part: super::PieceKind::ColumnMark | super::PieceKind::WallMark,
                        ..
                    }))
                )
            });
            if kind == ChangeKind::Added && !pieces.is_empty() && !labels_only {
                // An element that came with its pieces (pasted, even from another drawing)
                // keeps them, but its label is this drawing's to write: the mark comes from this
                // catalogue, which gives the type its number here, and with the labels off the
                // label it came with goes.
                let plans = crate::modules::structure::labels::plan_copied(self, handle, &record)
                    .map_err(|error| regeneration_error(handle, &record, error))?
                    .map(|plan| vec![(handle, plan)])
                    .unwrap_or_default();
                let report = super::apply_labels(self, plans)
                    .map_err(|error| regeneration_error(handle, &record, error))?;
                result.extend(report.changes());
                for notice in report.notices {
                    if !self.structural_follow_notices.contains(&notice) {
                        self.structural_follow_notices.push(notice);
                    }
                }
                // A slab's level mark and sunk hatch are the one pair of pieces that do not
                // travel with a copy as they are: a mirror or a rotation turns the SOLID
                // quadrants and the text, and a picked mark place is found again from the
                // slab. They are rebuilt; the rest of the pieces stay.
                if let Some(change) = super::plan_level_only(self, handle, &record)
                    .map_err(|error| regeneration_error(handle, &record, error))?
                {
                    let report = super::apply_record_change(self, handle, change)
                        .map_err(|error| regeneration_error(handle, &record, error))?;
                    result.extend(report.changes());
                }
                continue;
            }
            let notice = self.column_scale_notice(handle, &record)?;
            let plan = super::plan_record_change(self, handle, &record)
                .map_err(|error| regeneration_error(handle, &record, error))?;
            let report = super::apply_record_change(self, handle, plan)
                .map_err(|error| regeneration_error(handle, &record, error))?;
            result.extend(report.changes());
            for notice in report.notices {
                // A notice every regenerated element repeats is said once.
                let malformed = (notice.starts_with("Opening ")
                    && notice.ends_with(" is not a rectangle; it does not cut the slab."))
                    || notice.starts_with("The mark catalogue")
                    || notice == crate::modules::structure::labels::HELD_LABEL_NOTICE
                    || crate::modules::structure::labels::is_wall_label_notice(&notice);
                if !malformed || !self.structural_follow_notices.contains(&notice) {
                    self.structural_follow_notices.push(notice);
                }
            }
            if let Some(notice) = notice {
                self.structural_follow_notices.push(notice);
            }
            regenerated.insert(handle);
        }

        let mut supports = options.old_bounds;
        for &(handle, kind) in &net {
            if kind != ChangeKind::Removed {
                if let Some(entity) = self.document.get_entity(handle) {
                    for bound in support_bounds(&self.document, entity)
                        .map_err(|error| error.to_string())?
                    {
                        supports.push((handle, bound));
                    }
                }
            }
            if kind != ChangeKind::Added {
                if let Some(Some(before)) = self.recorded_entity_before(handle) {
                    for bound in before_support_bounds(&self.document, &before)
                        .map_err(|error| error.to_string())?
                    {
                        supports.push((handle, bound));
                    }
                }
            }
        }
        let mut beams = self
            .beams_near_supports(&supports)
            .map_err(|error| error.to_string())?;
        beams.extend(net.iter().filter_map(|(handle, _)| {
            matches!(
                StructRecord::read(&self.document, *handle),
                Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
            )
            .then_some(*handle)
        }));
        beams.sort_unstable_by_key(|handle| handle.value());
        beams.dedup();
        if !beams.is_empty() {
            let spaces = self.beam_cut_targets().map_err(|error| error.to_string())?;
            let tolerance =
                cm_to_drawing_for(self.document.header.insertion_units, slab::TOLERANCE_CM)
                    .map_err(|error| error.to_string())?;
            for handle in beams {
                let Some(EntityType::MLine(current)) = self.document.get_entity(handle) else {
                    continue;
                };
                let mut planned = current.clone();
                let space = beam::space_of(&self.document, current.common.owner_handle);
                // A beam near the edit that cannot be read keeps its lines and
                // is reported; it does not stop the edit.
                let (changed, inside_columns) = match beam::regenerate_cuts(
                    &mut planned,
                    spaces.get(&space).unwrap_or(&Default::default()),
                    tolerance,
                ) {
                    Ok(result) => result,
                    Err(error) => {
                        let notice = crate::tf!(
                            "Beam {handle}: {reason}",
                            handle = super::model::tag(handle),
                            reason = error.to_string()
                        )
                        .into_owned();
                        // Rebuilding this beam's section already replaced its
                        // lines. Only an untouched neighbour can be skipped.
                        if regenerated.contains(&handle) {
                            return Err(notice);
                        }
                        if !self.structural_follow_notices.contains(&notice) {
                            self.structural_follow_notices.push(notice);
                        }
                        continue;
                    }
                };
                if changed {
                    if self.is_layer_locked(handle) {
                        return Err(crate::tf!(
                            "Beam {handle} is on a locked layer; its face cuts cannot change.",
                            handle = super::model::tag(handle)
                        )
                        .into_owned());
                    }
                    self.update_entities_checked(vec![EntityType::MLine(planned)])
                        .map_err(|reason| {
                            crate::tf!(
                                "Beam {handle}: {reason}",
                                handle = super::model::tag(handle),
                                reason = reason
                            )
                            .into_owned()
                        })?;
                    result.push((handle, ChangeKind::Modified));
                }
                // Said when the beam's lines change to whole, not on every edit.
                if inside_columns && changed {
                    let notice = beam::inside_columns_notice(handle);
                    if !self.structural_follow_notices.contains(&notice) {
                        self.structural_follow_notices.push(notice);
                    }
                }
            }
        }

        let slabs = self
            .slabs_near_supports(&supports)
            .map_err(|error| error.to_string())?;
        for handle in slabs {
            if !regenerated.insert(handle) {
                continue;
            }
            let record = StructRecord::read(&self.document, handle)
                .map_err(|error| error.to_string())?
                .ok_or_else(|| StructError::NoRecord.to_string())?;
            let plan = super::plan_record_change(self, handle, &record)
                .map_err(|error| regeneration_error(handle, &record, error))?;
            let report = super::apply_record_change(self, handle, plan)
                .map_err(|error| regeneration_error(handle, &record, error))?;
            result.extend(report.changes());
            for notice in report.notices {
                // A notice every regenerated element repeats is said once.
                let malformed = (notice.starts_with("Opening ")
                    && notice.ends_with(" is not a rectangle; it does not cut the slab."))
                    || notice.starts_with("The mark catalogue")
                    || notice == crate::modules::structure::labels::HELD_LABEL_NOTICE
                    || crate::modules::structure::labels::is_wall_label_notice(&notice);
                if !malformed || !self.structural_follow_notices.contains(&notice) {
                    self.structural_follow_notices.push(notice);
                }
            }
        }

        // Revit-style clean join of intersecting/abutting shear walls: whenever any wall was
        // added, moved, resized, state-changed, erased or undone, touching walls of the same state
        // and plane weld into one monolithic outline and one continuous associative hatch.
        let is_wall = |entity: &EntityType| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Wall { .. })))
            )
        };
        if net.iter().any(|(handle, _)| {
            self.document.get_entity(*handle).is_some_and(is_wall)
                || self
                    .recorded_entity_before(*handle)
                    .flatten()
                    .is_some_and(|before| is_wall(&before))
        }) {
            let changes = crate::modules::structure::wall_join::plan(self)
                .map_err(|error| error.to_string())?;
            if !changes.is_empty() {
                for (_, report) in super::apply_record_changes(self, changes)
                    .map_err(|error| error.to_string())?
                {
                    result.extend(report.changes());
                    for notice in report.notices {
                        if !self.structural_follow_notices.contains(&notice) {
                            self.structural_follow_notices.push(notice);
                        }
                    }
                }
            }
        }

        // The merged PC base of the footings: whenever a footing was added, moved, edited, erased
        // or restored by undo, the footings whose PC outlines meet share one outline (the engineer,
        // 2026-11-17; `modules::structure::footing_pc`). Written here, in the same undo step.
        let is_footing = |entity: &EntityType| {
            matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Footing { .. })))
            )
        };
        if net.iter().any(|(handle, _)| {
            self.document.get_entity(*handle).is_some_and(is_footing)
                || self
                    .recorded_entity_before(*handle)
                    .flatten()
                    .is_some_and(|before| is_footing(&before))
        }) {
            let changes = crate::modules::structure::footing_pc::plan(self)
                .map_err(|error| error.to_string())?;
            if !changes.is_empty() {
                for (_, report) in super::apply_record_changes(self, changes)
                    .map_err(|error| error.to_string())?
                {
                    result.extend(report.changes());
                    for notice in report.notices {
                        if !self.structural_follow_notices.contains(&notice) {
                            self.structural_follow_notices.push(notice);
                        }
                    }
                }
            }
        }
        Ok(())
    }

    /// The same model-space cut sources as BEAM, read from record membership
    /// rather than walking every entity after each support edit.
    fn beam_cut_targets(
        &self,
    ) -> Result<std::collections::HashMap<Handle, AttachTargets>, StructError> {
        let doc = &self.document;
        let mut spaces = std::collections::HashMap::<Handle, AttachTargets>::new();
        let Some(model) = doc
            .block_records
            .get("*Model_Space")
            .map(|block| block.handle)
        else {
            return Ok(spaces);
        };
        for entity in super::record_entities_in(self, None) {
            let common = entity.common();
            if beam::space_of(doc, common.owner_handle) != model {
                continue;
            }
            let record = StructRecord::from_xdata(&common.extended_data)
                .ok()
                .flatten();
            match (entity, record) {
                (
                    EntityType::MLine(mline),
                    Some(StructRecord::Object(StructKind::Beam { width_cm, .. })),
                ) => {
                    let Ok(width) = cm_to_drawing_for(doc.header.insertion_units, width_cm) else {
                        continue;
                    };
                    spaces
                        .entry(model)
                        .or_default()
                        .centrelines
                        .push(Centreline {
                            handle: common.handle,
                            points: mline
                                .vertices
                                .iter()
                                .map(|vertex| {
                                    let point = vertex.position;
                                    DVec3::new(point.x, point.y, point.z)
                                })
                                .collect(),
                            half_width: width / 2.0,
                        });
                }
                (
                    _,
                    Some(StructRecord::Object(StructKind::Column { .. } | StructKind::ColumnGroup)),
                ) => {
                    for column in column::instances_of(doc, entity, false)? {
                        let elevation = match entity {
                            EntityType::Insert(insert) if column.nested.is_none() => {
                                (codec::types::Matrix3::arbitrary_axis(insert.normal)
                                    * insert.insert_point)
                                    .z
                            }
                            _ => 0.0,
                        };
                        spaces.entry(model).or_default().outlines.push(Outline {
                            handle: column.entity,
                            vertices: column
                                .corners
                                .iter()
                                .map(|point| DVec3::new(point.x, point.y, elevation))
                                .collect(),
                        });
                    }
                }
                (
                    EntityType::LwPolyline(polyline),
                    Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. })),
                ) => {
                    let Ok(width) = cm_to_drawing_for(doc.header.insertion_units, thickness_cm)
                    else {
                        continue;
                    };
                    for (points, closed) in attach::wall_centrelines(polyline) {
                        spaces
                            .entry(model)
                            .or_default()
                            .walls
                            .extend(attach::wall_quads(
                                &Centreline {
                                    handle: common.handle,
                                    points,
                                    half_width: width / 2.0,
                                },
                                closed,
                            ));
                    }
                }
                _ => {}
            }
        }
        Ok(spaces)
    }

    /// A column INSERT is regenerated at scale 1 (column::plan_regenerate). A
    /// reflection draws the same symmetric rectangle; only a scale that would
    /// change its size is reported.
    fn column_scale_notice(
        &self,
        handle: Handle,
        record: &StructRecord,
    ) -> Result<Option<String>, String> {
        let StructRecord::Object(StructKind::Column { .. }) = record else {
            return Ok(None);
        };
        let Some(EntityType::Insert(insert)) = self.document.get_entity(handle) else {
            return Err(StructError::NotARectangle.to_string());
        };
        column::check_insert_transform(insert).map_err(|error| error.to_string())?;
        // MIRROR and ROTATE rebuild the scale through trigonometry (1 +/- 2e-16).
        let resized = [insert.x_scale(), insert.y_scale(), insert.z_scale()]
            .iter()
            .any(|scale| (scale.abs() - 1.0).abs() > 1e-9);
        Ok(resized.then(|| {
            format!(
                "Column {}: its scale is kept at 1; its size is set in Properties.",
                super::model::tag(handle)
            )
        }))
    }

    fn slabs_near_supports(
        &self,
        supports: &[(Handle, SupportBounds)],
    ) -> Result<Vec<Handle>, StructError> {
        if supports.is_empty() {
            return Ok(Vec::new());
        }
        let handles = match self.structural_record_handles() {
            Some(handles) => {
                let mut handles = handles.iter().copied().collect::<Vec<_>>();
                handles.sort_unstable_by_key(|handle| handle.value());
                handles
            }
            None => self.structural_entities()
                .map(|entity| entity.common().handle)
                .collect(),
        };
        let mut slabs = Vec::new();
        for handle in handles {
            let Some(entity) = self.document.get_entity(handle) else {
                continue;
            };
            let Ok(Some(StructRecord::Object(StructKind::Slab { band_cm, .. }))) =
                StructRecord::from_xdata(&entity.common().extended_data)
            else {
                continue;
            };
            let outline = bounds(entity)?;
            for (_, support) in supports {
                if support.owner != entity.common().owner_handle {
                    continue;
                }
                let reach = cm_to_drawing_for(
                    self.document.header.insertion_units,
                    if support.opening.is_some() {
                        slab::TOLERANCE_CM
                    } else {
                        support.half_width_cm + band_cm + slab::TOLERANCE_CM
                    },
                )?;
                let expanded = [
                    outline[0] - reach,
                    outline[1] - reach,
                    outline[2] + reach,
                    outline[3] + reach,
                ];
                if !expanded.iter().all(|value| value.is_finite()) {
                    return Err(StructError::Malformed);
                }
                let other = support.bounds;
                if expanded[0] <= other[2]
                    && expanded[2] >= other[0]
                    && expanded[1] <= other[3]
                    && expanded[3] >= other[1]
                {
                    if let Some(opening) = &support.opening {
                        let EntityType::LwPolyline(poly) = entity else {
                            continue;
                        };
                        let tolerance = cm_to_drawing_for(
                            self.document.header.insertion_units,
                            slab::TOLERANCE_CM,
                        )?;
                        if !slab::overlaps_opening(&slab::outline_of(poly)?, opening, tolerance)? {
                            continue;
                        }
                    }
                    slabs.push(entity.common().handle);
                    break;
                }
            }
        }
        Ok(slabs)
    }

    fn beams_near_supports(
        &self,
        supports: &[(Handle, SupportBounds)],
    ) -> Result<Vec<Handle>, StructError> {
        if !supports.iter().any(|(_, support)| {
            support.column_outline.is_some()
                || support.beam_centreline.is_some()
                || support.wall_quads.is_some()
        }) {
            return Ok(Vec::new());
        }
        let tolerance =
            cm_to_drawing_for(self.document.header.insertion_units, slab::TOLERANCE_CM)?;
        let mut handles = self
            .structural_record_handles
            .iter()
            .copied()
            .collect::<Vec<_>>();
        handles.sort_unstable_by_key(|handle| handle.value());
        let mut beams = Vec::new();
        for handle in handles {
            let Some(entity @ EntityType::MLine(mline)) = self.document.get_entity(handle) else {
                continue;
            };
            if !matches!(
                StructRecord::read(&self.document, handle),
                Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
            ) {
                continue;
            }
            let outline = bounds(entity)?;
            let points: Vec<_> = mline
                .vertices
                .iter()
                .map(|v| DVec2::new(v.position.x, v.position.y))
                .collect();
            for (source, support) in supports {
                if *source == handle || support.owner != entity.common().owner_handle {
                    continue;
                }
                // A wall's bounds are its centreline's; its quads reach half its
                // thickness beyond them.
                // A beam's body reaches half its width beyond its centreline: an end
                // inside it (beam::rests_on_span) can be that far from the centreline.
                let body_reach = if support.beam_centreline.is_some() {
                    cm_to_drawing_for(self.document.header.insertion_units, support.half_width_cm)?
                } else {
                    0.0
                };
                let other = match &support.wall_quads {
                    Some(quads) => quads.iter().flatten().fold(
                        [f64::INFINITY, f64::INFINITY, f64::NEG_INFINITY, f64::NEG_INFINITY],
                        |[x0, y0, x1, y1], point| {
                            [x0.min(point.x), y0.min(point.y), x1.max(point.x), y1.max(point.y)]
                        },
                    ),
                    None => [
                        support.bounds[0] - body_reach,
                        support.bounds[1] - body_reach,
                        support.bounds[2] + body_reach,
                        support.bounds[3] + body_reach,
                    ],
                };
                // The beam's own bounds are its vertices'; its face lines reach
                // beyond them, and a column is met by the body.
                let own_reach = tolerance + beam::body_reach(mline);
                let expanded = [
                    outline[0] - own_reach,
                    outline[1] - own_reach,
                    outline[2] + own_reach,
                    outline[3] + own_reach,
                ];
                if !expanded.iter().all(|value| value.is_finite()) {
                    return Err(StructError::Malformed);
                }
                if expanded[0] > other[2]
                    || expanded[2] < other[0]
                    || expanded[1] > other[3]
                    || expanded[3] < other[1]
                {
                    continue;
                }
                let meets = if let Some(column) = &support.column_outline {
                    beam::body_meets_column(mline, &points, column, tolerance)?
                } else if let Some(through) = &support.beam_centreline {
                    let mut meets = false;
                    for pair in through.windows(2) {
                        if beam::rests_on_span(&points, pair[0], pair[1], body_reach, tolerance)? {
                            meets = true;
                            break;
                        }
                    }
                    meets
                } else if let Some(quads) = &support.wall_quads {
                    let mut meets = false;
                    for quad in quads {
                        if beam::meets_column(&points, quad, tolerance)? {
                            meets = true;
                            break;
                        }
                    }
                    meets
                } else {
                    false
                };
                if meets {
                    beams.push(handle);
                    break;
                }
            }
        }
        Ok(beams)
    }

    /// Capture dependents once at drag start; live frames never regenerate them.
    pub fn structural_grip_originals(
        &self,
        handles: &[Handle],
    ) -> Result<Vec<(Handle, EntityType)>, StructError> {
        let mut supports = Vec::new();
        let mut objects = handles
            .iter()
            .copied()
            .filter(|handle| {
                matches!(
                    StructRecord::read(&self.document, *handle),
                    Ok(Some(StructRecord::Object(_)))
                )
            })
            .collect::<Vec<_>>();
        for &handle in handles {
            if let Some(entity) = self.document.get_entity(handle) {
                for bound in support_bounds(&self.document, entity)? {
                    supports.push((handle, bound));
                }
            }
        }
        objects.extend(self.beams_near_supports(&supports)?);
        objects.extend(self.slabs_near_supports(&supports)?);
        let mut captured = HashSet::new();
        let mut result = Vec::new();
        for object in objects {
            for handle in std::iter::once(object).chain(column::pieces_of(self, object)) {
                if captured.insert(handle) {
                    if let Some(entity) = self.document.get_entity(handle) {
                        result.push((handle, entity.clone()));
                    }
                }
            }
        }
        Ok(result)
    }

    /// Follow a committed grip using its captured originals and old support boxes.
    pub fn refresh_structural_dependents_for_grip(
        &mut self,
        handles: &[Handle],
        old_bounds: Vec<(Handle, SupportBounds)>,
        originals: &[(Handle, EntityType)],
    ) -> Result<GripFollowReport, String> {
        let structure_before = self.document.snapshot_structure();
        let selected_before = self.selected.iter().copied().collect::<Vec<_>>();
        self.begin_undo_recording();
        for (handle, entity) in originals {
            self.record_undo_before(*handle, Some(Arc::new(entity.clone())));
        }
        let changes = handles
            .iter()
            .map(|handle| (*handle, ChangeKind::Modified))
            .collect::<Vec<_>>();
        self.refresh_structural_record_index(&changes);
        self.follow_structural(
            &changes,
            FollowOptions {
                old_bounds,
                ..Default::default()
            },
        );
        let parametric = self.take_parametric_solve_refusal();
        let structural = self.take_structural_follow_refusal();
        let refusal = parametric.or(structural);
        let before = self
            .take_undo_recording()
            .map(|recording| recording.into_recorded_images().0)
            .unwrap_or_default();
        if let Some(message) = refusal {
            // Restore through the same document images as grip cancellation. New
            // pieces have no original and must be removed as well.
            let added = before
                .iter()
                .filter_map(|(handle, image)| image.is_none().then_some(*handle))
                .collect::<Vec<_>>();
            self.rollback_new_entities(&added);
            let created_layers = self
                .document
                .layers
                .iter()
                .filter(|layer| !structure_before.layers.contains(&layer.name))
                .map(|layer| layer.name.clone())
                .collect::<Vec<_>>();
            let _ = self.document.swap_structure(structure_before);
            if !created_layers.is_empty() {
                self.invalidate_layer_dependencies(&created_layers);
                self.layer_table_dirty = true;
            }
            let mut restored = Vec::new();
            for (handle, image) in &before {
                if let Some(image) = image {
                    if let Some(entity) = self.document.get_entity_mut(*handle) {
                        *entity = image.as_ref().clone();
                    } else {
                        let _ = self.document.restore_entity_arc(Arc::clone(image));
                    }
                    self.reseed_derived_caches(*handle);
                    restored.push((*handle, ChangeKind::Modified));
                }
            }
            self.bump_entities_after_parametric_solve(&restored);
            self.replace_selection(selected_before.iter().copied().collect());
            return Err(message);
        }
        Ok(GripFollowReport {
            before,
            structure_before,
            selected_before,
        })
    }
}

fn regeneration_error(
    handle: Handle,
    record: &StructRecord,
    error: impl std::fmt::Display,
) -> String {
    match record {
        StructRecord::Object(StructKind::Slab { .. }) => crate::tf!(
            "Slab {handle}: {reason}",
            handle = super::model::tag(handle),
            reason = error.to_string()
        )
        .into_owned(),
        StructRecord::Object(StructKind::Beam { .. }) => crate::tf!(
            "Beam {handle}: {reason}",
            handle = super::model::tag(handle),
            reason = error.to_string()
        )
        .into_owned(),
        _ => error.to_string(),
    }
}

fn structural_work() {
    #[cfg(test)]
    STRUCTURAL_FOLLOW_WORK.with(|count| count.set(count.get() + 1));
}
