//! Paper-space dimension acquisition and measurement. Acquiring model geometry
//! supplies a viewport scale; sheet-only dimensions retain paper units.

use super::OpenCADStudio;
use crate::command::{DimensionAssociationSource, DimensionPreview};
use crate::entities::dim_override;
use crate::scene::viewport_ref::{AcceptedSnap, MeasurementScale, SnapSourceRef, ViewportFrame};
use codec::entities::Dimension;
use codec::types::Handle;
use codec::EntityType;
use glam::DVec3;

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum DimensionMeasureSpace {
    Direct,
    Viewport(ViewportFrame),
    ConflictingViewports,
}

impl OpenCADStudio {
    pub(crate) fn finish_command_click(&mut self, i: usize) {
        let mut selection = self.tabs[i].scene.selection.borrow_mut();
        selection.input.clear_left_buttons();
    }

    pub(crate) fn dimension_measure_space(&self, i: usize) -> DimensionMeasureSpace {
        self.dimension_measure_space_with_candidate(i, None)
    }

    fn dimension_measure_space_with_candidate(
        &self,
        i: usize,
        candidate: Option<ViewportFrame>,
    ) -> DimensionMeasureSpace {
        let scene = &self.tabs[i].scene;
        if scene.current_layout == "Model" || scene.active_viewport.is_some() {
            return DimensionMeasureSpace::Direct;
        }
        let mut frame: Option<ViewportFrame> = None;
        for f in self
            .accepted_snaps()
            .iter()
            .filter_map(|snap| snap.frame)
            .chain(candidate)
        {
            match frame {
                None => frame = Some(f),
                Some(previous) if previous.viewport == f.viewport => {}
                Some(_) => return DimensionMeasureSpace::ConflictingViewports,
            }
        }
        frame.map_or(
            DimensionMeasureSpace::Direct,
            DimensionMeasureSpace::Viewport,
        )
    }

    /// Reject an incompatible measuring input before it advances the command.
    pub(crate) fn dimension_acquisition_allowed(
        &mut self,
        i: usize,
        viewport: Option<Handle>,
    ) -> bool {
        if !self.tabs[i]
            .active_cmd
            .as_ref()
            .is_some_and(|c| c.measures_through_viewports())
        {
            return true;
        }
        // Sheet geometry and free sheet points may accompany one viewport.
        // A second viewport would make the measurement scale ambiguous.
        if viewport.is_some_and(|viewport| {
            self.accepted_snaps()
                .iter()
                .filter_map(|s| s.viewport)
                .any(|previous| previous != viewport)
        }) {
            self.command_line.push_error(crate::t!("Model geometry must come from one viewport. Paper-space points can be included.").as_ref());
            return false;
        }
        true
    }

    /// A command can reject a degenerate point without advancing its step.
    pub(crate) fn sync_dimension_snaps(&mut self, i: usize) {
        if let Some(cmd) = self.tabs[i]
            .active_cmd
            .as_ref()
            .filter(|c| c.measures_through_viewports())
        {
            self.accepted_snaps
                .truncate(cmd.dimension_acquired_points().len());
        }
    }

    /// Record each definition point actually acquired by an object pick.
    /// Arcs may supply three angular slots, lines two, and radial picks one.
    pub(crate) fn record_dimension_entity_points(
        &mut self,
        i: usize,
        frame: Option<ViewportFrame>,
        entity: Handle,
        block_path: Vec<Handle>,
    ) {
        let Some(cmd) = self.tabs[i]
            .active_cmd
            .as_ref()
            .filter(|c| c.measures_through_viewports())
        else {
            return;
        };
        let points = cmd.dimension_acquired_points();
        for paper_point in points.into_iter().skip(self.accepted_snaps.len()) {
            self.push_accepted_snap(AcceptedSnap {
                paper_point,
                model_point: frame.map_or(paper_point, |f| f.paper_to_model(paper_point)),
                viewport: frame.map(|f| f.viewport),
                frame,
                source: Some(SnapSourceRef {
                    source: DimensionAssociationSource::inferred(entity),
                    block_path: block_path.clone(),
                    snap_type: crate::snap::SnapType::ObjectPick,
                    intersection: None,
                }),
            });
        }
    }

