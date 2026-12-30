use super::*;

impl OpenCADStudio {
    pub(super) fn handle_edit_dimension_break(
        &mut self,
        dimensions: Vec<Handle>,
        operation: crate::command::DimensionBreakOperation,
    ) {
        let i = self.active_tab;
        self.push_undo_snapshot(i, "DIMBREAK");
        let result = apply_dimbreak(&mut self.tabs[i].scene, &dimensions, operation);
        if result.changed.is_empty() {
            self.command_line.push_info(&result.message);
        } else {
            for handle in &result.changed {
                self.tabs[i].scene.invalidate_dim_block_recorded(*handle);
            }
            let changes = result
                .changed
                .iter()
                .copied()
                .map(|handle| (handle, crate::scene::ChangeKind::Modified))
                .collect::<Vec<_>>();
            self.tabs[i].scene.bump_entities(&changes);
            self.tabs[i].dirty = true;
            self.command_line.push_output(&result.message);
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
    }

    pub(super) fn handle_edit_dimension_jog(&mut self, dimension: Handle, point: Option<glam::DVec3>) {
        let i = self.active_tab;
        let valid = matches!(
            self.tabs[i].scene.document.get_entity(dimension),
            Some(codec::EntityType::Dimension(
                codec::entities::Dimension::Linear(_)
                    | codec::entities::Dimension::Aligned(_)
            ))
        );
        if !valid {
            self.command_line.push_error(
                crate::t!("DIMJOGLINE: select a linear or aligned dimension.").as_ref(),
            );
        } else if !self.reject_locked_edit(i, dimension) {
            self.push_undo_snapshot(i, "DIMJOGLINE");
            let values = point.map(|point| {
                use codec::xdata::XDataValue;
                vec![
                    XDataValue::Integer16(387),
                    XDataValue::Integer16(3),
                    XDataValue::Integer16(389),
                    XDataValue::Point3D(codec::types::Vector3::new(
                        point.x, point.y, point.z,
                    )),
                ]
            });
            crate::scene::view::dispatch::set_entity_xdata(
                &mut self.tabs[i].scene.document,
                dimension,
                "ACAD_DSTYLE_DIMJAG_POSITION",
                values,
            );
            self.tabs[i].scene.invalidate_dim_block_recorded(dimension);
            self.tabs[i]
                .scene
                .bump_entities(&[(dimension, crate::scene::ChangeKind::Modified)]);
            self.tabs[i].dirty = true;
            self.command_line.push_output(
                if point.is_some() {
                    crate::t!("DIMJOGLINE: jog added.")
                } else {
                    crate::t!("DIMJOGLINE: jog removed.")
                }
                .as_ref(),
            );
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
    }

    pub(super) fn handle_space_dimensions(&mut self, base: Handle, others: Vec<Handle>, spacing: Option<f64>) {
        let i = self.active_tab;
        let (updates, skipped) = match dimspace_updates(&self.tabs[i].scene, base, &others, spacing) {
            Ok(updates) => updates,
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        if skipped != 0 {
            self.command_line.push_info(crate::tf!(
                "DIMSPACE: {} non-parallel dimension(s) skipped.", skipped
            ).as_ref());
        }
        if updates.is_empty() {
            self.command_line.push_info(crate::t!("DIMSPACE: no dimensions changed.").as_ref());
        } else {
            self.push_undo_snapshot(i, "DIMSPACE");
            apply_dimspace(&mut self.tabs[i].scene, updates);
            self.tabs[i].dirty = true;
            self.command_line
                .push_output(crate::t!("DIMSPACE  Spacing adjusted.").as_ref());
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
    }
}

struct DimBreakResult {
    changed: Vec<Handle>,
    message: String,
}

fn dimbreak_crossing_curves(
    scene: &crate::scene::Scene,
    handle: Handle,
    pass: &crate::entities::dimension::DimensionPassIndex,
) -> (
    Vec<(kernel::geom2d::Curve, Vec<Vec<[f64; 2]>>)>,
    Vec<(Handle, String)>,
) {
    use crate::scene::render_graph::RenderSceneGraph;
    let mut curves = Vec::new();
    let mut skipped = Vec::new();
    let Some(entity) = scene.document.get_entity(handle) else {
        return (curves, skipped);
    };
    let contextual = crate::scene::annotative::entity_for_annotation_context(
        &scene.document,
        entity,
        scene.displayed_annotation_scale_handle(),
    );
    let entity = contextual.as_ref();
    let mut append = |entity: &codec::EntityType,
                      transform: Option<&codec::types::Transform>,
                      clips: &[Vec<[f64; 2]>]| {
        let (pieces, complete) = dimbreak_entity_curves(scene, entity, transform, pass);
        curves.extend(pieces.into_iter().map(|curve| (curve, clips.to_vec())));
        if !complete {
            skipped.push((
                entity.common().handle,
                crate::entities::traits::entity_type_name(entity).to_uppercase(),
            ));
        }
    };
    if matches!(entity, codec::EntityType::Insert(_)) {
        let depths = rustc_hash::FxHashMap::default();
        let graph = RenderSceneGraph::new(
            &scene.document,
            None,
            scene.displayed_annotation_scale_handle(),
            scene.annotation_all_visible(),
            &depths,
        )
        .with_viewport(scene.active_viewport)
        .with_annotation_scale(scene.creation_annotation_multiplier() as f32);
        for block_use in crate::scene::render_graph::entity_render_block_uses(
            &scene.document,
            entity,
            scene.creation_annotation_multiplier() as f32,
        )
        .into_iter()
        .filter(|block_use| block_use.active)
        {
            graph.walk_block_use(
                &block_use,
                handle,
                |_, _| true,
                |entity, context| append(entity, Some(&context.transform), &context.clips),
            );
        }
    } else {
        append(entity, None, &[]);
    }
    (curves, skipped)
}

fn dimbreak_entity_curves(
    scene: &crate::scene::Scene,
    entity: &codec::EntityType,
    transform: Option<&codec::types::Transform>,
    pass: &crate::entities::dimension::DimensionPassIndex,
) -> (Vec<kernel::geom2d::Curve>, bool) {
    use crate::entities::curve::{
        entity_curve, entity_curves_xy, entity_straight_segments, planar_curves_xy,
    };
    let world = |point: codec::types::Vector3| {
        let point = transform.map_or(point, |transform| transform.apply(point));
        [point.x, point.y]
    };
    // A sloped straight object breaks a dimension where its plan view crosses
    // it; a vertical one is a point in plan and crosses nothing.
    let straight =
        |from: [f64; 2], to: [f64; 2], make: fn([f64; 2], [f64; 2]) -> kernel::geom2d::Curve| {
            if !from.iter().chain(&to).all(|value| value.is_finite()) {
                (Vec::new(), false)
            } else if from == to {
                (Vec::new(), true)
            } else {
                (vec![make(from, to)], true)
            }
        };
    match entity {
        codec::EntityType::Line(line) => {
            return straight(world(line.start), world(line.end), |start, end| {
                kernel::geom2d::Curve::Line(kernel::geom2d::Line { start, end })
            });
        }
        codec::EntityType::Ray(ray) => {
            return straight(
                world(ray.base_point),
                world(ray.base_point + ray.direction),
                |origin, tip| {
                    kernel::geom2d::Curve::Ray(kernel::geom2d::Ray {
                        origin,
                        direction: [tip[0] - origin[0], tip[1] - origin[1]],
                    })
                },
            );
        }
        codec::EntityType::XLine(line) => {
            return straight(
                world(line.base_point),
                world(line.base_point + line.direction),
                |base, tip| {
                    kernel::geom2d::Curve::XLine(kernel::geom2d::XLine {
                        base,
                        direction: [tip[0] - base[0], tip[1] - base[1]],
                    })
                },
            );
        }
        _ => {}
    }
    let multiplier = scene.creation_annotation_multiplier();
    let segments = if let codec::EntityType::Dimension(dimension) = entity {
        Some((
            crate::entities::dimension::dimension_break_segments(
                &scene.document,
                dimension,
                multiplier as f32,
                pass,
            )
            .into_iter()
            .map(|(first, second)| (first.to_array(), second.to_array()))
            .collect(),
            true,
        ))
    } else {
        entity_straight_segments(entity, &scene.document, multiplier)
    };
    if let Some((segments, mut complete)) = segments {
        let mut curves = Vec::new();
        let point = |point: [f64; 3]| {
            let point = codec::types::Vector3::new(point[0], point[1], point[2]);
            let point = transform.map_or(point, |transform| transform.apply(point));
            glam::DVec3::new(point.x, point.y, point.z)
        };
        for (first, second) in segments {
            let (first, second) = (point(first), point(second));
            if !first.is_finite() || !second.is_finite() {
                complete = false;
                continue;
            }
            if first.x == second.x && first.y == second.y {
                continue;
            }
            curves.push(kernel::geom2d::Curve::Line(kernel::geom2d::Line {
                start: [first.x, first.y],
                end: [second.x, second.y],
            }));
        }
        return (curves, complete);
    }
    let curves = if let Some(transform) = transform {
        entity_curve(entity).and_then(|source| {
            let vector = |point: [f64; 3]| codec::types::Vector3::new(point[0], point[1], point[2]);
            let origin = transform.apply(vector(source.plane.origin));
            let x = transform.apply_rotation(vector(source.plane.x_axis));
            let y = transform.apply_rotation(vector(source.plane.y_axis));
            planar_curves_xy(kernel::space::PlanarCurve::new(
                kernel::space::Plane::from_axes(
                    [origin.x, origin.y, origin.z],
                    [x.x, x.y, x.z],
                    [y.x, y.y, y.z],
                ),
                source.curve,
            ))
        })
    } else {
        entity_curves_xy(entity)
    };
    match curves {
        Some(curves) => (curves, true),
        None => (Vec::new(), !is_dimbreak_cutting_edge(entity)),
    }
}

/// The object types DIMBREAK breaks at (AutoCAD: lines, circles, arcs,
/// ellipses, splines, polylines, rays, xlines, dimensions, leaders, text).
/// Any other type (points, hatches, images, meshes, ...) is not a cutting
/// edge, so having no curve for it is not a skipped crossing.
fn is_dimbreak_cutting_edge(entity: &codec::EntityType) -> bool {
    use codec::EntityType as E;
    matches!(
        entity,
        E::Line(_)
            | E::Circle(_)
            | E::Arc(_)
            | E::Ellipse(_)
            | E::Polyline(_)
            | E::Polyline2D(_)
            | E::Polyline3D(_)
            | E::LwPolyline(_)
            | E::Spline(_)
            | E::Helix(_)
            | E::Ray(_)
            | E::XLine(_)
            | E::Dimension(_)
            | E::Leader(_)
            | E::MultiLeader(_)
            | E::MLine(_)
            | E::Text(_)
            | E::MText(_)
            | E::AttributeEntity(_)
            | E::Solid(_)
            | E::Face3D(_)
    )
}

fn break_object_handle(document: &codec::CadDocument, dimension: Handle) -> Option<Handle> {
    let is_break = |handle: &Handle| {
        matches!(document.objects.get(handle), Some(codec::objects::ObjectType::DataObject(object))
            if matches!(&object.data, codec::objects::DataObjectData::BreakData(data)
                if data.dimension_reference == dimension))
    };
    if let Some(handle) = document
        .extension_dictionary_handle(dimension)
        .and_then(|dictionary| match document.objects.get(&dictionary) {
            Some(codec::objects::ObjectType::Dictionary(dictionary)) => {
                dictionary.get("ACAD_BREAKDATA")
            }
            _ => None,
        })
        .filter(is_break)
    {
        return Some(handle);
    }
    // BreakData stored without the dictionary entry (older files).
    document.objects.iter().find_map(|(handle, object)| {
        let codec::objects::ObjectType::DataObject(object) = object else {
            return None;
        };
        let codec::objects::DataObjectData::BreakData(data) = &object.data else {
            return None;
        };
        (data.dimension_reference == dimension).then_some(*handle)
    })
}

fn remove_dimension_break_data(document: &mut codec::CadDocument, dimension: Handle) -> bool {
    let handles: Vec<_> = document
        .objects
        .iter()
        .filter_map(|(handle, object)| match object {
            codec::objects::ObjectType::DataObject(object) => match &object.data {
                codec::objects::DataObjectData::BreakData(data)
                    if data.dimension_reference == dimension =>
                {
                    Some(*handle)
                }
                _ => None,
            },
            _ => None,
        })
        .collect();
    if handles.is_empty() {
        return false;
    }
    for handle in &handles {
        document.objects.remove(handle);
    }
    if let Some(dictionary_handle) = document.extension_dictionary_handle(dimension) {
        if let Some(codec::objects::ObjectType::Dictionary(dictionary)) =
            document.objects.get_mut(&dictionary_handle)
        {
            dictionary.entries.retain(|(name, handle)| {
                !name.eq_ignore_ascii_case("ACAD_BREAKDATA") && !handles.contains(handle)
            });
            dictionary
                .hard_owner_entries
                .retain(|name| !name.eq_ignore_ascii_case("ACAD_BREAKDATA"));
        }
    }
    true
}

fn write_dimension_break_data(
    document: &mut codec::CadDocument,
    dimension: Handle,
    reserved_reference: Handle,
    references: Vec<codec::objects::BreakPointReference>,
) -> bool {
    use codec::objects::{BreakData, DataObject, DataObjectData, Dictionary, ObjectType};

    if references.is_empty() {
        return remove_dimension_break_data(document, dimension);
    }
    if let Some(handle) = break_object_handle(document, dimension) {
        if let Some(ObjectType::DataObject(object)) = document.objects.get_mut(&handle) {
            object.data = DataObjectData::BreakData(BreakData {
                version: 0,
                dimension_reference: dimension,
                reserved_reference,
                point_references: references,
            });
            return true;
        }
    }

    let dictionary_handle = match document.extension_dictionary_handle(dimension) {
        Some(handle) => handle,
        None => {
            let handle = document.allocate_handle();
            let mut dictionary = Dictionary::new();
            dictionary.handle = handle;
            dictionary.owner = dimension;
            dictionary.hard_owner = true;
            document
                .objects
                .insert(handle, ObjectType::Dictionary(dictionary));
            if let Some(entity) = document.get_entity_mut(dimension) {
                entity.common_mut().xdictionary_handle = Some(handle);
            }
            handle
        }
    };

    let object_handle = document.allocate_handle();
    let mut object = DataObject::new(DataObjectData::BreakData(BreakData {
        version: 0,
        dimension_reference: dimension,
        reserved_reference,
        point_references: references,
    }));
    object.handle = object_handle;
    object.owner = dictionary_handle;
    document
        .objects
        .insert(object_handle, ObjectType::DataObject(object));
    if let Some(ObjectType::Dictionary(dictionary)) = document.objects.get_mut(&dictionary_handle) {
        dictionary
            .entries
            .retain(|(name, _)| !name.eq_ignore_ascii_case("ACAD_BREAKDATA"));
        dictionary.add_entry("ACAD_BREAKDATA", object_handle);
        dictionary.set_entry_hard_owner("ACAD_BREAKDATA", true);
    }
    true
}

fn break_reference(
    identifier: i32,
    reference_type: i32,
    first: glam::DVec3,
    second: glam::DVec3,
) -> codec::objects::BreakPointReference {
    codec::objects::BreakPointReference {
        version: 0,
        reserved: 0,
        reference_type,
        flags: 0,
        identifier,
        first_point: codec::types::Vector3::new(first.x, first.y, first.z),
        second_point: codec::types::Vector3::new(second.x, second.y, second.z),
        trailing_version: 0,
    }
}

fn apply_dimbreak(
    scene: &mut crate::scene::Scene,
    requested: &[Handle],
    operation: crate::command::DimensionBreakOperation,
) -> DimBreakResult {
    use crate::command::DimensionBreakOperation;

    let dimensions: Vec<_> = requested
        .iter()
        .copied()
        .filter(|handle| {
            matches!(
                scene.document.get_entity(*handle),
                Some(codec::EntityType::Dimension(_))
            ) && !scene.is_layer_locked(*handle)
        })
        .collect();
    if dimensions.is_empty() {
        return DimBreakResult {
            changed: Vec::new(),
            message: crate::t!("DIMBREAK: no editable dimensions were selected.").into_owned(),
        };
    }

    if matches!(operation, DimensionBreakOperation::Remove) {
        let changed: Vec<_> = dimensions
            .into_iter()
            .filter(|handle| remove_dimension_break_data(&mut scene.document, *handle))
            .collect();
        return DimBreakResult {
            message: crate::tf!(
                "DIMBREAK: removed breaks from {} dimension(s).",
                changed.len()
            )
            .into_owned(),
            changed,
        };
    }

    let pass = crate::entities::dimension::DimensionPassIndex::new(&scene.document);
    let mut skipped = rustc_hash::FxHashMap::default();
    let mut unresolved_count = 0usize;
    let mut invalid_size_count = 0usize;
    let mut pending = Vec::new();
    for dimension in &dimensions {
        let existing: Vec<_> = break_object_handle(&scene.document, *dimension)
            .and_then(|handle| scene.document.objects.get(&handle))
            .and_then(|object| match object {
                codec::objects::ObjectType::DataObject(object) => match &object.data {
                    codec::objects::DataObjectData::BreakData(data) => {
                        Some(data.point_references.clone())
                    }
                    _ => None,
                },
                _ => None,
            })
            .unwrap_or_default();
        let mut references = if matches!(operation, DimensionBreakOperation::Manual(_, _)) {
            existing
        } else {
            existing
                .into_iter()
                .filter(|reference| reference.reference_type == 2)
                .collect()
        };
        match operation {
            DimensionBreakOperation::Manual(first, second) => {
                references.push(break_reference(references.len() as i32, 2, first, second));
            }
            DimensionBreakOperation::Auto | DimensionBreakOperation::Object(_) => {
                let Some(source) = scene.document.get_entity(*dimension) else {
                    continue;
                };
                let contextual = crate::scene::annotative::entity_for_annotation_context(
                    &scene.document,
                    source,
                    scene.displayed_annotation_scale_handle(),
                );
                let codec::EntityType::Dimension(entity) = contextual.as_ref() else {
                    continue;
                };
                let multiplier = scene.creation_annotation_multiplier();
                let Some(gap) = crate::entities::dimension::dimension_break_size(
                    &scene.document,
                    entity,
                    multiplier,
                    &pass,
                ) else {
                    invalid_size_count += 1;
                    continue;
                };
                let dimension_segments = crate::entities::dimension::dimension_break_segments(
                    &scene.document,
                    entity,
                    multiplier as f32,
                    &pass,
                );
                let mut extent = [
                    f64::INFINITY,
                    f64::INFINITY,
                    f64::NEG_INFINITY,
                    f64::NEG_INFINITY,
                ];
                for (first, second) in &dimension_segments {
                    for point in [first, second] {
                        extent[0] = extent[0].min(point.x);
                        extent[1] = extent[1].min(point.y);
                        extent[2] = extent[2].max(point.x);
                        extent[3] = extent[3].max(point.y);
                    }
                }
                let crossing_handles: Vec<_> = match operation {
                    DimensionBreakOperation::Object(handle) => vec![handle],
                    _ if extent.iter().all(|value| value.is_finite()) => {
                        scene.dimension_break_candidates(extent)
                    }
                    _ => Vec::new(),
                };
                let crossing_curves: Vec<_> = crossing_handles
                    .into_iter()
                    .filter(|handle| {
                        !dimensions.contains(handle)
                            && scene.entity_belongs_to_active_space(*handle)
                            && scene.document.get_entity(*handle).is_some_and(|entity| {
                                !entity.common().invisible
                                    && scene
                                        .document
                                        .layers
                                        .get(&entity.common().layer)
                                        .is_none_or(|layer| !layer.flags.off && !layer.flags.frozen)
                            })
                    })
                    .flat_map(|handle| {
                        #[cfg(test)]
                        crate::entities::dimension::DIMBREAK_CANDIDATES_TESTED
                            .with(|count| count.set(count.get() + 1));
                        let (curves, unsupported) = dimbreak_crossing_curves(scene, handle, &pass);
                        for (source, name) in unsupported {
                            skipped.insert((handle, source), name);
                        }
                        curves
                    })
                    .collect();
                let mut intersections = Vec::new();
                for dim_segment in &dimension_segments {
                    let delta = dim_segment.1 - dim_segment.0;
                    let Some(direction) = delta.try_normalize() else {
                        continue;
                    };
                    let line = kernel::geom2d::Curve::Line(kernel::geom2d::Line {
                        start: [dim_segment.0.x, dim_segment.0.y],
                        end: [dim_segment.1.x, dim_segment.1.y],
                    });
                    for (crossing_curve, clips) in &crossing_curves {
                        let crossings = match kernel::geom2d::cross::intersect_checked(
                            &line,
                            crossing_curve,
                            kernel::geom2d::Tolerance::new(1e-9),
                        ) {
                            Ok(crossings) => crossings,
                            Err(unresolved) => {
                                unresolved_count += 1;
                                unresolved.crossings
                            }
                        };
                        for hit in crossings {
                            let center = dim_segment.0 + delta * hit.t_a;
                            if !dimbreak_point_inside_clips(clips, [center.x, center.y]) {
                                continue;
                            }
                            let points = (
                                center - direction * (gap * 0.5),
                                center + direction * (gap * 0.5),
                            );
                            if !points.0.is_finite() || !points.1.is_finite() {
                                continue;
                            }
                            let center = (points.0 + points.1) * 0.5;
                            if intersections.iter().all(
                                |(first, second): &(glam::DVec3, glam::DVec3)| {
                                    center.distance_squared((*first + *second) * 0.5) > 1.0e-8
                                },
                            ) {
                                intersections.push(points);
                            }
                        }
                    }
                }
                let start = references.len() as i32;
                references.extend(
                    intersections
                        .into_iter()
                        .enumerate()
                        .map(|(index, points)| {
                            break_reference(start + index as i32, 1, points.0, points.1)
                        }),
                );
            }
            DimensionBreakOperation::Remove => {}
        }
        pending.push((*dimension, references));
    }

    let reserved = match operation {
        DimensionBreakOperation::Object(handle) => handle,
        _ => Handle::NULL,
    };
    let changed: Vec<_> = pending
        .into_iter()
        .filter_map(|(dimension, references)| {
            write_dimension_break_data(&mut scene.document, dimension, reserved, references)
                .then_some(dimension)
        })
        .collect();
    let mut message = if changed.is_empty() {
        crate::t!("DIMBREAK: no intersections were found.").into_owned()
    } else {
        crate::tf!("DIMBREAK: updated {} dimension(s).", changed.len()).into_owned()
    };
    if !skipped.is_empty() {
        let types: std::collections::BTreeSet<_> = skipped.values().cloned().collect();
        let types = types.into_iter().collect::<Vec<_>>().join(", ");
        message.push(' ');
        message.push_str(
            crate::tf!(
                "DIMBREAK: {} crossing objects skipped (unsupported type: {}).",
                skipped.len(),
                types,
            )
            .as_ref(),
        );
    }
    if invalid_size_count != 0 {
        message.push(' ');
        message.push_str(
            crate::tf!(
                "DIMBREAK: {} dimension(s) skipped (invalid break size or dimension scale).",
                invalid_size_count
            )
            .as_ref(),
        );
    }
    if unresolved_count != 0 {
        message.push(' ');
        message
            .push_str(crate::tf!("{} crossings could not be resolved", unresolved_count).as_ref());
    }
    DimBreakResult { message, changed }
}

/// Whether a crossing at `point` is drawn: inside every XCLIP boundary of the
/// INSERT path its object is drawn through.
fn dimbreak_point_inside_clips(clips: &[Vec<[f64; 2]>], point: [f64; 2]) -> bool {
    clips.iter().all(|polygon| {
        let boundary: Vec<_> = polygon
            .iter()
            .zip(polygon.iter().cycle().skip(1))
            .take(polygon.len())
            .map(|(&start, &end)| kernel::geom2d::Curve::Line(kernel::geom2d::Line { start, end }))
            .collect();
        kernel::geom2d::contains(&boundary, point, kernel::geom2d::Tolerance::new(1e-9))
    })
}

fn dimspace_updates(
    scene: &crate::scene::Scene,
    base_h: Handle,
    others: &[Handle],
    requested_spacing: Option<f64>,
) -> Result<(Vec<(Handle, codec::entities::Dimension)>, usize), String> {
    use codec::entities::Dimension;
    let (axis, normal, definition, auto_spacing) = match scene.document.get_entity(base_h) {
        Some(codec::EntityType::Dimension(dimension @ Dimension::Linear(d))) => {
            let spacing = crate::modules::annotate::dim_baseline::dimension_auto_spacing(
                &scene.document,
                dimension,
                scene.creation_annotation_multiplier(),
            );
            (
                [d.rotation.cos(), d.rotation.sin(), 0.0],
                [d.base.normal.x, d.base.normal.y, d.base.normal.z],
                [
                    d.definition_point.x,
                    d.definition_point.y,
                    d.definition_point.z,
                ],
                spacing,
            )
        }
        Some(codec::EntityType::Dimension(dimension @ Dimension::Aligned(d))) => {
            let spacing = crate::modules::annotate::dim_baseline::dimension_auto_spacing(
                &scene.document,
                dimension,
                scene.creation_annotation_multiplier(),
            );
            (
                [
                    d.second_point.x - d.first_point.x,
                    d.second_point.y - d.first_point.y,
                    d.second_point.z - d.first_point.z,
                ],
                [d.base.normal.x, d.base.normal.y, d.base.normal.z],
                [
                    d.definition_point.x,
                    d.definition_point.y,
                    d.definition_point.z,
                ],
                spacing,
            )
        }
        _ => return Err(crate::t!("DIMSPACE: select a linear or aligned dimension.").into_owned()),
    };
    let Some(frame) = kernel::space::dimension_spacing_frame(axis, normal, definition) else {
        return Err(crate::t!("DIMSPACE: select a linear or aligned dimension.").into_owned());
    };

    let effective_spacing = requested_spacing.unwrap_or(auto_spacing);
    let invalid_spacing = || crate::t!("DIMSPACE: enter a non-negative spacing value or Auto.").into_owned();
    if !effective_spacing.is_finite() || effective_spacing < 0.0 || !frame.coordinate.is_finite() {
        return Err(invalid_spacing());
    }
    let mut seen = rustc_hash::FxHashSet::default();
    let mut skipped = 0;
    let mut ordered: Vec<_> = others.iter().filter_map(|&handle| {
        if handle == base_h || !seen.insert(handle) {
            return None;
        }
        let (definition, other_axis) = match scene.document.get_entity(handle) {
            Some(codec::EntityType::Dimension(Dimension::Linear(d))) => (
                d.definition_point, [d.rotation.cos(), d.rotation.sin(), 0.0],
            ),
            Some(codec::EntityType::Dimension(Dimension::Aligned(d))) => (
                d.definition_point,
                [d.second_point.x - d.first_point.x, d.second_point.y - d.first_point.y,
                    d.second_point.z - d.first_point.z],
            ),
            _ => return None,
        };
        if !kernel::space::Vec3::from(axis).is_parallel_to(
            kernel::space::Vec3::from(other_axis), kernel::geom2d::RELATIVE_LENGTH,
        ) {
            skipped += 1;
            return None;
        }
        let coordinate = definition.x * frame.perpendicular[0]
            + definition.y * frame.perpendicular[1] + definition.z * frame.perpendicular[2];
        Some((handle, coordinate - frame.coordinate))
    }).collect();
    if ordered.iter().any(|(_, offset)| !offset.is_finite()) {
        return Err(invalid_spacing());
    }
    ordered.sort_by(|first, second| first.1.abs().total_cmp(&second.1.abs()));
    let mut below = 0usize;
    let mut above = 0usize;
    let mut updates = Vec::new();
    for (h, offset) in ordered {
        let (index, direction) = if offset < 0.0 {
            below += 1;
            (below, -1.0)
        } else {
            above += 1;
            (above, 1.0)
        };
        let target = frame.coordinate + direction * effective_spacing * index as f64;
        if !target.is_finite() {
            return Err(invalid_spacing());
        }
        if let Some(codec::EntityType::Dimension(mut dim)) = scene.document.get_entity(h).cloned() {
            let before = dim.clone();
            let slide = |p: &mut codec::types::Vector3| {
                let point =
                    kernel::space::move_to_dimension_spacing([p.x, p.y, p.z], frame, target);
                *p = codec::types::Vector3::new(point[0], point[1], point[2]);
            };
            match &mut dim {
                Dimension::Linear(d) => {
                    let previous = d.definition_point;
                    slide(&mut d.definition_point);
                    let displacement = d.definition_point - previous;
                    d.base.definition_point = d.definition_point;
                    if d.base.text_user_positioned {
                        d.base.text_middle_point = d.base.text_middle_point + displacement;
                        d.base.insertion_point = d.base.insertion_point + displacement;
                    }
                }
                Dimension::Aligned(d) => {
                    let previous = d.definition_point;
                    slide(&mut d.definition_point);
                    let displacement = d.definition_point - previous;
                    d.base.definition_point = d.definition_point;
                    if d.base.text_user_positioned {
                        d.base.text_middle_point = d.base.text_middle_point + displacement;
                        d.base.insertion_point = d.base.insertion_point + displacement;
                    }
                }
                _ => {}
            }
            let base = dim.base();
            if [base.definition_point, base.text_middle_point, base.insertion_point].iter()
                .any(|point| !point.x.is_finite() || !point.y.is_finite() || !point.z.is_finite()) {
                return Err(invalid_spacing());
            }
            if dim != before {
                updates.push((h, dim));
            }
        }
    }
    Ok((updates, skipped))
}

fn apply_dimspace(
    scene: &mut crate::scene::Scene,
    updates: Vec<(Handle, codec::entities::Dimension)>,
) -> bool {
    let mut changes = Vec::new();
    for (handle, dimension) in updates {
        if let Some(codec::EntityType::Dimension(current)) = scene.document.get_entity_mut(handle) {
            *current = dimension;
            // The dimension line moved, so its baked *D block is stale — drop it
            // so the next save re-bakes it. (#181)
            scene.invalidate_dim_block_recorded(handle);
            changes.push((handle, crate::scene::ChangeKind::Modified));
        }
    }
    if !changes.is_empty() {
        scene.bump_entities(&changes);
    }
    !changes.is_empty()
}

impl OpenCADStudio {
    /// DIMDISASSOCIATE, DIMREASSOCIATE and DIMINSPECT: apply the edit to the
    /// dimensions that take it. A locked-layer dimension is refused as the other
    /// dimension edits refuse it. An edit with nothing to change adds no undo step.
    pub(super) fn handle_edit_dimension_association(
        &mut self,
        edit: crate::command::DimensionAssociationEdit,
    ) {
        use crate::command::DimensionAssociationEdit as Edit;
        let i = self.active_tab;
        match edit {
            Edit::Disassociate(dimensions) => {
                let mut targets = Vec::new();
                for dimension in dimensions {
                    if self.tabs[i]
                        .scene
                        .dimension_association(dimension)
                        .is_some()
                        && !self.reject_locked_edit(i, dimension)
                    {
                        targets.push(dimension);
                    }
                }
                if !targets.is_empty() {
                    self.push_undo_snapshot(i, "DIMDISASSOCIATE");
                }
                let mut changed = Vec::new();
                for dimension in targets {
                    if self.tabs[i].scene.remove_dimension_association(dimension) {
                        changed.push(dimension);
                    }
                }
                let message = format!("{} disassociated.", changed.len());
                self.finish_dimension_association(i, &changed, Some(message));
            }
            Edit::Reassociate(pairs) => {
                let mut targets = Vec::new();
                for (dimension, line) in pairs {
                    if !self.reject_locked_edit(i, dimension) {
                        targets.push((dimension, line));
                    }
                }
                if !targets.is_empty() {
                    self.push_undo_snapshot(i, "DIMREASSOCIATE");
                }
                let mut changed = Vec::new();
                for (dimension, line) in targets {
                    if self.tabs[i].scene.rebind_dimension_to_line(dimension, line) {
                        changed.push(dimension);
                    } else {
                        self.command_line.push_error(
                            crate::t!(
                                "DIMREASSOCIATE: the dimension cannot be bound to that line."
                            )
                            .as_ref(),
                        );
                    }
                }
                self.finish_dimension_association(i, &changed, None);
            }
            Edit::Inspect {
                dimensions,
                inspection,
            } => {
                let mut targets = Vec::new();
                for dimension in dimensions {
                    if self.tabs[i].scene.document.get_entity(dimension).is_some()
                        && !self.reject_locked_edit(i, dimension)
                    {
                        targets.push(dimension);
                    }
                }
                if !targets.is_empty() {
                    self.push_undo_snapshot(i, "DIMINSPECT");
                }
                let mut changed = Vec::new();
                for dimension in targets {
                    let Some(mut entity) =
                        self.tabs[i].scene.document.get_entity(dimension).cloned()
                    else {
                        continue;
                    };
                    crate::entities::dim_inspect::set_inspection(
                        &mut entity.common_mut().extended_data,
                        &inspection,
                    );
                    if self.tabs[i].scene.update_entity(entity) {
                        changed.push(dimension);
                    }
                }
                self.finish_dimension_association(i, &changed, None);
            }
            Edit::RemoveInspection(dimensions) => {
                let mut targets = Vec::new();
                for dimension in dimensions {
                    let has_inspection = self.tabs[i]
                        .scene
                        .document
                        .get_entity(dimension)
                        .is_some_and(|entity| {
                            entity
                                .common()
                                .extended_data
                                .get_record(crate::entities::dim_inspect::APP_NAME)
                                .is_some()
                        });
                    if has_inspection && !self.reject_locked_edit(i, dimension) {
                        targets.push(dimension);
                    }
                }
                if !targets.is_empty() {
                    self.push_undo_snapshot(i, "DIMINSPECT");
                }
                let mut changed = Vec::new();
                for dimension in targets {
                    let Some(mut entity) =
                        self.tabs[i].scene.document.get_entity(dimension).cloned()
                    else {
                        continue;
                    };
                    if crate::entities::dim_inspect::remove_inspection(
                        &mut entity.common_mut().extended_data,
                    ) && self.tabs[i].scene.update_entity(entity)
                    {
                        changed.push(dimension);
                    }
                }
                let message = format!("{} of inspection removed", changed.len());
                self.finish_dimension_association(i, &changed, Some(message));
            }
        }
    }

    /// Mark the changed dimensions modified, print the result and end the command.
    fn finish_dimension_association(
        &mut self,
        i: usize,
        changed: &[Handle],
        message: Option<String>,
    ) {
        if !changed.is_empty() {
            let changes: Vec<_> = changed
                .iter()
                .map(|handle| (*handle, crate::scene::ChangeKind::Modified))
                .collect();
            self.tabs[i].scene.bump_entities(&changes);
            self.tabs[i].dirty = true;
        }
        if let Some(message) = message {
            self.command_line.push_output(&message);
        }
        self.tabs[i].active_cmd = None;
        self.tabs[i].snap_result = None;
    }
}

impl OpenCADStudio {
    /// DIM's Layer option: the layer new dimensions go on. An empty name is the
    /// current layer; a name must be an existing layer.
    pub(super) fn handle_set_dimension_layer(&mut self, name: String) {
        let i = self.active_tab;
        if !name.is_empty() && self.tabs[i].scene.document.layers.get(&name).is_none() {
            self.command_line.push_error(
                crate::tf!("DIMLAYER: no layer named \"{name}\".", name = name).as_ref(),
            );
            return;
        }
        self.push_undo_snapshot(i, "DIMLAYER");
        self.tabs[i].scene.document.header.dim_layer = name;
        self.tabs[i].dirty = true;
    }

    /// DIM's aliGn and Distribute: move `others` onto the base dimension's spacing
    /// frame. The command stays active.
    pub(super) fn handle_arrange_dimensions(
        &mut self,
        base: Handle,
        others: Vec<Handle>,
        spacing: Option<f64>,
    ) {
        let i = self.active_tab;
        let (updates, skipped) = match dimspace_updates(&self.tabs[i].scene, base, &others, spacing) {
            Ok(updates) => updates,
            Err(message) => {
                self.command_line.push_error(&message);
                return;
            }
        };
        if skipped != 0 {
            self.command_line.push_info(crate::tf!(
                "DIMSPACE: {} non-parallel dimension(s) skipped.", skipped
            ).as_ref());
        }
        if updates.is_empty() {
            self.command_line.push_info(crate::t!("DIMSPACE: no dimensions changed.").as_ref());
            return;
        }
        self.push_undo_snapshot(i, "DIM");
        if apply_dimspace(&mut self.tabs[i].scene, updates) {
            self.tabs[i].dirty = true;
        }
    }
}

impl OpenCADStudio {
    /// The layer a committed dimension goes on: DIMLAYER when the drawing names one,
    /// otherwise the current layer.
    pub(super) fn dimension_layer_for_commit(&self, i: usize) -> String {
        let dim_layer = &self.tabs[i].scene.document.header.dim_layer;
        if dim_layer.is_empty() {
            self.tabs[i].active_layer.clone()
        } else {
            dim_layer.clone()
        }
    }
}
