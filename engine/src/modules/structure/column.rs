//! The COLUMN tool and the column object (S1-B, `plan/phases/S1.md`).
//!
//! A column is an INSERT on `STR COL`, carrying its `TYREX_STRUCT` record.
//! Its shared block contains the outline, the associative state hatch on
//! `STR COL HATCH` and a near-clear solid pick fill on `STR COL AREA`, so a click
//! anywhere inside the column picks the column and not the slab under it.
//! Sizes are typed in centimetres; geometry is stored in drawing units.
//!
//! The same functions build the preview, the commit, the Convert of existing
//! rectangles and the regeneration after a record change, so they agree.

use codec::entities::{Insert, LwPolyline, LwVertex};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::{DVec2, DVec3};
use std::cell::{Ref, RefCell};

use crate::command::{
    CadCommand, CmdOption, CmdResult, DynAnchor, DynField, DynFieldSpec, DynGuide, DynRole, DynSpec,
    InputKind, SelectionEntity, WorkingPlane,
};
use crate::scene::model::hatch_model::HatchModel;
use crate::scene::model::wire_model::WireModel;
use crate::scene::Scene;
use crate::structural::plan_text::parse_size;
use crate::structural::record::rounded_size;
use crate::structural::units::{
    cm_to_drawing, cm_to_drawing_for, drawing_to_cm_for, metre_for, parse_cm, parse_number,
};
use crate::structural::{
    self, checked_size, size_text, ColumnState, PieceKind, StructError, StructKind, StructRecord,
    StructuralCommit,
};

inventory::submit!(crate::command::CommandRegistration { names: &["COLUMN"] });

/// How far a closing vertex may sit from the first one, relative to the
/// coordinates' magnitude.
const CLOSE_TOLERANCE: f64 = 1.0e-9;
/// The cosine of an angle between sides that counts as a right angle.
const RIGHT_ANGLE_TOLERANCE: f64 = 1.0e-6;

/// Which point on the column section's rectangle sits on the picked insertion
/// point while placing columns with `COLUMN`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ColumnBasePoint {
    #[default]
    Center,
    TopLeft,
    TopCenter,
    TopRight,
    MiddleLeft,
    MiddleRight,
    BottomLeft,
    BottomCenter,
    BottomRight,
}

impl ColumnBasePoint {
    pub const ALL: [Self; 9] = [
        Self::Center,
        Self::TopLeft,
        Self::TopCenter,
        Self::TopRight,
        Self::MiddleLeft,
        Self::MiddleRight,
        Self::BottomLeft,
        Self::BottomCenter,
        Self::BottomRight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Center => "Center",
            Self::TopLeft => "TL",
            Self::TopCenter => "TC",
            Self::TopRight => "TR",
            Self::MiddleLeft => "ML",
            Self::MiddleRight => "MR",
            Self::BottomLeft => "BL",
            Self::BottomCenter => "BC",
            Self::BottomRight => "BR",
        }
    }

    pub fn parse(text: &str) -> Option<Self> {
        let token = text
            .trim()
            .chars()
            .filter(|ch| !ch.is_whitespace() && *ch != '-' && *ch != '_')
            .collect::<String>()
            .to_ascii_uppercase();
        match token.as_str() {
            "C" | "CENTER" | "CENTRE" | "MC" | "MIDDLECENTER" | "MIDDLECENTRE" => {
                Some(Self::Center)
            }
            "TL" | "TOPLEFT" => Some(Self::TopLeft),
            "TC" | "TOPCENTER" | "TOPCENTRE" => Some(Self::TopCenter),
            "TR" | "TOPRIGHT" => Some(Self::TopRight),
            "ML" | "MIDLEFT" | "MIDDLELEFT" => Some(Self::MiddleLeft),
            "MR" | "MIDRIGHT" | "MIDDLERIGHT" => Some(Self::MiddleRight),
            "BL" | "BOTTOMLEFT" => Some(Self::BottomLeft),
            "BC" | "BOTTOMCENTER" | "BOTTOMCENTRE" => Some(Self::BottomCenter),
            "BR" | "BOTTOMRIGHT" => Some(Self::BottomRight),
            _ => None,
        }
    }

    /// Anchor location in normalized section coordinates (`[-0.5, +0.5]` along width and depth).
    pub(crate) fn normalized_offset(self) -> (f64, f64) {
        match self {
            Self::Center => (0.0, 0.0),
            Self::TopLeft => (-0.5, 0.5),
            Self::TopCenter => (0.0, 0.5),
            Self::TopRight => (0.5, 0.5),
            Self::MiddleLeft => (-0.5, 0.0),
            Self::MiddleRight => (0.5, 0.0),
            Self::BottomLeft => (-0.5, -0.5),
            Self::BottomCenter => (0.0, -0.5),
            Self::BottomRight => (0.5, -0.5),
        }
    }
}

/// The column settings a tab keeps for the session: the size, angle, base point
/// and state the next COLUMN starts with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ColumnSettings {
    pub width_cm: f64,
    pub depth_cm: f64,
    pub angle_deg: f64,
    pub state: ColumnState,
    pub base_point: ColumnBasePoint,
}

impl ColumnSettings {
    const DEFAULT: Self = Self {
        width_cm: 30.0,
        depth_cm: 60.0,
        angle_deg: 0.0,
        state: ColumnState::Continuous,
        base_point: ColumnBasePoint::Center,
    };
}

impl Default for ColumnSettings {
    fn default() -> Self {
        Self::DEFAULT
    }
}

/// The corners, in order, of the `width` by `depth` rectangle centred on
/// `centre`, whose width runs along the unit vector `along`.
pub(crate) fn outline_about(centre: DVec2, along: DVec2, width: f64, depth: f64) -> [DVec2; 4] {
    let across = DVec2::new(-along.y, along.x);
    let half_width = along * (width / 2.0);
    let half_depth = across * (depth / 2.0);
    [
        centre - half_width - half_depth,
        centre + half_width - half_depth,
        centre + half_width + half_depth,
        centre - half_width + half_depth,
    ]
}

/// A closed, straight-sided LWPOLYLINE through `corners` at `elevation`.
pub(crate) fn closed_polyline(corners: &[DVec2; 4], elevation: f64) -> LwPolyline {
    LwPolyline {
        vertices: corners
            .iter()
            .map(|corner| LwVertex::new(Vector2::new(corner.x, corner.y)))
            .collect(),
        elevation,
        is_closed: true,
        ..Default::default()
    }
}

/// The 2-D positions of a polyline's vertices, in its own frame.
pub(crate) fn positions(poly: &LwPolyline) -> Vec<DVec2> {
    poly.vertices
        .iter()
        .map(|vertex| DVec2::new(vertex.location.x, vertex.location.y))
        .collect()
}

/// A closed rectangle read from a polyline. The first side, from `corners[0]`
/// to `corners[1]`, is the width and points into the +X half-plane.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Rectangle {
    pub(crate) corners: [DVec2; 4],
    pub(crate) width: f64,
    pub(crate) depth: f64,
}

/// Whether the last of `points` repeats the first, within [`CLOSE_TOLERANCE`].
fn ends_where_it_starts(points: &[DVec2]) -> bool {
    points.len() > 1
        && (points[points.len() - 1] - points[0]).length()
            <= CLOSE_TOLERANCE * (1.0 + points[0].length())
}

/// Reads a closed rectangle from a polyline. The error names why it is not one,
/// as a skip message reads it.
pub(crate) fn read_rectangle(poly: &LwPolyline) -> Result<Rectangle, &'static str> {
    if poly.vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return Err("not a rectangle");
    }
    let points = positions(poly);
    if points.iter().any(|point| !point.is_finite()) {
        return Err("not a rectangle");
    }
    if !poly.is_closed && !ends_where_it_starts(&points) {
        return Err("not a closed polyline");
    }
    read_rectangle_points(&points)
}

/// The rectangle of `points` (4, or 5 with a closing duplicate), checked exactly
/// as [`read_rectangle`] checks a polyline, with the same refusal texts. The
/// points are a closed loop: an outline read from lines, a hatch or a block is
/// read the same way as a polyline.
pub(crate) fn read_rectangle_points(points: &[DVec2]) -> Result<Rectangle, &'static str> {
    if points.iter().any(|point| !point.is_finite()) {
        return Err("not a rectangle");
    }
    let mut points = points.to_vec();
    if ends_where_it_starts(&points) {
        points.pop();
    }
    if points.len() != 4 {
        return Err("not a rectangle");
    }
    let sides: [DVec2; 4] = std::array::from_fn(|k| points[(k + 1) % 4] - points[k]);
    let lengths: [f64; 4] = std::array::from_fn(|k| sides[k].length());
    if lengths.iter().any(|length| !(*length > 0.0)) {
        return Err("not a rectangle");
    }
    for k in 0..4 {
        let dot = sides[k].dot(sides[(k + 1) % 4]);
        if dot.abs() > RIGHT_ANGLE_TOLERANCE * lengths[k] * lengths[(k + 1) % 4] {
            return Err("not a rectangle");
        }
    }
    // The side nearer the X axis is the width, so the rectangle starts there.
    let nearer_x = |k: usize| sides[k].x.abs() / lengths[k];
    let start = if nearer_x(1) > nearer_x(0) { 1 } else { 0 };
    let mut corners: [DVec2; 4] = std::array::from_fn(|k| points[(start + k) % 4]);
    if (corners[1] - corners[0]).x < 0.0 {
        corners = [corners[1], corners[0], corners[3], corners[2]];
    }
    Ok(Rectangle {
        corners,
        width: (corners[1] - corners[0]).length(),
        depth: (corners[2] - corners[1]).length(),
    })
}

pub(crate) fn block_name(width_cm: f64, depth_cm: f64, state: ColumnState) -> String {
    format!(
        "STR COL {}x{} {}",
        size_text(width_cm),
        size_text(depth_cm),
        state.label().to_ascii_uppercase()
    )
}

#[derive(Clone, Debug)]
pub(crate) struct ColumnInstance {
    pub(crate) entity: Handle,
    pub(crate) nested: Option<Handle>,
    pub(crate) width_cm: f64,
    pub(crate) corners: [DVec2; 4],
}

/// Structural columns in model space, including the members of column groups.
pub(crate) fn column_instances(doc: &CadDocument) -> Result<Vec<ColumnInstance>, StructError> {
    let mut instances = Vec::new();
    for entity in doc.model_space_entities() {
        if matches!(
            StructRecord::from_xdata(&entity.common().extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column { .. } | StructKind::ColumnGroup)))
        ) {
            instances.extend(instances_of(doc, entity, false)?);
        }
    }
    Ok(instances)
}