    pub(crate) fn apply_viewport_dimension_measurement(
        &mut self,
        i: usize,
        entity: &mut EntityType,
    ) -> bool {
        if !matches!(entity, EntityType::Dimension(_)) {
            return true;
        }
        let angular = is_angular_dimension(entity);
        let frame = match self.dimension_measure_space(i) {
            DimensionMeasureSpace::Direct => return true,
            DimensionMeasureSpace::ConflictingViewports => {
                self.command_line.push_error(crate::t!("Model geometry must come from one viewport. Paper-space points can be included.").as_ref());
                return false;
            }
            DimensionMeasureSpace::Viewport(f) => f,
        };
        if angular {
            return true;
        }
        let Some(scale) = self.viewport_dimension_scale(i, entity, frame) else {
            return false;
        };
        // Owner is needed even by DIMASSOC=0's explode path, before insertion.
        entity.common_mut().owner_handle = self.tabs[i].scene.current_layout_block_handle_pub();
        scale.write_to_entity(entity);
        true
    }

    fn viewport_dimension_scale(
        &self,
        i: usize,
        entity: &EntityType,
        frame: ViewportFrame,
    ) -> Option<MeasurementScale> {
        let dimlfac = self.pending_dimension_style_dimlfac(i, entity);
        let scale = MeasurementScale {
            user_lfac: MeasurementScale::user_lfac_for_space(dimlfac, true),
            viewport_compensation: frame.paper_to_model_length_factor(),
        };
        (scale.paper_factor().is_finite() && scale.paper_factor() > 0.0).then_some(scale)
    }

    /// Styled dimensions for the placement preview at `cursor`, carrying the
    /// same style and viewport measurement the commit path would apply.
    /// `None` when the active command has no committable dimension at this
    /// stage; an empty list when the candidate geometry or scale is invalid.
    pub(crate) fn dimension_preview_entities(
        &self,
        i: usize,
        cursor: DVec3,
    ) -> Option<Vec<EntityType>> {
        let command = self.tabs[i].active_cmd.as_ref()?;
        let previews = command.dimension_preview(cursor)?;
        let scene = &self.tabs[i].scene;
        let measure_space = if command.measures_through_viewports() {
            // The hovered model snap supplies a provisional viewport only while
            // the second definition point is still being acquired.
            let candidate = if command.dimension_placement_pending() {
                None
            } else {
                self.vp_snap_frame.filter(|frame| {
                    self.tabs[i]
                        .snap_result
                        .is_some_and(|hit| hit.viewport == Some(frame.viewport))
                })
            };
            self.dimension_measure_space_with_candidate(i, candidate)
        } else {
            DimensionMeasureSpace::Direct
        };
        if matches!(measure_space, DimensionMeasureSpace::ConflictingViewports) {
            return Some(Vec::new());
        }
        let mut entities = Vec::with_capacity(previews.len());
        for DimensionPreview {
            mut entity,
            preserve_base_style,
        } in previews
        {
            if !preserve_base_style {
                crate::scene::creation_style::apply_current_creation_styles(
                    &scene.document,
                    &mut entity,
                );
            }
            entity.common_mut().owner_handle = scene.current_layout_block_handle_pub();
            if let DimensionMeasureSpace::Viewport(frame) = measure_space {
                if !is_angular_dimension(&entity) {
                    let Some(scale) = self.viewport_dimension_scale(i, &entity, frame) else {
                        return Some(Vec::new());
                    };
                    scale.write_to_entity(&mut entity);
                }
            }
            entities.push(entity);
        }
        Some(entities)
    }

