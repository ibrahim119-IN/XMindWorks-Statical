// Kernel B-rep solid modelling and exact ACIS persistence.

use codec::{
    entities::{
        AcisData, EntityCommon, Region, Solid3D, Surface, SurfaceData, SurfaceKind, Wire,
    },
    objects::{SolidHistoryBoolean, SolidHistoryOperation},
    EntityType, Handle,
};
use kernel::brep::{Body, EdgeKey, FaceKey};
use iced::Task;
use std::collections::{HashMap, HashSet};

use super::Message;
use crate::modules::model::boolean_cmd::BoolOp;
use crate::scene::model::solid_history;
use crate::scene::model::solid_model::{self, Bool};

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnionEntityKind {
    Solid,
    Region,
    Surface,
}

impl UnionEntityKind {
    fn from_entity(entity: &EntityType) -> Option<Self> {
        Some(match entity {
            EntityType::Solid3D(_) => Self::Solid,
            EntityType::Region(_) => Self::Region,
            EntityType::Surface(_) => Self::Surface,
            _ => return None,
        })
    }
}

fn subtract_entity_kind(entity: &EntityType, convert_meshes: bool) -> Option<UnionEntityKind> {
    UnionEntityKind::from_entity(entity).or_else(|| {
        (convert_meshes
            && matches!(
                entity,
                EntityType::Mesh(_) | EntityType::PolygonMesh(_) | EntityType::PolyfaceMesh(_)
            ))
        .then_some(UnionEntityKind::Solid)
    })
}

struct UnionGroup {
    kind: UnionEntityKind,
    handles: Vec<Handle>,
}

struct PreparedUnion {
    kind: UnionEntityKind,
    handles: Vec<Handle>,
    body: Body,
    common: EntityCommon,
}

struct SubtractGroup {
    kind: UnionEntityKind,
    plane: Option<kernel::space::Plane>,
    bases: Vec<Handle>,
    cutters: Vec<Handle>,
}

type PreparedSolidDisplay = (
    crate::scene::model::mesh_model::MeshLodSet,
    Vec<Wire>,
    [f64; 3],
);

struct PreparedSubtract {
    bases: Vec<Handle>,
    cutters: Vec<Handle>,
    result: Option<(Handle, EntityType, Body, PreparedSolidDisplay)>,
}

struct PreparedSlice {
    retained: Handle,
    entity: EntityType,
    body: Body,
    display: PreparedSolidDisplay,
    extra: Option<(EntityType, Body)>,
}

enum ModelSliceTool {
    Plane(kernel::space::Plane),
    Surface(Body),
}

impl ModelSliceTool {
    fn side(&self, point: [f64; 3]) -> Option<f64> {
        match self {
            Self::Plane(plane) => plane.distance_to(point),
            Self::Surface(surface) => kernel::brep::surface_side(surface, point),
        }
    }

    fn split(&self, body: &Body) -> Result<Option<kernel::brep::PlaneSlice>, kernel::brep::Snag> {
        match self {
            Self::Plane(plane) => kernel::brep::slice_by_plane(body, *plane),
            Self::Surface(surface) => kernel::brep::slice_by_surface(body, surface),
        }
    }
}

struct IntersectGroup {
    kind: UnionEntityKind,
    plane: Option<kernel::space::Plane>,
    handles: Vec<Handle>,
}

enum PreparedIntersectOutcome {
    Replace {
        retained: Handle,
        entity: EntityType,
        body: Body,
        display: PreparedSolidDisplay,
    },
    Consume,
}

struct PreparedIntersect {
    handles: Vec<Handle>,
    outcome: PreparedIntersectOutcome,
}

fn inherited_common(source: &EntityCommon) -> EntityCommon {
    let mut result = EntityCommon::new();
    result.layer = source.layer.clone();
    result.color = source.color;
    result.line_weight = source.line_weight;
    result.linetype = source.linetype.clone();
    result.linetype_handle = source.linetype_handle;
    result.linetype_scale = source.linetype_scale;
    result.transparency = source.transparency;
    result.color_name = source.color_name.clone();
    result.invisible = source.invisible;
    result.color_book_handle = source.color_book_handle;
    result.full_visual_style_handle = source.full_visual_style_handle;
    result.face_visual_style_handle = source.face_visual_style_handle;
    result.edge_visual_style_handle = source.edge_visual_style_handle;
    result.material_flags = source.material_flags;
    result.material_handle = source.material_handle;
    result.shadow_flags = source.shadow_flags;
    result.plotstyle_flags = source.plotstyle_flags;
    result.plotstyle_handle = source.plotstyle_handle;
    result
}

/// The solid pairs an INTERFERE checks: each solid of `first` against each solid
/// of `second`, or, with no second set, each unordered pair of the first set.
fn interfere_pairs(first: &[Handle], second: &[Handle]) -> Vec<(Handle, Handle)> {
    let mut pairs = Vec::new();
    if second.is_empty() {
        for (index, a) in first.iter().enumerate() {
            for b in &first[index + 1..] {
                pairs.push((*a, *b));
            }
        }
    } else {
        for a in first {
            for b in second {
                if a != b {
                    pairs.push((*a, *b));
                }
            }
        }
    }
    pairs
}

fn union_bodies(
    kind: UnionEntityKind,
    bodies: Vec<Body>,
) -> Result<Body, kernel::brep::Snag> {
    if kind == UnionEntityKind::Solid {
        let mut operands = bodies.into_iter();
        let mut result = operands
            .next()
            .ok_or(kernel::brep::Snag::CutRefused)?;
        for operand in operands {
            result = solid_model::boolean_result(Bool::Union, &result, &operand)?;
        }
        return Ok(result);
    }
    let references = bodies.iter().collect::<Vec<_>>();
    let tolerance = kernel::brep::operation_tolerance(&references);
    kernel::brep::union_planar_regions(&bodies, tolerance)
}

fn planar_body_plane(body: &Body) -> Option<kernel::space::Plane> {
    let mut faces = body.face_keys();
    let first = kernel::brep::planar_face_profile(body, faces.next()?)?.plane;
    let first_normal = glam::DVec3::from_array(first.normal()?);
    let tolerance = kernel::brep::operation_tolerance(&[body]);
    faces
        .all(|face| {
            let Some(profile) = kernel::brep::planar_face_profile(body, face) else {
                return false;
            };
            let Some(normal) = profile.plane.normal() else {
                return false;
            };
            first_normal.dot(glam::DVec3::from_array(normal)).abs() >= 1.0 - 1e-9
                && first
                    .distance_to(profile.plane.origin)
                    .is_some_and(|distance| distance.abs() <= tolerance * 4.0)
        })
        .then_some(first)
}

fn coplanar_bodies(plane: kernel::space::Plane, body: &Body) -> bool {
    let Some(other) = planar_body_plane(body) else {
        return false;
    };
    let Some(one_normal) = plane.normal().map(glam::DVec3::from_array) else {
        return false;
    };
    let Some(other_normal) = other.normal().map(glam::DVec3::from_array) else {
        return false;
    };
    let tolerance = kernel::brep::operation_tolerance(&[body]);
    one_normal.dot(other_normal).abs() >= 1.0 - 1e-9
        && plane
            .distance_to(other.origin)
            .is_some_and(|distance| distance.abs() <= tolerance * 4.0)
}

fn subtract_bodies(
    kind: UnionEntityKind,
    plane: Option<kernel::space::Plane>,
    bases: Vec<Body>,
    cutters: Vec<Body>,
) -> Result<Body, kernel::brep::Snag> {
    if kind != UnionEntityKind::Solid && plane.is_none() {
        return Err(kernel::brep::Snag::NoClosedForm);
    }
    if kind != UnionEntityKind::Solid && plane.is_some() {
        let references = bases.iter().chain(&cutters).collect::<Vec<_>>();
        let tolerance = kernel::brep::operation_tolerance(&references);
        return kernel::brep::subtract_planar_regions(&bases, &cutters, tolerance);
    }

    let mut bases = bases.into_iter();
    let mut result = bases
        .next()
        .ok_or(kernel::brep::Snag::CutRefused)?;
    for base in bases {
        result = solid_model::boolean_result(Bool::Union, &result, &base)?;
    }
    for cutter in cutters {
        result = solid_model::boolean_result(Bool::Subtract, &result, &cutter)?;
    }
    Ok(result)
}

fn entity_with_boolean_body(mut source: EntityType, body: &Body) -> Option<EntityType> {
    let document = crate::scene::convert::acis_export::solid_to_sat(body)?;
    let wires = solid_model::edge_wires(body);
    if matches!(
        &source,
        EntityType::Mesh(_) | EntityType::PolygonMesh(_) | EntityType::PolyfaceMesh(_)
    ) {
        let mut solid = Solid3D::new();
        solid.common = source.common().clone();
        source = EntityType::Solid3D(solid);
    }
    match &mut source {
        EntityType::Solid3D(entity) => {
            entity.wires = wires;
            entity.silhouettes.clear();
            entity.history_handle = None;
            entity.set_sat_document(&document);
        }
        EntityType::Region(entity) => {
            entity.wires = wires;
            entity.silhouettes.clear();
            entity.history_handle = None;
            entity.set_sat_document(&document);
        }
        EntityType::Surface(entity) => {
            entity.wires = wires;
            entity.silhouettes.clear();
            entity.history_handle = None;
            if entity.kind != SurfaceKind::Plane {
                entity.kind = SurfaceKind::Generic;
                entity.surface_data = SurfaceData::Generic;
            }
            entity.acis_data = AcisData::from_sat(&document.to_sat_string());
        }
        _ => return None,
    }
    Some(source)
}

fn entity_with_history_body(mut source: EntityType, body: &Body) -> Option<EntityType> {
    let document = crate::scene::convert::acis_export::solid_to_sat(body)?;
    let wires = solid_model::edge_wires(body);
    match &mut source {
        EntityType::Solid3D(entity) => {
            entity.wires = wires;
            entity.silhouettes.clear();
            entity.set_sat_document(&document);
        }
        EntityType::Surface(entity) => {
            entity.wires = wires;
            entity.silhouettes.clear();
            if entity.kind != SurfaceKind::Plane {
                entity.kind = SurfaceKind::Generic;
                entity.surface_data = SurfaceData::Generic;
            }
            entity.acis_data = AcisData::from_sat(&document.to_sat_string());
        }
        _ => return None,
    }
    Some(source)
}

enum IntersectBodyOutcome {
    Area(Body),
    Touching,
    Disjoint,
}

fn intersect_bodies(
    kind: UnionEntityKind,
    bodies: Vec<Body>,
) -> Result<IntersectBodyOutcome, kernel::brep::Snag> {
    if kind == UnionEntityKind::Solid {
        let mut operands = bodies.into_iter();
        let mut result = operands
            .next()
            .ok_or(kernel::brep::Snag::CutRefused)?;
        for operand in operands {
            result = solid_model::boolean_result(Bool::Intersect, &result, &operand)?;
            if result.faces.is_empty() {
                return Ok(IntersectBodyOutcome::Disjoint);
            }
        }
        return Ok(IntersectBodyOutcome::Area(result));
    }

    let references = bodies.iter().collect::<Vec<_>>();
    let tolerance = kernel::brep::operation_tolerance(&references);
    Ok(match kernel::brep::intersect_planar_regions(&bodies, tolerance)? {
        kernel::brep::PlanarIntersection::Area(body) => IntersectBodyOutcome::Area(body),
        kernel::brep::PlanarIntersection::Touching => IntersectBodyOutcome::Touching,
        kernel::brep::PlanarIntersection::Disjoint => IntersectBodyOutcome::Disjoint,
    })
}

impl super::OpenCADStudio {
    /// Add a solid and register its persistent B-rep.
    pub(super) fn add_solid_model(
        &mut self,
        entity: EntityType,
        solid: Body,
        history: SolidHistoryOperation,
    ) -> Handle {
        self.add_solid_model_inner(entity, solid, history, true)
    }

    fn add_solid_model_preserving_style(
        &mut self,
        entity: EntityType,
        solid: Body,
        history: SolidHistoryOperation,
    ) -> Handle {
        self.add_solid_model_inner(entity, solid, history, false)
    }

    fn add_solid_model_inner(
        &mut self,
        mut entity: EntityType,
        solid: Body,
        history: SolidHistoryOperation,
        apply_creation_style: bool,
    ) -> Handle {
        let i = self.active_tab;
        let EntityType::Solid3D(inner) = &mut entity else {
            return Handle::NULL;
        };
        if apply_creation_style {
            inner.common.plotstyle_flags = 2;
        }
        inner.wires = solid_model::edge_wires(&solid);
        let Some(document) = crate::scene::convert::acis_export::solid_to_sat(&solid)
        else {
            self.command_line
                .push_error(crate::t!("The solid could not be encoded as ACIS.").as_ref());
            return Handle::NULL;
        };
        inner.set_sat_document(&document);
        let handle = if apply_creation_style {
            self.commit_entity_handle(entity)
        } else {
            self.commit_entity_handle_preserve_style(entity)
        };
        let Some(handle) = handle else {
            return Handle::NULL;
        };
        self.tabs[i].scene.create_solid_history(handle, history);
        if !self.tabs[i].scene.register_solid_model(handle, solid) {
            // A command result is not successful until it has renderable
            // geometry, whatever its kind (F3D-022). Roll the new entity back so
            // DELOBJ cannot consume a visible source in exchange for an invisible
            // result, and say so.
            self.tabs[i].scene.rollback_new_entities(&[handle]);
            self.command_line.push_error(
                crate::t!("The result could not be displayed completely; nothing was added.").as_ref(),
            );
            return Handle::NULL;
        }
        handle
    }

    /// Add an open sheet body as a persistent Surface entity and register its
    /// exact B-rep for shaded and wireframe display.
    pub(super) fn add_surface_model(
        &mut self,
        entity: EntityType,
        surface: Body,
    ) -> Handle {
        self.add_surface_model_inner(entity, surface, true)
    }

    pub(super) fn add_surface_model_with_history(
        &mut self,
        entity: EntityType,
        surface: Body,
        history: SolidHistoryOperation,
    ) -> Handle {
        let i = self.active_tab;
        let handle = self.add_surface_model_inner(entity, surface, true);
        if handle.is_null() {
            return handle;
        }
        if !self.tabs[i].scene.create_solid_history(handle, history) {
            self.tabs[i].scene.rollback_new_entities(&[handle]);
            return Handle::NULL;
        }
        handle
    }

    fn add_surface_model_preserving_style(
        &mut self,
        entity: EntityType,
        surface: Body,
    ) -> Handle {
        self.add_surface_model_inner(entity, surface, false)
    }

    fn add_surface_model_inner(
        &mut self,
        mut entity: EntityType,
        surface: Body,
        apply_creation_style: bool,
    ) -> Handle {
        let i = self.active_tab;
        let EntityType::Surface(inner) = &mut entity else {
            return Handle::NULL;
        };
        if apply_creation_style {
            inner.common.plotstyle_flags = 2;
        }
        inner.wires = solid_model::edge_wires(&surface);
        let Some(document) = crate::scene::convert::acis_export::solid_to_sat(&surface)
        else {
            self.command_line
                .push_error(crate::t!("The surface could not be encoded as ACIS.").as_ref());
            return Handle::NULL;
        };
        inner.acis_data = codec::entities::AcisData::from_sat(&document.to_sat_string());
        let handle = if apply_creation_style {
            self.commit_entity_handle(entity)
        } else {
            self.commit_entity_handle_preserve_style(entity)
        };
        let Some(handle) = handle else {
            return Handle::NULL;
        };
        if !self.tabs[i].scene.register_solid_model(handle, surface) {
            // An incomplete display is refused for every surface kind (F3D-022).
            self.tabs[i].scene.rollback_new_entities(&[handle]);
            self.command_line.push_error(
                crate::t!("The result could not be displayed completely; nothing was added.").as_ref(),
            );
            return Handle::NULL;
        }
        handle
    }

    pub(super) fn add_region_model(&mut self, region: Region, body: Body) -> Handle {
        self.add_region_model_inner(region, body, false)
    }