/// The same reader for a live INSERT and an edit's before-image. The latter
/// uses the members' records rather than their shared outline definitions.
pub(crate) fn instances_of(
    doc: &CadDocument,
    entity: &EntityType,
    nominal: bool,
) -> Result<Vec<ColumnInstance>, StructError> {
    let EntityType::Insert(insert) = entity else {
        return Ok(Vec::new());
    };
    let record = StructRecord::from_xdata(&insert.common.extended_data)?;
    let read = |member: &EntityType| -> Result<ColumnInstance, StructError> {
        let Some(StructRecord::Object(StructKind::Column { width_cm, .. })) =
            StructRecord::from_xdata(&member.common().extended_data)?
        else {
            return Err(StructError::NotARectangle);
        };
        let corners = if nominal {
            nominal_outline(doc, member)?
        } else {
            column_outline(doc, member)?
        }
        .ok_or(StructError::NotARectangle)?;
        Ok(ColumnInstance {
            entity: insert.common.handle,
            nested: None,
            width_cm,
            corners,
        })
    };
    match record {
        Some(StructRecord::Object(StructKind::Column { .. })) => Ok(vec![read(entity)?]),
        Some(StructRecord::Object(StructKind::ColumnGroup)) => {
            let bad = |reason: String| {
                StructError::Polygon(format!(
                    "Column group {}: {reason}",
                    structural::model::tag(insert.common.handle)
                ))
            };
            if insert.column_count != 1
                || insert.row_count != 1
                || insert.normal.x != 0.0
                || insert.normal.y != 0.0
                // MIRROR and ROTATE leave magnitudes a rounding step off 1.
                || [insert.normal.z, insert.x_scale(), insert.y_scale(), insert.z_scale()]
                    .iter()
                    .any(|value| !((value.abs() - 1.0).abs() <= 1e-9))
                || !doc.block_records.contains(&insert.block_name)
            {
                return Err(bad("a column group must be a single INSERT with normal +Z or -Z and scales +1 or -1.".to_owned()));
            }
            if ![insert.insert_point.x, insert.insert_point.y, insert.insert_point.z, insert.rotation]
                .iter().all(|value| value.is_finite())
            {
                return Err(bad("its INSERT has a non-finite position or rotation.".to_owned()));
            }
            let transform = crate::scene::render_graph::insert_transform(doc, insert);
            let mut instances = Vec::new();
            for member in doc.entities_in_block(&insert.block_name) {
                let EntityType::Insert(nested) = member else {
                    return Err(bad("its block must contain only column INSERTs.".to_owned()));
                };
                if !matches!(
                    StructRecord::from_xdata(&nested.common.extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                ) {
                    return Err(bad(format!(
                        "member {} is not a column INSERT.",
                        structural::model::tag(nested.common.handle)
                    )));
                }
                check_insert_transform(nested).map_err(|error| bad(error.to_string()))?;
                if nested.column_count != 1 || nested.row_count != 1 {
                    return Err(bad(format!(
                        "Column {} is a MINSERT.",
                        structural::model::tag(nested.common.handle)
                    )));
                }
                if nested.insert_point.z != 0.0 {
                    return Err(bad(format!(
                        "Column {} is not at plan level (a vertex has a Z value).",
                        structural::model::tag(nested.common.handle)
                    )));
                }
                let mut instance = read(member).map_err(|error| bad(error.to_string()))?;
                instance.nested = Some(nested.common.handle);
                for corner in &mut instance.corners {
                    let p = transform.apply(Vector3::new(corner.x, corner.y, 0.0));
                    if ![p.x, p.y, p.z].iter().all(|value| value.is_finite()) || p.z != 0.0 {
                        return Err(bad(format!(
                            "Column {} is not at a finite plan position.",
                            structural::model::tag(nested.common.handle)
                        )));
                    }
                    *corner = DVec2::new(p.x, p.y);
                }
                instances.push(instance);
            }
            Ok(instances)
        }
        _ => Ok(Vec::new()),
    }
}

/// Read the source outline where the INSERT draws it, including its full transform.
pub(crate) fn column_outline(
    doc: &CadDocument,
    entity: &EntityType,
) -> Result<Option<[DVec2; 4]>, StructError> {
    let EntityType::Insert(insert) = entity else {
        return Ok(None);
    };
    let Some(StructRecord::Object(StructKind::Column {
        width_cm, depth_cm, ..
    })) = StructRecord::from_xdata(&insert.common.extended_data)?
    else {
        return Ok(None);
    };
    let bad = || {
        StructError::Polygon(format!(
            "Column {}: block \"{}\" must contain one closed four-vertex polyline.",
            structural::model::tag(insert.common.handle),
            insert.block_name
        ))
    };
    if insert.column_count != 1
        || insert.row_count != 1
        || !doc.block_records.contains(&insert.block_name)
    {
        return Err(bad());
    }
    let mut outlines =
        doc.entities_in_block(&insert.block_name)
            .filter_map(|entity| match entity {
                EntityType::LwPolyline(poly) => Some(poly),
                _ => None,
            });
    let poly = outlines.next().ok_or_else(bad)?;
    if outlines.next().is_some()
        || !poly.is_closed
        || poly.vertices.len() != 4
        || poly.elevation != 0.0
    {
        return Err(bad());
    }
    let rectangle = read_rectangle(poly).map_err(|_| bad())?;
    let transform = crate::scene::render_graph::insert_transform(doc, insert);
    let frame = codec::types::Matrix3::arbitrary_axis(poly.normal);
    let mapped = rectangle
        .corners
        .map(|p| transform.apply(frame * Vector3::new(p.x, p.y, 0.0)));
    let width = DVec2::new(mapped[1].x - mapped[0].x, mapped[1].y - mapped[0].y).length();
    let depth = DVec2::new(mapped[2].x - mapped[1].x, mapped[2].y - mapped[1].y).length();
    if !width.is_finite() || !depth.is_finite() {
        return Err(bad());
    }
    // A drawing without supported units reports that, not a bad definition.
    let tolerance = cm_to_drawing(doc, 0.1)?;
    let expected_width = cm_to_drawing(doc, width_cm)?;
    let expected_depth = cm_to_drawing(doc, depth_cm)?;
    if (width - expected_width).abs() > tolerance || (depth - expected_depth).abs() > tolerance {
        return Err(StructError::Polygon(format!(
            "Column {}: block \"{}\" draws {}x{} cm, not its record's {}x{} cm.",
            structural::model::tag(insert.common.handle),
            insert.block_name,
            size_text((width / tolerance).round() / 10.0),
            size_text((depth / tolerance).round() / 10.0),
            size_text(width_cm),
            size_text(depth_cm)
        )));
    }
    let mut corners = [DVec2::ZERO; 4];
    for (k, vertex) in poly.vertices.iter().enumerate() {
        let v = vertex.location;
        let p = transform.apply(frame * Vector3::new(v.x, v.y, poly.elevation));
        if ![p.x, p.y, p.z].iter().all(|v| v.is_finite()) {
            return Err(bad());
        }
        corners[k] = DVec2::new(p.x, p.y);
    }
    Ok(Some(corners))
}

/// The record's nominal outline at the INSERT's pose, without reading its
/// block, so the before-image of an edit stays readable when the shared
/// definition is damaged.
pub(crate) fn nominal_outline(
    doc: &CadDocument,
    entity: &EntityType,
) -> Result<Option<[DVec2; 4]>, StructError> {
    let EntityType::Insert(insert) = entity else {
        return Ok(None);
    };
    let Some(StructRecord::Object(StructKind::Column {
        width_cm, depth_cm, ..
    })) = StructRecord::from_xdata(&insert.common.extended_data)?
    else {
        return Ok(None);
    };
    nominal_outline_for(doc, insert, width_cm, depth_cm).map(Some)
}

/// The outline of a `width_cm` by `depth_cm` column at `insert`'s pose, without reading
/// its block: the sizes are the caller's, so a record change plans the corners of the
/// size it is about to write.
pub(crate) fn nominal_outline_for(
    doc: &CadDocument,
    insert: &Insert,
    width_cm: f64,
    depth_cm: f64,
) -> Result<[DVec2; 4], StructError> {
    check_insert_transform(insert)?;
    let corners = outline_about(
        DVec2::ZERO,
        DVec2::X,
        cm_to_drawing(doc, width_cm)?,
        cm_to_drawing(doc, depth_cm)?,
    );
    let transform = insert.get_transform();
    let mut world = [DVec2::ZERO; 4];
    for (k, corner) in corners.iter().enumerate() {
        let p = transform.apply(Vector3::new(corner.x, corner.y, 0.0));
        if ![p.x, p.y].iter().all(|v| v.is_finite()) {
            return Err(StructError::Malformed);
        }
        world[k] = DVec2::new(p.x, p.y);
    }
    Ok(world)
}

pub(crate) fn outline_bounds(corners: &[DVec2; 4]) -> [f64; 4] {
    let (min, max) = corners
        .iter()
        .fold((corners[0], corners[0]), |(min, max), p| {
            (min.min(*p), max.max(*p))
        });
    [min.x, min.y, max.x, max.y]
}

/// Every handle an associative hatch boundary or a dimension association
/// references, collected once for a batch, leaving out the hatches in `leaving`:
/// a hatch erased with its boundary does not hold that boundary in the drawing.
pub(crate) fn associated_handles_beside(
    doc: &CadDocument,
    leaving: &std::collections::HashSet<Handle>,
) -> std::collections::HashSet<Handle> {
    let mut referenced = std::collections::HashSet::new();
    // References anywhere in the drawing can prevent erasing a source.
    for entity in doc.entities() {
        if let EntityType::Hatch(hatch) = entity {
            if hatch.is_associative && !leaving.contains(&hatch.common.handle) {
                for path in &hatch.paths {
                    referenced.extend(path.boundary_handles.iter().copied());
                }
            }
        }
    }
    for object in doc.objects.values() {
        let codec::objects::ObjectType::Associative(object) = object else {
            continue;
        };
        let codec::objects::AssociativeData::DimensionAssociation(association) = &object.data
        else {
            continue;
        };
        for reference in association.references.iter().flatten() {
            referenced.extend(reference.xrefs.iter().copied());
            referenced.extend(reference.intersection_objects.iter().copied());
        }
    }
    referenced
}

/// Convert erases its source, so a source another entity is associated with is refused.
pub(crate) fn check_convert_source(
    referenced: &std::collections::HashSet<Handle>,
    source: Handle,
) -> Result<(), String> {
    if referenced.contains(&source) {
        return Err(format!(
            "Rectangle {}: an associative hatch or dimension references it; it cannot be converted to a column.",
            structural::model::tag(source)
        ));
    }
    Ok(())
}

fn definition_entities(
    insunits: i16,
    width_cm: f64,
    depth_cm: f64,
    state: ColumnState,
    style: &structural::style::StructStyle,
) -> Result<Vec<EntityType>, StructError> {
    let corners = outline_about(
        DVec2::ZERO,
        DVec2::X,
        cm_to_drawing_for(insunits, width_cm)?,
        cm_to_drawing_for(insunits, depth_cm)?,
    );
    let mut poly = closed_polyline(&corners, 0.0);
    poly.common.layer = "STR COL".to_owned();
    let vertices = poly.vertices.iter().map(|v| v.location).collect::<Vec<_>>();
    let metre = metre_for(insunits)?;
    let mut hatch = structural::hatch::state_hatch(&vertices, poly.normal, 0.0, state, metre)?;
    hatch.common.layer = structural::piece_layer(PieceKind::ColumnHatch).to_owned();
    let kind = StructKind::Column {
        width_cm,
        depth_cm,
        state,
        rebar: None,
    };
    // The pick fill is the outline's own ring, solid and not associative, on its no-plot layer. It is
    // added after the style is applied (the state pattern is not its look) and carries no record: it is
    // no piece of the object, so it changes no quantity, mark or schedule.
    let mut area = structural::hatch::area_hatch(&vertices, poly.normal, 0.0);
    area.common.layer = structural::COLUMN_AREA_LAYER.to_owned();
    let mut entities = vec![EntityType::LwPolyline(poly), EntityType::Hatch(hatch)];
    for entity in &mut entities {
        structural::take_layer_look(entity.common_mut(), metre);
    }
    style
        .apply_pieces(&kind, entities.iter_mut(), metre)
        .map_err(StructError::Style)?;
    let mut area = EntityType::Hatch(area);
    structural::take_layer_look(area.common_mut(), metre);
    entities.push(area);
    Ok(entities)
}

/// Whether `entity` is a column block's pick fill (its hatch on the pick-fill layer).
fn is_pick_fill(entity: &EntityType) -> bool {
    matches!(entity, EntityType::Hatch(hatch)
        if hatch.common.layer.eq_ignore_ascii_case(structural::COLUMN_AREA_LAYER))
}

pub(crate) fn definition_is_ready(doc: &CadDocument, entity: &EntityType) -> bool {
    match entity {
        EntityType::Insert(insert) => doc.block_records.contains(&insert.block_name),
        _ => true,
    }
}

/// Bind the shared definition inside the INSERT's transaction, as for SlabMark.
pub(crate) fn bind_column(scene: &mut Scene, entity: &EntityType) -> Result<(), String> {
    let Some(StructRecord::Object(StructKind::Column {
        width_cm,
        depth_cm,
        state,
        ..
    })) = StructRecord::from_xdata(&entity.common().extended_data).map_err(|e| e.to_string())?
    else {
        return Ok(());
    };
    let EntityType::Insert(insert) = entity else {
        return Err(StructError::NotARectangle.to_string());
    };
    if scene.document.block_records.contains(&insert.block_name) {
        return Ok(());
    }
    let entities = definition_entities(
        scene.document.header.insertion_units,
        width_cm,
        depth_cm,
        state,
        &scene.structural_style()?,
    )
    .map_err(|e| e.to_string())?;
    if scene.is_recording_undo() {
        scene.poison_undo_recording();
    }
    structural::ensure_object_layer(scene, false, "STR COL")?;
    structural::ensure_piece_layer(scene, structural::piece_layer(PieceKind::ColumnHatch))?;
    structural::ensure_piece_layer(scene, structural::COLUMN_AREA_LAYER)?;
    let mut added =
        scene.define_block_from_owned_entities(entities, &insert.block_name, DVec3::ZERO)?;
    let outline = added
        .first()
        .copied()
        .ok_or_else(|| StructError::PieceRefused.to_string())?;
    if let Some(block) = scene.document.block_records.get(&insert.block_name) {
        added.extend([block.block_entity_handle, block.block_end_handle]);
    }
    // Recorded as new before the hatch is bound, so undo removes the definition
    // rather than putting back the unbound hatch.
    if scene.is_recording_undo() {
        for handle in &added {
            scene.record_undo_before(*handle, None);
        }
    }
    if let Some(hatch_handle) = added.get(1).copied() {
        if let Some(EntityType::Hatch(mut hatch)) = scene.document.get_entity(hatch_handle).cloned() {
            hatch.is_associative = true;
            for path in &mut hatch.paths {
                path.boundary_handles = vec![outline];
            }
            hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
            scene.update_entities_checked_with(vec![EntityType::Hatch(hatch)], &[], true)?;
        }
    }
    Ok(())
}

/// Rebuild existing definitions at the drawing's units and hatch style, keeping handles.
pub(crate) fn plan_definitions(
    doc: &CadDocument,
    insunits: i16,
    style: &structural::style::StructStyle,
) -> Result<Vec<(Handle, EntityType)>, StructError> {
    let mut planned = Vec::new();
    for block in doc.block_records.iter() {
        let Some(rest) = block.name.strip_prefix("STR COL ") else {
            continue;
        };
        let Some((size, label)) = rest.split_once(' ') else {
            continue;
        };
        let Some((width, depth)) = size.split_once('x') else {
            continue;
        };
        let Some(state) = ColumnState::ALL
            .iter()
            .copied()
            .find(|state| state.label().eq_ignore_ascii_case(label))
        else {
            continue;
        };
        let (Ok(width_cm), Ok(depth_cm)) = (width.parse::<f64>(), depth.parse::<f64>()) else {
            return Err(StructError::Malformed);
        };
        let width_cm = checked_size("Width", width_cm)?;
        let depth_cm = checked_size("Depth", depth_cm)?;
        let mut probe = EntityType::Insert(Insert::new(&block.name, Vector3::ZERO));
        // A refusal names a column drawn with this definition.
        // Any user of the definition, in any space or block, names the refusal.
        if let Some(user) = doc.entities().find(|entity| {
            matches!(entity, EntityType::Insert(insert) if insert.block_name == block.name)
        }) {
            probe.common_mut().handle = user.common().handle;
        }
        StructRecord::Object(StructKind::Column {
            width_cm,
            depth_cm,
            state,
            rebar: None,
        })
        .write_xdata(&mut probe.common_mut().extended_data)?;
        column_outline(doc, &probe)?;
        let old = doc
            .entities_in_block(&block.name)
            .filter(|e| matches!(e, EntityType::LwPolyline(_) | EntityType::Hatch(_)))
            .collect::<Vec<_>>();
        // A definition made before the pick fill existed has none: it is rebuilt as it was and gets
        // the fill only when it is next defined (a definition cannot gain a member here).
        let outline = old
            .iter()
            .find(|e| matches!(e, EntityType::LwPolyline(_)))
            .ok_or(StructError::NotARectangle)?
            .common()
            .handle;
        for mut entity in definition_entities(insunits, width_cm, depth_cm, state, style)? {
            let pick_fill = is_pick_fill(&entity);
            let found = old.iter().copied().find(|old| {
                std::mem::discriminant(*old) == std::mem::discriminant(&entity)
                    && is_pick_fill(old) == pick_fill
            });
            let current = match found {
                Some(current) => current,
                None if pick_fill => continue,
                None => return Err(StructError::NoOutline),
            };
            let linetype_scale = entity.common().linetype_scale;
            *entity.common_mut() = current.common().clone();
            entity.common_mut().linetype_scale = linetype_scale;
            entity.common_mut().raw_record = None;
            if let EntityType::Hatch(hatch) = &mut entity {
                // The state hatch follows the outline; the pick fill is bound to nothing.
                if !pick_fill {
                    hatch.is_associative = true;
                    for path in &mut hatch.paths {
                        path.boundary_handles = vec![outline];
                    }
                }
                hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
            }
            planned.push((entity.common().handle, entity));
        }
    }
    Ok(planned)
}

/// The INSERT at the rectangle's centre and angle. Convert replaces the source.
pub(crate) fn column_commit(
    poly: LwPolyline,
    width_cm: f64,
    depth_cm: f64,
    state: ColumnState,
    insunits: i16,
    replaces: Option<Handle>,
) -> Result<StructuralCommit, StructError> {
    let kind = StructKind::Column {
        width_cm,
        depth_cm,
        state,
        rebar: None,
    };
    let (centre, along) = outline_frame(&positions(&poly)).ok_or(StructError::NotARectangle)?;
    cm_to_drawing_for(insunits, width_cm)?;
    cm_to_drawing_for(insunits, depth_cm)?;
    let mut insert = Insert::new(
        block_name(width_cm, depth_cm, state),
        Vector3::new(centre.x, centre.y, poly.elevation),
    );
    insert.normal = poly.normal;
    insert.rotation = along.y.atan2(along.x);
    insert.common.color = poly.common.color;
    insert.common.color_name = poly.common.color_name;
    insert.common.color_book_handle = poly.common.color_book_handle;
    insert.common.linetype = poly.common.linetype;
    insert.common.linetype_handle = poly.common.linetype_handle;
    insert.common.linetype_scale = poly.common.linetype_scale;
    insert.common.line_weight = poly.common.line_weight;
    insert.common.transparency = poly.common.transparency;
    insert.common.layer = structural::layer_for(&kind);
    StructRecord::Object(kind).write_xdata(&mut insert.common.extended_data)?;
    Ok(StructuralCommit {
        object: EntityType::Insert(insert),
        replaces,
        pieces: Vec::new(),
    })
}

/// A rectangle rebuilt at the nearest 0.1 cm as it became a column (Convert, or
/// a column read from a plan drawn by others): the size it measured and
/// the size it was rebuilt at, in centimetres, and its centre in the drawing's
/// coordinates (which find it, and which the rebuild keeps).
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Adjustment {
    pub(crate) from: (f64, f64),
    pub(crate) to: (f64, f64),
    pub(crate) at: DVec2,
}

/// The Convert note for the rectangles that were rebuilt: how many, and the first
/// few changes with the centre of each, as the checks name a location
/// (`2 columns adjusted to the nearest 0.1 cm (29.97x60 -> 30x60 cm at (1.20, 3.40),
/// 40.04x80 -> 40x80 cm at (5.00, 3.40)).`). `None` when none was.
pub(crate) fn adjusted_note(adjustments: &[Adjustment]) -> Option<String> {
    const SHOWN: usize = 3;
    if adjustments.is_empty() {
        return None;
    }
    let mut changes: Vec<String> = adjustments
        .iter()
        .take(SHOWN)
        .map(|change| {
            format!(
                "{}x{} -> {}x{} cm at ({:.2}, {:.2})",
                size_text(change.from.0),
                size_text(change.from.1),
                size_text(change.to.0),
                size_text(change.to.1),
                change.at.x,
                change.at.y
            )
        })
        .collect();
    if adjustments.len() > SHOWN {
        changes.push(format!("and {} more", adjustments.len() - SHOWN));
    }
    Some(format!(
        "{} adjusted to the nearest {} cm ({}).",
        match adjustments.len() {
            1 => "1 column".to_owned(),
            count => format!("{count} columns"),
        },
        size_text(structural::record::SIZE_STEP_CM),
        changes.join(", ")
    ))
}

/// The column that converts the existing closed rectangle `rectangle`, drawn
/// as `original`, keeping the object's frame and style. `replaces` is the
/// entity the column takes the place of (Convert's source); `None` builds a new
/// column, whose source the caller erases, or keeps, by itself.
///
/// A column's size is a whole 0.1 cm, so a rectangle that measures otherwise is
/// rebuilt: each measured size is rounded to the nearest 0.1 cm and the rectangle
/// is redrawn at it about the same centre and along the same direction, so the
/// geometry, the record and the layer name agree exactly. The change is pushed on
/// `adjustments` for the Convert note. A rectangle already on the step (within
/// [`structural::record::MEASURED_NOISE_CM`], the noise a drawing's coordinates
/// carry: 35.00000034 or 84.99997 for 85) stores the tenth it measures and has no
/// note. The INSERT always uses the nominal shared
/// definition, including when the measured difference is drawing noise.
pub(crate) fn converted_column(
    replaces: Option<Handle>,
    rectangle: &Rectangle,
    original: &LwPolyline,
    state: ColumnState,
    insunits: i16,
    adjustments: &mut Vec<Adjustment>,
) -> Result<StructuralCommit, StructError> {
    let measured = (
        drawing_to_cm_for(insunits, rectangle.width)?,
        drawing_to_cm_for(insunits, rectangle.depth)?,
    );
    let (width_cm, width_moved) = rounded_size("Width", measured.0)?;
    let (depth_cm, depth_moved) = rounded_size("Depth", measured.1)?;
    let [c0, c1, c2, c3] = rectangle.corners;
    let centre = (c0 + c1 + c2 + c3) / 4.0;
    let corners = if width_moved || depth_moved {
        let along = (c1 - c0).normalize_or_zero();
        // The perpendicular of `along` on the side the drawn rectangle turns to, so
        // the rebuilt shape is an exact rectangle with the drawn winding.
        let left = DVec2::new(-along.y, along.x);
        let across = if (c2 - c1).dot(left) < 0.0 {
            -left
        } else {
            left
        };
        let (half_width, half_depth) = (
            cm_to_drawing_for(insunits, width_cm)? / 2.0,
            cm_to_drawing_for(insunits, depth_cm)? / 2.0,
        );
        [
            centre - along * half_width - across * half_depth,
            centre + along * half_width - across * half_depth,
            centre + along * half_width + across * half_depth,
            centre - along * half_width + across * half_depth,
        ]
    } else {
        rectangle.corners
    };
    let mut poly = original.clone();
    poly.vertices = corners
        .iter()
        .map(|corner| LwVertex::new(Vector2::new(corner.x, corner.y)))
        .collect();
    poly.is_closed = true;
    let commit = column_commit(poly, width_cm, depth_cm, state, insunits, replaces)?;
    if width_moved || depth_moved {
        adjustments.push(Adjustment {
            from: measured,
            to: (width_cm, depth_cm),
            at: centre,
        });
    }
    Ok(commit)
}

/// What a Convert made and what it skipped, each skip with its reason.
pub(crate) struct Conversion {
    pub(crate) commits: Vec<StructuralCommit>,
    skipped: Vec<String>,
}

impl Conversion {
    /// The note saying how many selected objects were skipped and why.
    pub(crate) fn skipped_note(&self) -> Option<String> {
        if self.skipped.is_empty() {
            return None;
        }
        let mut reasons: Vec<(&str, usize)> = Vec::new();
        for reason in &self.skipped {
            match reasons
                .iter_mut()
                .find(|(known, _)| *known == reason.as_str())
            {
                Some((_, count)) => *count += 1,
                None => reasons.push((reason.as_str(), 1)),
            }
        }
        let parts: Vec<String> = reasons
            .iter()
            .map(|(reason, count)| format!("{count} {reason}"))
            .collect();
        Some(format!(
            "Skipped {} of the selected objects: {}.",
            self.skipped.len(),
            parts.join(", ")
        ))
    }
}

/// Converts each of `chosen` that `make` accepts as a structural object, reading
/// its geometry from `selection`. Objects that are not closed rectangles, or
/// already structural, are skipped with a reason.
pub(crate) fn convert_selection(
    selection: &[SelectionEntity],
    chosen: &[Handle],
    mut make: impl FnMut(Handle, &LwPolyline, &Rectangle) -> Result<StructuralCommit, StructError>,
) -> Conversion {
    let mut conversion = Conversion {
        commits: Vec::new(),
        skipped: Vec::new(),
    };
    for &handle in chosen {
        let Some(item) = selection.iter().find(|item| item.handle == handle) else {
            conversion.skipped.push("not in the selection".to_owned());
            continue;
        };
        let EntityType::LwPolyline(poly) = &item.entity else {
            conversion.skipped.push("not a closed polyline".to_owned());
            continue;
        };
        match StructRecord::from_xdata(&poly.common.extended_data) {
            Ok(None) => {}
            Ok(Some(_)) => {
                conversion
                    .skipped
                    .push("already a structural object".to_owned());
                continue;
            }
            Err(error) => {
                conversion.skipped.push(format!(
                    "with an unreadable structural record: {}",
                    error.to_string().trim_end_matches('.')
                ));
                continue;
            }
        }
        let rectangle = match read_rectangle(poly) {
            Ok(rectangle) => rectangle,
            Err(reason) => {
                conversion.skipped.push(reason.to_owned());
                continue;
            }
        };
        match make(handle, poly, &rectangle) {
            Ok(commit) => conversion.commits.push(commit),
            Err(error) => conversion.skipped.push(skip_reason(&error)),
        }
    }
    conversion
}

/// Why a rectangle was not converted, as a skip note reads it after its count
/// (`1 with a measured width of 1500 cm, outside 1 to 1000 cm`). A size off the
/// 0.1 cm step is not a reason: Convert rounds it ([`rounded_size`]).
fn skip_reason(error: &StructError) -> String {
    use structural::record::{value_text, MAX_SIZE_CM, MIN_SIZE_CM};
    match error {
        StructError::InvalidSize { name, value } => format!(
            "with a measured {} of {} cm, outside {} to {} cm",
            name.to_ascii_lowercase(),
            value_text(*value),
            size_text(MIN_SIZE_CM),
            size_text(MAX_SIZE_CM)
        ),
        other => other.to_string().trim_end_matches('.').to_owned(),
    }
}

/// The centre and the unit direction of a column outline, read from its four
/// corners: the direction of the first side, which is the width.
fn outline_frame(points: &[DVec2]) -> Option<(DVec2, DVec2)> {
    if points.len() != 4 || points.iter().any(|point| !point.is_finite()) {
        return None;
    }
    let sum = points.iter().fold(DVec2::ZERO, |sum, point| sum + *point);
    let along = (points[1] - points[0]).normalize_or_zero();
    (along != DVec2::ZERO && sum.is_finite()).then_some((sum / 4.0, along))
}

/// Every entity that names `object` as the parent of its piece record, in the same
/// owner (model space, a layout) as the object: with the part it is and the layer it
/// sits on. An entity of a block definition that still carries the record is not one.
pub(crate) fn piece_records(
    source: &impl structural::RecordSource,
    object: Handle,
) -> Vec<(Handle, PieceKind, String)> {
    let doc = source.structural_document();
    let Some(owner) = doc
        .get_entity(object)
        .map(|entity| entity.common().owner_handle)
    else {
        return Vec::new();
    };
    let piece = |entity: &EntityType| {
        let common = entity.common();
        if common.owner_handle != owner {
            return None;
        }
        match StructRecord::from_xdata(&common.extended_data) {
            Ok(Some(StructRecord::Piece { part, parent })) if parent == object => {
                Some((common.handle, part, common.layer.clone()))
            }
            _ => None,
        }
    };
    match source.structural_record_handles() {
        Some(handles) => {
            let mut handles = handles.iter().copied().collect::<Vec<_>>();
            handles.sort_unstable_by_key(|handle| handle.value());
            handles
                .into_iter()
                .filter_map(|handle| doc.get_entity(handle))
                .filter_map(piece)
                .collect()
        }
        // The pieces share the object's owner: read that space or block only. An
        // object without an owner is in no block's list, so its pieces are looked
        // for among every entity.
        None if owner.is_null() => doc.entities().filter_map(piece).collect(),
        None => doc
            .block_records
            .iter()
            .filter(|record| record.handle == owner)
            .flat_map(|record| record.entity_handles.iter())
            .filter_map(|handle| doc.get_entity(*handle))
            .filter_map(piece)
            .collect(),
    }
}

/// Whether the piece `part` on `layer` is out of its object's reach: the layer is
/// locked and is not the layer the part is drawn on. A piece is regenerated and
/// erased with its object even on a locked layer of its own, but a piece the
/// engineer moved to another layer (office standards) and locked there is theirs to
/// release.
pub(crate) fn piece_is_held(source: &impl structural::RecordSource, handle: Handle) -> bool {
    let doc = source.structural_document();
    let Some(entity) = doc.get_entity(handle) else {
        return false;
    };
    let common = entity.common();
    source.structural_entity_locked(handle)
        && !matches!(
            StructRecord::read(doc, handle),
            Ok(Some(StructRecord::Piece { part, .. }))
                if structural::record::is_piece_layer(&common.layer, part)
        )
}

/// The drawing-only pieces that belong to `object`, of any part: the entities in the
/// object's owner whose piece record names it, on whatever layer they sit on (a
/// piece moved to another layer by office standards stays a piece, so a
/// regeneration replaces it instead of adding a second set). A piece on a locked
/// layer other than its own is left out, so it is neither erased nor rewritten;
/// see [`held_pieces_of`].
pub(crate) fn pieces_of(source: &impl structural::RecordSource, object: Handle) -> Vec<Handle> {
    piece_records(source, object)
        .into_iter()
        .filter(|(handle, _, _)| !piece_is_held(source, *handle))
        .map(|(handle, _, _)| handle)
        .collect()
}

/// The pieces of `object` that a regeneration leaves where they are because they sit
/// on a locked layer other than their own, as (piece, layer).
pub(crate) fn held_pieces_of(
    source: &impl structural::RecordSource,
    object: Handle,
) -> Vec<(Handle, String)> {
    piece_records(source, object)
        .into_iter()
        .filter(|(handle, _, _)| piece_is_held(source, *handle))
        .map(|(handle, _, layer)| (handle, layer))
        .collect()
}

/// The outline is symmetric about the column's own axes, so a reflection (a
/// negative scale or a -Z normal from MIRROR) draws the same rectangle at the
/// rotation of the transformed X axis; only a tilted normal is refused.
pub(crate) fn check_insert_transform(insert: &Insert) -> Result<(), StructError> {
    if insert.normal.x != 0.0
        || insert.normal.y != 0.0
        || !insert.normal.z.is_finite()
        || insert.normal.z == 0.0
        || !insert.x_scale().is_finite()
        || !insert.y_scale().is_finite()
        || !insert.z_scale().is_finite()
    {
        return Err(StructError::Polygon(format!(
            "Column {}: a tilted normal or a non-finite scale is not supported.",
            structural::model::tag(insert.common.handle)
        )));
    }
    Ok(())
}

/// A record change switches the same INSERT to the nominal size/state definition.
/// Read from the drawing, nothing written. Other records regenerate nothing here.
pub(crate) fn plan_regenerate(
    source: &impl structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Vec<(Handle, EntityType)>, StructError> {
    let doc = source.structural_document();
    let StructRecord::Object(StructKind::Column {
        width_cm,
        depth_cm,
        state,
        ..
    }) = record
    else {
        return Ok(Vec::new());
    };
    let mut insert = match doc.get_entity(handle) {
        Some(EntityType::Insert(insert)) => insert.clone(),
        _ => return Err(StructError::NotARectangle),
    };
    check_insert_transform(&insert)?;
    cm_to_drawing(doc, *width_cm)?;
    cm_to_drawing(doc, *depth_cm)?;
    let reflected = insert.normal.z < 0.0
        || insert.x_scale() < 0.0
        || insert.y_scale() < 0.0
        || insert.z_scale() < 0.0;
    if reflected {
        // Re-express the pose for normal +Z and scale 1: the world centre and
        // the angle of the transformed X axis (the outline is symmetric).
        let transform = insert.get_transform();
        let origin = transform.apply(Vector3::ZERO);
        let x = transform.apply(Vector3::new(1.0, 0.0, 0.0)) - origin;
        if ![origin.x, origin.y, origin.z, x.x, x.y].iter().all(|v| v.is_finite())
            || (x.x == 0.0 && x.y == 0.0)
        {
            return Err(StructError::Malformed);
        }
        insert.insert_point = origin;
        insert.rotation = x.y.atan2(x.x);
    }
    insert.block_name = block_name(*width_cm, *depth_cm, *state);
    insert.normal = Vector3::new(0.0, 0.0, 1.0);
    insert.set_x_scale(1.0);
    insert.set_y_scale(1.0);
    insert.set_z_scale(1.0);
    record.write_xdata(&mut insert.common.extended_data)?;
    Ok(vec![(handle, EntityType::Insert(insert))])
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Centre,
    Width,
    Depth,
    Angle,
    BasePoint,
    State,
    Convert,
}

#[derive(Clone, Copy)]
enum SizeField {
    Width,
    Depth,
}

impl SizeField {
    fn name(self) -> &'static str {
        match self {
            Self::Width => "Width",
            Self::Depth => "Depth",
        }
    }
}

/// The step an option keyword opens, from the Centre prompt.
fn option_step(text: &str) -> Option<Step> {
    match text.to_ascii_uppercase().as_str() {
        "W" | "WIDTH" => Some(Step::Width),
        "D" | "DEPTH" => Some(Step::Depth),
        "A" | "ANGLE" => Some(Step::Angle),
        "B" | "BASE" | "BASEPOINT" => Some(Step::BasePoint),
        "S" | "STATE" => Some(Step::State),
        "C" | "CONVERT" => Some(Step::Convert),
        _ => None,
    }
}

/// The COLUMN tool: places columns by centre point, or converts closed
/// rectangles picked from the drawing.
pub struct ColumnCommand {
    pub(crate) style: structural::style::StructStyle,
    step: Step,
    ribbon_step: Option<Step>,
    settings: ColumnSettings,
    /// The drawing's INSUNITS, handed in before each input (see `set_insunits`).
    insunits: i16,
    plane: WorkingPlane,
    cursor: Option<DVec3>,
    selection: Vec<SelectionEntity>,
    chosen: Vec<Handle>,
    preview: RefCell<Option<ColumnPreview>>,
}

struct ColumnPreview {
    insunits: i16,
    width_cm: f64,
    depth_cm: f64,
    state: ColumnState,
    style: structural::style::StructStyle,
    entities: Vec<EntityType>,
}

impl ColumnCommand {
    /// A COLUMN that draws with `settings` in a drawing whose INSUNITS is
    /// `insunits`. A unitless drawing is refused when a column would be placed.
    pub fn new(settings: ColumnSettings, insunits: i16) -> Self {
        Self {
            step: Step::Centre,
            ribbon_step: None,
            style: structural::style::StructStyle::default(),
            settings,
            insunits,
            plane: WorkingPlane::default(),
            cursor: None,
            selection: Vec::new(),
            chosen: Vec::new(),
            preview: RefCell::new(None),
        }
    }

    /// The column placed with its active base point at `picked` (plane-local),
    /// with the current settings, in the drawing's units as they are now.
    fn placed(&self, picked: DVec3) -> Result<StructuralCommit, String> {
        let settings = self.settings;
        let angle = settings.angle_deg.to_radians();
        let width =
            cm_to_drawing_for(self.insunits, settings.width_cm).map_err(|e| e.to_string())?;
        let depth =
            cm_to_drawing_for(self.insunits, settings.depth_cm).map_err(|e| e.to_string())?;
        if !picked.is_finite() || !angle.is_finite() {
            return Err(StructError::Malformed.to_string());
        }
        let (fx, fy) = settings.base_point.normalized_offset();
        let along = DVec2::new(angle.cos(), angle.sin());
        let across = DVec2::new(-angle.sin(), angle.cos());
        let anchor_offset = along * (fx * width) + across * (fy * depth);
        let centre = DVec3::new(
            picked.x - anchor_offset.x,
            picked.y - anchor_offset.y,
            picked.z,
        );
        if !centre.is_finite() {
            return Err(StructError::Malformed.to_string());
        }
        let kind = StructKind::Column {
            width_cm: settings.width_cm,
            depth_cm: settings.depth_cm,
            state: settings.state,
            rebar: None,
        };
        let mut insert = Insert::new(
            block_name(settings.width_cm, settings.depth_cm, settings.state),
            Vector3::new(centre.x, centre.y, centre.z),
        );
        insert.rotation = angle;
        insert.common.layer = structural::layer_for(&kind);
        StructRecord::Object(kind)
            .write_xdata(&mut insert.common.extended_data)
            .map_err(|e| e.to_string())?;
        let mut object = self.plane.place_entity(EntityType::Insert(insert));
        let EntityType::Insert(insert) = &mut object else {
            return Err(StructError::Malformed.to_string());
        };
        if ![
            insert.insert_point.x,
            insert.insert_point.y,
            insert.insert_point.z,
            insert.normal.x,
            insert.normal.y,
            insert.normal.z,
            insert.rotation,
        ]
        .iter()
        .all(|v| v.is_finite())
        {
            return Err(StructError::Malformed.to_string());
        }
        insert.set_x_scale(1.0);
        insert.set_y_scale(1.0);
        insert.set_z_scale(1.0);
        Ok(StructuralCommit {
            object,
            replaces: None,
            pieces: Vec::new(),
        })
    }

    /// Preview the same INSERT against its nominal definition before first use.
    fn preview_definition(&self, pt: DVec3) -> Result<(Ref<'_, Vec<EntityType>>, EntityType), String> {
        let commit = self.placed(self.plane.to_local(pt))?;
        let reusable = self.preview.borrow().as_ref().is_some_and(|preview| {
            preview.insunits == self.insunits
                && preview.width_cm == self.settings.width_cm
                && preview.depth_cm == self.settings.depth_cm
                && preview.state == self.settings.state
                && preview.style == self.style
        });
        if !reusable {
            let entities = definition_entities(
                self.insunits,
                self.settings.width_cm,
                self.settings.depth_cm,
                self.settings.state,
                &self.style,
            )
            .map_err(|error| error.to_string())?;
            *self.preview.borrow_mut() = Some(ColumnPreview {
                insunits: self.insunits,
                width_cm: self.settings.width_cm,
                depth_cm: self.settings.depth_cm,
                state: self.settings.state,
                style: self.style.clone(),
                entities,
            });
        }
        let entities = Ref::filter_map(self.preview.borrow(), |preview| {
            preview.as_ref().map(|p| &p.entities)
        })
        .map_err(|_| StructError::Malformed.to_string())?;
        Ok((entities, commit.object))
    }

    fn centre_prompt(&self) -> String {
        format!(
            "Column {}x{} {}, angle {}, base {}. Specify insertion point or [Width/Depth/Angle/BasePoint/State/Convert]:",
            size_text(self.settings.width_cm),
            size_text(self.settings.depth_cm),
            self.settings.state.label(),
            size_text(self.settings.angle_deg),
            self.settings.base_point.label(),
        )
    }

    /// A typed `WxD` size in centimetres at the Centre prompt (`40x80`, `40*80`, `٤٠×٨٠`), read
    /// by the one size reader ([`parse_size`]).
    fn size_entry(&mut self, text: &str) -> CmdResult {
        let Some([width, depth]) = parse_size(text) else {
            return CmdResult::ReportError(
                "Type the column size as width x depth in centimetres, for example 40x80, or an option."
                    .to_owned(),
            );
        };
        // A number is range checked as every typed size is; a side that is not a number is
        // refused in `parse_cm`'s own words, which name it as typed.
        let side_cm = |name: &'static str, side: Result<f64, String>| match side {
            Ok(value) => checked_size(name, value).map_err(|error| error.to_string()),
            Err(typed) => parse_cm(name, &typed),
        };
        match (side_cm("Width", width), side_cm("Depth", depth)) {
            (Ok(width_cm), Ok(depth_cm)) => {
                match self
                    .fits_drawing(width_cm)
                    .and_then(|()| self.fits_drawing(depth_cm))
                {
                    Ok(()) => {
                        self.settings.width_cm = width_cm;
                        self.settings.depth_cm = depth_cm;
                        CmdResult::NeedPoint
                    }
                    Err(message) => CmdResult::ReportError(message),
                }
            }
            (Err(message), _) | (_, Err(message)) => CmdResult::ReportError(message),
        }
    }

    /// Whether a size of `cm` centimetres fits this drawing: a size whose drawing
    /// length overflows, or a drawing without units, is refused when it is typed.
    fn fits_drawing(&self, cm: f64) -> Result<(), String> {
        cm_to_drawing_for(self.insunits, cm)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    fn size_value(&mut self, text: &str, field: SizeField) -> CmdResult {
        match parse_cm(field.name(), text) {
            Ok(value) => {
                if let Err(message) = self.fits_drawing(value) {
                    return CmdResult::ReportError(message);
                }
                match field {
                    SizeField::Width => self.settings.width_cm = value,
                    SizeField::Depth => self.settings.depth_cm = value,
                }
                self.step = Step::Centre;
                CmdResult::NeedPoint
            }
            Err(message) => CmdResult::ReportError(message),
        }
    }

    fn angle_value(&mut self, text: &str) -> CmdResult {
        match parse_number(text) {
            Some(angle) => {
                self.settings.angle_deg = angle;
                self.step = Step::Centre;
                CmdResult::NeedPoint
            }
            None => CmdResult::ReportError(format!(
                "Angle must be a number of degrees (got \"{}\").",
                text.trim()
            )),
        }
    }

    fn base_point_value(&mut self, text: &str) -> CmdResult {
        match ColumnBasePoint::parse(text) {
            Some(base_point) => {
                self.settings.base_point = base_point;
                self.step = Step::Centre;
                CmdResult::NeedPoint
            }
            None => CmdResult::ReportError(format!(
                "\"{}\" is not a column base point: Center, TL, TC, TR, ML, MR, BL, BC or BR.",
                text.trim()
            )),
        }
    }

    fn state_value(&mut self, text: &str) -> CmdResult {
        let typed = text.trim();
        let found = ColumnState::ALL.iter().copied().find(|state| {
            state.label().eq_ignore_ascii_case(typed)
                || (typed.len() == 1 && state.label()[..1].eq_ignore_ascii_case(typed))
        });
        match found {
            Some(state) => {
                self.settings.state = state;
                self.step = Step::Centre;
                CmdResult::NeedPoint
            }
            None => CmdResult::ReportError(format!(
                "\"{typed}\" is not a column state: Continuous, Stopped, Planted or Rotated."
            )),
        }
    }

    /// Converts the picked rectangles, one undo step for the batch.
    fn finish_convert(&mut self) -> CmdResult {
        self.step = Step::Centre;
        let chosen = std::mem::take(&mut self.chosen);
        let selection = std::mem::take(&mut self.selection);
        if chosen.is_empty() {
            return CmdResult::NeedPoint;
        }
        let state = self.settings.state;
        let insunits = self.insunits;
        let mut adjustments: Vec<Adjustment> = Vec::new();
        let mut conversion = convert_selection(&selection, &chosen, |handle, poly, rectangle| {
            converted_column(Some(handle), rectangle, poly, state, insunits, &mut adjustments)
        });
        let note = match (adjusted_note(&adjustments), conversion.skipped_note()) {
            (Some(adjusted), Some(skipped)) => Some(format!("{adjusted} {skipped}")),
            (adjusted, skipped) => adjusted.or(skipped),
        };
        if conversion.commits.is_empty() {
            return CmdResult::ReportError(
                note.unwrap_or_else(|| "No closed rectangle was selected.".to_owned()),
            );
        }
        for commit in &mut conversion.commits {
            if let Err(message) = self.style.apply_commit(commit, self.insunits) {
                return CmdResult::ReportError(message);
            }
        }
        let result = CmdResult::CommitStructural(conversion.commits);
        match note {
            Some(note) => CmdResult::Noted {
                result: Box::new(result),
                note,
            },
            None => result,
        }
    }
}

impl CadCommand for ColumnCommand {
    fn set_structure_style(&mut self, style: &structural::style::StructStyle) {
        self.style = style.clone();
    }

    fn structure_panel(&self) -> Option<super::ribbon::StructurePanel> {
        let mut panel = super::ribbon::StructurePanel::of(&StructKind::Column {
            width_cm: self.settings.width_cm,
            depth_cm: self.settings.depth_cm,
            state: self.settings.state,
            rebar: None,
        })?;
        panel.creating = true;
        panel.angle = Some(self.settings.angle_deg);
        panel.column_base_point = Some(self.settings.base_point);
        Some(panel)
    }

    fn structure_control_keys(
        &mut self,
        control: &super::ribbon::StructureControl,
    ) -> Option<Vec<String>> {
        let keys = control.keys(super::ribbon::StructureKind::Column)?;
        self.ribbon_step = Some(self.step);
        self.step = Step::Centre;
        Some(keys)
    }

    fn finish_structure_control(&mut self) {
        if let Some(step) = self.ribbon_step.take() {
            self.step = step;
        }
    }

    fn name(&self) -> &'static str {
        "COLUMN"
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn set_insunits(&mut self, insunits: i16) {
        self.insunits = insunits;
    }

    fn column_settings_setting(&self) -> Option<ColumnSettings> {
        Some(self.settings)
    }

    fn prompt(&self) -> String {
        match self.step {
            Step::Centre => self.centre_prompt(),
            Step::Width => format!(
                "Column  Specify width in cm <{}>:",
                size_text(self.settings.width_cm)
            ),
            Step::Depth => format!(
                "Column  Specify depth in cm <{}>:",
                size_text(self.settings.depth_cm)
            ),
            Step::Angle => format!(
                "Column  Specify angle in degrees <{}>:",
                size_text(self.settings.angle_deg)
            ),
            Step::BasePoint => format!(
                "Column  Specify base point [Center/TL/TC/TR/ML/MR/BL/BC/BR] <{}>:",
                self.settings.base_point.label()
            ),
            Step::State => format!(
                "Column  Specify state [Continuous/Stopped/Planted/Rotated] <{}>:",
                self.settings.state.label()
            ),
            Step::Convert => {
                "Column  Select closed rectangular polylines to convert, then press Enter:"
                    .to_owned()
            }
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Centre => vec![
                CmdOption::new("Width", "WIDTH"),
                CmdOption::new("Depth", "DEPTH"),
                CmdOption::new("Angle", "ANGLE"),
                CmdOption::new("BasePoint", "BASEPOINT"),
                CmdOption::new("State", "STATE"),
                CmdOption::new("Convert", "CONVERT"),
            ],
            Step::BasePoint => ColumnBasePoint::ALL
                .iter()
                .map(|bp| CmdOption::new(bp.label(), &bp.label().to_ascii_uppercase()))
                .collect(),
            Step::State => ColumnState::ALL
                .iter()
                .map(|state| CmdOption::new(state.label(), &state.label().to_ascii_uppercase()))
                .collect(),
            _ => Vec::new(),
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        self.step == Step::Centre
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            Step::Centre | Step::Convert => InputKind::Point,
            _ => InputKind::SingleToken,
        }
    }

    fn dyn_field(&self) -> DynField {
        match self.step {
            Step::Centre | Step::Convert => DynField::Point,
            Step::Angle => DynField::Angle,
            _ => DynField::Scalar,
        }
    }

    fn dyn_spec(&self) -> Option<DynSpec> {
        if self.step != Step::Centre {
            return None;
        }
        Some(DynSpec {
            anchor: DynAnchor::Absolute,
            fields: vec![DynFieldSpec::new(DynRole::X), DynFieldSpec::new(DynRole::Y)],
            guide: DynGuide::None,
            ref_point: None,
        })
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let raw = text.trim();
        let result = match self.step {
            Step::Centre => match option_step(raw) {
                Some(step) => {
                    self.step = step;
                    CmdResult::NeedPoint
                }
                None => self.size_entry(raw),
            },
            Step::Width => self.size_value(raw, SizeField::Width),
            Step::Depth => self.size_value(raw, SizeField::Depth),
            Step::Angle => self.angle_value(raw),
            Step::BasePoint => self.base_point_value(raw),
            Step::State => self.state_value(raw),
            Step::Convert => return None,
        };
        Some(result)
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        match self.step {
            Step::Centre => match self.placed(self.plane.to_local(pt)) {
                Ok(commit) => CmdResult::CommitStructural(vec![commit]),
                Err(message) => CmdResult::ReportError(message),
            },
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Centre => CmdResult::Cancel,
            Step::Convert => self.finish_convert(),
            _ => {
                self.step = Step::Centre;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Centre => CmdResult::Cancel,
            _ => {
                self.step = Step::Centre;
                self.chosen.clear();
                CmdResult::NeedPoint
            }
        }
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.cursor = Some(pt);
        None
    }

    fn on_preview_wires(&mut self, pt: DVec3) -> Vec<WireModel> {
        self.cursor = Some(pt);
        if self.step != Step::Centre {
            return Vec::new();
        }
        let Ok((entities, EntityType::Insert(insert))) = self.preview_definition(pt) else {
            return Vec::new();
        };
        let transform = insert.get_transform();
        let Some(EntityType::LwPolyline(poly)) = entities.first() else {
            return Vec::new();
        };
        let mut points = poly
            .vertices
            .iter()
            .map(|vertex| {
                let point = transform.apply(Vector3::new(
                    vertex.location.x,
                    vertex.location.y,
                    poly.elevation,
                ));
                [point.x, point.y, point.z]
            })
            .collect::<Vec<_>>();
        if points.iter().flatten().any(|value| !value.is_finite()) {
            return Vec::new();
        }
        if let Some(first) = points.first().copied() {
            points.push(first);
        }
        vec![WireModel::solid_f64(
            "preview_column".to_owned(),
            points,
            WireModel::PREVIEW,
            false,
        )]
    }

    fn hatch_preview_models(&self) -> Option<Vec<HatchModel>> {
        if self.step != Step::Centre {
            return None;
        }
        let cursor = self.cursor?;
        let (entities, entity) = self.preview_definition(cursor).ok()?;
        let EntityType::Insert(insert) = entity else {
            return None;
        };
        let transform = insert.get_transform();
        let model = entities.iter().find_map(|entity| {
            let EntityType::Hatch(hatch) = entity else {
                return None;
            };
            let mut hatch = hatch.clone();
            codec::Entity::apply_transform(&mut hatch, &transform);
            Scene::hatch_model_from_dxf(&hatch, WireModel::PREVIEW).map(|model| vec![model])
        });
        model
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Convert
    }

    fn selection_entities_exclude_locked(&self) -> bool {
        true
    }

    fn inject_selection_entities(&mut self, entities: Vec<SelectionEntity>) {
        self.selection = entities;
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.chosen = handles;
        CmdResult::NeedPoint
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::app::{Message, OpenCADStudio};

    pub(crate) fn draw(
        app: &mut OpenCADStudio,
        width_cm: f64,
        depth_cm: f64,
        state: ColumnState,
        centre: DVec3,
        angle_deg: f64,
    ) -> Handle {
        let before = app.active_scene_for_test()
            .document
            .entities()
            .map(|e| e.common().handle)
            .collect::<Vec<_>>();
        for text in [
            "COLUMN".to_owned(),
            format!("{}x{}", size_text(width_cm), size_text(depth_cm)),
            "A".to_owned(),
            angle_deg.to_string(),
            "S".to_owned(),
            state.label().to_owned(),
            format!("{},{},{}", centre.x, centre.y, centre.z),
            String::new(),
        ] {
            let _ = app.update(Message::CommandInput(text));
            let _ = app.update(Message::CommandSubmit);
        }
        let found = app
            .active_scene_for_test()
            .document
            .entities()
            .find_map(|e| {
                (!before.contains(&e.common().handle)
                    && matches!(e, EntityType::Insert(_))
                    && matches!(
                        StructRecord::from_xdata(&e.common().extended_data),
                        Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                    ))
                .then_some(e.common().handle)
            });
        found.unwrap_or_else(|| {
                panic!(
                    "COLUMN drew no INSERT: {:?}",
                    app.command_line_for_test()
                        .history
                        .iter()
                        .map(|line| line.text.clone())
                        .collect::<Vec<_>>()
                )
            })
    }

    pub(crate) fn outline(doc: &CadDocument, handle: Handle) -> LwPolyline {
        let entity = doc.get_entity(handle).expect("the column exists");
        let corners = column_outline(doc, entity)
            .expect("readable column definition")
            .expect("column INSERT");
        let mut poly = closed_polyline(&corners, 0.0);
        poly.common = entity.common().clone();
        poly
    }

    pub(crate) fn hatch(doc: &CadDocument, handle: Handle) -> (Handle, codec::entities::Hatch) {
        let Some(EntityType::Insert(insert)) = doc.get_entity(handle) else {
            panic!("column INSERT")
        };
        doc.entities_in_block(&insert.block_name)
            .find_map(|e| match e {
                EntityType::Hatch(hatch) => Some((hatch.common.handle, hatch.clone())),
                _ => None,
            })
            .expect("the definition has a hatch")
    }

    pub(crate) fn outline_handle(doc: &CadDocument, handle: Handle) -> Handle {
        let Some(EntityType::Insert(insert)) = doc.get_entity(handle) else {
            panic!("column INSERT")
        };
        doc.entities_in_block(&insert.block_name)
            .find(|e| matches!(e, EntityType::LwPolyline(_)))
            .expect("definition outline")
            .common()
            .handle
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::{Line as LineEntity, LwVertex as Vertex};
    use codec::types::Vector3;
    use codec::CadDocument;

    fn metres() -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        doc
    }

    fn millimetres() -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4;
        doc
    }

    fn rectangle_poly(corners: [(f64, f64); 4], closed: bool) -> LwPolyline {
        let mut poly = LwPolyline::new();
        poly.vertices = corners
            .iter()
            .map(|&(x, y)| Vertex::new(Vector2::new(x, y)))
            .collect();
        poly.is_closed = closed;
        poly
    }

    fn column_state(doc: &CadDocument, handle: Handle) -> Option<StructRecord> {
        StructRecord::read(doc, handle).ok().flatten()
    }

    /// A column of `width_cm` by `depth_cm` placed at the origin in `doc`.
    fn place_column(
        doc: &mut CadDocument,
        width_cm: f64,
        depth_cm: f64,
        state: ColumnState,
    ) -> (Handle, Handle) {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        std::mem::swap(&mut app.active_scene_for_test().document, doc);
        let object = test_support::draw(&mut app, width_cm, depth_cm, state, DVec3::ZERO, 0.0);
        let hatch = test_support::hatch(&app.active_scene_for_test().document, object).0;
        std::mem::swap(&mut app.active_scene_for_test().document, doc);
        (object, hatch)
    }

    fn place_wall(doc: &mut CadDocument) -> (Handle, Handle) {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        std::mem::swap(&mut app.active_scene_for_test().document, doc);
        for text in ["WALL", "0,0", "1,0", ""] {
            let _ = app.update(crate::app::Message::CommandInput(text.to_owned()));
            let _ = app.update(crate::app::Message::CommandSubmit);
        }
        let object = app.active_scene_for_test()
            .document
            .entities()
            .find_map(|e| {
                matches!(
                    StructRecord::from_xdata(&e.common().extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Wall { .. })))
                )
                .then_some(e.common().handle)
            })
            .expect("WALL drew a wall");
        let hatch = pieces_of(&app.active_scene_for_test().document, object)
            .into_iter()
            .find(|h| {
                matches!(
                    app.active_scene_for_test().document.get_entity(*h),
                    Some(EntityType::Hatch(_))
                )
            })
            .unwrap();
        std::mem::swap(&mut app.active_scene_for_test().document, doc);
        (object, hatch)
    }

    #[test]
    fn centimetres_are_drawing_units_in_metre_and_millimetre_drawings() {
        assert_eq!(cm_to_drawing(&metres(), 40.0), Ok(0.4));
        assert_eq!(cm_to_drawing(&millimetres(), 40.0), Ok(400.0));
        assert_eq!(metre_for(metres().header.insertion_units), Ok(1.0));
        assert_eq!(metre_for(millimetres().header.insertion_units), Ok(1000.0));
        assert_eq!(
            cm_to_drawing(&CadDocument::new(), 40.0),
            Err(StructError::UnitlessDrawing)
        );
    }

    #[test]
    fn outline_about_is_the_true_size_centred_on_the_point() {
        let corners = outline_about(DVec2::new(10.0, 20.0), DVec2::X, 0.4, 0.8);
        assert_eq!(
            corners,
            [
                DVec2::new(9.8, 19.6),
                DVec2::new(10.2, 19.6),
                DVec2::new(10.2, 20.4),
                DVec2::new(9.8, 20.4),
            ]
        );
    }

    #[test]
    fn a_rectangle_is_read_with_its_width_along_x() {
        // A 0.8 wide by 0.4 deep rectangle given with its long side vertical:
        // the width is the side nearer the X axis, and it points to +X.
        let poly = rectangle_poly([(0.0, 0.0), (0.0, 0.8), (-0.4, 0.8), (-0.4, 0.0)], true);
        let rectangle = read_rectangle(&poly).expect("a rectangle");
        assert!((rectangle.width - 0.4).abs() < 1.0e-12);
        assert!((rectangle.depth - 0.8).abs() < 1.0e-12);
        assert!(rectangle.corners[1].x >= rectangle.corners[0].x);
        assert!((rectangle.corners[1] - rectangle.corners[0]).y.abs() < 1.0e-12);

        // The same rectangle given as points, with or without a closing duplicate,
        // reads exactly as the polyline does; a fifth point that does not close is
        // not a rectangle.
        let points = positions(&poly);
        assert_eq!(read_rectangle_points(&points), Ok(rectangle));
        let mut closed = points.clone();
        closed.push(points[0]);
        assert_eq!(read_rectangle_points(&closed), Ok(rectangle));
        closed[4] = DVec2::new(-0.2, 0.0);
        assert_eq!(read_rectangle_points(&closed), Err("not a rectangle"));
    }

    #[test]
    fn an_open_polyline_that_repeats_its_first_vertex_is_a_closed_rectangle() {
        let poly = rectangle_poly([(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (0.0, 1.0)], false);
        let mut open = poly.clone();
        open.vertices.push(Vertex::new(Vector2::new(0.0, 0.0)));
        assert!(
            read_rectangle(&poly).is_err(),
            "an open polyline is refused"
        );
        let rectangle = read_rectangle(&open).expect("a repeated closing vertex closes it");
        assert_eq!(rectangle.width, 2.0);
        assert_eq!(rectangle.depth, 1.0);
    }

    #[test]
    fn a_non_rectangle_is_refused_with_its_reason() {
        let skewed = rectangle_poly([(0.0, 0.0), (2.0, 0.0), (3.0, 1.0), (1.0, 1.0)], true);
        assert_eq!(read_rectangle(&skewed), Err("not a rectangle"));
        let triangle = rectangle_poly([(0.0, 0.0), (2.0, 0.0), (1.0, 1.0), (1.0, 1.0)], true);
        assert_eq!(read_rectangle(&triangle), Err("not a rectangle"));
        let mut arc = rectangle_poly([(0.0, 0.0), (2.0, 0.0), (2.0, 1.0), (0.0, 1.0)], true);
        arc.vertices[0].bulge = 0.5;
        assert_eq!(read_rectangle(&arc), Err("not a rectangle"));
    }

    #[test]
    fn a_column_commit_carries_its_record_and_state_hatch() {
        let mut doc = metres();
        let (object, hatch) = place_column(&mut doc, 40.0, 80.0, ColumnState::Rotated);
        let Some(EntityType::Insert(insert)) = doc.get_entity(object) else {
            panic!("column INSERT")
        };
        assert_eq!(insert.common.layer, "STR COL");
        assert_eq!(insert.block_name, "STR COL 40x80 ROTATED");
        assert_eq!(
            column_state(&doc, object),
            Some(StructRecord::Object(StructKind::Column {
                width_cm: 40.0,
                depth_cm: 80.0,
                state: ColumnState::Rotated,
                rebar: None,
            }))
        );
        assert_eq!(column_state(&doc, hatch), None);
        assert!(pieces_of(&doc, object).is_empty());
    }

    #[test]
    fn the_state_hatch_pattern_and_spacing_follow_the_state_in_both_drawings() {
        // The definition lines of a hatch are the stored offsets; the spacing is the
        // distance between neighbouring lines of one family.
        fn spacing(line: &codec::entities::HatchPatternLine) -> f64 {
            let (sin, cos) = line.angle.sin_cos();
            (line.offset.x * -sin + line.offset.y * cos).abs()
        }
        let cases = [
            (ColumnState::Continuous, "ANSI31", false, 0.125, 1.0),
            (ColumnState::Stopped, "ANSI37", false, 0.125, 1.0),
            (ColumnState::Planted, "SOLID", true, 0.0, 1.0),
            (ColumnState::Rotated, "SQUARE", false, 0.1875, 1.0),
        ];
        for (state, name, solid, metres_spacing, _) in cases {
            for (mut doc, metre) in [(metres(), 1.0), (millimetres(), 1000.0)] {
                let (object, _) = place_column(&mut doc, 40.0, 80.0, state);
                let hatch = doc
                    .entities()
                    .find_map(|entity| match entity {
                        EntityType::Hatch(hatch) => Some(hatch.clone()),
                        _ => None,
                    })
                    .expect("the state hatch is in the drawing");
                assert_eq!(hatch.pattern.name, name, "{state:?} pattern");
                assert_eq!(hatch.is_solid, solid, "{state:?} solid");
                assert!(hatch.is_associative, "the hatch is associative");
                assert_eq!(
                    hatch.paths[0].boundary_handles,
                    vec![test_support::outline_handle(&doc, object)]
                );
                if !solid {
                    let expected = metres_spacing * metre;
                    for line in &hatch.pattern.lines {
                        let actual = spacing(line);
                        assert!(
                            (actual - expected).abs() <= 1.0e-9 * expected,
                            "{state:?} spacing {actual} != {expected} (unit {metre})"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn a_size_change_rebuilds_the_rectangle_about_its_centre() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        app.active_scene_for_test().document.header.insertion_units = 6;
        let object = test_support::draw(
            &mut app,
            40.0,
            80.0,
            ColumnState::Continuous,
            DVec3::new(10.0, 20.0, 0.0),
            0.0,
        );
        app.active_scene_for_test().select_entities(&[object]);
        app.set_properties_source_for_test(vec![object]);
        for (field, value) in [("struct_width", "50"), ("struct_depth", "30")] {
            let _ = app.update(crate::app::Message::PropGeomInput {
                field,
                value: value.to_owned(),
            });
            let _ = app.update(crate::app::Message::PropGeomCommit(field));
        }
        let doc = &app.active_scene_for_test().document;
        let points = positions(&test_support::outline(doc, object));
        // Centre (10,20); 50x30 cm gives half sizes .25 and .15 metres.
        assert_eq!(
            points,
            vec![
                DVec2::new(9.75, 19.85),
                DVec2::new(10.25, 19.85),
                DVec2::new(10.25, 20.15),
                DVec2::new(9.75, 20.15)
            ]
        );
        let Some(EntityType::Insert(insert)) = doc.get_entity(object) else {
            panic!("same INSERT handle")
        };
        assert_eq!(insert.block_name, "STR COL 50x30 CONTINUOUS");
        let (_, hatch) = test_support::hatch(doc, object);
        let codec::entities::BoundaryEdge::Polyline(edge) = &hatch.paths[0].edges[0] else {
            panic!("polyline boundary")
        };
        assert_eq!(edge.vertices.len(), 4);
        assert!(((edge.vertices[1] - edge.vertices[0]).length() - 0.5).abs() < 1e-12);
    }

    #[test]
    fn a_state_change_rebuilds_the_hatch_pattern_and_keeps_its_link() {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        app.active_scene_for_test().document.header.insertion_units = 6;
        let object = test_support::draw(
            &mut app,
            40.0,
            80.0,
            ColumnState::Continuous,
            DVec3::ZERO,
            0.0,
        );
        app.active_scene_for_test().select_entities(&[object]);
        app.set_properties_source_for_test(vec![object]);
        let _ = app.update(crate::app::Message::PropGeomChoiceChanged {
            field: "struct_state",
            value: "Planted".to_owned(),
        });
        let doc = &app.active_scene_for_test().document;
        let Some(EntityType::Insert(insert)) = doc.get_entity(object) else {
            panic!("same INSERT handle")
        };
        assert_eq!(insert.block_name, "STR COL 40x80 PLANTED");
        let (_, hatch) = test_support::hatch(doc, object);
        assert!(hatch.is_solid);
        assert!(hatch.is_associative);
        let outline = doc
            .entities_in_block(&insert.block_name)
            .find(|e| matches!(e, EntityType::LwPolyline(_)))
            .unwrap()
            .common()
            .handle;
        assert_eq!(hatch.paths[0].boundary_handles, vec![outline]);
        assert!(pieces_of(doc, object).is_empty());
    }

    #[test]
    fn a_non_column_record_needs_no_regeneration() {
        let mut doc = metres();
        let line = doc
            .add_entity(EntityType::Line(LineEntity::from_points(
                Vector3::ZERO,
                Vector3::new(1.0, 0.0, 0.0),
            )))
            .unwrap();
        let record = StructRecord::Object(StructKind::Opening);
        assert_eq!(plan_regenerate(&doc, line, &record), Ok(Vec::new()));
    }

    #[test]
    fn the_settings_default_to_30_by_60_continuous_at_zero() {
        assert_eq!(
            ColumnSettings::DEFAULT,
            ColumnSettings {
                width_cm: 30.0,
                depth_cm: 60.0,
                angle_deg: 0.0,
                state: ColumnState::Continuous,
            }
        );
    }

    #[test]
    fn a_pieces_of_lookup_finds_only_the_pieces_of_its_object() {
        let mut doc = metres();
        let (object, hatch) = place_wall(&mut doc);
        let other = doc
            .add_entity(EntityType::Line(LineEntity::from_points(
                Vector3::ZERO,
                Vector3::new(1.0, 0.0, 0.0),
            )))
            .unwrap();
        assert!(pieces_of(&doc, object).contains(&hatch));
        assert_eq!(pieces_of(&doc, object).len(), 2);
        assert!(pieces_of(&doc, other).is_empty());
        assert_eq!(column_state(&doc, hatch).is_some(), true);
    }

    /// COLUMN Convert, through the command, on the closed rectangle `corners` of a
    /// metre drawing. Returns what the command answers at Enter.
    fn convert_rectangle(corners: [(f64, f64); 4]) -> crate::app::OpenCADStudio {
        let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
        app.active_scene_for_test().document.header.insertion_units = 6;
        let source = app.active_scene_for_test()
            .add_entity(EntityType::LwPolyline(rectangle_poly(corners, true)));
        for text in ["COLUMN", "CONVERT"] {
            let _ = app.update(crate::app::Message::CommandInput(text.to_owned()));
            let _ = app.update(crate::app::Message::CommandSubmit);
        }
        let _ = app.feed_command_for_test(crate::command::StepInput::SelectionComplete(vec![source]));
        let _ = app.update(crate::app::Message::CommandSubmit);
        app
    }

    /// The commits and the note of a Convert that converted something.
    struct ConvertedColumn {
        insert: Insert,
        outline: EntityType,
    }

    fn committed(mut app: crate::app::OpenCADStudio) -> (Vec<ConvertedColumn>, Option<String>) {
        let doc = &app.active_scene_for_test().document;
        let columns = doc
            .entities()
            .filter_map(|entity| {
                let EntityType::Insert(insert) = entity else {
                    return None;
                };
                if !matches!(
                    StructRecord::from_xdata(&insert.common.extended_data),
                    Ok(Some(StructRecord::Object(StructKind::Column { .. })))
                ) {
                    return None;
                }
                Some(ConvertedColumn {
                    insert: insert.clone(),
                    outline: EntityType::LwPolyline(test_support::outline(
                        doc,
                        insert.common.handle,
                    )),
                })
            })
            .collect();
        let note = app.command_line_for_test()
            .history
            .iter()
            .find(|line| line.text.contains(" adjusted to the nearest "))
            .map(|line| line.text.clone());
        (columns, note)
    }

    #[test]
    fn convert_stores_the_whole_tenth_a_noisy_measured_rectangle_stands_at() {
        // The measured width differs from nominal by 0.00000034191544 cm.
        let width = 35.000_000_341_915_44 / 100.0;
        let (columns, note) = committed(convert_rectangle([
            (0.0, 0.0),
            (width, 0.0),
            (width, 0.7),
            (0.0, 0.7),
        ]));
        assert_eq!(note, None);
        assert_eq!(columns[0].insert.block_name, "STR COL 35x70 CONTINUOUS");
        assert_eq!(
            StructRecord::from_xdata(&columns[0].insert.common.extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 35.0,
                depth_cm: 70.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
        let EntityType::LwPolyline(poly) = &columns[0].outline else {
            panic!("world outline")
        };
        let tolerance = cm_to_drawing_for(6, structural::record::MEASURED_NOISE_CM).unwrap();
        assert!((poly.vertices[1].location.x - width).abs() <= tolerance);
        assert_eq!(poly.common.layer, "STR COL");
    }

    #[test]
    fn convert_rounds_a_rectangle_off_the_tenth_step_and_rebuilds_it_about_its_centre() {
        // 29.97 x 60.04 cm: the nearest tenths are 30 x 60.
        let (commits, note) = committed(convert_rectangle([
            (0.0, 0.0),
            (0.2997, 0.0),
            (0.2997, 0.6004),
            (0.0, 0.6004),
        ]));
        let EntityType::LwPolyline(poly) = &commits[0].outline else {
            panic!("the object is a polyline");
        };
        assert_eq!(
            StructRecord::from_xdata(&poly.common.extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 30.0,
                depth_cm: 60.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
        assert_eq!(poly.common.layer, "STR COL");
        let expected = outline_about(DVec2::new(0.14985, 0.3002), DVec2::X, 0.3, 0.6);
        for (vertex, corner) in poly.vertices.iter().zip(expected) {
            assert!(
                (vertex.location.x - corner.x).abs() < 1.0e-12
                    && (vertex.location.y - corner.y).abs() < 1.0e-12,
                "{:?} != {corner:?}",
                vertex.location
            );
        }
        assert_eq!(
            note.as_deref(),
            Some("1 column adjusted to the nearest 0.1 cm (29.97x60.04 -> 30x60 cm at (0.15, 0.30)).")
        );
    }

    #[test]
    fn convert_rebuilds_a_rotated_rectangle_along_the_same_direction() {
        let angle = 30.0_f64.to_radians();
        let along = DVec2::new(angle.cos(), angle.sin());
        let centre = DVec2::new(12.34, -5.6);
        let drawn = outline_about(centre, along, 0.2997, 0.6004);
        let (commits, note) = committed(convert_rectangle(std::array::from_fn(|k| {
            (drawn[k].x, drawn[k].y)
        })));
        let EntityType::LwPolyline(poly) = &commits[0].outline else {
            panic!("the object is a polyline");
        };
        let expected = outline_about(centre, along, 0.3, 0.6);
        for (vertex, corner) in poly.vertices.iter().zip(expected) {
            assert!(
                (vertex.location.x - corner.x).abs() < 1.0e-12
                    && (vertex.location.y - corner.y).abs() < 1.0e-12,
                "{:?} != {corner:?}",
                vertex.location
            );
        }
        assert!(note.is_some_and(|note| note.contains("29.97x60.04 -> 30x60 cm at (12.34, -5.60)")));
    }

    #[test]
    fn convert_adjusts_only_the_size_that_is_off_and_keeps_an_exact_rectangle_untouched() {
        let (commits, note) = committed(convert_rectangle([
            (0.0, 0.0),
            (0.2997, 0.0),
            (0.2997, 0.6),
            (0.0, 0.6),
        ]));
        assert_eq!(
            note.as_deref(),
            Some("1 column adjusted to the nearest 0.1 cm (29.97x60 -> 30x60 cm at (0.15, 0.30)).")
        );
        let EntityType::LwPolyline(poly) = &commits[0].outline else {
            panic!("the object is a polyline");
        };
        assert!((poly.vertices[2].location.y - poly.vertices[1].location.y - 0.6).abs() < 1.0e-12);

        // On the step: no note, and the drawn corners are kept as they are.
        let (commits, note) = committed(convert_rectangle([
            (0.0, 0.0),
            (0.4, 0.0),
            (0.4, 0.8),
            (0.0, 0.8),
        ]));
        assert_eq!(note, None);
        let EntityType::LwPolyline(poly) = &commits[0].outline else {
            panic!("the object is a polyline");
        };
        let drawn: Vec<(f64, f64)> = poly
            .vertices
            .iter()
            .map(|vertex| (vertex.location.x, vertex.location.y))
            .collect();
        assert_eq!(drawn, vec![(0.0, 0.0), (0.4, 0.0), (0.4, 0.8), (0.0, 0.8)]);
    }

    /// The signed area of a polygon: positive anticlockwise.
    fn signed_area(corners: &[DVec2]) -> f64 {
        (0..corners.len())
            .map(|k| corners[k].perp_dot(corners[(k + 1) % corners.len()]))
            .sum::<f64>()
            / 2.0
    }

    /// Converts the off-step rectangle `drawn` (29.97 x 60.04 cm) and checks that the
    /// result is an exact rectangle at the nearest tenths with the centre, the direction of the
    /// width and the winding of the rectangle Convert reads it as.
    fn assert_rebuilt_exactly(drawn: [(f64, f64); 4]) {
        let read = read_rectangle(&rectangle_poly(drawn, true)).expect("a rectangle");
        let (commits, note) = committed(convert_rectangle(drawn));
        assert!(note.is_some(), "the rebuild is reported");
        let EntityType::LwPolyline(poly) = &commits[0].outline else {
            panic!("the object is a polyline");
        };
        let corners = positions(poly);
        let sides: [DVec2; 4] = std::array::from_fn(|k| corners[(k + 1) % 4] - corners[k]);
        // The width is the side Convert reads first (the one nearer the X axis), at
        // the nearest 0.1 cm.
        let tenths = |length: f64| (length * 1000.0).round() / 1000.0;
        assert!(
            (sides[0].length() - tenths(read.width)).abs() < 1.0e-12,
            "{sides:?}"
        );
        assert!(
            (sides[1].length() - tenths(read.depth)).abs() < 1.0e-12,
            "{sides:?}"
        );
        for k in 0..4 {
            assert!(
                sides[k].dot(sides[(k + 1) % 4]).abs() < 1.0e-15,
                "a right angle at corner {k}: {sides:?}"
            );
        }
        assert!((sides[0] + sides[2]).length() < 1.0e-12, "opposite sides");
        let centre = corners.iter().fold(DVec2::ZERO, |sum, c| sum + *c) / 4.0;
        let read_centre = read.corners.iter().fold(DVec2::ZERO, |sum, c| sum + *c) / 4.0;
        assert!(
            (centre - read_centre).length() < 1.0e-12,
            "the centre is kept"
        );
        let direction = (read.corners[1] - read.corners[0]).normalize();
        assert!(
            (sides[0].normalize() - direction).length() < 1.0e-12,
            "the direction is kept"
        );
        assert_eq!(
            signed_area(&corners).signum(),
            1.0,
            "the nominal definition is anticlockwise"
        );
    }

    #[test]
    fn convert_rebuilds_a_clockwise_rectangle_exactly_with_its_winding() {
        let drawn = [(0.0, 0.0), (0.0, 0.6004), (0.2997, 0.6004), (0.2997, 0.0)];
        let corners: Vec<DVec2> = drawn.iter().map(|&(x, y)| DVec2::new(x, y)).collect();
        assert!(signed_area(&corners) < 0.0, "drawn clockwise");
        assert_rebuilt_exactly(drawn);
    }

    #[test]
    fn convert_rebuilds_a_rectangle_rotated_120_degrees_exactly() {
        let angle = 120.0_f64.to_radians();
        let drawn = outline_about(
            DVec2::new(-7.31, 4.2),
            DVec2::new(angle.cos(), angle.sin()),
            0.2997,
            0.6004,
        );
        assert_rebuilt_exactly(std::array::from_fn(|k| (drawn[k].x, drawn[k].y)));
        // The same rectangle drawn the other way round.
        assert_rebuilt_exactly(std::array::from_fn(|k| (drawn[3 - k].x, drawn[3 - k].y)));
    }

    #[test]
    fn convert_uses_the_nominal_block_for_drawing_noise_within_the_existing_tolerance() {
        // Source width 84.99997085712323 cm differs from 85 by 0.00002914287677 cm.
        // Centred canonicalisation moves each X corner by half that difference.
        let width = 84.999_970_857_123_23 / 100.0;
        let drawn = [
            (2.0, 3.0),
            (2.0 + width, 3.0),
            (2.0 + width, 3.4),
            (2.0, 3.4),
        ];
        let (commits, note) = committed(convert_rectangle(drawn));
        assert_eq!(note, None);
        let column = &commits[0];
        assert_eq!(column.insert.block_name, "STR COL 85x40 CONTINUOUS");
        assert_eq!(
            (
                column.insert.x_scale(),
                column.insert.y_scale(),
                column.insert.z_scale()
            ),
            (1.0, 1.0, 1.0)
        );
        assert_eq!(
            StructRecord::from_xdata(&column.insert.common.extended_data),
            Ok(Some(StructRecord::Object(StructKind::Column {
                width_cm: 85.0,
                depth_cm: 40.0,
                state: ColumnState::Continuous,
                rebar: None,
            })))
        );
        let EntityType::LwPolyline(poly) = &column.outline else {
            panic!("world outline")
        };
        let tolerance = cm_to_drawing_for(6, structural::record::MEASURED_NOISE_CM).unwrap();
        for (vertex, source) in poly.vertices.iter().zip(drawn) {
            assert!(
                DVec2::new(vertex.location.x - source.0, vertex.location.y - source.1).length()
                    <= tolerance
            );
        }
        let width = 84.998 / 100.0;
        let (_, note) = committed(convert_rectangle([
            (2.0, 3.0),
            (2.0 + width, 3.0),
            (2.0 + width, 3.4),
            (2.0, 3.4),
        ]));
        assert!(note.is_some_and(|note| note.contains("84.998x40 -> 85x40 cm")));
    }

    #[test]
    fn convert_adjusted_note_shows_the_first_few_changes_then_the_count() {
        let change = |width: f64| Adjustment {
            from: (width, 60.04),
            to: (width.round(), 60.0),
            at: DVec2::new(width, 1.0),
        };
        let note = adjusted_note(&[change(29.97), change(39.96), change(49.98), change(59.97)]);
        assert_eq!(
            note.as_deref(),
            Some("4 columns adjusted to the nearest 0.1 cm (29.97x60.04 -> 30x60 cm at (29.97, 1.00), 39.96x60.04 -> 40x60 cm at (39.96, 1.00), 49.98x60.04 -> 50x60 cm at (49.98, 1.00), and 1 more).")
        );
        assert_eq!(adjusted_note(&[]), None);
    }

    #[test]
    fn convert_still_skips_a_rectangle_out_of_the_size_range_naming_it() {
        let mut app = convert_rectangle([(0.0, 0.0), (15.0, 0.0), (15.0, 0.6), (0.0, 0.6)]);
        assert!(app.command_line_for_test().history.iter().any(|line| line
            .text
            .contains("with a measured width of 1500 cm, outside 1 to 1000 cm")));
        assert!(!app.active_scene_for_test()
            .document
            .entities()
            .any(|e| matches!(e, EntityType::Insert(_))));
    }

    /// A copy of `hatch` (a piece record naming the same parent) put in the
    /// drawing on `layer` and owned by `owner` (`None`: where the drawing puts it).
    fn copy_of_piece(
        doc: &mut CadDocument,
        hatch: Handle,
        layer: &str,
        owner: Option<Handle>,
    ) -> Handle {
        let Some(EntityType::Hatch(source)) = doc.get_entity(hatch) else {
            panic!("the piece is a hatch");
        };
        let mut copy = source.clone();
        copy.common.handle = Handle::NULL;
        copy.common.layer = layer.to_owned();
        if let Some(owner) = owner {
            copy.common.owner_handle = owner;
        } else {
            copy.common.owner_handle = Handle::NULL;
        }
        doc.add_entity(EntityType::Hatch(copy))
            .expect("the copy is added")
    }

    #[test]
    fn a_piece_is_found_on_any_layer_but_not_in_a_block_definition() {
        let mut doc = metres();
        let (object, hatch) = place_wall(&mut doc);
        assert_eq!(
            doc.get_entity(hatch).unwrap().common().layer,
            "STR COL HATCH",
            "a real piece sits on its piece layer"
        );
        // A piece the office standards moved to a layer of their own, and one on its
        // own layer written in another case: both stay pieces.
        let initial = pieces_of(&doc, object);
        let moved = copy_of_piece(&mut doc, hatch, "Office hatch", None);
        let shouted = copy_of_piece(&mut doc, hatch, "str col hatch", None);
        // An entity of a block definition that still carries the record.
        let mut definition = codec::tables::BlockRecord::new("STALE");
        definition.handle = doc.allocate_handle();
        let definition_handle = definition.handle;
        doc.block_records.add(definition).unwrap();
        let stale = copy_of_piece(&mut doc, hatch, "STR COL HATCH", Some(definition_handle));
        assert!(
            doc.entities_in_block("STALE")
                .any(|entity| entity.common().handle == stale),
            "the stale entity is in the block definition"
        );

        let mut found = pieces_of(&doc, object);
        found.sort_by_key(|handle| handle.value());
        let mut expected = initial;
        expected.extend([moved, shouted]);
        expected.sort_by_key(|handle| handle.value());
        assert_eq!(found, expected);
        assert!(!found.contains(&stale));
        assert!(held_pieces_of(&doc, object).is_empty());
    }

    #[test]
    fn a_piece_on_a_locked_layer_of_its_own_is_found_and_one_on_another_locked_layer_is_held() {
        let mut doc = metres();
        let (object, hatch) = place_wall(&mut doc);
        let initial = pieces_of(&doc, object);
        let moved = copy_of_piece(&mut doc, hatch, "Office hatch", None);
        for name in ["STR COL HATCH", "Office hatch"] {
            if doc.layers.get(name).is_none() {
                let mut layer = codec::tables::Layer::new(name);
                layer.handle = doc.allocate_handle();
                doc.layers.add(layer).unwrap();
            }
            doc.layers.get_mut(name).unwrap().lock();
        }
        assert_eq!(
            pieces_of(&doc, object),
            initial,
            "the piece on its own locked layer is still the object's"
        );
        assert_eq!(
            held_pieces_of(&doc, object),
            vec![(moved, "Office hatch".to_owned())]
        );
    }
}