    pub(crate) fn dimension_preview_wires(
        &self,
        i: usize,
        cursor: DVec3,
    ) -> Option<Vec<crate::scene::WireModel>> {
        let entities = self.dimension_preview_entities(i, cursor)?;
        // Degenerate geometry, an invalid scale, or conflicting viewports
        // produce no styled dimension. Returning None lets the command's
        // plain rubber-band preview run, which shows no value to mistrust.
        if entities.is_empty() {
            return None;
        }
        let mut wires = self.tabs[i].scene.wires_for_entities(&entities);
        for wire in &mut wires {
            wire.color = crate::scene::WireModel::PREVIEW;
            for vertex in &mut wire.text_verts {
                vertex.color = crate::scene::WireModel::PREVIEW;
            }
        }
        Some(wires)
    }

    pub(crate) fn try_dimension_viewport_entity_pick(
        &mut self,
        i: usize,
        paper: DVec3,
        aperture_paper: f64,
    ) -> Option<crate::command::CmdResult> {
        let pick = self.tabs[i]
            .scene
            .dimension_pick_through_viewport(paper, aperture_paper)?;
        if !self.dimension_acquisition_allowed(i, Some(pick.frame.viewport)) {
            return Some(crate::command::CmdResult::NeedPoint);
        }
        let command = self.tabs[i].active_cmd.as_mut()?;
        command.inject_picked_entity(pick.paper_entity);
        let result = command.on_entity_pick(pick.entity_handle, pick.paper_point);
        self.record_dimension_entity_points(
            i,
            Some(pick.frame),
            pick.entity_handle,
            pick.block_path,
        );
        Some(result)
    }

    fn pending_dimension_style_dimlfac(&self, i: usize, entity: &EntityType) -> f64 {
        let EntityType::Dimension(dimension) = entity else {
            return 1.0;
        };
        dim_override::real(
            &dimension.base().common.extended_data,
            dim_override::DIMLFAC,
        )
        .or_else(|| {
            self.tabs[i]
                .scene
                .document
                .dim_styles
                .iter()
                .find(|s| s.name.eq_ignore_ascii_case(&dimension.base().style_name))
                .map(|s| s.dimlfac)
        })
        .unwrap_or(1.0)
    }
}

impl OpenCADStudio {
    pub(crate) fn viewport_dimension_snaps(
        &self,
        i: usize,
        dimension: Handle,
    ) -> Vec<Option<AcceptedSnap>> {
        let slots = self.tabs[i]
            .scene
            .dimension_association_slot_points(dimension);
        if slots.is_empty() {
            return Vec::new();
        }
        let measuring = self.accepted_snaps();
        let acquisition = self.tabs[i].scene.document.get_entity(dimension).and_then(|entity| match entity {
            codec::EntityType::Dimension(dimension) => Some(dimension.clone()),
            _ => None,
        });
        slots
            .iter()
            .enumerate()
            .map(|(index, slot)| {
                // The acquired point that fills this slot (AutoCAD's slot order).
                let order = match acquisition.as_ref() {
                    Some(dimension) => crate::scene::dimension_assoc::acquisition_index_for_slot(
                        dimension, index,
                    )?,
                    None => index,
                };
                let snap = measuring.get(order)?.clone();
                let frame = snap.frame;
                let slot = DVec3::new(slot.x, slot.y, slot.z);
                if snap
                    .paper_point
                    .truncate()
                    .distance_squared(slot.truncate())
                    <= 1e-12
                {
                    return Some(snap);
                }
                Some(AcceptedSnap {
                    paper_point: slot,
                    model_point: frame.map_or(slot, |frame| frame.paper_to_model(slot)),
                    ..snap
                })
            })
            .collect()
    }