    fn add_region_model_preserving_style(&mut self, region: Region, body: Body) -> Handle {
        self.add_region_model_inner(region, body, true)
    }

    fn add_region_model_inner(
        &mut self,
        mut region: Region,
        body: Body,
        preserve_style: bool,
    ) -> Handle {
        let i = self.active_tab;
        region.wires = solid_model::edge_wires(&body);
        let Some(document) = crate::scene::convert::acis_export::solid_to_sat(&body) else {
            self.command_line
                .push_error(crate::t!("The region could not be encoded as ACIS.").as_ref());
            return Handle::NULL;
        };
        region.set_sat_document(&document);
        let entity = EntityType::Region(region);
        let handle = if preserve_style {
            self.commit_entity_handle_preserve_style(entity)
        } else {
            self.commit_entity_handle(entity)
        };
        let Some(handle) = handle else {
            return Handle::NULL;
        };
        if !self.tabs[i].scene.register_solid_model(handle, body) {
            self.tabs[i].scene.rollback_new_entities(&[handle]);
            self.command_line.push_error(
                crate::t!("The result could not be displayed completely; nothing was added.").as_ref(),
            );
            return Handle::NULL;
        }
        handle
    }

    fn selected_solid_handles(&mut self) -> Vec<Handle> {
        let i = self.active_tab;
        let mut handles: Vec<Handle> = self.tabs[i]
            .scene
            .selected_handles_in_order()
            .into_iter()
            .filter(|handle| {
                matches!(
                    self.tabs[i].scene.document.get_entity(*handle),
                    Some(EntityType::Solid3D(_))
                )
            })
            .collect();
        self.retain_unlocked_targets(i, &mut handles);
        self.tabs[i].scene.restore_solid_models(&handles);
        handles.retain(|handle| self.tabs[i].scene.solid_models.contains_key(handle));
        handles
    }

    /// The layer, colour, linetype and lineweight a 3D modify result takes from
    /// the solid it was made from, as AutoCAD keeps them under these operations.
    fn modified_solid_common(&self, i: usize, source: Handle) -> EntityCommon {
        self.tabs[i]
            .scene
            .document
            .get_entity(source)
            .map(|entity| inherited_common(entity.common()))
            .unwrap_or_else(EntityCommon::new)
    }

    fn selected_union_groups(&self) -> Vec<UnionGroup> {
        let scene = &self.tabs[self.active_tab].scene;
        let mut groups: Vec<UnionGroup> = Vec::new();
        for handle in scene.selected_handles_in_order() {
            if scene.is_layer_locked(handle) {
                continue;
            }
            let Some(kind) = scene
                .document
                .get_entity(handle)
                .and_then(UnionEntityKind::from_entity)
            else {
                continue;
            };
            if let Some(group) = groups.iter_mut().find(|group| group.kind == kind) {
                group.handles.push(handle);
            } else {
                groups.push(UnionGroup {
                    kind,
                    handles: vec![handle],
                });
            }
        }
        groups
    }

    pub(super) fn union_ready(&self) -> bool {
        self.selected_union_groups()
            .iter()
            .any(|group| group.handles.len() >= 2)
    }

    pub(super) fn intersect_ready(&self) -> bool {
        self.union_ready()
    }

    fn selected_intersect_handles(&self) -> Vec<Handle> {
        let scene = &self.tabs[self.active_tab].scene;
        scene
            .selected_handles_in_order()
            .into_iter()
            .filter(|handle| {
                scene
                    .document
                    .get_entity(*handle)
                    .and_then(UnionEntityKind::from_entity)
                    .is_some()
            })
            .collect()
    }

    fn intersect_groups(
        &self,
        handles: &[Handle],
        bodies: &HashMap<Handle, Body>,
    ) -> Vec<IntersectGroup> {
        let scene = &self.tabs[self.active_tab].scene;
        let mut groups = Vec::<IntersectGroup>::new();
        for handle in handles {
            let Some(kind) = scene
                .document
                .get_entity(*handle)
                .and_then(UnionEntityKind::from_entity)
            else {
                continue;
            };
            let plane = (kind != UnionEntityKind::Solid)
                .then(|| planar_body_plane(&bodies[handle]))
                .flatten();
            if let Some(group) = groups.iter_mut().find(|group| {
                group.kind == kind
                    && if kind == UnionEntityKind::Solid {
                        true
                    } else {
                        match (group.plane, plane) {
                            (Some(group_plane), Some(_)) => {
                                coplanar_bodies(group_plane, &bodies[handle])
                            }
                            (None, None) => true,
                            _ => false,
                        }
                    }
            }) {
                group.handles.push(*handle);
            } else {
                groups.push(IntersectGroup {
                    kind,
                    plane,
                    handles: vec![*handle],
                });
            }
        }
        groups.retain(|group| group.handles.len() >= 2);
        groups
    }

    fn replace_solid_body_with_fillet(
        &mut self,
        handle: Handle,
        source: &Body,
        result: Body,
        edges: &[EdgeKey],
        radius: f64,
    ) -> bool {
        let i = self.active_tab;
        let Some(display) = self.tabs[i]
            .scene
            .prepare_solid_model_display(handle, &result)
            .filter(|display| display.0.complete)
        else {
            self.command_line.push_error(crate::t!("The result could not be displayed completely. The original edge body was retained.").as_ref());
            return false;
        };
        let ordered = source.edge_keys().collect::<Vec<_>>();
        let Some(history_edges) = edges
            .iter()
            .map(|edge| {
                ordered
                    .iter()
                    .position(|candidate| candidate == edge)
                    .and_then(|ordinal| i32::try_from(ordinal).ok())
            })
            .collect::<Option<Vec<_>>>()
        else {
            self.command_line
                .push_error(crate::t!("A selected edge no longer belongs to the body.").as_ref());
            return false;
        };

        self.push_undo_snapshot(i, "FILLETEDGE");
        // A solid without history stays without one, as in the reference.
        let has_history = self.tabs[i].scene.document.solid_history_graph(handle).is_some();
        if has_history && !self.tabs[i].scene.append_solid_history(
            handle,
            solid_history::fillet_op(history_edges, radius),
        ) {
            self.command_line
                .push_error(crate::t!("The fillet history could not be recorded.").as_ref());
            return false;
        }
        if has_history {
            let _ = self.tabs[i].scene.apply_solid_history_choice(
                handle,
                solid_history::PROP_HISTORY,
                "Record",
            );
        }
        let Some(entity) = self.tabs[i].scene.document.get_entity(handle).cloned() else {
            return false;
        };
        let Some(entity) = entity_with_history_body(entity, &result) else {
            return false;
        };
        if !self.tabs[i].scene.update_entity(entity) {
            self.command_line
                .push_error(crate::t!("The edge body could not be updated.").as_ref());
            return false;
        }
        self.tabs[i]
            .scene
            .register_prepared_solid_model(handle, result, display);
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.select_entity(handle, false);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        true
    }

    fn replace_edge_body_with_chamfer(
        &mut self,
        handle: Handle,
        source: &Body,
        result: Body,
        edges: &[EdgeKey],
        base_face: FaceKey,
        base_distance: f64,
        other_distance: f64,
    ) -> bool {
        let i = self.active_tab;
        let Some(display) = self.tabs[i]
            .scene
            .prepare_solid_model_display(handle, &result)
            .filter(|display| display.0.complete)
        else {
            self.command_line.push_error(crate::t!("The result could not be displayed completely. The original edge body was retained.").as_ref());
            return false;
        };
        let ordered_edges = source.edge_keys().collect::<Vec<_>>();
        let Some(history_edges) = edges
            .iter()
            .map(|edge| {
                ordered_edges
                    .iter()
                    .position(|candidate| candidate == edge)
                    .and_then(|ordinal| i32::try_from(ordinal).ok())
            })
            .collect::<Option<Vec<_>>>()
        else {
            self.command_line
                .push_error(crate::t!("A selected edge no longer belongs to the body.").as_ref());
            return false;
        };
        let Some(history_face) = source
            .face_keys()
            .position(|candidate| candidate == base_face)
            .and_then(|ordinal| i32::try_from(ordinal).ok())
        else {
            self.command_line
                .push_error(crate::t!("The selected base face no longer belongs to the body.").as_ref());
            return false;
        };

        self.push_undo_snapshot(i, "CHAMFEREDGE");
        let has_history = self.tabs[i].scene.document.solid_history_graph(handle).is_some();
        if has_history && !self.tabs[i].scene.append_solid_history(
            handle,
            solid_history::chamfer_op(
                history_edges,
                history_face,
                base_distance,
                other_distance,
            ),
        ) {
            self.command_line
                .push_error(crate::t!("The chamfer history could not be recorded.").as_ref());
            return false;
        }
        if has_history {
            let _ = self.tabs[i].scene.apply_solid_history_choice(
                handle,
                solid_history::PROP_HISTORY,
                "Record",
            );
        }
        let Some(entity) = self.tabs[i].scene.document.get_entity(handle).cloned() else {
            return false;
        };
        let Some(entity) = entity_with_history_body(entity, &result) else {
            return false;
        };
        if !self.tabs[i].scene.update_entity(entity) {
            self.command_line
                .push_error(crate::t!("The edge body could not be updated.").as_ref());
            return false;
        }
        self.tabs[i]
            .scene
            .register_prepared_solid_model(handle, result, display);
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.select_entity(handle, false);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        true
    }