    /// Associate the definition points a dimension command acquired, each with
    /// the feature it was taken on: a snapped point keeps the snap's object and
    /// kind as it was accepted (nothing is searched again); a typed point binds to
    /// the line it lies on the way AutoCAD binds it, and a typed point on another
    /// object keeps the legacy inference; a typed point on no object stays
    /// non-associative. Returns the referenced source objects, or `None` when the
    /// command recorded no acquisition, so the caller keeps its legacy inference.
    pub(crate) fn attach_acquired_dimension_association(
        &mut self,
        i: usize,
        dimension: Handle,
    ) -> Option<Vec<Handle>> {
        if self.accepted_snaps().is_empty() {
            return None;
        }
        let slots = self.viewport_dimension_snaps(i, dimension);
        if slots.is_empty() {
            return None;
        }
        let slot_points = self.tabs[i]
            .scene
            .dimension_association_slot_points(dimension);
        let mut inferred: Option<Vec<Option<Handle>>> = None;
        let mut resolved: Vec<Option<AcceptedSnap>> = Vec::with_capacity(slots.len());
        for (index, slot) in slots.into_iter().enumerate() {
            let point = slot_points
                .get(index)
                .copied()
                .unwrap_or(codec::types::Vector3::ZERO);
            resolved.push(slot.map(|mut snap| {
                self.resolve_typed_slot_source(i, dimension, index, point, &mut snap, &mut inferred);
                snap
            }));
        }
        if resolved
            .iter()
            .flatten()
            .all(|snap| snap.source.is_none())
        {
            return Some(Vec::new());
        }
        self.tabs[i]
            .scene
            .attach_viewport_dimension_association(dimension, &resolved);
        Some(
            resolved
                .iter()
                .flatten()
                .filter_map(|snap| snap.source.as_ref().map(|source| source.source.handle))
                .collect(),
        )
    }

    /// Bind a snap that carries no object to the line or object its typed point
    /// lies on: a typed point on a line binds the way AutoCAD binds it (see
    /// `Scene::typed_point_line_source`); a typed point on no line falls back to
    /// the geometric inference of the legacy path. Snaps that already name their
    /// object are left alone.
    fn resolve_typed_slot_source(
        &self,
        i: usize,
        dimension: Handle,
        index: usize,
        point: codec::types::Vector3,
        snap: &mut AcceptedSnap,
        inferred: &mut Option<Vec<Option<Handle>>>,
    ) {
        if snap.source.is_some() {
            return;
        }
        snap.source = match self.tabs[i]
            .scene
            .typed_point_line_source(dimension, point)
        {
            Some(source) => Some(source),
            None => {
                if inferred.is_none() {
                    *inferred = Some(self.infer_dimension_sources_guarded(i, dimension));
                }
                inferred
                    .as_ref()
                    .and_then(|handles| handles.get(index).copied().flatten())
                    .map(|handle| crate::scene::viewport_ref::SnapSourceRef {
                        source: DimensionAssociationSource::inferred(handle),
                        block_path: Vec::new(),
                        snap_type: crate::snap::SnapType::Nearest,
                        intersection: None,
                    })
            }
        };
    }

    /// Associate the inherited definition points of a continued or baseline
    /// dimension and the snap this step acquired.
    pub(crate) fn attach_chained_dimension_association(
        &mut self,
        i: usize,
        dimension: Handle,
        reference: Option<Handle>,
        inherited_slots: [Option<usize>; 4],
        acquired_slot: usize,
    ) -> Vec<Handle> {
        let slot_points = self.tabs[i]
            .scene
            .dimension_association_slot_points(dimension);
        let mut inferred: Option<Vec<Option<Handle>>> = None;
        // The step's point is the newest accepted snap; earlier steps' snaps
        // were released when their dimensions were committed.
        let acquired = self.accepted_snaps().last().cloned().map(|mut snap| {
            let point = slot_points
                .get(acquired_slot)
                .copied()
                .unwrap_or(codec::types::Vector3::ZERO);
            self.resolve_typed_slot_source(i, dimension, acquired_slot, point, &mut snap, &mut inferred);
            snap
        });
        self.tabs[i].scene.attach_chained_dimension_association(
            dimension,
            reference,
            inherited_slots,
            acquired_slot,
            acquired.as_ref(),
        );
        self.tabs[i].scene.dimension_association_sources(dimension)
    }