    pub(super) fn solid_edge_blend(
        &mut self,
        handle: Handle,
        edges: &[EdgeKey],
        base_face: Option<FaceKey>,
        value: f64,
        other_value: f64,
        fillet: bool,
    ) -> Task<Message> {
        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return Task::none();
        }
        if !matches!(self.tabs[i].scene.document.get_entity(handle), Some(
            EntityType::Solid3D(_) | EntityType::Surface(_)
        )) {
            self.command_line
                .push_error(crate::t!("Select a 3D solid or surface edge.").as_ref());
            return Task::none();
        }
        self.tabs[i].scene.restore_solid_models(&[handle]);
        let Some(body) = self.tabs[i].scene.solid_models.get(&handle).cloned() else {
            self.command_line
                .push_error(crate::t!("The solid geometry could not be restored.").as_ref());
            return Task::none();
        };
        let result = if fillet {
            match kernel::brep::fillet_edges(&body, edges, value) {
                Ok(result) => Some(result),
                Err(error) => {
                    self.command_line
                        .push_error(&format!("FILLETEDGE: {error}"));
                    return Task::none();
                }
            }
        } else {
            let Some(base_face) = base_face else {
                self.command_line
                    .push_error(crate::t!("CHAMFEREDGE: select a base face edge.").as_ref());
                return Task::none();
            };
            match kernel::brep::chamfer_edges(
                &body,
                edges,
                base_face,
                value,
                other_value,
            ) {
                Ok(result) => Some(result),
                Err(error) => {
                    self.command_line
                        .push_error(&format!("CHAMFEREDGE: {error}"));
                    return Task::none();
                }
            }
        };
        let Some(result) = result else {
            self.command_line.push_error(
                crate::t!("Edge operation failed. Use a convex planar solid and a smaller value.")
                    .as_ref(),
            );
            return Task::none();
        };
        let label = if fillet { "FILLETEDGE" } else { "CHAMFEREDGE" };
        let updated = if fillet {
            self.replace_solid_body_with_fillet(handle, &body, result, edges, value)
        } else {
            self.replace_edge_body_with_chamfer(
                handle,
                &body,
                result,
                edges,
                base_face.expect("checked chamfer face"),
                value,
                other_value,
            )
        };
        if updated {
            if !fillet {
                self.tabs[i].scene.document.header.chamfer_distance_a = value;
                self.tabs[i].scene.document.header.chamfer_distance_b = other_value;
            }
            self.command_line
                .push_output(crate::tf!("{label}: solid updated.", label = label).as_ref());
        }
        Task::none()
    }

    pub(super) fn solid_shell(
        &mut self,
        handle: Handle,
        actions: &[crate::command::ShellFaceAction],
        distance: f64,
    ) -> Task<Message> {
        use crate::command::ShellFaceAction;

        let i = self.active_tab;
        if self.reject_locked_edit(i, handle) {
            return Task::none();
        }
        if !matches!(
            self.tabs[i].scene.document.get_entity(handle),
            Some(EntityType::Solid3D(_))
        ) {
            self.command_line
                .push_error(crate::t!("Select a 3D solid.").as_ref());
            return Task::none();
        }
        if !distance.is_finite() || distance.abs() <= f64::EPSILON {
            self.command_line
                .push_error(crate::t!("The shell offset distance must be nonzero.").as_ref());
            return Task::none();
        }

        self.tabs[i].scene.restore_solid_models(&[handle]);
        let Some(body) = self.tabs[i].scene.solid_models.get(&handle).cloned() else {
            self.command_line
                .push_error(crate::t!("The solid geometry could not be restored.").as_ref());
            return Task::none();
        };

        let all_faces = body.face_keys().collect::<Vec<_>>();
        let mut removed = HashSet::new();
        for action in actions {
            match *action {
                ShellFaceAction::Remove(point) => {
                    let Some(face) = kernel::brep::shell_face_at_point(&body, point.to_array())
                    else {
                        self.command_line.push_error(
                            crate::t!("A selected face could not be resolved.").as_ref(),
                        );
                        return Task::none();
                    };
                    removed.insert(face);
                }
                ShellFaceAction::Add(point) => {
                    let Some(face) = kernel::brep::shell_face_at_point(&body, point.to_array())
                    else {
                        self.command_line.push_error(
                            crate::t!("A selected face could not be resolved.").as_ref(),
                        );
                        return Task::none();
                    };
                    removed.remove(&face);
                }
                ShellFaceAction::RemoveAll => removed.extend(all_faces.iter().copied()),
                ShellFaceAction::AddAll => removed.clear(),
            }
        }
        let removed = removed.into_iter().collect::<Vec<_>>();

        let result = match kernel::brep::shell(&body, &removed, distance) {
            Ok(result) => result,
            Err(kernel::brep::ShellError::InvalidDistance) => {
                self.command_line
                    .push_error(crate::t!("The shell offset distance must be nonzero.").as_ref());
                return Task::none();
            }
            Err(kernel::brep::ShellError::UnsupportedSolid) => {
                self.command_line.push_error(
                    crate::t!("SHELL supports rectangular boxes, circular cylinders, and spheres.")
                        .as_ref(),
                );
                return Task::none();
            }
            Err(kernel::brep::ShellError::UnknownFace) => {
                self.command_line
                    .push_error(crate::t!("A selected face does not belong to the solid.").as_ref());
                return Task::none();
            }
            Err(kernel::brep::ShellError::NoMaterial) => {
                self.command_line.push_error(
                    crate::t!("The offset removes all material. Use a smaller distance or add a face back.")
                        .as_ref(),
                );
                return Task::none();
            }
            Err(kernel::brep::ShellError::Kernel(_)) => {
                self.command_line.push_error(
                    crate::t!("The shell could not be constructed from the selected solid and distance.")
                        .as_ref(),
                );
                return Task::none();
            }
        };

        let Some(source) = self.tabs[i].scene.document.get_entity(handle).cloned() else {
            return Task::none();
        };
        let Some(entity) = entity_with_boolean_body(source, &result) else {
            self.command_line
                .push_error(crate::t!("The result could not be encoded as ACIS.").as_ref());
            return Task::none();
        };
        let Some(display) = self.tabs[i]
            .scene
            .prepare_solid_model_display(handle, &result)
            .filter(|display| display.0.complete)
        else {
            self.command_line.push_error(crate::t!("The result could not be displayed completely. The original solid was retained.").as_ref());
            return Task::none();
        };

        self.push_undo_snapshot(i, "SHELL");
        if !self.tabs[i].scene.update_entity(entity) {
            // The solid keeps its history, and the pending undo step is dropped
            // with whatever the failed update had touched.
            self.rollback_pending_history(i);
            self.command_line
                .push_error(crate::t!("The solid could not be updated.").as_ref());
            return Task::none();
        }
        self.tabs[i].scene.delete_solid_history(handle);
        self.tabs[i]
            .scene
            .create_solid_history(handle, solid_history::brep_op(&result));
        self.tabs[i]
            .scene
            .register_prepared_solid_model(handle, result, display);
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.select_entity(handle, false);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line
            .push_output(crate::t!("SHELL: solid updated.").as_ref());
        Task::none()
    }

    /// Intersect compatible selected solids, Regions, and coplanar Surfaces.
    /// Before a boolean replaces `retained` with `entity`: with SOLIDHIST on,
    /// join the histories of the solids it combined (`steps`, in the order
    /// the result applied them) into `retained`'s and hand that history to
    /// `entity`; otherwise drop it. True when the history was kept.
    fn join_boolean_history(
        &mut self,
        retained: Handle,
        entity: &mut EntityType,
        steps: &[(Handle, u8)],
        bodies: &HashMap<Handle, Body>,
    ) -> bool {
        let scene = &mut self.tabs[self.active_tab].scene;
        let joined = scene.document.header.record_solid_history
            && scene.join_boolean_histories(retained, retained, steps, bodies);
        if !joined {
            scene.delete_solid_history(retained);
            return false;
        }
        if let (EntityType::Solid3D(entity), Some(EntityType::Solid3D(current))) =
            (entity, scene.document.get_entity(retained))
        {
            entity.history_handle = current.history_handle;
        }
        true
    }

    pub(super) fn solid_intersect(&mut self) -> Task<Message> {
        let i = self.active_tab;
        let mut handles = self.selected_intersect_handles();
        self.retain_unlocked_targets(i, &mut handles);
        self.tabs[i].scene.restore_solid_models(&handles);
        handles.retain(|handle| self.tabs[i].scene.solid_models.contains_key(handle));
        let bodies = handles
            .iter()
            .filter_map(|handle| {
                self.tabs[i]
                    .scene
                    .solid_models
                    .get(handle)
                    .cloned()
                    .map(|body| (*handle, body))
            })
            .collect::<HashMap<_, _>>();
        let groups = self.intersect_groups(&handles, &bodies);
        if groups.is_empty() {
            self.command_line.push_error(
                crate::t!("INTERSECT: select at least two solids, Regions, or coplanar Surfaces of a compatible type.")
                    .as_ref(),
            );
            return Task::none();
        }

        let mut prepared = Vec::new();
        let mut retained_without_change = 0usize;
        for group in groups {
            let operands = group
                .handles
                .iter()
                .map(|handle| bodies[handle].clone())
                .collect::<Vec<_>>();
            let outcome = match intersect_bodies(group.kind, operands) {
                Ok(outcome) => outcome,
                Err(kernel::brep::Snag::NoClosedForm) => {
                    self.command_line.push_error(
                        crate::t!("INTERSECT: the selected objects do not have a supported coplanar surface intersection.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::Coincident) => {
                    self.command_line.push_error(
                        crate::t!("INTERSECT: the selected coincident geometry is ambiguous.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::CutRefused) => {
                    self.command_line.push_error(
                        crate::t!("INTERSECT: the selected topology could not be intersected safely.")
                            .as_ref(),
                    );
                    return Task::none();
                }
            };

            match outcome {
                IntersectBodyOutcome::Area(body) => {
                    let retained = group.handles[0];
                    let Some(source) = self.tabs[i].scene.document.get_entity(retained).cloned()
                    else {
                        return Task::none();
                    };
                    let Some(entity) = entity_with_boolean_body(source, &body) else {
                        self.command_line.push_error(
                            crate::t!("The INTERSECT result could not be encoded as ACIS.")
                                .as_ref(),
                        );
                        return Task::none();
                    };
                    let Some(display) = self.tabs[i]
                        .scene
                        .prepare_solid_model_display(retained, &body)
                        .filter(|display| display.0.complete)
                    else {
                        self.command_line.push_error(
                            crate::t!("The INTERSECT result could not be displayed completely. The original objects were retained.")
                                .as_ref(),
                        );
                        return Task::none();
                    };
                    prepared.push(PreparedIntersect {
                        handles: group.handles,
                        outcome: PreparedIntersectOutcome::Replace {
                            retained,
                            entity,
                            body,
                            display,
                        },
                    });
                }
                IntersectBodyOutcome::Touching
                    if group.kind == UnionEntityKind::Region
                        || group.kind == UnionEntityKind::Surface =>
                {
                    prepared.push(PreparedIntersect {
                        handles: group.handles,
                        outcome: PreparedIntersectOutcome::Consume,
                    });
                }
                IntersectBodyOutcome::Disjoint if group.kind == UnionEntityKind::Region => {
                    prepared.push(PreparedIntersect {
                        handles: group.handles,
                        outcome: PreparedIntersectOutcome::Consume,
                    });
                }
                IntersectBodyOutcome::Touching | IntersectBodyOutcome::Disjoint => {
                    retained_without_change += group.handles.len();
                }
            }
        }

        if prepared.is_empty() {
            self.command_line.push_output(
                crate::t!(
                    "INTERSECT: no positive-area common result; %{count} original object(s) retained.",
                    count = retained_without_change
                )
                .as_ref(),
            );
            return Task::none();
        }

        let record_history = self.tabs[i].scene.document.header.record_solid_history;
        self.push_undo_snapshot(i, "INTERSECT");
        let mut results = Vec::new();
        let mut consumed = Vec::new();
        for group in prepared {
            match group.outcome {
                PreparedIntersectOutcome::Replace {
                    retained,
                    mut entity,
                    body,
                    display,
                } => {
                    let steps = group
                        .handles
                        .iter()
                        .filter(|handle| **handle != retained)
                        .map(|handle| (*handle, SolidHistoryBoolean::INTERSECT))
                        .collect::<Vec<_>>();
                    let joined = self.join_boolean_history(retained, &mut entity, &steps, &bodies);
                    if !self.tabs[i].scene.update_entity(entity) {
                        self.command_line.push_error(
                            crate::t!("INTERSECT: the retained object could not be updated.")
                                .as_ref(),
                        );
                        return Task::none();
                    }
                    if record_history
                        && !joined
                        && matches!(
                            self.tabs[i].scene.document.get_entity(retained),
                            Some(EntityType::Solid3D(_))
                        )
                    {
                        let history = solid_history::brep_op(&body);
                        self.tabs[i].scene.create_solid_history(retained, history);
                    }
                    self.tabs[i]
                        .scene
                        .register_prepared_solid_model(retained, body, display);
                    results.push(retained);
                    consumed.extend(
                        group
                            .handles
                            .into_iter()
                            .filter(|handle| *handle != retained),
                    );
                }
                PreparedIntersectOutcome::Consume => consumed.extend(group.handles),
            }
        }
        self.tabs[i].scene.erase_entities(&consumed);
        self.tabs[i].scene.deselect_all();
        for handle in &results {
            self.tabs[i].scene.select_entity(*handle, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::t!(
                "INTERSECT: created %{count} result object(s).",
                count = results.len()
            )
            .as_ref(),
        );
        Task::none()
    }

    /// Run a boolean over the selected solids in selection order.
    pub(super) fn solid_boolean(&mut self, op: BoolOp) -> Task<Message> {
        match op {
            BoolOp::Union => return self.union_selected_entities(),
            BoolOp::Intersect => return self.solid_intersect(),
            BoolOp::Subtract => {}
        }
        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.len() < 2 {
            self.command_line
                .push_error(crate::t!("Boolean: select at least two solids.").as_ref());
            return Task::none();
        }
        let kind = match op {
            BoolOp::Union => Bool::Union,
            BoolOp::Subtract => Bool::Subtract,
            BoolOp::Intersect => Bool::Intersect,
        };
        let mut operands = handles
            .iter()
            .filter_map(|handle| self.tabs[i].scene.solid_models.get(handle).cloned());
        let mut result = operands.next().expect("at least two restored solids");
        for operand in operands {
            let Some(combined) = solid_model::boolean(kind, &result, &operand) else {
                self.command_line.push_error(
                    crate::t!("Boolean failed while combining the selected solids.").as_ref(),
                );
                return Task::none();
            };
            result = combined;
        }
        if crate::scene::convert::acis_export::solid_to_sat(&result).is_none() {
            self.command_line
                .push_error(crate::t!("The boolean result could not be encoded as ACIS.").as_ref());
            return Task::none();
        }

        self.push_undo_snapshot(i, "BOOLEAN");
        self.tabs[i].scene.erase_entities(&handles);
        let mut s3d = Solid3D::new();
        s3d.wires = solid_model::edge_wires(&result);
        let history = solid_history::brep_op(&result);
        let handle = self.add_solid_model(EntityType::Solid3D(s3d), result, history);
        self.tabs[i].scene.deselect_all();
        if !handle.is_null() {
            self.tabs[i].scene.select_entity(handle, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        Task::none()
    }

    fn union_selected_entities(&mut self) -> Task<Message> {
        let i = self.active_tab;
        // selected_union_groups also answers the ribbon's readiness check, so
        // the locked members it skips are counted and reported here instead.
        let locked_members = {
            let scene = &self.tabs[i].scene;
            scene
                .selected_handles_in_order()
                .into_iter()
                .filter(|handle| scene.is_layer_locked(*handle))
                .filter(|handle| {
                    scene
                        .document
                        .get_entity(*handle)
                        .and_then(UnionEntityKind::from_entity)
                        .is_some()
                })
                .count()
        };
        self.report_locked_layer_skips(locked_members);
        let mut groups = self.selected_union_groups();
        let handles = groups
            .iter()
            .flat_map(|group| group.handles.iter().copied())
            .collect::<Vec<_>>();
        self.tabs[i].scene.restore_solid_models(&handles);
        for group in &mut groups {
            group
                .handles
                .retain(|handle| self.tabs[i].scene.solid_models.contains_key(handle));
        }
        groups.retain(|group| group.handles.len() >= 2);
        if groups.is_empty() {
            self.command_line.push_error(
                crate::t!("UNION: select at least two solids, Regions, or planar Surfaces of the same type.")
                    .as_ref(),
            );
            return Task::none();
        }

        let mut prepared = Vec::with_capacity(groups.len());
        for group in groups {
            let bodies = group
                .handles
                .iter()
                .filter_map(|handle| self.tabs[i].scene.solid_models.get(handle).cloned())
                .collect::<Vec<_>>();
            let result = match union_bodies(group.kind, bodies) {
                Ok(result) => result,
                Err(kernel::brep::Snag::NoClosedForm) => {
                    self.command_line.push_error(
                        crate::t!("UNION: the selected geometry includes an unsupported surface intersection.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::Coincident) => {
                    self.command_line.push_error(
                        crate::t!("UNION: the selected coincident geometry is ambiguous.").as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::CutRefused) => {
                    self.command_line.push_error(
                        crate::t!("UNION: the selected topology could not be closed safely.").as_ref(),
                    );
                    return Task::none();
                }
            };
            if crate::scene::convert::acis_export::solid_to_sat(&result).is_none() {
                self.command_line.push_error(
                    crate::t!("The UNION result could not be encoded as ACIS.").as_ref(),
                );
                return Task::none();
            }
            let Some(source) = group
                .handles
                .first()
                .and_then(|handle| self.tabs[i].scene.document.get_entity(*handle))
            else {
                return Task::none();
            };
            prepared.push(PreparedUnion {
                kind: group.kind,
                handles: group.handles,
                body: result,
                common: inherited_common(source.common()),
            });
        }

        let consumed = prepared
            .iter()
            .flat_map(|group| group.handles.iter().copied())
            .collect::<Vec<_>>();
        let revision_before = self.tabs[i].edit_revision;
        self.push_undo_snapshot(i, "UNION");
        let record = self.tabs[i].scene.document.header.record_solid_history;
        let mut created = Vec::with_capacity(prepared.len());
        // The operands' histories are joined into each new solid only once every
        // result has been added: a result that fails to add must leave the
        // operands as they were, and a join is not undone by the rollback below.
        let mut joins: Vec<(Handle, Vec<Handle>)> = Vec::new();
        for group in prepared {
            let handle = match group.kind {
                UnionEntityKind::Solid => {
                    let history = solid_history::brep_op(&group.body);
                    let mut entity = Solid3D::new();
                    entity.common = group.common;
                    let handle = self.add_solid_model_preserving_style(
                        EntityType::Solid3D(entity),
                        group.body,
                        history,
                    );
                    if !handle.is_null() && record {
                        joins.push((handle, group.handles.clone()));
                    }
                    handle
                }
                UnionEntityKind::Region => {
                    let mut entity = Region::new();
                    entity.common = group.common;
                    self.add_region_model_preserving_style(entity, group.body)
                }
                UnionEntityKind::Surface => {
                    let mut entity = Surface::new(SurfaceKind::Generic);
                    entity.common = group.common;
                    self.add_surface_model_preserving_style(
                        EntityType::Surface(Box::new(entity)),
                        group.body,
                    )
                }
            };
            if handle.is_null() {
                // Nothing was joined yet: the operands' histories are untouched.
                self.tabs[i].scene.rollback_new_entities(&created);
                self.rollback_pending_history(i);
                // The rollback restored the model, so the revision it bumped is
                // put back: a refused command leaves the revision as it was.
                self.tabs[i].edit_revision = revision_before;
                return Task::none();
            }
            created.push(handle);
        }

        // Every result is in: each new solid's history becomes the joined
        // histories of the solids it unites, while the operands still exist.
        for (handle, operands) in joins {
            let bodies = operands
                .iter()
                .filter_map(|operand| {
                    let body = self.tabs[i].scene.solid_models.get(operand)?;
                    Some((*operand, body.clone()))
                })
                .collect::<HashMap<_, _>>();
            let steps = operands
                .iter()
                .skip(1)
                .map(|operand| (*operand, SolidHistoryBoolean::UNION))
                .collect::<Vec<_>>();
            let scene = &mut self.tabs[i].scene;
            if !scene.join_boolean_histories(handle, operands[0], &steps, &bodies) {
                if let Some(body) = scene.solid_models.get(&handle).cloned() {
                    scene.create_solid_history(handle, solid_history::brep_op(&body));
                }
            }
        }

        self.tabs[i].scene.erase_entities(&consumed);
        self.tabs[i].scene.deselect_all();
        for handle in &created {
            self.tabs[i].scene.select_entity(*handle, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::t!("UNION: created %{count} result object(s).", count = created.len()).as_ref(),
        );
        Task::none()
    }

    pub(super) fn solid_subtract(
        &mut self,
        bases: &[Handle],
        cutters: &[Handle],
        convert_meshes: bool,
    ) -> Task<Message> {
        let i = self.active_tab;
        let valid_operand = |handle: &Handle| {
            self.tabs[i]
                .scene
                .document
                .get_entity(*handle)
                .and_then(|entity| subtract_entity_kind(entity, convert_meshes))
                .is_some()
        };
        let mut base_handles: Vec<_> = bases.iter().copied().filter(valid_operand).collect();
        let mut cutter_handles: Vec<_> = cutters.iter().copied().filter(valid_operand).collect();
        self.retain_unlocked_targets(i, &mut base_handles);
        self.retain_unlocked_targets(i, &mut cutter_handles);
        cutter_handles.retain(|handle| !base_handles.contains(handle));

        let mut operands = base_handles.clone();
        operands.extend(cutter_handles.iter().copied());
        self.tabs[i].scene.restore_solid_models(&operands);
        let mut operand_bodies = std::collections::HashMap::<Handle, Body>::new();
        for handle in &operands {
            if let Some(body) = self.tabs[i].scene.solid_models.get(handle).cloned() {
                operand_bodies.insert(*handle, body);
                continue;
            }
            let Some(entity) = self.tabs[i].scene.document.get_entity(*handle) else {
                continue;
            };
            if convert_meshes
                && matches!(
                    entity,
                    EntityType::Mesh(_) | EntityType::PolygonMesh(_) | EntityType::PolyfaceMesh(_)
                )
            {
                let Some(body) = crate::entities::mesh::closed_mesh_body(entity) else {
                    self.command_line.push_error(
                        crate::t!("SUBTRACT: a selected Mesh is not a supported closed single-shell mesh; no object was changed.")
                            .as_ref(),
                    );
                    return Task::none();
                };
                operand_bodies.insert(*handle, body);
            }
        }
        base_handles.retain(|handle| operand_bodies.contains_key(handle));
        cutter_handles.retain(|handle| operand_bodies.contains_key(handle));
        if base_handles.is_empty() || cutter_handles.is_empty() {
            self.command_line.push_error(
                crate::t!("SUBTRACT: select at least one base and one cutter Solid, Region, or Surface.")
                    .as_ref(),
            );
            return Task::none();
        }

        let kind_for = |handle: Handle| {
            self.tabs[i]
                .scene
                .document
                .get_entity(handle)
                .and_then(|entity| subtract_entity_kind(entity, convert_meshes))
        };
        let mut groups = Vec::<SubtractGroup>::new();
        for kind in [
            UnionEntityKind::Solid,
            UnionEntityKind::Region,
            UnionEntityKind::Surface,
        ] {
            let kind_bases = base_handles
                .iter()
                .copied()
                .filter(|handle| kind_for(*handle) == Some(kind))
                .collect::<Vec<_>>();
            if kind_bases.is_empty() {
                continue;
            }
            if kind == UnionEntityKind::Solid {
                let kind_cutters = cutter_handles
                    .iter()
                    .copied()
                    .filter(|handle| kind_for(*handle) == Some(kind))
                    .collect::<Vec<_>>();
                if !kind_cutters.is_empty() {
                    groups.push(SubtractGroup {
                        kind,
                        plane: None,
                        bases: kind_bases,
                        cutters: kind_cutters,
                    });
                }
                continue;
            }

            for handle in kind_bases {
                let body = &operand_bodies[&handle];
                let plane = planar_body_plane(body);
                if let Some(group) = groups.iter_mut().find(|group| {
                    group.kind == kind
                        && match (group.plane, plane) {
                            (Some(group_plane), Some(_)) => coplanar_bodies(group_plane, body),
                            (None, None) => true,
                            _ => false,
                        }
                }) {
                    group.bases.push(handle);
                } else {
                    groups.push(SubtractGroup {
                        kind,
                        plane,
                        bases: vec![handle],
                        cutters: Vec::new(),
                    });
                }
            }
            for handle in cutter_handles
                .iter()
                .copied()
                .filter(|handle| kind_for(*handle) == Some(kind))
            {
                let body = &operand_bodies[&handle];
                let plane = planar_body_plane(body);
                if let Some(group) = groups.iter_mut().find(|group| {
                    group.kind == kind
                        && match (group.plane, plane) {
                            (Some(group_plane), Some(_)) => coplanar_bodies(group_plane, body),
                            (None, None) => true,
                            _ => false,
                        }
                }) {
                    group.cutters.push(handle);
                }
            }
        }
        groups.retain(|group| !group.bases.is_empty() && !group.cutters.is_empty());
        if groups.is_empty() {
            self.command_line.push_error(
                crate::t!("SUBTRACT: no compatible base and cutter types or planes were selected.")
                    .as_ref(),
            );
            return Task::none();
        }
        // A cutter with no base of its type or plane would stay in the drawing
        // unconsumed, with no word about it. The command is refused instead.
        let used: usize = groups.iter().map(|group| group.cutters.len()).sum();
        let unused = cutter_handles.len().saturating_sub(used);
        if unused > 0 {
            self.command_line.push_error(
                crate::t!(
                    "SUBTRACT: %{count} cutter(s) have no base of their type or plane; no object was changed.",
                    count = unused
                )
                .as_ref(),
            );
            return Task::none();
        }

        let mut prepared = Vec::with_capacity(groups.len());
        for group in groups {
            let base_bodies = group
                .bases
                .iter()
                .map(|handle| operand_bodies[handle].clone())
                .collect::<Vec<_>>();
            let cutter_bodies = group
                .cutters
                .iter()
                .map(|handle| operand_bodies[handle].clone())
                .collect::<Vec<_>>();
            let result = match subtract_bodies(group.kind, group.plane, base_bodies, cutter_bodies) {
                Ok(result) => result,
                Err(kernel::brep::Snag::NoClosedForm) => {
                    self.command_line.push_error(
                        crate::t!("SUBTRACT: the selected geometry includes an unsupported surface intersection.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::Coincident) => {
                    self.command_line.push_error(
                        crate::t!("SUBTRACT: the selected coincident geometry is ambiguous.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::CutRefused) => {
                    self.command_line.push_error(
                        crate::t!("SUBTRACT: the selected topology could not be cut safely.")
                            .as_ref(),
                    );
                    return Task::none();
                }
            };
            let staged_result = if result.faces.is_empty() {
                None
            } else {
                let retained = group.bases[0];
                let Some(source) = self.tabs[i].scene.document.get_entity(retained).cloned() else {
                    return Task::none();
                };
                let Some(entity) = entity_with_boolean_body(source, &result) else {
                    self.command_line.push_error(
                        crate::t!("The SUBTRACT result could not be encoded as ACIS.").as_ref(),
                    );
                    return Task::none();
                };
                let Some(display) = self.tabs[i]
                    .scene
                    .prepare_solid_model_display(retained, &result)
                    .filter(|display| display.0.complete)
                else {
                    self.command_line.push_error(
                        crate::t!("The SUBTRACT result could not be displayed completely. The original objects were retained.")
                            .as_ref(),
                    );
                    return Task::none();
                };
                Some((retained, entity, result, display))
            };
            prepared.push(PreparedSubtract {
                bases: group.bases,
                cutters: group.cutters,
                result: staged_result,
            });
        }

        let record_history = self.tabs[i].scene.document.header.record_solid_history;
        self.push_undo_snapshot(i, "SUBTRACT");
        let mut retained = Vec::new();
        let mut consumed = Vec::new();
        for group in prepared {
            if let Some((handle, mut entity, body, display)) = group.result {
                let steps = group
                    .bases
                    .iter()
                    .skip(1)
                    .map(|base| (*base, SolidHistoryBoolean::UNION))
                    .chain(
                        group
                            .cutters
                            .iter()
                            .map(|cutter| (*cutter, SolidHistoryBoolean::SUBTRACT)),
                    )
                    .collect::<Vec<_>>();
                let joined = self.join_boolean_history(handle, &mut entity, &steps, &operand_bodies);
                if !self.tabs[i].scene.update_entity(entity) {
                    self.command_line.push_error(
                        crate::t!("SUBTRACT: the retained base object could not be updated.").as_ref(),
                    );
                    return Task::none();
                }
                if record_history
                    && !joined
                    && matches!(
                        self.tabs[i].scene.document.get_entity(handle),
                        Some(EntityType::Solid3D(_))
                    )
                {
                    let history = solid_history::brep_op(&body);
                    self.tabs[i].scene.create_solid_history(handle, history);
                }
                self.tabs[i]
                    .scene
                    .register_prepared_solid_model(handle, body, display);
                retained.push(handle);
                consumed.extend(group.bases.into_iter().skip(1));
            } else {
                consumed.extend(group.bases);
            }
            consumed.extend(group.cutters);
        }
        self.tabs[i].scene.erase_entities(&consumed);
        self.tabs[i].scene.deselect_all();
        for handle in &retained {
            self.tabs[i].scene.select_entity(*handle, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::t!(
                "SUBTRACT: created %{count} result object(s).",
                count = retained.len()
            )
            .as_ref(),
        );
        Task::none()
    }

    /// Split every selected solid or surface by an arbitrary plane.  All
    /// geometry, persistence records, and displays are prepared before the
    /// first source entity is changed.
    pub(super) fn solid_slice(
        &mut self,
        requested: &[Handle],
        plane: kernel::space::Plane,
        keep_point: Option<glam::DVec3>,
    ) -> Task<Message> {
        self.solid_slice_with_tool(requested, ModelSliceTool::Plane(plane), keep_point)
    }

    pub(super) fn solid_slice_surface(
        &mut self,
        requested: &[Handle],
        cutter: Body,
        keep_point: Option<glam::DVec3>,
    ) -> Task<Message> {
        self.solid_slice_with_tool(requested, ModelSliceTool::Surface(cutter), keep_point)
    }

    fn solid_slice_with_tool(
        &mut self,
        requested: &[Handle],
        tool: ModelSliceTool,
        keep_point: Option<glam::DVec3>,
    ) -> Task<Message> {
        let i = self.active_tab;
        let mut handles = requested
            .iter()
            .copied()
            .filter(|handle| {
                matches!(
                    self.tabs[i].scene.document.get_entity(*handle),
                    Some(EntityType::Solid3D(_) | EntityType::Surface(_))
                )
            })
            .collect::<Vec<_>>();
        self.retain_unlocked_targets(i, &mut handles);
        handles.sort_unstable_by_key(|handle| handle.value());
        handles.dedup();
        self.tabs[i].scene.restore_solid_models(&handles);
        handles.retain(|handle| self.tabs[i].scene.solid_models.contains_key(handle));
        if handles.is_empty() {
            self.command_line.push_error(
                crate::t!("SLICE: select at least one solid or surface.").as_ref(),
            );
            return Task::none();
        }

        let keep_positive = if let Some(point) = keep_point {
            let tolerance = kernel::brep::operation_tolerance(
                &handles
                    .iter()
                    .map(|handle| &self.tabs[i].scene.solid_models[handle])
                    .collect::<Vec<_>>(),
            );
            let Some(distance) = tool.side(point.to_array()) else {
                self.command_line
                    .push_error(crate::t!("SLICE: the cutting plane is invalid.").as_ref());
                return Task::none();
            };
            if distance.abs() <= tolerance {
                self.command_line.push_error(
                    crate::t!("SLICE: choose a point away from the cutting plane.").as_ref(),
                );
                return Task::none();
            }
            Some(distance > 0.0)
        } else {
            None
        };

        let mut prepared = Vec::with_capacity(handles.len());
        for handle in &handles {
            let body = &self.tabs[i].scene.solid_models[handle];
            let result = match tool.split(body) {
                Ok(Some(result)) => result,
                Ok(None) => {
                    self.command_line.push_error(
                        crate::t!("SLICE: the cutting plane does not cross every selected object; no object was changed.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::NoClosedForm) => {
                    self.command_line.push_error(
                        crate::t!("SLICE: the selected geometry has an unsupported surface intersection; no object was changed.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::Coincident) => {
                    self.command_line.push_error(
                        crate::t!("SLICE: the cutting plane is coincident with source geometry; no object was changed.")
                            .as_ref(),
                    );
                    return Task::none();
                }
                Err(kernel::brep::Snag::CutRefused) => {
                    self.command_line.push_error(
                        crate::t!("SLICE: the selected topology could not be split safely; no object was changed.")
                            .as_ref(),
                    );
                    return Task::none();
                }
            };
            let (body, extra_body) = match keep_positive {
                Some(true) => (result.positive, None),
                Some(false) => (result.negative, None),
                None => (result.negative, Some(result.positive)),
            };
            let Some(source) = self.tabs[i].scene.document.get_entity(*handle).cloned() else {
                return Task::none();
            };
            let Some(entity) = entity_with_boolean_body(source.clone(), &body) else {
                self.command_line.push_error(
                    crate::t!("SLICE: a result could not be encoded; no object was changed.")
                        .as_ref(),
                );
                return Task::none();
            };
            let Some(display) = self.tabs[i]
                .scene
                .prepare_solid_model_display(*handle, &body)
                .filter(|display| display.0.complete)
            else {
                self.command_line.push_error(
                    crate::t!("SLICE: a result could not be displayed completely; no object was changed.")
                        .as_ref(),
                );
                return Task::none();
            };
            let extra = match extra_body {
                Some(extra_body) => {
                    let mut extra_entity = match entity_with_boolean_body(source, &extra_body) {
                        Some(entity) => entity,
                        None => {
                            self.command_line.push_error(
                                crate::t!("SLICE: a result could not be encoded; no object was changed.")
                                    .as_ref(),
                            );
                            return Task::none();
                        }
                    };
                    extra_entity.common_mut().handle = Handle::NULL;
                    Some((extra_entity, extra_body))
                }
                None => None,
            };
            prepared.push(PreparedSlice {
                retained: *handle,
                entity,
                body,
                display,
                extra,
            });
        }

        self.push_undo_snapshot(i, "SLICE");
        let mut created = Vec::new();
        for item in &prepared {
            let Some((entity, body)) = &item.extra else {
                continue;
            };
            let handle = match entity {
                EntityType::Solid3D(_) => self.add_solid_model_preserving_style(
                    entity.clone(),
                    body.clone(),
                    solid_history::brep_op(body),
                ),
                EntityType::Surface(_) => {
                    self.add_surface_model_preserving_style(entity.clone(), body.clone())
                }
                _ => Handle::NULL,
            };
            if handle.is_null() {
                self.tabs[i].scene.rollback_new_entities(&created);
                self.rollback_pending_history(i);
                self.command_line.push_error(
                    crate::t!("SLICE: a result could not be committed; all source objects were retained.")
                        .as_ref(),
                );
                return Task::none();
            }
            created.push(handle);
        }

        let record_history = self.tabs[i].scene.document.header.record_solid_history;
        let mut retained = Vec::with_capacity(prepared.len());
        for item in prepared {
            if !self.tabs[i].scene.update_entity(item.entity) {
                // Earlier items were already changed, so the whole batch is
                // undone and every source object is kept as it was.
                self.tabs[i].scene.rollback_new_entities(&created);
                self.rollback_pending_history(i);
                self.command_line.push_error(
                    crate::t!("SLICE: a retained result could not be updated.").as_ref(),
                );
                return Task::none();
            }
            self.tabs[i].scene.delete_solid_history(item.retained);
            if record_history
                && matches!(
                    self.tabs[i].scene.document.get_entity(item.retained),
                    Some(EntityType::Solid3D(_))
                )
            {
                self.tabs[i]
                    .scene
                    .create_solid_history(item.retained, solid_history::brep_op(&item.body));
            }
            self.tabs[i].scene.register_prepared_solid_model(
                item.retained,
                item.body,
                item.display,
            );
            retained.push(item.retained);
        }

        retained.extend(created);
        self.tabs[i].scene.deselect_all();
        for handle in &retained {
            self.tabs[i].scene.select_entity(*handle, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::t!(
                "SLICE: created %{count} result object(s).",
                count = retained.len()
            )
            .as_ref(),
        );
        Task::none()
    }

    pub(super) fn slice_selected(
        &mut self,
        plane: kernel::space::Plane,
        keep_point: Option<glam::DVec3>,
    ) -> Task<Message> {
        let handles = self.tabs[self.active_tab].scene.selected_handles_in_order();
        self.solid_slice(&handles, plane, keep_point)
    }

    /// INTERFERE: adds the overlap of every pair of the first and second sets as a
    /// solid of its own, leaving the originals in place (a non-destructive
    /// boolean intersect). An empty second set checks the first set against
    /// itself. Every overlap is computed before anything is added, and all of them
    /// are added in one undo step; one that cannot be added refuses the command,
    /// and nothing it added is kept.
    pub(super) fn solid_interfere_sets(
        &mut self,
        first: &[Handle],
        second: &[Handle],
    ) -> Task<Message> {
        let i = self.active_tab;
        let mut overlaps: Vec<(Handle, kernel::brep::Body)> = Vec::new();
        for (a, b) in interfere_pairs(first, second) {
            let (Some(body_a), Some(body_b)) = (
                self.tabs[i].scene.solid_models.get(&a).cloned(),
                self.tabs[i].scene.solid_models.get(&b).cloned(),
            ) else {
                self.command_line.push_error(
                    crate::t!("INTERFERE: a selected solid has no body; nothing was added.")
                        .as_ref(),
                );
                return Task::none();
            };
            if let Some(result) = solid_model::boolean(Bool::Intersect, &body_a, &body_b) {
                overlaps.push((a, result));
            }
        }
        if overlaps.is_empty() {
            self.command_line
                .push_output(crate::t!("INTERFERE: the selected solids do not overlap.").as_ref());
            return Task::none();
        }

        let revision_before = self.tabs[i].edit_revision;
        self.push_undo_snapshot(i, "INTERFERE");
        let mut created = Vec::with_capacity(overlaps.len());
        for (a, result) in overlaps {
            // The overlap takes the first solid's layer and style, as UNION does.
            let common = self.modified_solid_common(i, a);
            let mut s3d = Solid3D::new();
            s3d.common = common;
            s3d.wires = solid_model::edge_wires(&result);
            let history = solid_history::brep_op(&result);
            let added =
                self.add_solid_model_preserving_style(EntityType::Solid3D(s3d), result, history);
            if added.is_null() {
                self.tabs[i].scene.rollback_new_entities(&created);
                self.rollback_pending_history(i);
                // The rollback restored the model, so the revision it bumped is put back.
                self.tabs[i].edit_revision = revision_before;
                self.command_line.push_error(
                    crate::t!("INTERFERE: the interference solid could not be registered; nothing was added.")
                        .as_ref(),
                );
                return Task::none();
            }
            created.push(added);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::t!(
                "INTERFERE: created %{count} interference solid(s).",
                count = created.len()
            )
            .as_ref(),
        );
        Task::none()
    }

    /// 3DROTATE — rotate the one selected solid about the X/Y/Z axis (0/1/2)
    /// through its centre by `angle_deg` degrees. Rotation preserves the solid's
    /// orientation, so it reuses the cached B-rep directly.
    pub(super) fn solid_rotate3d(&mut self, axis: usize, angle_deg: f64) -> Task<Message> {
        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.len() != 1 {
            self.command_line
                .push_error(crate::t!("3DROTATE: select exactly one solid created this session.").as_ref());
            return Task::none();
        }
        let solid = self.tabs[i].scene.solid_models[&handles[0]].clone();
        let Some(middle) = solid_model::centre(&solid) else {
            self.command_line
                .push_error(crate::t!("3DROTATE: could not determine the solid's extent.").as_ref());
            return Task::none();
        };
        let Some(rotated) =
            solid_model::turned(&solid, axis, angle_deg.to_radians(), middle)
        else {
            self.command_line
                .push_error(crate::t!("3DROTATE: could not turn the solid.").as_ref());
            return Task::none();
        };
        let common = self.modified_solid_common(i, handles[0]);
        self.push_undo_snapshot(i, "3DROTATE");
        // The replacement is registered before the source is erased, so a
        // refused replacement leaves the original where it was.
        let mut s3d = Solid3D::new();
        s3d.common = common;
        s3d.wires = solid_model::edge_wires(&rotated);
        let history = solid_history::brep_op(&rotated);
        let handle =
            self.add_solid_model_preserving_style(EntityType::Solid3D(s3d), rotated, history);
        if handle.is_null() {
            self.rollback_pending_history(i);
            self.command_line.push_error(
                crate::t!("3DROTATE: the rotated solid could not be registered; the original is unchanged.")
                    .as_ref(),
            );
            return Task::none();
        }
        self.tabs[i].scene.erase_entities(&handles);
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.select_entity(handle, false);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::tf!(
                "3DROTATE: rotated {angle_deg}° about the {} axis.",
                ["X", "Y", "Z"][axis]; angle_deg = angle_deg
            )
            .as_ref(),
        );
        Task::none()
    }

    /// 3DMIRROR — add a mirrored copy of the one selected solid across the plane
    /// perpendicular to the X/Y/Z axis (0/1/2) through its centre, keeping the
    /// original. A reflection loses handedness, so the kernel reverses every
    /// loop on the way through; without that the copy lights black.
    pub(super) fn solid_mirror3d(&mut self, axis: usize) -> Task<Message> {
        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.len() != 1 {
            self.command_line
                .push_error(crate::t!("3DMIRROR: select exactly one solid created this session.").as_ref());
            return Task::none();
        }
        let solid = self.tabs[i].scene.solid_models[&handles[0]].clone();
        let Some(middle) = solid_model::centre(&solid) else {
            self.command_line
                .push_error(crate::t!("3DMIRROR: could not determine the solid's extent.").as_ref());
            return Task::none();
        };
        let Some(reflected) = solid_model::mirrored(&solid, axis, middle) else {
            self.command_line
                .push_error(crate::t!("3DMIRROR: could not mirror the solid.").as_ref());
            return Task::none();
        };
        let common = self.modified_solid_common(i, handles[0]);
        self.push_undo_snapshot(i, "3DMIRROR");
        let mut s3d = Solid3D::new();
        s3d.common = common;
        s3d.wires = solid_model::edge_wires(&reflected);
        let history = solid_history::brep_op(&reflected);
        let h = self.add_solid_model_preserving_style(EntityType::Solid3D(s3d), reflected, history);
        self.tabs[i].scene.deselect_all();
        if !h.is_null() {
            self.tabs[i].scene.select_entity(h, false);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(crate::tf!(
            "3DMIRROR: added a mirror across the {} plane.",
            ["X", "Y", "Z"][axis]
        ).as_ref());
        Task::none()
    }

    /// 3DALIGN — move/rotate the one selected solid so its three source points
    /// land on the three destination points. The frame-to-frame transform is
    /// computed in glam (`M = D · S⁻¹`); both frames are right-handed, so the
    /// result is a pure rotation and translation and the kernel accepts it.
    pub(super) fn solid_align3d(
        &mut self,
        src: [[f64; 3]; 3],
        dst: [[f64; 3]; 3],
    ) -> Task<Message> {
        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.len() != 1 {
            self.command_line
                .push_error(crate::t!("3DALIGN: select exactly one solid created this session.").as_ref());
            return Task::none();
        }
        // Build a right-handed frame (origin + orthonormal axes) from 3 points.
        let frame = |p: [[f64; 3]; 3]| -> Option<glam::DMat4> {
            let p1 = glam::DVec3::from_array(p[0]);
            let p2 = glam::DVec3::from_array(p[1]);
            let p3 = glam::DVec3::from_array(p[2]);
            let x = (p2 - p1).normalize_or_zero();
            let z = (p2 - p1).cross(p3 - p1).normalize_or_zero();
            if x.length_squared() < 1e-12 || z.length_squared() < 1e-12 {
                return None; // coincident or collinear points
            }
            let y = z.cross(x);
            Some(glam::DMat4::from_cols(
                x.extend(0.0),
                y.extend(0.0),
                z.extend(0.0),
                p1.extend(1.0),
            ))
        };
        let (Some(s), Some(d)) = (frame(src), frame(dst)) else {
            self.command_line
                .push_error(crate::t!("3DALIGN: each point triple must be non-coincident and non-collinear.").as_ref());
            return Task::none();
        };
        let solid = self.tabs[i].scene.solid_models[&handles[0]].clone();
        let Some(aligned) = solid_model::by_matrix(&solid, (d * s.inverse()).to_cols_array())
        else {
            self.command_line
                .push_error(crate::t!("3DALIGN: could not align the solid.").as_ref());
            return Task::none();
        };
        let common = self.modified_solid_common(i, handles[0]);
        self.push_undo_snapshot(i, "3DALIGN");
        // As in 3DROTATE, the source is erased only after its replacement is
        // registered.
        let mut s3d = Solid3D::new();
        s3d.common = common;
        s3d.wires = solid_model::edge_wires(&aligned);
        let history = solid_history::brep_op(&aligned);
        let h = self.add_solid_model_preserving_style(EntityType::Solid3D(s3d), aligned, history);
        if h.is_null() {
            self.rollback_pending_history(i);
            self.command_line.push_error(
                crate::t!("3DALIGN: the aligned solid could not be registered; the original is unchanged.")
                    .as_ref(),
            );
            return Task::none();
        }
        self.tabs[i].scene.erase_entities(&handles);
        self.tabs[i].scene.deselect_all();
        self.tabs[i].scene.select_entity(h, false);
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line
            .push_output(crate::t!("3DALIGN: aligned the solid to the destination points.").as_ref());
        Task::none()
    }

    /// SECTION — draw the cross-section outline where an axis-aligned plane
    /// (X/Y/Z = `axis` at `value`) cuts the one selected solid. The outline is
    /// the body's own exact edges on the plane: lines, circles, arcs and
    /// ellipses. Only a section with a spline edge falls back to display-mesh
    /// chords, and then the message says so.
    pub(super) fn solid_section(&mut self, axis: usize, value: f64) -> Task<Message> {
        use codec::types::Vector3;
        use codec::Line;

        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.len() != 1 {
            self.command_line.push_error(
                crate::t!("SECTION: select exactly one solid created this session.").as_ref(),
            );
            return Task::none();
        }
        let solid = self.tabs[i].scene.solid_models[&handles[0]].clone();
        let Some((min, max)) = solid_model::extent(&solid) else {
            self.command_line
                .push_error(crate::t!("SECTION: could not determine the solid's extent.").as_ref());
            return Task::none();
        };
        // The plane has to actually reach the solid to cut it.
        if value < min[axis] || value > max[axis] {
            self.command_line
                .push_output(crate::t!("SECTION: the plane does not cross the solid.").as_ref());
            return Task::none();
        }
        let axis_name = ["X", "Y", "Z"][axis];
        let mut normal = [0.0; 3];
        normal[axis] = 1.0;
        let mut origin = [0.0; 3];
        origin[axis] = value;
        let x_hint = if axis == 0 {
            [0.0, 1.0, 0.0]
        } else {
            [1.0, 0.0, 0.0]
        };
        // The body's own outline on the cut plane, as exact entities.
        let exact = match kernel::space::Plane::orthonormal(origin, x_hint, normal)
            .map(|plane| kernel::brep::section_curves(&solid, plane))
        {
            Some(Ok(Some(curves))) => curves
                .iter()
                .map(|(curve, start, end)| solid_model::section_entity(curve, *start, *end))
                .collect::<Option<Vec<_>>>()
                .filter(|entities| !entities.is_empty()),
            Some(Ok(None)) => {
                self.command_line.push_output(
                    crate::t!("SECTION: the plane does not cross the solid.").as_ref(),
                );
                return Task::none();
            }
            _ => None,
        };
        if let Some(entities) = exact {
            let count = entities.len();
            self.push_undo_snapshot(i, "SECTION");
            for entity in entities {
                self.tabs[i].scene.add_entity(entity);
            }
            self.tabs[i].dirty = true;
            self.refresh_properties();
            self.command_line.push_output(
                crate::tf!(
                    "SECTION: created {count} exact section curve(s) at {axis}={value}.",
                    count = count,
                    axis = axis_name,
                    value = value
                )
                .as_ref(),
            );
            return Task::none();
        }
        // The exact outline has a spline edge, or the kernel could not cut the
        // body, so the display mesh gives the chords. The message says so.
        let segs = solid_model::section(&solid, axis, value);
        if segs.is_empty() {
            self.command_line
                .push_output(crate::t!("SECTION: the plane does not cross the solid.").as_ref());
            return Task::none();
        }
        self.push_undo_snapshot(i, "SECTION");
        for (p1, p2) in &segs {
            let line = Line::from_points(
                Vector3::new(p1[0], p1[1], p1[2]),
                Vector3::new(p2[0], p2[1], p2[2]),
            );
            self.tabs[i].scene.add_entity(EntityType::Line(line));
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::tf!(
                "SECTION: created {count} approximate section line(s) at {axis}={value} from the display mesh; the exact outline is not available for this solid yet.",
                count = segs.len(),
                axis = axis_name,
                value = value
            )
            .as_ref(),
        );
        Task::none()
    }

    /// PYRAMID — create an `n`-sided pyramid: a regular polygon base of the
    /// given circumradius with its apex at `height`.
    ///
    /// A real B-rep rather than a bag of faces, so it joins the boolean tools
    /// and the exact-geometry save path like every other primitive.
    pub(super) fn solid_pyramid(
        &mut self,
        radius: f64,
        height: f64,
        sides: usize,
    ) -> Task<Message> {
        use crate::modules::insert::solid3d_cmds::empty_solid3d;

        let i = self.active_tab;
        // Refused, not clamped: a count the user did not ask for must not
        // quietly become another pyramid.
        let max = kernel::brep::make::MAX_PYRAMID_SIDES;
        if !(3..=max).contains(&sides) {
            self.command_line.push_error(
                crate::tf!(
                    "PYRAMID: sides must be an integer from 3 to {max}.",
                    max = max
                )
                .as_ref(),
            );
            return Task::none();
        }
        let n = sides;
        let Some(solid) = solid_model::pyramid_solid([0.0; 3], radius, height, n) else {
            self.command_line
                .push_error(crate::t!("PYRAMID: radius and height must be positive.").as_ref());
            return Task::none();
        };
        self.push_undo_snapshot(i, "PYRAMID");
        let mut entity = empty_solid3d();
        if let EntityType::Solid3D(inner) = &mut entity {
            inner.wires = solid_model::edge_wires(&solid);
        }
        let history = solid_history::pyramid_op(
            glam::DMat4::IDENTITY.to_cols_array(),
            radius,
            0.0,
            height,
            n,
            true,
        );
        let handle = self.add_solid_model(entity, solid, history);
        self.tabs[i].scene.deselect_all();
        if !handle.is_null() {
            self.tabs[i].scene.select_entity(handle, false);
            self.tabs[i].dirty = true;
            self.refresh_properties();
            self.command_line.push_output(
                crate::tf!(
                    "PYRAMID: created a {n}-sided pyramid (radius {radius}, height {height}).",
                    n = n,
                    radius = radius,
                    height = height
                )
                .as_ref(),
            );
        }
        Task::none()
    }

    /// SPLINEFIT — replace the selected polyline with a cubic spline that passes
    /// through its vertices. Control points come from the Catmull-Rom → cubic
    /// Bézier formula (the curve provably interpolates each vertex), with a
    /// clamped piecewise-Bézier knot vector the spline renderer reads directly.
    pub(super) fn fit_spline(&mut self) -> Task<Message> {
        use codec::entities::Spline;
        use codec::types::Vector3;

        let i = self.active_tab;
        // A locked polyline is passed over, and that is said once.
        let locked_polylines = self.tabs[i]
            .scene
            .selected_entities()
            .iter()
            .filter(|(h, e)| {
                self.tabs[i].scene.is_layer_locked(*h) && matches!(e, EntityType::LwPolyline(_))
            })
            .count();
        self.report_locked_layer_skips(locked_polylines);
        // The vertices, whether the polyline is closed, and whether any segment
        // is an arc (a non-zero bulge), which a spline through the vertices
        // cannot represent.
        let found: Option<(Handle, Vec<[f64; 3]>, bool, bool)> = self.tabs[i]
            .scene
            .selected_entities()
            .iter()
            .filter(|(h, _)| !self.tabs[i].scene.is_layer_locked(*h))
            .find_map(|(h, e)| {
                let EntityType::LwPolyline(_) = e else {
                    return None;
                };
                let curve = crate::entities::curve::entity_curve(e)?;
                let kernel::geom2d::Curve::Polyline(polyline) = &curve.curve else {
                    return None;
                };
                let bulged = polyline.vertices.iter().any(|vertex| vertex.bulge != 0.0);
                Some((
                    *h,
                    polyline
                        .vertices
                        .iter()
                        .map(|vertex| curve.plane.point_at(vertex.position))
                        .collect(),
                    polyline.closed,
                    bulged,
                ))
            });
        let Some((handle, fit, closed, bulged)) = found else {
            self.command_line
                .push_error(crate::t!("SPLINEFIT: select a polyline to fit a spline through.").as_ref());
            return Task::none();
        };
        if fit.len() < 3 {
            self.command_line
                .push_error(crate::t!("SPLINEFIT: need at least 3 points.").as_ref());
            return Task::none();
        }
        if bulged {
            self.command_line.push_error(
                crate::t!("SPLINEFIT: a polyline with arc segments cannot be fitted; no object was changed.")
                    .as_ref(),
            );
            return Task::none();
        }
        let n = fit.len();
        // A closed polyline has one more segment, from its last vertex back to
        // its first, and every neighbour wraps around.
        let m = if closed { n } else { n - 1 }; // Bézier segments
        let p = |k: usize| glam::DVec3::new(fit[k][0], fit[k][1], fit[k][2]);
        let prev_index = |seg: usize| {
            if closed {
                (seg + n - 1) % n
            } else {
                seg.saturating_sub(1)
            }
        };
        let next_index = |seg: usize| {
            if closed {
                (seg + 2) % n
            } else if seg + 2 <= m {
                seg + 2
            } else {
                seg + 1
            }
        };
        // Catmull-Rom → cubic Bézier control points: [P0, b1,b2,P1, b1,b2,P2, …].
        let mut ctrl: Vec<Vector3> = Vec::with_capacity(3 * m + 1);
        ctrl.push(Vector3::new(fit[0][0], fit[0][1], fit[0][2]));
        for seg in 0..m {
            let p0 = p(seg);
            let p1 = p((seg + 1) % n);
            let prev = p(prev_index(seg));
            let next = p(next_index(seg));
            let b1 = p0 + (p1 - prev) / 6.0;
            let b2 = p1 - (next - p0) / 6.0;
            ctrl.push(Vector3::new(b1.x, b1.y, b1.z));
            ctrl.push(Vector3::new(b2.x, b2.y, b2.z));
            ctrl.push(Vector3::new(p1.x, p1.y, p1.z));
        }
        // Clamped piecewise-Bézier knots (degree 3): len == ctrl.len()+degree+1.
        let mut knots: Vec<f64> = vec![0.0; 4];
        for s in 1..m {
            knots.extend_from_slice(&[s as f64, s as f64, s as f64]);
        }
        knots.extend_from_slice(&[m as f64; 4]);
        let mut spl = Spline::new();
        spl.degree = 3;
        spl.flags.closed = closed;
        spl.control_points = ctrl;
        spl.knots = knots;
        spl.fit_points = fit
            .iter()
            .map(|q| Vector3::new(q[0], q[1], q[2]))
            .collect();
        // flags.rational defaults to false (non-rational) — exactly what we want.
        self.push_undo_snapshot(i, "SPLINEFIT");
        self.tabs[i].scene.erase_entities(&[handle]);
        self.tabs[i].scene.add_entity(EntityType::Spline(spl));
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line
            .push_output(crate::tf!("SPLINEFIT: fit a spline through {n} points.", n = n).as_ref());
        Task::none()
    }

    /// FLATSHOT — project the selected solid's edges onto the XY plane (Z=0).
    /// The projection is taken from the body's own edges: lines, circles and
    /// ellipses come out as their exact shadows, and an edge hidden behind a
    /// face seen from above is removed. Only a body with a spline edge falls
    /// back to display-mesh chords, and then the message says so.
    pub(super) fn solid_flatshot(&mut self) -> Task<Message> {
        let i = self.active_tab;
        let handles = self.selected_solid_handles();
        if handles.is_empty() {
            self.command_line
                .push_error(crate::t!("FLATSHOT: select a solid created this session.").as_ref());
            return Task::none();
        }
        // Every solid is projected before anything is added, so a solid that
        // cannot be projected leaves the drawing as it was.
        let mut projected: Vec<EntityType> = Vec::new();
        let mut exact = true;
        for h in &handles {
            let solid = self.tabs[i].scene.solid_models[h].clone();
            if let Some(entities) = solid_model::flat_entities(&solid) {
                projected.extend(entities);
                continue;
            }
            exact = false;
            let Some(lines) = solid_model::flat_chord_lines(&solid) else {
                self.command_line.push_error(
                    crate::t!("FLATSHOT: a solid could not be triangulated, so it cannot be projected.")
                        .as_ref(),
                );
                return Task::none();
            };
            projected.extend(lines);
        }
        self.push_undo_snapshot(i, "FLATSHOT");
        let n = projected.len();
        for entity in projected {
            self.tabs[i].scene.add_entity(entity);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        if exact {
            self.command_line.push_output(
                crate::tf!(
                    "FLATSHOT: created {count} projected edge(s) at Z=0 from the exact edges, with hidden lines removed.",
                    count = n
                )
                .as_ref(),
            );
        } else {
            self.command_line.push_output(
                crate::tf!(
                    "FLATSHOT: created {count} approximate projected edge(s) at Z=0 from the display mesh, with hidden lines removed; a spline edge is not projected exactly yet.",
                    count = n
                )
                .as_ref(),
            );
        }
        Task::none()
    }

    /// CONVTOSURFACE — convert the selected solid(s) into Surface entities. Each
    /// surface keeps the solid's layer, colour and other common properties, and
    /// carries the solid's own B-rep, so later modelling works on it. A solid
    /// with no B-rep, or any selected object that is not a solid, is refused by
    /// name and nothing is converted.
    pub(super) fn solid_convtosurface(&mut self) -> Task<Message> {
        use codec::entities::{Surface, SurfaceKind};
        let i = self.active_tab;
        let selected = self.tabs[i].scene.selected_handles_in_order();
        if let Some(other) = selected.iter().find(|handle| {
            !matches!(
                self.tabs[i].scene.document.get_entity(**handle),
                Some(EntityType::Solid3D(_))
            )
        }) {
            let name = self.tabs[i]
                .scene
                .document
                .get_entity(*other)
                .map(|entity| crate::entities::traits::entity_type_name(entity).to_string())
                .unwrap_or_else(|| "object".to_string());
            self.command_line.push_error(
                crate::tf!(
                    "CONVTOSURFACE: cannot convert a {name}; only solids convert.",
                    name = name
                )
                .as_ref(),
            );
            return Task::none();
        }
        let handles = self.selected_solid_handles();
        if handles.is_empty() {
            self.command_line
                .push_error(crate::t!("CONVTOSURFACE: select a solid created this session.").as_ref());
            return Task::none();
        }
        let mut prepared = Vec::with_capacity(handles.len());
        for handle in &handles {
            let Some(body) = self.tabs[i].scene.solid_models.get(handle).cloned() else {
                self.command_line.push_error(
                    crate::tf!("CONVTOSURFACE: the solid {handle} has no B-rep to convert; nothing was converted.", handle = handle)
                        .as_ref(),
                );
                return Task::none();
            };
            let mut surface = Surface::new(SurfaceKind::Generic);
            surface.common = self.modified_solid_common(i, *handle);
            prepared.push((surface, body));
        }

        self.push_undo_snapshot(i, "CONVTOSURFACE");
        let mut created = Vec::with_capacity(prepared.len());
        for (surface, body) in prepared {
            let handle = self.add_surface_model_preserving_style(
                EntityType::Surface(Box::new(surface)),
                body,
            );
            if handle.is_null() {
                // Earlier surfaces are rolled back with the rest of the step.
                self.tabs[i].scene.rollback_new_entities(&created);
                self.rollback_pending_history(i);
                self.command_line.push_error(
                    crate::t!("CONVTOSURFACE: a surface could not be registered; nothing was converted.")
                        .as_ref(),
                );
                return Task::none();
            }
            created.push(handle);
        }
        if self.delete_objects != 0 {
            self.tabs[i].scene.erase_entities(&handles);
        }
        self.tabs[i].dirty = true;
        self.refresh_properties();
        self.command_line.push_output(
            crate::tf!("CONVTOSURFACE: converted {count} solid(s) to surface(s).", count = created.len())
                .as_ref(),
        );
        Task::none()
    }
}

#[cfg(test)]
mod pyramid_tests {
    use crate::app::OpenCADStudio;

    /// A typed command line, dispatched with no command active.
    fn typed(app: &mut OpenCADStudio, text: &str) {
        let task = app.dispatch_command(text);
        app.drive_headless_task(task).unwrap();
    }

    fn fresh_app() -> OpenCADStudio {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        app
    }

    #[test]
    fn a_typed_pyramid_with_a_side_count_out_of_range_is_refused_not_clamped() {
        for text in [
            "PYRAMID 10 20 100000000",
            "PYRAMID 10 20 2",
            "PYRAMID 10 20 33",
            "PYRAMID 10 20 40",
            "PYRAMID 10 20 1e300",
        ] {
            let mut app = fresh_app();
            typed(&mut app, text);
            let i = app.active_tab;
            // The typed form refuses before any kernel work and prints the usage
            // line (F3D-001), so no solid is made and nothing is clamped.
            assert!(
                app.command_line.history_plain_text().contains("Usage: PYRAMID"),
                "{text}: the usage line is printed"
            );
            assert!(app.tabs[i].scene.solid_models.is_empty(), "{text}");
        }
    }

    #[test]
    fn a_typed_pyramid_with_a_legal_side_count_is_created() {
        for text in ["PYRAMID 10 20 3", "PYRAMID 10 20 6", "PYRAMID 10 20 32"] {
            let mut app = fresh_app();
            typed(&mut app, text);
            let i = app.active_tab;
            assert!(app.command_line.last_error.is_none(), "{text}: {:?}", app.command_line.last_error);
            assert_eq!(app.tabs[i].scene.solid_models.len(), 1, "{text}");
        }
    }
}

#[cfg(test)]
mod subtract_tests {
    use crate::app::OpenCADStudio;
    use codec::entities::{Surface, SurfaceKind};
    use codec::EntityType;
    use kernel::geom2d::{Curve, NurbsCurve};
    use kernel::space::{Parameterization, Plane};

    /// A solid box added to the active drawing with its own history.
    fn add_box(app: &mut OpenCADStudio, origin: [f64; 3], size: [f64; 3]) -> codec::Handle {
        let body = kernel::brep::make::cuboid(origin, size).unwrap();
        let history = crate::scene::model::solid_history::brep_op(&body);
        app.add_solid_model(
            crate::modules::insert::solid3d_cmds::empty_solid3d(),
            body,
            history,
        )
    }

    /// A solid base with one solid cutter and one surface cutter. The surface
    /// has no surface base to cut, so the whole SUBTRACT is refused: the message
    /// says so, and the solids and the surface are left as they were. Before
    /// this, the solid pair was cut and the surface stayed behind unreported.
    #[test]
    fn an_unused_surface_cutter_refuses_the_whole_subtract() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        let base = add_box(&mut app, [0.0; 3], [4.0; 3]);
        let cutter = add_box(&mut app, [2.0; 3], [4.0; 3]);
        let sheet = kernel::brep::extrude_surface(
            Plane::XY,
            &[Curve::Nurbs(
                NurbsCurve::interpolate(
                    &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
                    None,
                    None,
                    Parameterization::Chord,
                )
                .unwrap(),
            )],
            [0.0, 0.0, 2.0],
        )
        .unwrap();
        let surface = app.add_surface_model(
            EntityType::Surface(Box::new(Surface::new(SurfaceKind::Generic))),
            sheet,
        );
        let before = app.tabs[i].scene.document.entities().count();

        let _ = app.solid_subtract(&[base], &[cutter, surface], false);

        assert!(
            app.command_line.last_error.is_some(),
            "no message for the unused surface cutter"
        );
        assert_eq!(app.tabs[i].scene.document.entities().count(), before);
        for handle in [base, cutter, surface] {
            assert!(app.tabs[i].scene.document.get_entity(handle).is_some());
        }
    }
}

#[cfg(test)]
mod union_history_tests {
    use crate::app::test_outcome::{refused, succeeds};
    use crate::app::OpenCADStudio;
    use codec::objects::{SolidHistoryBoolean, SolidHistoryOperation};

    /// A solid box added to the active drawing with its own history.
    fn add_box(app: &mut OpenCADStudio, origin: [f64; 3], size: [f64; 3]) -> codec::Handle {
        let body = kernel::brep::make::cuboid(origin, size).unwrap();
        let history = crate::scene::model::solid_history::brep_op(&body);
        app.add_solid_model(
            crate::modules::insert::solid3d_cmds::empty_solid3d(),
            body,
            history,
        )
    }

    /// UNION of two overlapping boxes, with solid history recorded, leaves one
    /// solid that carries a UNION step over the joined operand histories, and
    /// consumes both operands. The joins run after every result is added; this
    /// is the success path of that ordering.
    #[test]
    fn union_result_carries_the_joined_operand_histories() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.record_solid_history = true;
        let first = add_box(&mut app, [0.0; 3], [4.0; 3]);
        let second = add_box(&mut app, [2.0; 3], [4.0; 3]);
        app.tabs[i].scene.select_entities(&[first, second]);

        succeeds(&mut app, |a| a.run_command_line("UNION"));

        let log = app.command_line.history_plain_text();
        let results = app.tabs[i].scene.selected_handles_in_order();
        assert_eq!(results.len(), 1, "{log}");
        let result = results[0];
        assert!(app.tabs[i].scene.document.get_entity(first).is_none(), "{log}");
        assert!(app.tabs[i].scene.document.get_entity(second).is_none(), "{log}");
        let operations = app.tabs[i]
            .scene
            .document
            .solid_history_operations(result)
            .expect("the union result has a history");
        assert!(
            operations.iter().any(|operation| matches!(
                operation,
                SolidHistoryOperation::Boolean(step) if step.operation == SolidHistoryBoolean::UNION
            )),
            "no UNION step among {} operations",
            operations.len()
        );
    }

    /// H1-005: a UNION whose second group cannot be displayed changes nothing.
    /// The first group's result is rolled back with it, so every handle, the
    /// selection, the undo stack, the revision, the dirty flag and the operands'
    /// histories are as they were, and the command says so. The seam makes the
    /// second solid display incomplete through the real registration path.
    #[test]
    fn union_with_a_null_second_group_changes_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let i = app.active_tab;
        app.tabs[i].scene.document.header.record_solid_history = true;
        // Solids are one group and Regions another: the solid union is the
        // first group and the Region union the second.
        let first_a = add_box(&mut app, [0.0; 3], [4.0; 3]);
        let first_b = add_box(&mut app, [2.0; 3], [4.0; 3]);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 0,0 3"}"#);
        app.automation_op(r#"{"op":"run","cmd":"CIRCLE 2,0 3"}"#);
        let circles: Vec<_> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|entity| matches!(entity, codec::EntityType::Circle(_)))
            .map(|entity| entity.common().handle)
            .collect();
        app.tabs[i].scene.select_entities(&circles);
        succeeds(&mut app, |a| a.dispatch_command("REGION"));
        let mut regions: Vec<_> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|entity| matches!(entity, codec::EntityType::Region(_)))
            .map(|entity| entity.common().handle)
            .collect();
        regions.sort_by_key(|handle| handle.value());
        assert_eq!(regions.len(), 2, "two Regions for the second group");
        let selected = [first_a, first_b, regions[0], regions[1]];
        app.tabs[i].scene.select_entities(&selected);
        // The update loop closes the REGION step before the next command; the
        // test drives commands directly, so it closes that step here.
        app.finish_pending_history(i);

        let handles = |app: &OpenCADStudio| {
            let mut ids: Vec<_> = app.tabs[i]
                .scene
                .document
                .entities()
                .map(|entity| entity.common().handle.value())
                .collect();
            ids.sort_unstable();
            ids
        };
        let meshes = |app: &OpenCADStudio| {
            let mut ids: Vec<_> = app.tabs[i].scene.meshes.keys().map(|h| h.value()).collect();
            ids.sort_unstable();
            ids
        };
        let operands = [first_a, first_b];
        let operation_counts = |app: &OpenCADStudio| {
            operands.map(|h| app.tabs[i].scene.document.solid_history_operations(h).map(|ops| ops.len()))
        };
        let handles_before = handles(&app);
        let meshes_before = meshes(&app);
        let entities_before = app.tabs[i].scene.document.entities().count();
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].edit_revision;
        let dirty_before = app.tabs[i].dirty;
        let selected_before = app.tabs[i].scene.selected_handles_in_order();
        let counts_before = operation_counts(&app);

        // The first group's result displays; the second group's does not.
        let guard = crate::scene::IncompleteSolidDisplayGuard::after(1);
        refused(&mut app, "The result could not be displayed completely; nothing was added.", |a| a.run_command_line("UNION"));
        drop(guard);

        let log = app.command_line.history_plain_text();
        assert!(log.contains("nothing was added"), "{log}");
        assert_eq!(handles(&app), handles_before, "{log}");
        assert_eq!(meshes(&app), meshes_before, "every operand is still displayed: {log}");
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities_before, "{log}");
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "{log}");
        assert_eq!(app.tabs[i].edit_revision, revision_before, "{log}");
        assert_eq!(app.tabs[i].dirty, dirty_before, "{log}");
        assert_eq!(app.tabs[i].scene.selected_handles_in_order(), selected_before, "{log}");
        for handle in selected {
            assert!(app.tabs[i].scene.document.get_entity(handle).is_some(), "{handle:?} is kept");
        }
        assert_eq!(operation_counts(&app), counts_before, "the operands keep their histories");
    }
}

#[cfg(test)]
mod solid_modify_tests {
    use crate::app::test_outcome::succeeds;
    use crate::app::OpenCADStudio;
    use codec::entities::Solid3D;
    use codec::types::Color;
    use codec::EntityType;

    /// A box on layer LAY1 in colour 1, added and selected as the only solid.
    fn selected_box(app: &mut OpenCADStudio) -> codec::Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .add_or_replace(codec::tables::Layer::new("LAY1"));
        let body = kernel::brep::make::cuboid([0.0; 3], [4.0; 3]).unwrap();
        let mut solid = Solid3D::new();
        solid.common.layer = "LAY1".to_string();
        solid.common.color = Color::Index(1);
        let history = crate::scene::model::solid_history::brep_op(&body);
        let handle =
            app.add_solid_model_preserving_style(EntityType::Solid3D(solid), body, history);
        app.tabs[i].scene.select_entity(handle, false);
        handle
    }

    /// The one solid the drawing now has selected, read back with its layer and
    /// colour.
    fn only_selected_solid(app: &OpenCADStudio) -> (String, bool) {
        let i = app.active_tab;
        let selected = app.tabs[i].scene.selected_handles_in_order();
        assert_eq!(selected.len(), 1, "one new solid is selected");
        let common = app.tabs[i]
            .scene
            .document
            .get_entity(selected[0])
            .expect("the new solid")
            .common();
        (common.layer.clone(), matches!(common.color, Color::Index(1)))
    }

    /// 3DROTATE replaces its solid, and the rotated solid keeps the layer and
    /// colour of the one it came from.
    #[test]
    fn a_rotated_solid_keeps_its_layer_and_colour() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box(&mut app);
        let _ = app.solid_rotate3d(0, 90.0);
        let (layer, colour_one) = only_selected_solid(&app);
        assert_eq!(layer, "LAY1");
        assert!(colour_one, "colour 1 was not kept");
        let i = app.active_tab;
        assert!(app.tabs[i].scene.document.get_entity(source).is_none());
    }

    /// A typed 3DROTATE whose first token is no axis is refused with the usage
    /// line, and the solid is left where it was. Before this, `3DROTATE 45`
    /// turned the solid about Z without the user choosing an axis.
    #[test]
    fn a_typed_rotate_with_an_unknown_axis_token_is_refused() {
        for text in ["3DROTATE 45", "3DROTATE Q 45", "3DROTATE ZZ 90"] {
            let mut app = OpenCADStudio::new_for_test();
            assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
            let source = selected_box(&mut app);
            let i = app.active_tab;
            let task = app.dispatch_command(text);
            app.drive_headless_task(task).unwrap();
            assert!(
                app.command_line
                    .history
                    .iter()
                    .any(|entry| entry.text.contains("Usage: 3DROTATE")),
                "{text}: no usage line"
            );
            assert!(app.tabs[i].scene.document.get_entity(source).is_some(), "{text}");
            assert_eq!(app.tabs[i].scene.solid_models.len(), 1, "{text}");
        }
    }

    /// The selected box with one coedge taken out of a loop. Its ACIS round trip
    /// is refused, so any replacement made from it cannot be registered.
    fn selected_box_with_an_open_loop(app: &mut OpenCADStudio) -> codec::Handle {
        let handle = selected_box(app);
        let i = app.active_tab;
        let body = app
            .tabs[i]
            .scene
            .solid_models
            .get_mut(&handle)
            .expect("the box body");
        let face = body.face_keys().next().expect("a face");
        let ring = body.faces.get(face).expect("the face").loops[0];
        body.loops.get_mut(ring).expect("the loop").coedges.pop();
        handle
    }

    /// A rotate whose replacement cannot be registered is refused: the original
    /// solid, the drawing and the undo history stay as they were.
    #[test]
    fn a_rotate_whose_replacement_cannot_be_registered_keeps_the_solid() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box_with_an_open_loop(&mut app);
        let i = app.active_tab;
        let entities_before = app.tabs[i].scene.document.entities().count();
        let undo_before = app.tabs[i].history.undo_stack.len();

        let _ = app.solid_rotate3d(0, 90.0);

        assert!(app.tabs[i].scene.document.get_entity(source).is_some(), "the source was erased");
        assert!(app.tabs[i].scene.solid_models.contains_key(&source));
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities_before);
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "an undo step was kept");
        assert_eq!(
            app.command_line.last_error.as_deref(),
            Some("3DROTATE: the rotated solid could not be registered; the original is unchanged.")
        );
    }

    /// An align whose replacement cannot be registered is refused the same way.
    #[test]
    fn an_align_whose_replacement_cannot_be_registered_keeps_the_solid() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box_with_an_open_loop(&mut app);
        let i = app.active_tab;
        let entities_before = app.tabs[i].scene.document.entities().count();
        let src = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]];
        let dst = [[5.0, 5.0, 0.0], [6.0, 5.0, 0.0], [5.0, 6.0, 0.0]];

        let _ = app.solid_align3d(src, dst);

        assert!(app.tabs[i].scene.document.get_entity(source).is_some(), "the source was erased");
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities_before);
        assert_eq!(
            app.command_line.last_error.as_deref(),
            Some("3DALIGN: the aligned solid could not be registered; the original is unchanged.")
        );
    }

    /// The happy path keeps the volume of the solid it turns: a 4 mm cube
    /// turned about X is still 64 cubic millimetres.
    #[test]
    fn a_rotated_solid_keeps_its_volume() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let _ = selected_box(&mut app);
        let _ = app.solid_rotate3d(0, 90.0);
        let i = app.active_tab;
        let (handle, body) = app.tabs[i]
            .scene
            .solid_models
            .iter()
            .next()
            .expect("the rotated solid");
        assert_eq!(app.tabs[i].scene.solid_models.len(), 1);
        assert!(app.tabs[i].scene.document.get_entity(*handle).is_some());
        let volume = crate::scene::model::solid_model::volume(body);
        assert!((volume - 64.0).abs() < 1e-6, "volume {volume}");
    }

    /// The typed Z axis still rotates about Z.
    #[test]
    fn a_typed_rotate_about_z_is_accepted() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box(&mut app);
        let i = app.active_tab;
        let task = app.dispatch_command("3DROTATE Z 90");
        app.drive_headless_task(task).unwrap();
        assert!(app.command_line.last_error.is_none(), "{:?}", app.command_line.last_error);
        assert!(app.tabs[i].scene.document.get_entity(source).is_none());
    }

    /// CONVTOSURFACE makes a surface that keeps the solid's layer and colour and
    /// carries the solid's B-rep, so later modelling works on it.
    #[test]
    fn a_converted_surface_keeps_the_solid_layer_colour_and_brep() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box(&mut app);
        let i = app.active_tab;
        let _ = app.solid_convtosurface();
        assert!(app.command_line.last_error.is_none(), "{:?}", app.command_line.last_error);
        assert!(app.tabs[i].scene.document.get_entity(source).is_none(), "the solid was kept");
        let surfaces: Vec<_> = app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|entity| matches!(entity, EntityType::Surface(_)))
            .cloned()
            .collect();
        let [surface] = surfaces.as_slice() else {
            panic!("one surface expected, found {}", surfaces.len());
        };
        let common = surface.common();
        assert_eq!(common.layer, "LAY1");
        assert!(matches!(common.color, Color::Index(1)), "colour not kept");
        let handle = common.handle;
        let body = app.tabs[i]
            .scene
            .solid_models
            .get(&handle)
            .expect("the surface has a B-rep");
        let volume = crate::scene::model::solid_model::volume(body);
        assert!((volume - 64.0).abs() < 1e-6, "volume {volume}");
    }

    /// A selection that holds a non-solid is refused by name, and nothing is
    /// converted.
    #[test]
    fn convtosurface_refuses_a_non_solid_by_name() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box(&mut app);
        let i = app.active_tab;
        let line = app.tabs[i].scene.add_entity(EntityType::Line(codec::entities::Line::from_points(
            codec::types::Vector3::new(0.0, 0.0, 0.0),
            codec::types::Vector3::new(1.0, 0.0, 0.0),
        )));
        app.tabs[i].scene.select_entity(line, false);
        let entities_before = app.tabs[i].scene.document.entities().count();

        let _ = app.solid_convtosurface();

        let error = app.command_line.last_error.clone().unwrap_or_default();
        assert!(error.contains("cannot convert"), "{error}");
        assert!(app.tabs[i].scene.document.get_entity(source).is_some());
        assert_eq!(app.tabs[i].scene.document.entities().count(), entities_before);
    }

    /// A 4 mm solid box at `origin` on layer LAY1 in colour 1. It is not selected.
    fn solid_box_at(app: &mut OpenCADStudio, origin: f64) -> codec::Handle {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .layers
            .add_or_replace(codec::tables::Layer::new("LAY1"));
        let body = kernel::brep::make::cuboid([origin; 3], [4.0; 3]).unwrap();
        let mut solid = Solid3D::new();
        solid.common.layer = "LAY1".to_string();
        solid.common.color = Color::Index(1);
        let history = crate::scene::model::solid_history::brep_op(&body);
        app.add_solid_model_preserving_style(EntityType::Solid3D(solid), body, history)
    }

    /// Picks a set of solids as a selection and hands it to the active command,
    /// the way a completed window or click selection does. Enter follows separately.
    fn pick_set(app: &mut OpenCADStudio, set: &[codec::Handle]) {
        let i = app.active_tab;
        app.tabs[i].scene.deselect_all();
        app.tabs[i].scene.select_entities(set);
        succeeds(app, |a| a.feed_command(crate::command::StepInput::SelectionComplete(set.to_vec())));
    }

    /// Runs INTERFERE from the command line: the first set is picked and confirmed
    /// with Enter, then the second set is picked and confirmed. An absent second
    /// set is confirmed with Enter alone.
    fn run_interfere(
        app: &mut OpenCADStudio,
        first: &[codec::Handle],
        second: Option<&[codec::Handle]>,
    ) {
        succeeds(app, |a| a.run_command_line("INTERFERE"));
        pick_set(app, first);
        let _ = app.update(crate::app::Message::CommandSubmit);
        if let Some(second) = second {
            pick_set(app, second);
        }
        let _ = app.update(crate::app::Message::CommandSubmit);
        // The update loop closes the pending undo entry; the test drives commands
        // directly, so it closes that entry here.
        let i = app.active_tab;
        app.finish_pending_history(i);
    }

    /// The solids added since `before` was taken, with their volumes.
    fn solids_added_since(
        app: &OpenCADStudio,
        before: &std::collections::HashSet<codec::Handle>,
    ) -> Vec<(codec::Handle, f64)> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .solid_models
            .iter()
            .filter(|(handle, _)| !before.contains(handle))
            .map(|(handle, body)| (*handle, crate::scene::model::solid_model::volume(body)))
            .collect()
    }

    /// INTERFERE adds the overlap of two solids picked as a first and a second
    /// set. Two 4 mm cubes offset by 2 mm overlap in a 2 mm cube, 8 cubic
    /// millimetres. The prompts are the ones the command asks.
    #[test]
    fn interfere_adds_the_overlap_of_two_solids() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let first = solid_box_at(&mut app, 0.0);
        let second = solid_box_at(&mut app, 2.0);
        let i = app.active_tab;
        let before: std::collections::HashSet<_> =
            app.tabs[i].scene.solid_models.keys().copied().collect();

        run_interfere(&mut app, &[first], Some(&[second]));

        let log = app.command_line.history_plain_text();
        assert!(
            app.command_line.last_error.is_none(),
            "{:?}",
            app.command_line.last_error
        );
        assert!(
            log.contains("Select first set of objects or [Nested selection/Settings]:"),
            "{log}"
        );
        assert!(
            log.contains(
                "Select second set of objects or [Nested selection/checK current] <checK>:"
            ),
            "{log}"
        );
        let added = solids_added_since(&app, &before);
        let [(_, volume)] = added.as_slice() else {
            panic!("one overlap solid expected, found {}: {log}", added.len());
        };
        assert!((volume - 8.0).abs() < 1e-6, "overlap volume {volume}");
        assert!(app.tabs[i].dirty, "the drawing is not marked changed");
    }

    /// INTERFERE is one undo step: undo takes the overlap away and both solids
    /// stay where they were.
    #[test]
    fn interfere_is_one_undo_step() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let first = solid_box_at(&mut app, 0.0);
        let second = solid_box_at(&mut app, 2.0);
        let i = app.active_tab;
        app.finish_pending_history(i);
        let entities_before = app.tabs[i].scene.document.entities().count();
        let undo_before = app.tabs[i].history.undo_stack.len();

        run_interfere(&mut app, &[first], Some(&[second]));

        assert_eq!(
            app.tabs[i].history.undo_stack.len(),
            undo_before + 1,
            "one undo step"
        );
        assert_eq!(
            app.tabs[i].scene.document.entities().count(),
            entities_before + 1
        );
        let _ = app.update(crate::app::Message::Undo);
        assert_eq!(
            app.tabs[i].scene.document.entities().count(),
            entities_before,
            "undo removes the overlap"
        );
        assert!(
            app.tabs[i].scene.document.get_entity(first).is_some(),
            "first solid kept"
        );
        assert!(
            app.tabs[i].scene.document.get_entity(second).is_some(),
            "second solid kept"
        );
    }

    /// With no second set, Enter checks the first set against itself. That `<checK>`
    /// default is taken from the AutoCAD documentation, not from a measured
    /// session, so this test follows the documentation.
    #[test]
    fn interfere_with_no_second_set_checks_the_first_set_against_itself() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let first = solid_box_at(&mut app, 0.0);
        let second = solid_box_at(&mut app, 2.0);
        let i = app.active_tab;
        let before: std::collections::HashSet<_> =
            app.tabs[i].scene.solid_models.keys().copied().collect();

        run_interfere(&mut app, &[first, second], None);

        let log = app.command_line.history_plain_text();
        assert!(
            app.command_line.last_error.is_none(),
            "{:?}",
            app.command_line.last_error
        );
        let added = solids_added_since(&app, &before);
        let [(_, volume)] = added.as_slice() else {
            panic!("one overlap solid expected, found {}: {log}", added.len());
        };
        assert!((volume - 8.0).abs() < 1e-6, "overlap volume {volume}");
    }

    /// The first prompt's Settings and Nested selection are not built yet: each is
    /// refused by name and the prompt asks again. At the second prompt checK is the
    /// default, so typing it checks the first set against itself as Enter does.
    #[test]
    fn interfere_refuses_settings_and_nested_selection_by_name_and_takes_check() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let first = solid_box_at(&mut app, 0.0);
        let second = solid_box_at(&mut app, 2.0);
        let i = app.active_tab;
        let before: std::collections::HashSet<_> =
            app.tabs[i].scene.solid_models.keys().copied().collect();

        succeeds(&mut app, |a| a.run_command_line("INTERFERE"));
        let _ = app.feed_active_cmd("Settings");
        assert_eq!(
            app.command_line.last_error.as_deref(),
            Some("INTERFERE: SETTINGS is not available yet.")
        );
        let _ = app.feed_active_cmd("Nested selection");
        assert_eq!(
            app.command_line.last_error.as_deref(),
            Some("INTERFERE: NESTED SELECTION is not available yet.")
        );

        pick_set(&mut app, &[first, second]);
        let _ = app.update(crate::app::Message::CommandSubmit);
        let _ = app.feed_active_cmd("checK");
        let i = app.active_tab;
        app.finish_pending_history(i);

        let added = solids_added_since(&app, &before);
        assert_eq!(added.len(), 1, "checK checks the first set against itself");
    }

    /// An overlap that cannot be registered refuses the whole command: nothing is
    /// added or kept, the drawing is not marked changed, and undo and the
    /// revision keep their values.
    #[test]
    fn a_refused_interference_solid_changes_nothing() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let first = solid_box_at(&mut app, 0.0);
        let second = solid_box_at(&mut app, 2.0);
        let i = app.active_tab;
        app.finish_pending_history(i);
        let handles = |app: &OpenCADStudio| {
            let mut ids: Vec<_> = app.tabs[i]
                .scene
                .document
                .entities()
                .map(|entity| entity.common().handle.value())
                .collect();
            ids.sort_unstable();
            ids
        };
        let meshes = |app: &OpenCADStudio| {
            let mut ids: Vec<_> = app.tabs[i].scene.meshes.keys().map(|h| h.value()).collect();
            ids.sort_unstable();
            ids
        };
        let handles_before = handles(&app);
        let meshes_before = meshes(&app);
        let undo_before = app.tabs[i].history.undo_stack.len();
        let revision_before = app.tabs[i].edit_revision;
        let dirty_before = app.tabs[i].dirty;

        let guard = crate::scene::IncompleteSolidDisplayGuard::after(0);
        run_interfere(&mut app, &[first], Some(&[second]));
        drop(guard);

        let log = app.command_line.history_plain_text();
        assert!(log.contains("nothing was added"), "{log}");
        assert_eq!(handles(&app), handles_before, "{log}");
        assert_eq!(
            meshes(&app),
            meshes_before,
            "both operands are still displayed: {log}"
        );
        assert_eq!(app.tabs[i].history.undo_stack.len(), undo_before, "{log}");
        assert_eq!(app.tabs[i].edit_revision, revision_before, "{log}");
        assert_eq!(app.tabs[i].dirty, dirty_before, "{log}");
    }

    /// 3DMIRROR adds a copy that keeps the layer and colour of the original.
    #[test]
    fn a_mirrored_solid_keeps_its_layer_and_colour() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let source = selected_box(&mut app);
        let _ = app.solid_mirror3d(0);
        let (layer, colour_one) = only_selected_solid(&app);
        assert_eq!(layer, "LAY1");
        assert!(colour_one, "colour 1 was not kept");
        let i = app.active_tab;
        assert!(app.tabs[i].scene.document.get_entity(source).is_some());
    }
}

#[cfg(test)]
mod spline_fit_tests {
    use crate::app::OpenCADStudio;
    use codec::entities::{LwPolyline, LwVertex};
    use codec::types::Vector2;
    use codec::EntityType;

    /// A polyline through `corners`, its first vertex bulged by `bulge`.
    fn polyline(corners: &[[f64; 2]], closed: bool, bulge: f64) -> LwPolyline {
        let mut polyline = LwPolyline::new();
        for (index, corner) in corners.iter().enumerate() {
            let mut vertex = LwVertex::new(Vector2::new(corner[0], corner[1]));
            if index == 0 {
                vertex.bulge = bulge;
            }
            polyline.add_vertex(vertex);
        }
        polyline.is_closed = closed;
        polyline
    }

    /// Adds the polyline, selects it, and runs SPLINEFIT on it.
    fn fit(app: &mut OpenCADStudio, source: LwPolyline) {
        let i = app.active_tab;
        let handle = app.tabs[i].scene.add_entity(EntityType::LwPolyline(source));
        app.tabs[i].scene.select_entity(handle, false);
        let _ = app.fit_spline();
    }

    /// The closed flag and the fit points of the spline SPLINEFIT made, if any.
    fn spline(app: &OpenCADStudio) -> Option<(bool, Vec<(f64, f64)>)> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .entities()
            .find_map(|entity| match entity {
                EntityType::Spline(spl) => Some((
                    spl.flags.closed,
                    spl.fit_points.iter().map(|p| (p.x, p.y)).collect(),
                )),
                _ => None,
            })
    }

    /// A closed square fits a closed spline through all four of its corners,
    /// including the side that joins the last corner back to the first.
    #[test]
    fn a_closed_polyline_fits_a_closed_spline_through_every_vertex() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        let corners = [[0.0, 0.0], [10.0, 0.0], [10.0, 10.0], [0.0, 10.0]];
        fit(&mut app, polyline(&corners, true, 0.0));
        let (closed, points) = spline(&app).expect("a spline");
        assert!(closed, "the spline is not closed");
        assert_eq!(points.len(), 4);
        for corner in corners {
            assert!(points.contains(&(corner[0], corner[1])), "{corner:?} is missing");
        }
    }

    /// An open polyline still fits an open spline ending at its last vertex.
    #[test]
    fn an_open_polyline_still_fits_an_open_spline() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        fit(&mut app, polyline(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], false, 0.0));
        let (closed, points) = spline(&app).expect("a spline");
        assert!(!closed);
        assert_eq!(points.len(), 3);
    }

    /// A polyline with an arc segment cannot be fitted through its vertices, so
    /// it is refused with a message and nothing is made.
    #[test]
    fn a_polyline_with_an_arc_segment_is_refused() {
        let mut app = OpenCADStudio::new_for_test();
        assert_eq!(app.automation_op(r#"{"op":"new"}"#)["ok"], true);
        fit(&mut app, polyline(&[[0.0, 0.0], [10.0, 0.0], [10.0, 10.0]], false, 0.5));
        assert!(spline(&app).is_none(), "a spline was made from an arc polyline");
        assert!(app.command_line.last_error.is_some());
    }
}

#[cfg(test)]
mod section_tests {
    use crate::app::OpenCADStudio;
    use codec::entities::Solid3D;
    use codec::types::{Matrix3, Vector3};
    use codec::EntityType;
    use std::collections::HashSet;
    use std::f64::consts::{FRAC_PI_2, FRAC_PI_4, TAU};

    /// Adds `body` as a solid in a fresh drawing and selects it.
    fn select_solid(app: &mut OpenCADStudio, body: kernel::brep::Body) {
        let i = app.active_tab;
        let history = crate::scene::model::solid_history::brep_op(&body);
        let handle = app.add_solid_model_preserving_style(
            EntityType::Solid3D(Solid3D::new()),
            body,
            history,
        );
        app.tabs[i].scene.select_entity(handle, false);
    }

    fn drawing_handles(app: &OpenCADStudio) -> HashSet<codec::Handle> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .entities()
            .map(|entity| entity.common().handle)
            .collect()
    }

    /// The entities that SECTION added: those not in the drawing before it ran.
    fn added_entities(app: &OpenCADStudio, before: &HashSet<codec::Handle>) -> Vec<EntityType> {
        let i = app.active_tab;
        app.tabs[i]
            .scene
            .document
            .entities()
            .filter(|entity| !before.contains(&entity.common().handle))
            .cloned()
            .collect()
    }

    /// The world point at `angle` on a planar entity's circle. Its centre and
    /// axes are in the entity's own frame, which `arbitrary_axis` gives for its
    /// normal.
    fn point_on(normal: Vector3, centre: Vector3, radius: f64, angle: f64) -> [f64; 3] {
        let frame = Matrix3::arbitrary_axis(normal);
        let world = |v: Vector3| {
            let w = frame.transform_point(v);
            [w.x, w.y, w.z]
        };
        let c = world(centre);
        let ox = world(Vector3::new(1.0, 0.0, 0.0));
        let oy = world(Vector3::new(0.0, 1.0, 0.0));
        std::array::from_fn(|k| c[k] + radius * (angle.cos() * ox[k] + angle.sin() * oy[k]))
    }

    /// Points on every drawn entity: eight on each circle, and the two ends and
    /// the middle of each arc.
    fn sample_points(entities: &[EntityType]) -> Vec<[f64; 3]> {
        let mut points = Vec::new();
        for entity in entities {
            match entity {
                EntityType::Circle(circle) => {
                    for k in 0..8 {
                        let angle = TAU * k as f64 / 8.0;
                        points.push(point_on(circle.normal, circle.center, circle.radius, angle));
                    }
                }
                EntityType::Arc(arc) => {
                    for t in [0.0, 0.5, 1.0] {
                        let angle = arc.start_angle + (arc.end_angle - arc.start_angle) * t;
                        points.push(point_on(arc.normal, arc.center, arc.radius, angle));
                    }
                }
                _ => panic!("SECTION drew an entity that is neither a circle nor an arc"),
            }
        }
        points
    }

    /// A cylinder of radius 500 cut at z = 50 is drawn as its exact circle: every
    /// point on the drawn curve is 500 from the axis and at z = 50, to 1e-6.
    #[test]
    fn a_cylinder_sectioned_across_its_axis_is_drawn_as_its_exact_circle() {
        let mut app = OpenCADStudio::new_for_test();
        select_solid(
            &mut app,
            kernel::brep::make::cylinder([0.0; 3], 500.0, 100.0).unwrap(),
        );
        let before = drawing_handles(&app);
        let _ = app.solid_section(2, 50.0);
        let added = added_entities(&app, &before);
        assert!(!added.is_empty(), "no section was drawn");
        for point in sample_points(&added) {
            let radial = point[0].hypot(point[1]);
            assert!((radial - 500.0).abs() < 1e-6, "{point:?}");
            assert!((point[2] - 50.0).abs() < 1e-6, "{point:?}");
        }
    }

    /// A sphere of radius 10 cut at x = 3 has a circle of radius sqrt(91) on the
    /// plane x = 3. Its normal is along X, so the entity uses a frame that is not
    /// the Z frame, and every point drawn must still lie on that circle.
    #[test]
    fn a_sphere_sectioned_along_x_is_drawn_on_its_own_frame() {
        let mut app = OpenCADStudio::new_for_test();
        select_solid(
            &mut app,
            kernel::brep::make::sphere([0.0; 3], 10.0).unwrap(),
        );
        let before = drawing_handles(&app);
        let _ = app.solid_section(0, 3.0);
        let added = added_entities(&app, &before);
        assert!(!added.is_empty(), "no section was drawn");
        for point in sample_points(&added) {
            assert!((point[0] - 3.0).abs() < 1e-6, "{point:?}");
            assert!(
                (point[1].hypot(point[2]) - 91f64.sqrt()).abs() < 1e-6,
                "{point:?}"
            );
        }
    }

    /// FLATSHOT of `body` in a fresh drawing: what it drew.
    fn flattened(body: kernel::brep::Body) -> Vec<EntityType> {
        let mut app = OpenCADStudio::new_for_test();
        select_solid(&mut app, body);
        let before = drawing_handles(&app);
        let _ = app.solid_flatshot();
        added_entities(&app, &before)
    }

    /// The 5 x 10 cylinder turned about the Y axis by `angle`.
    fn cylinder_turned_about_y(angle: f64) -> kernel::brep::Body {
        let body = kernel::brep::make::cylinder([0.0; 3], 5.0, 10.0).unwrap();
        crate::scene::model::solid_model::by_matrix(
            &body,
            glam::DMat4::from_rotation_y(angle).to_cols_array(),
        )
        .unwrap()
    }

    fn length_of(start: Vector3, end: Vector3) -> f64 {
        let (dx, dy, dz) = (end.x - start.x, end.y - start.y, end.z - start.z);
        (dx * dx + dy * dy + dz * dz).sqrt()
    }

    /// A cylinder of radius 5 flattened upright: its two end circles are drawn
    /// as circles at z = 0 of radius 5, with no chord pieces.
    #[test]
    fn a_cylinder_flattened_is_its_exact_circle_with_no_chords() {
        let drawn = flattened(kernel::brep::make::cylinder([0.0; 3], 5.0, 10.0).unwrap());
        assert!(!drawn.is_empty(), "nothing was drawn");
        assert!(
            drawn
                .iter()
                .all(|entity| matches!(entity, EntityType::Circle(_) | EntityType::Arc(_))),
            "a chord or a line was drawn for a circle"
        );
        for point in sample_points(&drawn) {
            assert!((point[0].hypot(point[1]) - 5.0).abs() < 1e-9, "{point:?}");
            assert!(point[2].abs() < 1e-9, "{point:?}");
        }
    }

    /// Hidden lines are removed: the 5 x 10 cylinder seen from above draws its
    /// top circle once, as one circle of radius 5 at z = 0. The bottom circle
    /// lies under the top cap and is not drawn, and the seam is vertical and
    /// shadows to a point.
    #[test]
    fn a_cylinder_flattened_draws_only_its_visible_top_circle() {
        let drawn = flattened(kernel::brep::make::cylinder([0.0; 3], 5.0, 10.0).unwrap());
        assert_eq!(drawn.len(), 1, "{drawn:?}");
        let EntityType::Circle(circle) = &drawn[0] else {
            panic!("expected one circle, got {:?}", drawn[0]);
        };
        assert!((circle.radius - 5.0).abs() < 1e-9, "{}", circle.radius);
        assert!(circle.center.z.abs() < 1e-9, "{:?}", circle.center);
    }

    /// The same cylinder tipped 45 degrees: the end circles shadow as ellipses
    /// with semi-axes 5 and 5 cos 45, to 1e-6, and the seam, a tilted line,
    /// shadows as a line of at most 10 sin 45. Parts of either are hidden
    /// under the cylinder's own faces, so the ellipses may be drawn as arcs and
    /// the seam as a piece, but never beyond their exact shadows.
    #[test]
    fn a_cylinder_tipped_forty_five_degrees_flattens_to_its_exact_ellipse() {
        let drawn = flattened(cylinder_turned_about_y(FRAC_PI_4));
        let mut ellipses = 0;
        for entity in &drawn {
            match entity {
                EntityType::Ellipse(ellipse) => {
                    ellipses += 1;
                    assert!(ellipse.center.z.abs() < 1e-9, "{:?}", ellipse.center);
                    assert!(
                        ellipse.major_axis.z.abs() < 1e-9,
                        "{:?}",
                        ellipse.major_axis
                    );
                    let m = ellipse.major_axis;
                    let major = (m.x * m.x + m.y * m.y + m.z * m.z).sqrt();
                    let minor = major * ellipse.minor_axis_ratio;
                    let (long, short) = (major.max(minor), major.min(minor));
                    assert!((long - 5.0).abs() < 1e-6, "{long}");
                    assert!((short - 5.0 * FRAC_PI_4.cos()).abs() < 1e-6, "{short}");
                }
                EntityType::Line(line) => {
                    assert!(length_of(line.start, line.end) <= 10.0 * FRAC_PI_4.sin() + 1e-6);
                }
                _ => panic!("FLATSHOT drew an entity that is neither an ellipse nor a line"),
            }
        }
        assert!(ellipses >= 1, "no end circle was drawn");
    }

    /// A box flattened from above draws its top square once. Its bottom square
    /// lies under the top and is hidden, and its vertical edges shadow to
    /// points: four lines of length 10 and no more.
    #[test]
    fn a_box_flattened_draws_its_visible_top_square_only() {
        let drawn = flattened(kernel::brep::make::cuboid([0.0; 3], [10.0; 3]).unwrap());
        assert_eq!(drawn.len(), 4, "{drawn:?}");
        for entity in &drawn {
            let EntityType::Line(line) = entity else {
                panic!("FLATSHOT drew a curve for a box");
            };
            assert!(line.start.z.abs() < 1e-9 && line.end.z.abs() < 1e-9);
            assert!((length_of(line.start, line.end) - 10.0).abs() < 1e-6);
        }
    }

    /// The cylinder lying on its side: its end circles stand on edge on the
    /// outline of its top. Only the upper half of each end circle is seen and
    /// the lower half is hidden under the top, so each end shadows as one
    /// segment of length 10 at x = 0 or x = 10, twenty in all. A line along the
    /// axis, the seam, is drawn only where it is on top.
    #[test]
    fn a_cylinder_lying_on_its_side_flattens_to_its_visible_rims() {
        let drawn = flattened(cylinder_turned_about_y(FRAC_PI_2));
        assert!(!drawn.is_empty(), "nothing was drawn");
        let mut rim = 0.0;
        for entity in &drawn {
            let EntityType::Line(line) = entity else {
                panic!("FLATSHOT drew a curve for an edge that stands on edge");
            };
            assert!(line.start.z.abs() < 1e-9 && line.end.z.abs() < 1e-9);
            let len = length_of(line.start, line.end);
            if (line.start.x - line.end.x).abs() < 1e-9 {
                rim += len;
            } else {
                assert!(len <= 10.0 + 1e-6, "{len}");
            }
        }
        assert!((rim - 20.0).abs() < 1e-2, "rim shadows total {rim}");
    }
}