    /// Associate a dimension whose definition points were picked as objects
    /// (`explicit`, one slot each) while the command also took snapped points.
    /// An explicit object keeps that object and its pick; a slot without one
    /// takes the snap the command accepted for it. Returns the objects the
    /// association depends on.
    pub(crate) fn attach_explicit_dimension_association(
        &mut self,
        i: usize,
        dimension: Handle,
        explicit: &[Option<DimensionAssociationSource>],
    ) -> Vec<Handle> {
        let accepted = self.viewport_dimension_snaps(i, dimension);
        let slot_points = self.tabs[i]
            .scene
            .dimension_association_slot_points(dimension);
        let mut inferred: Option<Vec<Option<Handle>>> = None;
        let mut resolved: Vec<Option<AcceptedSnap>> = Vec::with_capacity(slot_points.len());
        for (index, point) in slot_points.iter().enumerate() {
            let snap = accepted.get(index).cloned().flatten();
            let source = explicit.get(index).copied().flatten();
            let snap = match (source, snap) {
                (Some(source), Some(mut snap)) if snap.source.as_ref().is_none_or(|s| s.source.handle == source.handle) => {
                    let snap_type = snap
                        .source
                        .as_ref()
                        .map_or(crate::snap::SnapType::ObjectPick, |s| s.snap_type);
                    let block_path = snap
                        .source
                        .as_ref()
                        .map(|s| s.block_path.clone())
                        .unwrap_or_default();
                    snap.source = Some(crate::scene::viewport_ref::SnapSourceRef {
                        source,
                        block_path,
                        snap_type,
                        intersection: None,
                    });
                    Some(snap)
                }
                (Some(source), _) => Some(AcceptedSnap {
                    paper_point: DVec3::new(point.x, point.y, point.z),
                    model_point: DVec3::new(point.x, point.y, point.z),
                    viewport: None,
                    frame: None,
                    source: Some(crate::scene::viewport_ref::SnapSourceRef {
                        source,
                        block_path: Vec::new(),
                        snap_type: crate::snap::SnapType::ObjectPick,
                        intersection: None,
                    }),
                }),
                (None, Some(mut snap)) => {
                    self.resolve_typed_slot_source(i, dimension, index, *point, &mut snap, &mut inferred);
                    Some(snap)
                }
                (None, None) => None,
            };
            resolved.push(snap.filter(|snap| snap.source.is_some()));
        }
        if resolved.iter().flatten().next().is_none() {
            return Vec::new();
        }
        self.tabs[i]
            .scene
            .attach_viewport_dimension_association(dimension, &resolved);
        self.tabs[i].scene.dimension_association_sources(dimension)
    }

    /// Record the viewport association for a dimension that has just been
    /// committed while measuring through a layout viewport.
    ///
    /// The stored reference chains establish dependencies. Only the new
    /// dimension needs a render update; its sources have not changed.
    pub(crate) fn attach_viewport_dimension_association(&mut self, i: usize, dimension: Handle) {
        let snaps = self.viewport_dimension_snaps(i, dimension);
        if snaps.iter().flatten().all(|snap| snap.source.is_none()) {
            return;
        }
        self.tabs[i]
            .scene
            .attach_viewport_dimension_association(dimension, &snaps);
        self.tabs[i]
            .scene
            .bump_entities(&[(dimension, crate::scene::ChangeKind::Modified)]);
    }
}

fn is_angular_dimension(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::Dimension(Dimension::Angular2Ln(_) | Dimension::Angular3Pt(_))
    )
}
