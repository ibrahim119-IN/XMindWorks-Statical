//! The SLAB tool and the slab object (S1-D, `plan/phases/S1.md`).
//!
//! A slab is a closed LWPOLYLINE on the layer its data names (`STR X-DIR`,
//! `STR SOLID 15`, ...) carrying its `TYREX_STRUCT` record. Its boundary is drawn
//! corner by corner, picked as the face that encloses a point among beam, wall
//! and column centrelines, made in every such face at once (`All`), or converted from a
//! closed polyline.
//!
//! A hollow block subtracts beam and wall bodies, columns and openings from its
//! region. Dropped and inverted beams, walls, columns and openings grow by the
//! slab's band; hidden beams and ribs under a wall keep their body width. Each remaining boundary is a solid-band
//! ring on `STR SOLID BAND`, and each remaining region has a hatch on `STR RIBS`.
//! Free slab edges have no band. Every slab adds a mark, a block insert centred
//! outside the openings: a solid or flat slab a SLAB-MARK circle with its thickness
//! in millimetres; a hollow slab a SLAB-MARK-HOLLOW circle split in three by a
//! horizontal diameter and a vertical radius down, the total thickness in its upper
//! half, the topping thickness in the lower right part and the rib depth (total less
//! topping) in the lower left part, all in millimetres.
//!
//! Pick carries a beam or wall that meets a column or member body into it; a
//! remaining free end reaches the first column or centreline ahead. The beam or
//! wall itself is never changed, and the carried stretch is never stored, drawn
//! or exported. Band cuts use only the supports as drawn.
//!
//! A boundary edge drawn along a beam or wall inside its width (on its outer
//! face, say) is measured from the centreline: the band lies where it would for
//! an edge drawn on the centreline, which is the inner face of the support plus
//! the slab's band width. The slab polyline itself is never moved by this; SLAB Convert moves it
//! only when asked to.
//!
//! `All` finds each closed face of the centrelines as Pick does, leaves out a column's
//! interior, a closed loop joined to nothing inside another face (a shaft) and a bay that
//! existing slabs already hold, and makes the rest in one commit: hollow with the direction
//! of [`crate::structural::rib_rule`] for each bay, or solid.
//!
//! Commit, Convert and the Properties regeneration all go through
//! [`build_pieces`], so they agree. A record change is planned first
//! ([`plan_regenerate`]) and applied through the scene by
//! `structural::apply_record_change`. The slab's geometry is in the drawing's
//! plan (x, y), as the beams, walls and columns it lies on are.

use std::cmp::Ordering;
use std::collections::HashSet;

use codec::entities::attribute_definition::{HorizontalAlignment, VerticalAlignment};
use codec::entities::text::{TextHorizontalAlignment, TextVerticalAlignment};
use codec::entities::hatch::{BoundaryEdge, BoundaryPath, BoundaryPathFlags, PolylineEdge};
use codec::entities::{
    AttributeDefinition, AttributeEntity, Circle, Hatch, Insert, LwPolyline, LwVertex, Text,
};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::{DVec2, DVec3};
use kernel::geom2d::polyline::{BulgeArc, Polyline, PolylineVertex};
use kernel::geom2d::{
    bounded_faces, closest_point, contains, inside_spans, line_line, segment_crossing,
    segment_lies_on, signed_area, subtract_polygon_union, Curve, Line, SegmentCoverage,
    SegmentCrossing, Tolerance, XLine,
};

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, SelectionEntity, WorkingPlane};
use crate::modules::structure::attach::{self, AttachTargets};
use crate::modules::structure::column::pieces_of;
use crate::scene::model::wire_model::WireModel;
use crate::scene::Scene;
use crate::modules::structure::level::{self, LevelFrame};
use crate::structural::hatch::{area_hatch, rib_hatch, rib_pattern, sunk_pattern};
use crate::structural::rib_rule::rib_rule;
use crate::structural::units::{
    cm_to_drawing_for, drawing_to_cm_for, metre_for, mm_per_unit, parse_number,
};
use crate::structural::{
    checked_size, checked_topping, layer_for, level_text, piece_layer, rib_depth_cm, size_text,
    BeamKind, ChangeReport, MarkSpot, PieceKind, RibSpec, SlabLevel, SlabType, StructError,
    StructKind, StructRecord, StructuralCommit, DEFAULT_RIB_WIDTH_CM, DEFAULT_TOPPING_CM,
    LEVEL_NEAR_CM,
};

inventory::submit!(crate::command::CommandRegistration { names: &["SLAB"] });

/// The solid band a hollow block keeps along a supporting edge, measured from
/// the face of the dropped beam or wall (Ibrahim, 2026-10-23).
pub const SOLID_BAND_CM: f64 = 30.0;
/// Distances closer than this are the same point: one micron.
pub(crate) const TOLERANCE_CM: f64 = 1.0e-4;
/// Edges and supports this close to parallel run the same way (sin 2°), for
/// Convert's centreline shifts and Pick's removal of straight joints.
const PARALLEL_SINE: f64 = 0.034_899_496_702_500_97;
/// The block of the thickness mark of a solid or flat slab: one circle, one text.
pub(crate) const MARK_BLOCK: &str = "SLAB-MARK";
/// The block of the thickness mark of a hollow slab: the same circle split in three
/// parts, one text in each (see [`hollow_mark_texts`]).
pub(crate) const HOLLOW_MARK_BLOCK: &str = "SLAB-MARK-HOLLOW";
const DEFAULT_THICKNESS_CM: f64 = 25.0;

/// The drawing's length scale, read through the structural units at use: the
/// command keeps the drawing's INSUNITS, so a UNITS change made while it runs is
/// honoured. A unitless drawing has no scale and is refused.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Units {
    insunits: i16,
}

impl Units {
    /// The units of `doc`, refused when it has none.
    pub(crate) fn of(doc: &CadDocument) -> Result<Self, StructError> {
        Self::for_insunits(doc.header.insertion_units)
    }

    /// The units for an INSUNITS code, refused when it has none.
    pub(crate) fn for_insunits(insunits: i16) -> Result<Self, StructError> {
        mm_per_unit(insunits)?;
        Ok(Self { insunits })
    }

    /// `cm` centimetres in drawing units.
    pub(crate) fn cm(self, cm: f64) -> Result<f64, StructError> {
        cm_to_drawing_for(self.insunits, cm)
    }

    /// `value` drawing units in centimetres.
    pub(crate) fn to_cm(self, value: f64) -> Result<f64, StructError> {
        drawing_to_cm_for(self.insunits, value)
    }

    /// One metre in drawing units.
    fn metre(self) -> Result<f64, StructError> {
        metre_for(self.insunits)
    }
}

/// The type and thickness the next slab is drawn with. Kept per drawing tab for
/// the session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SlabSettings {
    pub slab_type: SlabType,
    pub thickness_cm: f64,
    /// The topping of a hollow slab over its ribs; a solid or flat slab keeps the value
    /// without using it.
    pub topping_cm: f64,
    pub band_cm: f64,
}

impl Default for SlabSettings {
    fn default() -> Self {
        Self {
            slab_type: SlabType::HollowX,
            thickness_cm: DEFAULT_THICKNESS_CM,
            topping_cm: DEFAULT_TOPPING_CM,
            band_cm: SOLID_BAND_CM,
        }
    }
}

impl SlabSettings {
    fn structure(self) -> StructKind {
        StructKind::Slab {
            slab_type: self.slab_type,
            thickness_cm: self.thickness_cm,
            band_cm: self.band_cm,
            topping_cm: self.topping_cm,
            // The settings carry no rib type: the rib type of a hollow slab is named
            // automatically at commit ([`slab_commit`], [`automatic_rib`]), and the
            // creating panel keeps its rib rows hidden while the tool runs.
            rib: None,
            level: None,
        }
    }

    /// The layer a slab with these settings draws on, e.g. `STR X-DIR` or `STR SOLID 15`.
    fn layer(self) -> String {
        layer_for(&self.structure())
    }

    /// The name the prompt leads with: the layer prefix of the type.
    fn prefix(self) -> &'static str {
        match self.slab_type {
            SlabType::HollowX => "X-DIR",
            SlabType::HollowY => "Y-DIR",
            SlabType::HollowXY => "XY-DIR",
            SlabType::Solid => "Solid",
            SlabType::Flat => "Flat",
        }
    }

    /// The short type name the Type option lists.
    fn type_word(self) -> &'static str {
        match self.slab_type {
            SlabType::HollowX => "X",
            SlabType::HollowY => "Y",
            SlabType::HollowXY => "XY",
            SlabType::Solid => "Solid",
            SlabType::Flat => "Flat",
        }
    }
}

fn plan(point: DVec3) -> DVec2 {
    DVec2::new(point.x, point.y)
}

/// A drawn support: its centreline vertices in drawing units, half width and
/// whether its body takes a solid band.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Support {
    handle: Handle,
    points: Vec<DVec3>,
    half_width_cm: f64,
    solid_band: bool,
}

/// What the drawing offers a slab: the centrelines its edges can lie on, and the
/// closed column outlines.
#[derive(Default, Clone)]
pub(crate) struct Drawn {
    pub(crate) supports: Vec<Support>,
    pub(crate) columns: Vec<Vec<DVec3>>,
    column_handles: Vec<Handle>,
    column_bounds: Vec<[DVec2; 2]>,
    /// Each wall arc segment: its wall, its extent and the wall's half thickness in cm.
    wall_arcs: Vec<(Handle, [DVec2; 2], f64)>,
    openings: Vec<EntityType>,
    /// The rib type of every slab record that carries one (any slab type), in drawing
    /// order, with that slab's thickness in cm: what [`automatic_rib`] names a new rib
    /// type from. The SLAB tool appends each slab it commits.
    ribs: Vec<(f64, RibSpec)>,
    /// The outline of every slab record in plan, without a repeated closing corner:
    /// what `SLAB All` reads to leave a bay that already holds a slab alone. An arc
    /// of a boundary is read as its chord.
    slabs: Vec<Vec<[f64; 2]>>,
    /// The handle of each outline of `slabs`, in step with it: what a pick in a bay
    /// that already holds a slab names.
    slab_handles: Vec<Handle>,
    owner: Handle,
}

/// The beams, walls and columns of `doc`, read from their records. Beams are
/// MLINEs on their centreline; walls are polylines or lines on their centreline.
fn collect(doc: &CadDocument) -> Result<Drawn, StructError> {
    collect_in(doc, None)
}

fn collect_in(doc: &CadDocument, edited_block: Option<Handle>) -> Result<Drawn, StructError> {
    collect_from(doc, edited_block)
}

/// The outline of a slab polyline in plan, without a repeated closing corner. An arc
/// of the boundary is read as its chord. `None` below three corners.
fn slab_outline(poly: &LwPolyline) -> Option<Vec<[f64; 2]>> {
    let mut ring: Vec<[f64; 2]> = poly
        .vertices
        .iter()
        .map(|vertex| [vertex.location.x, vertex.location.y])
        .collect();
    if ring.len() > 1 && ring.first() == ring.last() {
        ring.pop();
    }
    (ring.len() >= 3).then_some(ring)
}

fn collect_from(
    source: &impl crate::structural::RecordSource,
    edited_block: Option<Handle>,
) -> Result<Drawn, StructError> {
    let doc = source.structural_document();
    let mut drawn = Drawn {
        owner: doc
            .block_records
            .get("*Model_Space")
            .map_or(Handle::NULL, |block| block.handle),
        ..Default::default()
    };
    let entities = crate::structural::record_entities_in(source, edited_block);
    for entity in entities.iter().copied() {
        let record = StructRecord::from_xdata(&entity.common().extended_data)
            .ok()
            .flatten();
        if let (
            EntityType::LwPolyline(poly),
            Some(StructRecord::Object(StructKind::Slab { .. })),
        ) = (entity, record.as_ref())
        {
            if let Some(ring) = slab_outline(poly) {
                drawn.slabs.push(ring);
                drawn.slab_handles.push(poly.common.handle);
            }
        }
        match (entity, record) {
            (
                EntityType::MLine(mline),
                Some(StructRecord::Object(StructKind::Beam { width_cm, kind, .. })),
            ) => {
                let points = mline
                    .vertices
                    .iter()
                    .map(|v| DVec3::new(v.position.x, v.position.y, v.position.z))
                    .collect();
                drawn.supports.push(Support {
                    handle: mline.common.handle,
                    points,
                    half_width_cm: width_cm / 2.0,
                    solid_band: matches!(kind, BeamKind::Dropped | BeamKind::Inverted),
                });
            }
            (
                EntityType::LwPolyline(poly),
                Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. })),
            ) => {
                // Each arc segment's own extent (the box of its whole circle,
                // which holds it), so a far arc does not concern this slab.
                let count = poly.vertices.len();
                let segments = if poly.is_closed {
                    count
                } else {
                    count.saturating_sub(1)
                };
                for index in 0..segments {
                    let (first, second) =
                        (&poly.vertices[index], &poly.vertices[(index + 1) % count]);
                    let Some(arc) = BulgeArc::from_bulge(
                        [first.location.x, first.location.y],
                        [second.location.x, second.location.y],
                        first.bulge,
                    ) else {
                        continue;
                    };
                    let centre = DVec2::from(arc.center);
                    drawn.wall_arcs.push((
                        poly.common.handle,
                        [
                            centre - DVec2::splat(arc.radius),
                            centre + DVec2::splat(arc.radius),
                        ],
                        thickness_cm / 2.0,
                    ));
                }
                // The straight runs of the centreline, read as the attach targets read
                // them: an arc is not a run, so no chord stands in for it. A closed loop
                // is closed by repeating its first corner.
                for (mut points, closed) in attach::wall_centrelines(poly) {
                    if closed {
                        if let Some(first) = points.first().copied() {
                            points.push(first);
                        }
                    }
                    drawn.supports.push(Support {
                        handle: poly.common.handle,
                        points,
                        half_width_cm: thickness_cm / 2.0,
                        solid_band: true,
                    });
                }
            }
            (
                EntityType::Line(line),
                Some(StructRecord::Object(StructKind::Wall { thickness_cm, .. })),
            ) => {
                drawn.supports.push(Support {
                    handle: line.common.handle,
                    points: vec![
                        DVec3::new(line.start.x, line.start.y, line.start.z),
                        DVec3::new(line.end.x, line.end.y, line.end.z),
                    ],
                    half_width_cm: thickness_cm / 2.0,
                    solid_band: true,
                });
            }
            (_, Some(StructRecord::Object(StructKind::Opening))) => {
                drawn.openings.push(entity.clone())
            }
            (
                _,
                Some(StructRecord::Object(StructKind::Slab {
                    thickness_cm,
                    rib: Some(rib),
                    ..
                })),
            ) => drawn.ribs.push((thickness_cm, rib)),
            _ => {}
        }
    }
    let edited_columns = edited_block
        .and_then(|handle| doc.block_records.iter().find(|block| block.handle == handle))
        .filter(|block| !block.is_model_space() && !block.is_paper_space())
        .map(|block| block.handle);
    let mut columns = Vec::new();
    for entity in entities {
        let owner = super::beam::space_of(doc, entity.common().owner_handle);
        if (owner == drawn.owner || edited_columns == Some(owner))
            && matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(
                    StructKind::Column { .. } | StructKind::ColumnGroup
                )))
            )
        {
            columns.extend(super::column::instances_of(doc, entity, false)?);
        }
    }
    for column in columns {
        let elevation = match doc.get_entity(column.entity) {
            Some(EntityType::Insert(insert)) if column.nested.is_none() => {
                (codec::types::Matrix3::arbitrary_axis(insert.normal) * insert.insert_point).z
            }
            _ => 0.0,
        };
        drawn.column_handles.push(column.entity);
        let bounds = super::column::outline_bounds(&column.corners);
        drawn.column_bounds.push([
            DVec2::new(bounds[0], bounds[1]),
            DVec2::new(bounds[2], bounds[3]),
        ]);
        drawn.columns.push(
            column.corners.iter()
                .map(|p| DVec3::new(p.x, p.y, elevation))
                .collect(),
        );
    }
    Ok(drawn)
}

fn framing_targets(drawn: &Drawn, units: Units) -> Result<AttachTargets, StructError> {
    Ok(AttachTargets {
        centrelines: drawn
            .supports
            .iter()
            .map(|support| {
                Ok(attach::Centreline {
                    handle: support.handle,
                    points: support.points.clone(),
                    half_width: units.cm(support.half_width_cm)?,
                })
            })
            .collect::<Result<_, StructError>>()?,
        outlines: drawn
            .columns
            .iter()
            .zip(&drawn.column_handles)
            .map(|(vertices, handle)| attach::Outline {
                handle: *handle,
                vertices: vertices.clone(),
            })
            .collect(),
        loops: Vec::new(),
        walls: Vec::new(),
    })
}

/// The pick arrangement: beam and wall centrelines, with their ends carried
/// through columns to their crossings in the columns' beam overlap zones, or
/// through the column centre when there is no crossing.
/// Carried lines keep their source end so an open-end notice names the beam or
/// wall as drawn.
/// A beam end that the framing rule carried on, and what the slab says about it.
#[derive(Clone, Debug)]
struct Extended {
    line: (DVec2, DVec2),
    text: String,
}

/// The notices of the extensions that belong to `ring`: those that touch it or
/// lie inside it, not every extension in the drawing.
fn extensions_of(extended: Vec<Extended>, ring: &[DVec2], tolerance: f64) -> Vec<String> {
    let outline = [closed_curve(ring)];
    let Some(slack) = Tolerance::try_new(tolerance) else {
        return vec![StructError::Malformed.to_string()];
    };
    let touches = |point: DVec2| {
        on_ring(ring, point, tolerance) || contains(&outline, [point.x, point.y], slack)
    };
    extended
        .into_iter()
        .filter(|found| touches(found.line.0) || touches(found.line.1))
        .map(|found| found.text)
        .collect()
}

fn pick_lines(
    drawn: &Drawn,
    units: Units,
    tolerance: f64,
) -> Result<
    (
        Vec<Line>,
        Vec<(Line, DVec2, usize)>,
        Vec<Extended>,
    ),
    StructError,
> {
    let mut lines = Vec::new();
    let mut targets = Vec::new();
    let mut ends = Vec::new();
    let mut carried_lines = Vec::new();
    let mut notices = Vec::new();
    for (support_index, support) in drawn.supports.iter().enumerate() {
        let half_width = units.cm(support.half_width_cm)?;
        let first = lines.len();
        for pair in support.points.windows(2) {
            let (from, to) = (plan(pair[0]), plan(pair[1]));
            if !(from.is_finite() && to.is_finite() && (to - from).length_squared().is_finite()) {
                return Err(StructError::Malformed);
            }
            let line = line_between(from, to);
            lines.push(line);
            targets.push(Divider {
                line,
                support: support_index,
            });
        }
        let count = support.points.len();
        if count < 2 || support.points.first() == support.points.last() {
            continue;
        }
        for (end, other, own) in [
            (plan(support.points[0]), plan(support.points[1]), first),
            (
                plan(support.points[count - 1]),
                plan(support.points[count - 2]),
                lines.len() - 1,
            ),
        ] {
            let length = (end - other).length();
            if !(end.is_finite() && other.is_finite() && length.is_finite()) {
                return Err(StructError::Malformed);
            }
            if length > tolerance {
                ends.push((end, (end - other) / length, own, half_width));
            }
        }
    }
    let framing = framing_targets(drawn, units)?;
    for (end, _, own, half_width) in &mut ends {
        let source = *end;
        let support = &drawn.supports[targets[*own].support];
        let line = targets[*own].line;
        let previous = if (DVec2::from(line.start) - source).length() <= tolerance {
            DVec2::from(line.end)
        } else {
            DVec2::from(line.start)
        };
        if let Some(found) = attach::frame_end(
            &framing,
            DVec3::new(previous.x, previous.y, 0.0),
            DVec3::new(source.x, source.y, 0.0),
            *half_width,
            support.handle,
            tolerance,
            true,
        )? {
            let point = plan(found.point);
            if (point - source).length() > tolerance {
                carried_lines.push((line_between(source, point), source, targets[*own].support));
                let (label, handle) = match found.support {
                    attach::EndSupport::Column(index) => ("column", framing.outlines[index].handle),
                    attach::EndSupport::Beam(handle) => ("beam", handle),
                };
                notices.push(Extended {
                    line: (source, point),
                    text: format!(
                        "Beam {}: its end is extended {} to {label} {handle}.",
                        support.handle,
                        gap_text(units, found.gap)?,
                    ),
                });
                *end = point;
            }
        }
    }
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    for column in &drawn.columns {
        let column: Vec<DVec2> = column.iter().map(|corner| plan(*corner)).collect();
        if column.iter().any(|corner| !corner.is_finite()) {
            return Err(StructError::Malformed);
        }
        let (low, high) = column.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), point| (low.min(*point), high.max(*point)),
        );
        let outline = [closed_curve(&column)];
        let carried: Vec<_> = ends
            .iter()
            .copied()
            .filter(|(end, _, _, _)| {
                end.x >= low.x - tolerance
                    && end.x <= high.x + tolerance
                    && end.y >= low.y - tolerance
                    && end.y <= high.y + tolerance
                    && contains(&outline, [end.x, end.y], slack)
            })
            .collect();
        if carried.is_empty() {
            continue;
        }
        let half_width = carried.iter().map(|end| end.3).fold(0.0_f64, f64::max);
        let reach = ring_reach(&column) + half_width;
        if !reach.is_finite() {
            return Err(StructError::Malformed);
        }
        // Its diagonal plus the largest half width reaches the overlap zone,
        // on either side of an end. Judge all ends against the same source lines.
        let mut extended = Vec::with_capacity(carried.len());
        for (end, dir, _, _) in &carried {
            let (from, to) = (*end - *dir * reach, *end + *dir * reach);
            if !(from.is_finite() && to.is_finite() && (to - from).length_squared().is_finite()) {
                return Err(StructError::Malformed);
            }
            extended.push(line_between(from, to));
        }
        let mut crossed = vec![false; carried.len()];
        for (index, (end, dir, own, _)) in carried.iter().copied().enumerate() {
            if is_joined(end, own, &targets, &[], tolerance) {
                crossed[index] = true;
                continue;
            }
            // Search crossings against all source segments,
            // including those that pass through this column without ending in it.
            let mut ahead: Option<Ahead> = None;
            for direction in [dir, -dir] {
                if let Some(candidate) =
                    first_ahead(end, direction, reach, &[], &targets, own, tolerance)
                {
                    if stretch_inside(&column, end, candidate.at, tolerance)?
                        && ahead.is_none_or(|known| candidate.distance < known.distance)
                    {
                        ahead = Some(candidate);
                    }
                }
            }
            if let Some(ahead) = ahead {
                if !(ahead.at.is_finite() && ahead.distance.is_finite()) {
                    return Err(StructError::Malformed);
                }
                carried_lines.push((line_between(end, ahead.at), end, targets[own].support));
                crossed[index] = true;
            }
        }
        for first in 0..carried.len() {
            for second in (first + 1)..carried.len() {
                // Collinear lines have no unique crossing here; an end not
                // already joined falls back to the centre below.
                let SegmentCrossing::Point { a, .. } =
                    segment_crossing(extended[first], extended[second], slack)
                else {
                    continue;
                };
                let crossing = along(extended[first], a);
                if !crossing.is_finite() {
                    return Err(StructError::Malformed);
                }
                let inside = contains(&outline, [crossing.x, crossing.y], slack);
                let half_width = carried[first].3.max(carried[second].3);
                let in_overlap = if inside {
                    stretch_inside(&column, carried[first].0, crossing, tolerance)?
                        && stretch_inside(&column, carried[second].0, crossing, tolerance)?
                } else {
                    on_ring(&column, crossing, half_width + tolerance)
                };
                if in_overlap {
                    for index in [first, second] {
                        let (end, _, own, _) = carried[index];
                        carried_lines.push((
                            line_between(end, crossing),
                            end,
                            targets[own].support,
                        ));
                        crossed[index] = true;
                    }
                }
            }
        }
        // The same column centre as attachment uses, including rotated
        // rectangles. Only the pick arrangement receives these connections.
        let centre = (low + high) * 0.5;
        if !centre.is_finite() {
            return Err(StructError::Malformed);
        }
        for (index, (end, dir, own, _)) in carried.iter().enumerate() {
            if crossed[index]
                || is_joined(*end, *own, &targets, &[], tolerance)
                || carried_lines.iter().any(|(line, _, support)| {
                    *support != targets[*own].support
                        && distance_to_segment(*end, DVec2::from(line.start), DVec2::from(line.end))
                            <= tolerance
                })
            {
                continue;
            }
            let projected = *end + *dir * (centre - *end).dot(*dir);
            if !projected.is_finite() {
                return Err(StructError::Malformed);
            }
            let mut foot = projected;
            if !stretch_inside(&column, *end, foot, tolerance)? {
                // Clamp the foot to the part of its line reachable inside the
                // footprint, keeping the whole carried stretch inside it.
                foot = *end;
                let stretch = line_between(*end, projected);
                for edge in ring_edges(&column) {
                    let parameters = match segment_crossing(stretch, edge, slack) {
                        SegmentCrossing::None => continue,
                        SegmentCrossing::Point { a, .. } => [a, a],
                        SegmentCrossing::Overlap { a, .. } => a,
                    };
                    for parameter in parameters {
                        let at = along(stretch, parameter.clamp(0.0, 1.0));
                        if !at.is_finite() {
                            return Err(StructError::Malformed);
                        }
                        if stretch_inside(&column, *end, at, tolerance)?
                            && (at - projected).length() < (foot - projected).length()
                        {
                            foot = at;
                        }
                    }
                }
            }
            if !stretch_inside(&column, foot, centre, tolerance)? {
                return Err(StructError::Malformed);
            }
            let support = targets[*own].support;
            carried_lines.push((line_between(*end, foot), *end, support));
            carried_lines.push((line_between(foot, centre), *end, support));
        }
    }
    lines.extend(carried_lines.iter().map(|(line, _, _)| *line));
    Ok((lines, carried_lines, notices))
}

/// The boundary as it is in its own frame, without a repeated closing corner. A
/// boundary with arcs (a bulge from PEDIT or a grip) has no straight outline: its
/// band and ribs are drawn from straight edges only, so it is refused, not
/// straightened into chords.
pub(crate) fn outline_of(poly: &LwPolyline) -> Result<Vec<DVec2>, StructError> {
    if poly.vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return Err(StructError::CurvedBoundary);
    }
    let mut points: Vec<DVec2> = poly
        .vertices
        .iter()
        .map(|v| DVec2::new(v.location.x, v.location.y))
        .collect();
    if points.len() > 1 && points.first() == points.last() {
        points.pop();
    }
    Ok(points)
}

/// A place in drawing units as metres, for the messages.
fn at_metres(units: Units, point: DVec2) -> Result<String, StructError> {
    Ok(format!(
        "({:.2}, {:.2}) m",
        units.to_cm(point.x)? / 100.0,
        units.to_cm(point.y)? / 100.0
    ))
}

/// One piece of a boundary: where it starts, its direction along the edge it
/// lies on. A piece runs from its start to the next one's.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Piece {
    start: DVec2,
    dir: DVec2,
}

/// Drops piece starts on one straight edge of Pick's boundary. Such a start
/// is where a support or stub meets the edge, rather than a corner.
fn drop_straight_joints(pieces: &mut Vec<Piece>, tolerance: f64) {
    let count = pieces.len();
    if count < 3 {
        return;
    }
    let kept: Vec<Piece> = (0..count)
        .filter(|&index| {
            let previous = pieces[(index + count - 1) % count];
            let here = pieces[index];
            !(here.dir.perp_dot(previous.dir).abs() <= PARALLEL_SINE
                && here.dir.dot(previous.dir) > 0.0
                && (here.start - previous.start).perp_dot(previous.dir).abs() <= tolerance)
        })
        .map(|index| pieces[index])
        .collect();
    // A ring of one straight line has no corners to keep; leave it as it is.
    if kept.len() >= 3 {
        *pieces = kept;
    }
}

/// The distance of `point` from the segment `a`..`b`.
fn distance_to_segment(point: DVec2, a: DVec2, b: DVec2) -> f64 {
    if a == b {
        return point.distance(a);
    }
    closest_point(&Curve::Line(line_between(a, b)), point.to_array()).distance
}

/// The half width, in drawing units, of the widest beam or wall that the
/// centreline segment `own` (support index, segment index) meets at `point`, its
/// end: another segment whose centreline passes through `point`. That is the
/// joint an edge drawn along the face of a support reaches at the end of its
/// centreline: the face line runs on to the face of the member the support meets
/// there. Zero at a free end, where the segment meets nothing: the face line stops
/// at the end of the support, and does not count as covered past it.
fn joint_half_width(
    units: Units,
    drawn: &Drawn,
    point: DVec2,
    tolerance: f64,
    own: (usize, usize),
) -> Result<f64, StructError> {
    let mut widest = 0.0_f64;
    for (support_index, support) in drawn.supports.iter().enumerate() {
        for (segment_index, pair) in support.points.windows(2).enumerate() {
            if (support_index, segment_index) != own
                && distance_to_segment(point, plan(pair[0]), plan(pair[1])) <= tolerance
            {
                widest = widest.max(support.half_width_cm);
            }
        }
    }
    units.cm(widest)
}

/// A centreline segment that runs parallel to a boundary edge within the
/// support's width: how far it lies from the edge (signed, along the edge's left
/// normal) and the stretch of the edge it reaches, along the edge from its start.
#[derive(Clone, Copy, Debug)]
struct Beside {
    offset: f64,
    low: f64,
    high: f64,
    dir: DVec2,
}

/// The centreline segments beside the edge from `start` along `dir`: parallel to
/// it, and no farther from it than their half width. Exactly on the edge a segment
/// covers what it is drawn over. Off it, the edge runs along a face of the support
/// and reaches the joint at each end of the centreline ([`joint_half_width`]):
/// the face of the member met there, and nothing past a free end.
fn supports_beside(
    units: Units,
    drawn: &Drawn,
    start: DVec2,
    dir: DVec2,
    tolerance: f64,
) -> Result<Vec<Beside>, StructError> {
    let mut found = Vec::new();
    for (support_index, support) in drawn.supports.iter().enumerate() {
        let half = units.cm(support.half_width_cm)?;
        for (segment_index, pair) in support.points.windows(2).enumerate() {
            let own = (support_index, segment_index);
            let (p, q) = (plan(pair[0]), plan(pair[1]));
            let segment_length = (q - p).length();
            // A support that cannot be read is skipped: it does not stop the slab.
            if !(p.is_finite() && q.is_finite() && segment_length.is_finite()) {
                continue;
            }
            if segment_length <= tolerance {
                continue;
            }
            let span = q - p;
            let mut support_dir = span / segment_length;
            if dir.perp_dot(support_dir).abs() > PARALLEL_SINE {
                continue;
            }
            if support_dir.dot(dir) < 0.0 {
                support_dir = -support_dir;
            }
            let support_normal = support_dir.perp();
            let offset = (p - start).dot(support_normal);
            let (along_p, along_q) = ((p - start).dot(dir), (q - start).dot(dir));
            let (first, last) = if along_p <= along_q { (p, q) } else { (q, p) };
            let (reach_low, reach_high) = if offset.abs() > tolerance
                || dir.perp_dot(support_dir).abs() * segment_length > tolerance
            {
                (
                    joint_half_width(units, drawn, first, tolerance, own)?,
                    joint_half_width(units, drawn, last, tolerance, own)?,
                )
            } else {
                (0.0, 0.0)
            };
            let mut low = along_p.min(along_q) - reach_low;
            let mut high = along_p.max(along_q) + reach_high;
            let slope = dir.dot(support_normal);
            if slope != 0.0 {
                let first = (offset - half - tolerance) / slope;
                let last = (offset + half + tolerance) / slope;
                if !(first.is_finite() && last.is_finite()) {
                    return Err(StructError::Malformed);
                }
                low = low.max(first.min(last));
                high = high.min(first.max(last));
            } else if offset.abs() > half + tolerance {
                continue;
            }
            if !(offset.is_finite() && low.is_finite() && high.is_finite()) {
                return Err(StructError::Malformed);
            }
            if high <= low {
                continue;
            }
            found.push(Beside {
                offset,
                low,
                high,
                dir: support_dir,
            });
        }
    }
    Ok(found)
}

/// Whether the stretches between them cover an edge from its start to `length`.
fn cover_edge(stretches: &[Beside], length: f64, tolerance: f64) -> bool {
    let mut sorted: Vec<&Beside> = stretches.iter().collect();
    sorted.sort_by(|a, b| a.low.total_cmp(&b.low));
    let mut reached = 0.0_f64;
    for stretch in sorted {
        if stretch.low > reached + tolerance {
            break;
        }
        reached = reached.max(stretch.high);
    }
    reached >= length - tolerance
}

/// A boundary with its edges that run inside a support's width brought onto the
/// support's centreline.
pub(crate) struct OnCentrelines {
    /// The boundary corners after the move, in the order of the input.
    pub(crate) ring: Vec<DVec2>,
    /// How many edges moved.
    pub(crate) moved: usize,
}

/// Brings each edge of `outline` that runs parallel to a beam or wall, inside its
/// width and along the whole of its length, onto the support's centreline, and
/// puts each corner where the lines of its two edges meet. An edge already on a
/// centreline, or beside none, stays. SLAB Convert gives this boundary to the
/// polyline only when asked to.
///
/// Refused, with the reason, when a neighbour of a moved edge runs parallel but
/// did not move the same way (the two would no longer meet), or when the moved
/// boundary folds back or crosses itself. The reason is a clause that reads after
/// "because" or after a colon, for the callers to put in their own sentence.
pub(crate) fn onto_centrelines(
    units: Units,
    outline: &[DVec2],
    drawn: &Drawn,
) -> Result<OnCentrelines, String> {
    let text = |error: StructError| error.to_string();
    let tolerance = units.cm(TOLERANCE_CM).map_err(text)?;
    let slack = Tolerance::try_new(tolerance).ok_or_else(|| StructError::Malformed.to_string())?;
    let count = outline.len();
    let unchanged = || OnCentrelines {
        ring: outline.to_vec(),
        moved: 0,
    };
    let steps: Vec<DVec2> = (0..count)
        .map(|index| outline[(index + 1) % count] - outline[index])
        .collect();
    // Leave a boundary without usable edge directions unchanged.
    if count < 3 || steps.iter().any(|step| !(step.length() > tolerance)) {
        return Ok(unchanged());
    }
    let mut shifts = vec![0.0_f64; count];
    for index in 0..count {
        let start = outline[index];
        let length = steps[index].length();
        let dir = steps[index] / length;
        let beside = supports_beside(units, drawn, start, dir, tolerance).map_err(text)?;
        let (exact, off): (Vec<Beside>, Vec<Beside>) = beside
            .into_iter()
            .filter(|stretch| stretch.dir.perp_dot(dir).abs() * length <= tolerance)
            .partition(|stretch| stretch.offset.abs() <= tolerance);
        if cover_edge(&exact, length, tolerance) {
            continue;
        }
        let mut offsets: Vec<f64> = off.iter().map(|stretch| stretch.offset).collect();
        offsets.sort_by(|a, b| a.abs().total_cmp(&b.abs()));
        let covering = offsets.iter().copied().find(|&offset| {
            let group: Vec<Beside> = off
                .iter()
                .copied()
                .filter(|stretch| (stretch.offset - offset).abs() <= tolerance)
                .collect();
            cover_edge(&group, length, tolerance)
        });
        if let Some(offset) = covering {
            shifts[index] = offset;
        }
    }
    let moved = |shifts: &[f64]| shifts.iter().filter(|shift| **shift != 0.0).count();
    if moved(&shifts) == 0 {
        return Ok(unchanged());
    }
    let mut result = ring_after_shifts(units, outline, &steps, &shifts, tolerance);
    if result.is_err() {
        // An edge on a column's outline (the notch a picked boundary makes around
        // a column) can lie inside a wide beam's width without being its face.
        // Those stay where they are, and the rest move.
        let relaxed: Vec<f64> = (0..count)
            .map(|index| {
                let (a, b) = (outline[index], outline[(index + 1) % count]);
                let on_column = drawn.columns.iter().any(|column| {
                    (0..column.len()).any(|corner| {
                        let (c0, c1) = (
                            plan(column[corner]),
                            plan(column[(corner + 1) % column.len()]),
                        );
                        segment_lies_on(
                            [a.x, a.y],
                            [b.x, b.y],
                            [c0.x, c0.y],
                            [c1.x, c1.y],
                            slack,
                        ) == SegmentCoverage::Covered
                    })
                });
                if on_column {
                    0.0
                } else {
                    shifts[index]
                }
            })
            .collect();
        if relaxed != shifts {
            if moved(&relaxed) == 0 {
                return Ok(unchanged());
            }
            shifts = relaxed;
            result = ring_after_shifts(units, outline, &steps, &shifts, tolerance);
        }
    }
    Ok(OnCentrelines {
        ring: result?,
        moved: moved(&shifts),
    })
}

/// The corners of `outline` once edge `i` has moved by `shifts[i]` along its left
/// normal: each where the lines of its two edges meet. `steps` are the edge
/// vectors. Refused, with the reason (a clause, see [`onto_centrelines`]), when a
/// parallel neighbour did not move the same way, or when the result folds back or
/// crosses itself.
fn ring_after_shifts(
    units: Units,
    outline: &[DVec2],
    steps: &[DVec2],
    shifts: &[f64],
    tolerance: f64,
) -> Result<Vec<DVec2>, String> {
    let text = |error: StructError| error.to_string();
    let count = outline.len();
    // Each edge's line after its move: a point on it and its direction.
    let lines: Vec<(DVec2, DVec2)> = (0..count)
        .map(|index| {
            let dir = steps[index] / steps[index].length();
            (outline[index] + dir.perp() * shifts[index], dir)
        })
        .collect();
    let mut ring = Vec::with_capacity(count);
    for index in 0..count {
        let before = (index + count - 1) % count;
        let ((p0, d0), (p1, d1)) = (lines[before], lines[index]);
        let cross = d0.perp_dot(d1);
        let corner = if cross.abs() <= PARALLEL_SINE {
            // Parallel neighbours stay joined only when both moved the same way.
            let (away_before, away_here) = (d0.perp() * shifts[before], d1.perp() * shifts[index]);
            if (shifts[before] - shifts[index]).abs() > tolerance || d0.dot(d1) < 0.0 {
                return Err(format!(
                    "the edge near {} and its neighbour run parallel but would no longer meet",
                    at_metres(units, outline[index]).map_err(text)?
                ));
            }
            outline[index] + (away_before + away_here) * 0.5
        } else {
            let Some((t, _)) = line_line(p0.to_array(), d0.to_array(), p1.to_array(), d1.to_array())
            else {
                return Err(format!(
                    "the edge near {} cannot be moved onto its centreline",
                    at_metres(units, outline[index]).map_err(text)?
                ));
            };
            DVec2::from(
                Curve::XLine(kernel::geom2d::XLine {
                    base: p0.to_array(),
                    direction: d0.to_array(),
                })
                .point_at(t),
            )
        };
        if !corner.is_finite() {
            return Err(format!(
                "the edge near {} cannot be moved onto its centreline",
                at_metres(units, outline[index]).map_err(text)?
            ));
        }
        ring.push(corner);
    }
    let folds_back = |index: usize| {
        let step = ring[(index + 1) % count] - ring[index];
        !(step.dot(lines[index].1) > tolerance)
    };
    let before_area = signed_area(&outline.iter().map(|p| [p.x, p.y]).collect::<Vec<_>>());
    let corners: Vec<[f64; 2]> = ring.iter().map(|p| [p.x, p.y]).collect();
    let flipped = (signed_area(&corners) > 0.0) != (before_area > 0.0);
    if let Some(index) = (0..count).find(|&index| folds_back(index)) {
        return Err(format!(
            "the boundary would fold back near {}",
            at_metres(units, outline[index]).map_err(text)?
        ));
    }
    if flipped || self_crossing(&corners, tolerance).is_some() {
        return Err("the boundary would cross itself".to_owned());
    }
    Ok(ring)
}

/// The closed curve through the corners of `points`.
fn closed_curve(points: &[DVec2]) -> Curve {
    Curve::Polyline(Polyline {
        vertices: points
            .iter()
            .map(|p| PolylineVertex::straight([p.x, p.y]))
            .collect(),
        closed: true,
    })
}

/// The edges of the closed ring `points`.
fn ring_edges(points: &[DVec2]) -> Vec<Line> {
    (0..points.len())
        .map(|index| {
            let (from, to) = (points[index], points[(index + 1) % points.len()]);
            line_between(from, to)
        })
        .collect()
}

fn line_between(from: DVec2, to: DVec2) -> Line {
    Line {
        start: [from.x, from.y],
        end: [to.x, to.y],
    }
}

/// The point the fraction `t` of the way along `line`.
fn along(line: Line, t: f64) -> DVec2 {
    DVec2::from(Curve::Line(line).point_at(t))
}

/// Whether `point` is on the boundary `ring`, to within `tolerance`.
fn on_ring(ring: &[DVec2], point: DVec2, tolerance: f64) -> bool {
    (0..ring.len()).any(|index| {
        let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
        a != b && distance_to_segment(point, a, b) <= tolerance
    })
}

/// Whether the whole stretch `a`..`b` lies inside the closed `outline`, its edges
/// included, to within `tolerance`: no part of it leaves the outline, even to come
/// back in.
fn stretch_inside(
    outline: &[DVec2],
    a: DVec2,
    b: DVec2,
    tolerance: f64,
) -> Result<bool, StructError> {
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let curve = [closed_curve(outline)];
    let length = (b - a).length();
    if !(length > tolerance) {
        return Ok(contains(&curve, [a.x, a.y], slack));
    }
    let stretch = line_between(a, b);
    let mut cuts = vec![0.0_f64, 1.0];
    for edge in ring_edges(outline) {
        match segment_crossing(stretch, edge, slack) {
            SegmentCrossing::None => {}
            SegmentCrossing::Point { a: t, .. } => cuts.push(t.clamp(0.0, 1.0)),
            SegmentCrossing::Overlap { a: range, .. } => {
                cuts.extend(range.iter().map(|t| t.clamp(0.0, 1.0)));
            }
        }
    }
    cuts.sort_by(f64::total_cmp);
    Ok(cuts.windows(2).all(|span| {
        if (span[1] - span[0]) * length <= tolerance {
            return true;
        }
        let middle = along(stretch, 0.5 * (span[0] + span[1]));
        contains(&curve, [middle.x, middle.y], slack)
    }))
}

/// A source centreline in Pick's arrangement.
struct Divider {
    line: Line,
    support: usize,
}

/// The first thing an end meets along its direction.
#[derive(Clone, Copy)]
struct Ahead {
    distance: f64,
    at: DVec2,
}

/// The diagonal of the box around `ring`: no stretch inside the boundary is longer.
fn ring_reach(ring: &[DVec2]) -> f64 {
    let (low, high) = ring.iter().fold(
        (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
        |(low, high), point| (low.min(*point), high.max(*point)),
    );
    (high - low).length() * 1.5
}

/// What the ray from `from` along `dir` meets first, up to `reach` away: the
/// boundary `ring` or one of the `dividers` other than `own`. Where it runs along
/// a divider it meets it at the near end.
fn first_ahead(
    from: DVec2,
    dir: DVec2,
    reach: f64,
    ring: &[DVec2],
    dividers: &[Divider],
    own: usize,
    tolerance: f64,
) -> Option<Ahead> {
    let ray = line_between(from, from + dir * reach);
    let slack = Tolerance::try_new(tolerance)?;
    let mut best: Option<Ahead> = None;
    let mut consider = |target: Line| {
        let at = match segment_crossing(ray, target, slack) {
            SegmentCrossing::None => return,
            SegmentCrossing::Point { b, .. } => along(target, b.clamp(0.0, 1.0)),
            SegmentCrossing::Overlap { b, .. } => along(target, b[0].clamp(0.0, 1.0)),
        };
        let distance = (at - from).length();
        if best.is_none_or(|known| distance < known.distance) {
            best = Some(Ahead { distance, at });
        }
    };
    for edge in ring_edges(ring) {
        consider(edge);
    }
    for (index, divider) in dividers.iter().enumerate() {
        if index != own {
            consider(divider.line);
        }
    }
    best
}

/// Whether the end `point` of the divider `own` is joined: on the boundary, or on
/// another divider.
fn is_joined(
    point: DVec2,
    own: usize,
    dividers: &[Divider],
    ring: &[DVec2],
    tolerance: f64,
) -> bool {
    on_ring(ring, point, tolerance)
        || dividers.iter().enumerate().any(|(other, divider)| {
            other != own
                && distance_to_segment(
                    point,
                    DVec2::from(divider.line.start),
                    DVec2::from(divider.line.end),
                ) <= tolerance
        })
}

/// A distance in drawing units for the messages: centimetres up to a metre,
/// metres past it.
fn gap_text(units: Units, distance: f64) -> Result<String, StructError> {
    let cm = units.to_cm(distance)?;
    Ok(if cm >= 100.0 {
        format!("{:.2} m", cm / 100.0)
    } else if cm >= 1.0 {
        format!("{cm:.1} cm")
    } else {
        format!("{cm:.2} cm")
    })
}

/// Orders two places by x and then y, each rounded to `tolerance` first so that
/// places closer than that in x count as level. It is a total order: rounded
/// values, then the exact ones, are compared with `total_cmp`, never "closer than",
/// which is not transitive.
pub(crate) fn left_to_right(a: DVec2, b: DVec2, tolerance: f64) -> Ordering {
    let rounded = |p: DVec2| ((p.x / tolerance).round(), (p.y / tolerance).round());
    let (ra, rb) = (rounded(a), rounded(b));
    ra.0.total_cmp(&rb.0)
        .then(ra.1.total_cmp(&rb.1))
        .then(a.x.total_cmp(&b.x))
        .then(a.y.total_cmp(&b.y))
}

/// The perimeter of the ring.
fn perimeter_of(ring: &[[f64; 2]]) -> f64 {
    Curve::Polyline(Polyline {
        vertices: ring.iter().copied().map(PolylineVertex::straight).collect(),
        closed: true,
    })
    .length()
}

pub(crate) fn overlaps_opening(
    boundary: &[DVec2],
    opening: &[DVec2],
    tolerance: f64,
) -> Result<bool, StructError> {
    let tol = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let bounds = |ring: &[DVec2]| {
        ring.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), p| (low.min(*p), high.max(*p)),
        )
    };
    let (a0, a1) = bounds(boundary);
    let (b0, b1) = bounds(opening);
    if a1.x < b0.x || b1.x < a0.x || a1.y < b0.y || b1.y < a0.y {
        return Ok(false);
    }
    let outer = [closed_curve(boundary)];
    let hole = [closed_curve(opening)];
    Ok(opening.iter().any(|p| contains(&outer, p.to_array(), tol))
        || boundary.iter().any(|p| contains(&hole, p.to_array(), tol))
        || ring_edges(boundary).iter().any(|a| {
            ring_edges(opening)
                .iter()
                .any(|b| segment_crossing(*a, *b, tol) != SegmentCrossing::None)
        }))
}

/// Only source openings overlapping this slab take part; a rectangle outside it
/// cannot cut it merely because its grown band would reach across the free edge.
fn opening_cuts(
    units: Units,
    boundary: &[DVec2],
    drawn: &Drawn,
    growth: f64,
    notices: &mut Vec<OpeningNotice>,
) -> Result<Vec<(Handle, Vec<[f64; 2]>)>, StructError> {
    let tolerance = units.cm(TOLERANCE_CM)?;
    let mut cuts = Vec::new();
    let bounds = |ring: &[DVec2]| {
        ring.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), point| (low.min(*point), high.max(*point)),
        )
    };
    let (low, high) = bounds(boundary);
    for entity in &drawn.openings {
        if entity.common().owner_handle != drawn.owner {
            continue;
        }
        let bound = entity.as_entity().bounding_box();
        if bound.max.x < low.x
            || bound.min.x > high.x
            || bound.max.y < low.y
            || bound.min.y > high.y
        {
            continue;
        }
        let handle = entity.common().handle;
        let rectangle = match entity {
            EntityType::LwPolyline(poly) => {
                crate::modules::structure::column::read_rectangle(poly).ok()
            }
            _ => None,
        };
        let Some(rectangle) = rectangle else {
            let notice = OpeningNotice::Malformed(handle);
            if !notices.contains(&notice) {
                notices.push(notice);
            }
            continue;
        };
        if !overlaps_opening(boundary, &rectangle.corners, tolerance)? {
            continue;
        }
        let grown = (|| {
            let area = signed_area(&rectangle.corners.map(|p| p.to_array()));
            if !area.is_finite() || area == 0.0 {
                return None;
            }
            let mut grown = Vec::with_capacity(rectangle.corners.len());
            for index in 0..rectangle.corners.len() {
                let point = rectangle.corners[index];
                let before = point - rectangle.corners[(index + 3) % 4];
                let after = point - rectangle.corners[(index + 1) % 4];
                let (first, second) = (before.length(), after.length());
                if !(first.is_finite()
                    && second.is_finite()
                    && first > tolerance
                    && second > tolerance)
                {
                    return None;
                }
                let incoming = before / first;
                let outgoing = -after / second;
                let first_normal = DVec2::new(incoming.y, -incoming.x) * area.signum();
                let second_normal = DVec2::new(outgoing.y, -outgoing.x) * area.signum();
                let denominator = 1.0 + first_normal.dot(second_normal);
                if !denominator.is_finite() || denominator <= 0.0 {
                    return None;
                }
                // For unit outward normals n1,n2, the offset
                // growth*(n1+n2)/(1+n1.dot(n2)) projects to growth on both faces.
                let point = point + (first_normal + second_normal) * (growth / denominator);
                if !point.is_finite() {
                    return None;
                }
                grown.push(point.to_array());
            }
            Some(grown)
        })();
        if let Some(grown) = grown {
            cuts.push((handle, grown));
        } else {
            let notice = OpeningNotice::Malformed(handle);
            if !notices.contains(&notice) {
                notices.push(notice);
            }
        }
    }
    Ok(cuts)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum OpeningNotice {
    HollowCovered,
    MarkCovered,
    RibMarkCovered,
    /// No place beside the thickness mark is free for the level mark: it is drawn on it.
    LevelCovered,
    Malformed(Handle),
}

impl OpeningNotice {
    fn text(self, handle: Handle) -> String {
        match self {
            Self::HollowCovered => crate::tf!(
                "Slab {handle}: the openings cover the hollow-block zone of a bay; no ribs are drawn there.",
                handle = handle,
            ).into_owned(),
            Self::MarkCovered => crate::tf!(
                "Slab {handle}: no place outside the openings for the slab mark; it is kept at its usual place.",
                handle = handle,
            ).into_owned(),
            Self::RibMarkCovered => crate::tf!(
                "Slab {handle}: no place outside the openings for the rib type's line; it is drawn below or beside the slab mark across them.",
                handle = handle,
            ).into_owned(),
            Self::LevelCovered => format!(
                "Slab {handle}: no free place beside the slab mark for the level mark; it is drawn on the slab mark."
            ),
            Self::Malformed(opening) => format!(
                "Opening {opening} is not a rectangle; it does not cut the slab."
            ),
        }
    }
}

fn subtract_openings(
    boundary: &[[f64; 2]],
    cuts: &[(Handle, Vec<[f64; 2]>)],
    tolerance: Tolerance,
    slab: Handle,
) -> Result<Vec<Vec<[f64; 2]>>, StructError> {
    let mut union = Vec::new();
    let mut remaining = vec![boundary.to_vec()];
    for (opening, ring) in cuts {
        union.push(ring.clone());
        remaining = subtract_polygon_union(boundary, &union, tolerance).map_err(|reason| {
            // A slab being drawn has no handle yet.
            StructError::Polygon(if slab.is_null() {
                format!("The new slab: the opening {opening} cannot cut it: {reason}")
            } else {
                format!("Slab {slab}: the opening {opening} cannot cut it: {reason}")
            })
        })?;
    }
    Ok(remaining)
}

/// The rings of the slab `outline` minus the opening `cuts` (taken at growth 0 by the
/// marks): its outer loops and the islands the openings leave. The thickness mark and
/// the rib type's lines both read the region from here.
fn rings_outside_openings(
    outline: &[DVec2],
    cuts: &[(Handle, Vec<[f64; 2]>)],
    tol: Tolerance,
    slab: Handle,
) -> Result<Vec<Vec<[f64; 2]>>, StructError> {
    let boundary: Vec<_> = outline.iter().map(|p| p.to_array()).collect();
    if cuts.is_empty() {
        // The kernel's tolerance-aware boolean also cleans an outline that
        // crosses itself within the tolerance (a drawn slab whose closing
        // vertex overshoots by under a micrometre), which the exact
        // triangulation below would otherwise reject as having no triangles.
        subtract_polygon_union(&boundary, &[], tol)
            .map_err(|reason| StructError::Polygon(format!("Slab {slab}: {reason}")))
    } else {
        subtract_openings(&boundary, cuts, tol, slab)
    }
}

fn place_mark_outside_openings(
    units: Units,
    outline: &[DVec2],
    drawn: &Drawn,
    point: &mut Vector3,
    slab: Handle,
    notices: &mut Vec<OpeningNotice>,
) -> Result<Option<OpeningNotice>, StructError> {
    let cuts = opening_cuts(units, outline, drawn, 0.0, notices)?;
    let at = [point.x, point.y];
    let tol = Tolerance::try_new(units.cm(TOLERANCE_CM)?).ok_or(StructError::Malformed)?;
    let curves: Vec<_> = cuts
        .iter()
        .map(|(_, ring)| closed_curve(&ring.iter().copied().map(DVec2::from).collect::<Vec<_>>()))
        .collect();
    if contains(&[closed_curve(outline)], at, tol)
        && !curves
            .iter()
            .any(|curve| contains(std::slice::from_ref(curve), at, tol))
    {
        return Ok(None);
    }
    let remaining = rings_outside_openings(outline, &cuts, tol, slab)?;
    if remaining.is_empty() {
        return Ok(Some(OpeningNotice::MarkCovered));
    }
    let (points, triangles) = kernel::geom2d::triangulate_rings(&remaining);
    let mut best = None;
    for triangle in triangles {
        let a = DVec2::from(points[triangle[0]]);
        let b = DVec2::from(points[triangle[1]]);
        let c = DVec2::from(points[triangle[2]]);
        let centre = a + (b - a) / 3.0 + (c - a) / 3.0;
        if !centre.is_finite() {
            return Err(StructError::Polygon(
                kernel::geom2d::InsetError::Degenerate.to_string(),
            ));
        }
        if contains(&[closed_curve(outline)], centre.to_array(), tol)
            && !curves
                .iter()
                .any(|curve| contains(std::slice::from_ref(curve), centre.to_array(), tol))
        {
            let twice_area = (b - a).perp_dot(c - a).abs();
            if !twice_area.is_finite() {
                return Err(StructError::Polygon(
                    kernel::geom2d::InsetError::Degenerate.to_string(),
                ));
            }
            if best.is_none_or(|(area, _)| twice_area > area) {
                best = Some((twice_area, centre));
            }
        }
    }
    if let Some((_, centre)) = best {
        point.x = centre.x;
        point.y = centre.y;
        return Ok(None);
    }
    Err(StructError::Polygon(
        kernel::geom2d::InsetError::Degenerate.to_string(),
    ))
}

/// The height of the total thickness text of a mark in metres, the solid mark's own
/// text height (plans.dxf).
const MARK_TEXT_HEIGHT_M: f64 = 0.151875;
/// The width factor of the mark texts.
const MARK_WIDTH_FACTOR: f64 = 0.9;
/// The most the lower texts of a hollow mark are of the upper text's height: they are
/// the smaller ones.
const MARK_LOWER_SHARE: f64 = 0.7;
/// The clear space kept between a hollow mark's text and the circle or a dividing line,
/// as a share of the circle's radius.
const MARK_TEXT_CLEARANCE: f64 = 0.07;
/// Where the centroid of a half disc lies from its diameter, and of a quarter disc from
/// each of its radii, as a share of the radius: 4 / (3 pi). A text is centred there.
const MARK_CENTROID: f64 = 4.0 / (3.0 * std::f64::consts::PI);

/// How wide `value` is drawn in Arial at the mark's width factor, as a multiple of its
/// height: the width the horizontal centre of the text is taken over (the advance box,
/// as [`crate::entities::text_start`] centres it).
fn mark_text_aspect(value: &str) -> f64 {
    crate::entities::text_support::text_local_bounds("Arial", value, 9.0, 1.0, 0.0)
        .map(|bounds| {
            let left = f64::from(bounds.ink_min[0]).min(0.0);
            let right = f64::from(bounds.ink_max[0]).max(f64::from(bounds.advance));
            (right - left) / 9.0 * MARK_WIDTH_FACTOR
        })
        .filter(|aspect| aspect.is_finite() && *aspect > 0.0)
        // A digit of Arial is 0.556 em advance under a 0.716 em cap height.
        .unwrap_or(value.chars().count() as f64 * 0.556 / 0.716 * MARK_WIDTH_FACTOR)
}

/// Where a text of a hollow mark is centred and how tall it is.
#[derive(Clone, Copy, Debug, PartialEq)]
struct MarkText {
    /// The text's centre from the mark's centre, in metres.
    at: DVec2,
    /// The text's height in metres.
    height: f64,
}

/// The places and heights of the three texts of a hollow mark of circle `radius`
/// (metres), for texts whose widths over heights are `aspects`: the total in the upper
/// half, the topping in the lower right part, the rib depth in the lower left part.
/// Each is centred at the centroid of its part. The upper text has the solid mark's
/// height unless it would not fit; the two lower texts share one height, at most
/// [`MARK_LOWER_SHARE`] of the upper one, the largest at which both fit. A text fits
/// when it stays [`MARK_TEXT_CLEARANCE`] of the radius off the dividing lines and its
/// corners inside the circle less that clearance.
fn hollow_mark_texts(radius: f64, aspects: [f64; 3]) -> [MarkText; 3] {
    let inner = radius * (1.0 - MARK_TEXT_CLEARANCE);
    let gap = radius * MARK_TEXT_CLEARANCE;
    let centroid = radius * MARK_CENTROID;
    let upper_at = DVec2::new(0.0, centroid);
    let right_at = DVec2::new(centroid, -centroid);
    let left_at = DVec2::new(-centroid, -centroid);
    // The tallest height up to `wanted` at which a text of `aspect` centred at `at`
    // fits its part; a part's fit grows with the height, so it is found by halving.
    let fit = |at: DVec2, aspect: f64, wanted: f64| {
        let fits = |height: f64| {
            let (half_width, half_height) = (aspect * height / 2.0, height / 2.0);
            let clear = if at.y > 0.0 {
                at.y - half_height >= gap
            } else {
                -at.y - half_height >= gap && at.x.abs() - half_width >= gap
            };
            clear
                && DVec2::new(at.x.abs() + half_width, at.y.abs() + half_height).length() <= inner
        };
        if fits(wanted) {
            return wanted;
        }
        let (mut low, mut high) = (0.0, wanted);
        for _ in 0..60 {
            let middle = (low + high) / 2.0;
            if fits(middle) {
                low = middle;
            } else {
                high = middle;
            }
        }
        low
    };
    let upper = fit(upper_at, aspects[0], MARK_TEXT_HEIGHT_M);
    let wanted = MARK_LOWER_SHARE * upper;
    let lower = fit(right_at, aspects[1], wanted).min(fit(left_at, aspects[2], wanted));
    [
        MarkText {
            at: upper_at,
            height: upper,
        },
        MarkText {
            at: right_at,
            height: lower,
        },
        MarkText {
            at: left_at,
            height: lower,
        },
    ]
}

/// One text of a mark at `at`, centred on it, on the mark's layer.
fn mark_attribute(
    tag: &str,
    value: String,
    at: Vector3,
    height: f64,
    normal: Vector3,
) -> Result<AttributeEntity, StructError> {
    let mut attribute = AttributeEntity::simple(tag, value);
    attribute.common.layer = piece_layer(PieceKind::SlabMark).to_owned();
    attribute.insertion_point = at;
    attribute.alignment_point = at;
    attribute.horizontal_alignment = HorizontalAlignment::Center;
    attribute.vertical_alignment = VerticalAlignment::Middle;
    attribute.text_style = "Arial".to_owned();
    attribute.height = height;
    attribute.width_factor = MARK_WIDTH_FACTOR;
    attribute.normal = normal;
    if let Some(start) = crate::entities::text_start::attribute_text_start(&attribute, "Arial")
        .map_err(|message| StructError::Style(message.to_owned()))?
    {
        attribute.insertion_point = start;
    }
    Ok(attribute)
}

/// One thickness mark, using the definition and instance sizes in plans.dxf. A solid or
/// flat slab's is one circle with its thickness in millimetres. A hollow slab's is the
/// circle split in three ([`hollow_mark_texts`]): the total thickness above, the topping
/// (lower right) and the rib depth, the total less the topping (lower left), all in
/// millimetres (the drawing's own convention; no ACI 318-25 clause is cited for it).
fn mark(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    elevation: f64,
    slab_type: SlabType,
    thickness_cm: f64,
    topping_cm: f64,
    drawn: &Drawn,
    slab: Handle,
    notices: &mut Vec<OpeningNotice>,
) -> Result<Insert, StructError> {
    let corners = outline
        .iter()
        .map(|point| PolylineVertex::straight([point.x, point.y]))
        .collect();
    let centre = Curve::Polyline(Polyline {
        vertices: corners,
        closed: true,
    })
    .enclosed_centroid()
    .ok_or(StructError::NoArea)?;
    let mut point = Vector3::new(centre[0], centre[1], elevation);
    if let Some(notice) =
        place_mark_outside_openings(units, outline, drawn, &mut point, slab, notices)?
    {
        notices.push(notice);
    }
    let metre = units.metre()?;
    // checked_size accepts only 0.1 cm = 1 mm steps, apart from its documented
    // floating point noise. A genuinely fractional millimetre is refused there.
    let thickness_cm = checked_size("Thickness", thickness_cm)?;
    let millimetres = |cm: f64| format!("{:.0}", cm * 10.0);
    if !slab_type.is_hollow() {
        let mut insert = Insert::new(MARK_BLOCK, point).with_uniform_scale(0.08505 * metre);
        insert.normal = normal;
        insert.attributes.push(mark_attribute(
            "SLAB",
            millimetres(thickness_cm),
            point,
            MARK_TEXT_HEIGHT_M * metre,
            normal,
        )?);
        return Ok(insert);
    }
    let topping_cm = checked_topping(topping_cm, thickness_cm, true)?;
    let rib_cm = rib_depth_cm(thickness_cm, topping_cm);
    let values = [
        millimetres(thickness_cm),
        millimetres(topping_cm),
        millimetres(rib_cm),
    ];
    let texts = hollow_mark_texts(MARK_RADIUS_M, values.clone().map(|value| mark_text_aspect(&value)));
    let mut insert = Insert::new(HOLLOW_MARK_BLOCK, point).with_uniform_scale(0.08505 * metre);
    insert.normal = normal;
    for ((tag, value), text) in ["SLAB", "TOPPING", "RIB"].into_iter().zip(values).zip(texts) {
        let at = Vector3::new(
            point.x + text.at.x * metre,
            point.y + text.at.y * metre,
            point.z,
        );
        insert
            .attributes
            .push(mark_attribute(tag, value, at, text.height * metre, normal)?);
    }
    Ok(insert)
}

/// The rib type label's height, in metres, and the gap from its line to the label's
/// baseline.
const RIB_LABEL_HEIGHT_M: f64 = 0.25;
const RIB_LABEL_GAP_M: f64 = 0.03;
/// The radius of the thickness mark's circle in metres: the block's circle at the
/// scale [`mark`] inserts it with.
const MARK_RADIUS_M: f64 = 3.1676931331219946 * 0.08505;
/// The clear space between the thickness mark's circle and the rib type's label, in
/// metres.
const RIB_CLEARANCE_M: f64 = 0.1;
/// Each slanted tick of the direction line: its length in metres and its angle to the
/// shaft in degrees.
const RIB_TICK_M: f64 = 0.25;
const RIB_TICK_DEGREES: f64 = 36.0;
/// The shaft's share of the chord it crosses, the shortest shaft in metres, and the
/// share of the chord a chord too short for that shaft gives it.
const RIB_SHAFT_SHARE: f64 = 0.6;
const RIB_SHAFT_MIN_M: f64 = 1.0;
const RIB_SHAFT_SHORT_SHARE: f64 = 0.9;

/// The rib type of a hollow slab drawn with `thickness_cm` that the drawing does not
/// yet name differently. `existing` gives, in drawing order, the thickness in cm and
/// the rib type of every slab record that carries one (any slab type).
///
/// A rib type is identified by the triple (slab thickness, rib width, rib
/// reinforcement text without its ends); sizes are compared on their tenth of a
/// centimetre, the step they are stored on. The new rib type has the default width and
/// no reinforcement. When an existing entry has the same identity the result takes
/// that entry's name, whatever it is (the first such entry in the order given).
/// Otherwise it is named `R -<n>`: `n` is one more than the largest `k` among the
/// existing names that are exactly `R -k` (`k` a positive integer), and 1 when there
/// is none.
pub(crate) fn automatic_rib<'a>(
    thickness_cm: f64,
    existing: impl IntoIterator<Item = (f64, &'a RibSpec)>,
) -> RibSpec {
    let tenths = |cm: f64| (cm * 10.0).round() as i64;
    let wanted = (tenths(thickness_cm), tenths(DEFAULT_RIB_WIDTH_CM), "");
    let mut same = None;
    let mut next = 1_u64;
    for (other_thickness, other) in existing {
        let identity = (
            tenths(other_thickness),
            tenths(other.width_cm),
            other.reinforcement.trim(),
        );
        if same.is_none() && identity == wanted {
            same = Some(other.name.clone());
        }
        let number = other
            .name
            .strip_prefix("R -")
            // The number is written plainly: digits only, and no leading zero (`R -03`
            // does not count).
            .filter(|digits| {
                !digits.is_empty()
                    && !digits.starts_with('0')
                    && digits.bytes().all(|b| b.is_ascii_digit())
            })
            .and_then(|digits| digits.parse::<u64>().ok())
            .filter(|k| *k > 0);
        if let Some(k) = number {
            next = next.max(k.saturating_add(1));
        }
    }
    RibSpec {
        name: same.unwrap_or_else(|| format!("R -{next}")),
        width_cm: DEFAULT_RIB_WIDTH_CM,
        reinforcement: String::new(),
    }
}

/// Whether `point` is a place [`place_mark_outside_openings`] leaves as it is: inside
/// the outline and outside every opening.
fn is_free_point(
    units: Units,
    outline: &[DVec2],
    drawn: &Drawn,
    point: Vector3,
    slab: Handle,
    notices: &mut Vec<OpeningNotice>,
) -> Result<bool, StructError> {
    let mut moved = point;
    let covered = place_mark_outside_openings(units, outline, drawn, &mut moved, slab, notices)?;
    Ok(covered.is_none() && moved.x == point.x && moved.y == point.y)
}

/// The plan marking of a slab's rib type: for each direction its type draws (+X for a
/// hollow X slab, +Y for a hollow Y slab, both for a hollow XY slab) one open
/// polyline of four vertices, a Z (a slanted tick, the shaft along the ribs, a slanted
/// tick on the other side, both ticks leaning back toward the middle of the shaft),
/// and the rib type's name as one label centred above the shaft (turned 90 degrees on
/// a Y line, standing on the line's left). The shaft is 0.6 of the chord of its line
/// inside the slab outline minus its openings, centred on it, and its line stands
/// beside the thickness mark at `mark_at`: below it for X and left of it for Y, else
/// above it for X and right of it for Y, the first place where the whole line and the
/// label are free of the openings. A place counts as taken by openings when any of
/// its points lies inside the outline and inside an opening, or its foot lies inside
/// the outline with no span of the region through it. When openings take the places,
/// the line is drawn at the first place across them and the notice says so; when that
/// place has no span inside the outline, the line goes through the mark itself, still
/// with the notice. When the slab is only too narrow for the line beside the mark (no
/// opening takes a place), the line is drawn through the mark itself, with no notice.
/// The rib's width and reinforcement are data and are not drawn. A solid or flat slab
/// has no ribs, so nothing is drawn for it. The pieces take the slab-mark layer and
/// style.
fn rib_mark(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    slab_type: SlabType,
    rib: &RibSpec,
    mark_at: Vector3,
    drawn: &Drawn,
    slab: Handle,
    notices: &mut Vec<OpeningNotice>,
) -> Result<Vec<(PieceKind, EntityType)>, StructError> {
    if rib.name.trim().is_empty() {
        return Ok(Vec::new());
    }
    let directions: &[DVec2] = match slab_type {
        SlabType::HollowX => &[DVec2::X],
        SlabType::HollowY => &[DVec2::Y],
        SlabType::HollowXY => &[DVec2::X, DVec2::Y],
        SlabType::Solid | SlabType::Flat => return Ok(Vec::new()),
    };
    let metre = units.metre()?;
    let height = RIB_LABEL_HEIGHT_M * metre;
    let gap = RIB_LABEL_GAP_M * metre;
    let tick = RIB_TICK_M * metre;
    // The shaft stands `offset` from the mark's centre, so that its label (which
    // stands on the line's left, `gap` above it and `height` high) stays
    // RIB_CLEARANCE_M clear of the thickness circle on whichever side the line is:
    // 0.26941 + 0.1 + 0.03 + 0.25 = 0.64941 m.
    let offset = (MARK_RADIUS_M + RIB_CLEARANCE_M + RIB_LABEL_GAP_M + RIB_LABEL_HEIGHT_M) * metre;
    // The label's half width from its glyph count: a generous estimate, used only to
    // test that the label stands clear of the openings.
    let half_width = 0.5 * rib.name.chars().count() as f64 * 0.7 * height * 0.9;
    let tolerance = units.cm(TOLERANCE_CM)?;
    let tol = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let slant = RIB_TICK_DEGREES.to_radians();
    let centre = DVec2::new(mark_at.x, mark_at.y);
    let at = |point: DVec2| Vector3::new(point.x, point.y, mark_at.z);
    // The region of the marks: the outline minus its openings at growth 0.
    let cuts = opening_cuts(units, outline, drawn, 0.0, notices)?;
    let rings = match rings_outside_openings(outline, &cuts, tol, slab) {
        Ok(rings) => rings,
        // The polygon operation refuses this outline: the band reports that (it keeps
        // only the marks), and must stay the one to say so, so the rib type's line is
        // looked for in the outline itself, or nowhere when openings take part.
        Err(_) if cuts.is_empty() => vec![outline.iter().map(|p| p.to_array()).collect()],
        Err(_) => Vec::new(),
    };
    let region: Vec<Curve> = rings
        .iter()
        .map(|ring| closed_curve(&ring.iter().copied().map(DVec2::from).collect::<Vec<_>>()))
        .collect();
    let whole = [closed_curve(outline)];
    // The span of the line through `foot` along `direction` that lies inside `curves`
    // and holds `foot` (t = 0), as distances along the direction from `foot`.
    let chord = |curves: &[Curve], foot: DVec2, direction: DVec2| -> Option<[f64; 2]> {
        let line = Curve::XLine(XLine {
            base: foot.to_array(),
            direction: direction.to_array(),
        });
        inside_spans(curves, &line, tol)
            .into_iter()
            .find(|span| span[0] <= tolerance && span[1] >= -tolerance)
    };
    let mut pieces = Vec::new();
    // Each direction is placed on its own. `u` is the direction of the ribs, `n` its
    // left normal (X: (0, 1); Y: (-1, 0)), and `side` the other axis, along which the
    // two places lie either side of the mark.
    for &u in directions {
        let n = u.perp();
        let side = DVec2::new(u.y, u.x);
        let rotation = u.y.atan2(u.x);
        let feet = [centre - side * offset, centre + side * offset];
        // The Z through the chord `span` of the line at `foot`, and its label's
        // alignment point: the shaft is RIB_SHAFT_SHARE of the chord, centred on it;
        // a chord that leaves it under RIB_SHAFT_MIN_M gives min(that, 0.9 of itself).
        let line_at = |foot: DVec2, span: [f64; 2]| -> ([DVec2; 4], DVec2, DVec2) {
            let length = span[1] - span[0];
            let middle = foot + u * (0.5 * (span[0] + span[1]));
            let mut shaft = RIB_SHAFT_SHARE * length;
            if shaft < RIB_SHAFT_MIN_M * metre {
                shaft = (RIB_SHAFT_MIN_M * metre).min(RIB_SHAFT_SHORT_SHARE * length);
            }
            let start = middle - u * (0.5 * shaft);
            let end = middle + u * (0.5 * shaft);
            let lean = u * (tick * slant.cos()) - n * (tick * slant.sin());
            (
                [start + lean, start, end, end - lean],
                middle + n * gap,
                middle,
            )
        };
        let mut chosen = None;
        // Whether an opening is what kept a place from being free: any point of the
        // line or of its label that lies inside the outline and is not free (every
        // point is looked at, not only the first one that fails: that one may lie
        // outside the outline while a later one lies in an opening), or a foot inside
        // the outline with no span of the region through it. A place the outline alone
        // refuses (a slab too narrow for the line) is not that.
        let mut by_openings = false;
        for foot in feet {
            let Some(span) = chord(&region, foot, u) else {
                by_openings |= chord(&whole, foot, u).is_some();
                continue;
            };
            let (vertices, label_at, middle) = line_at(foot, span);
            // Every vertex, the label's alignment point and the label's four corners.
            let mut points = vertices.to_vec();
            points.push(label_at);
            for along in [-half_width, half_width] {
                for lift in [gap, gap + height] {
                    points.push(middle + u * along + n * lift);
                }
            }
            let mut free = true;
            for point in points {
                if !is_free_point(units, outline, drawn, at(point), slab, notices)? {
                    free = false;
                    by_openings |= contains(&whole, point.to_array(), tol);
                }
            }
            if free {
                chosen = Some((vertices, label_at));
                break;
            }
        }
        let (vertices, label_at) = match chosen {
            Some(place) => place,
            // No opening takes a place, the slab is only too narrow for the line beside
            // the mark: the line goes through the mark itself (its foot is the mark's
            // centre, the shaft by the same length rule, the label on its usual side),
            // and no notice is given, for there is nothing to say about openings.
            None if !by_openings => {
                let Some(span) = chord(&whole, centre, u) else {
                    continue;
                };
                let (vertices, label_at, _) = line_at(centre, span);
                (vertices, label_at)
            }
            None => {
                // Openings take the places: the line is drawn at the first one, across
                // them, as far as the outline alone holds it. When that place is outside
                // the outline (the other one being the one the openings took), the line
                // goes through the mark itself, by the same rule. Only when even that has
                // no span inside the outline is nothing drawn; the notice stays.
                let notice = OpeningNotice::RibMarkCovered;
                if !notices.contains(&notice) {
                    notices.push(notice);
                }
                let Some((foot, span)) = chord(&whole, feet[0], u)
                    .map(|span| (feet[0], span))
                    .or_else(|| chord(&whole, centre, u).map(|span| (centre, span)))
                else {
                    continue;
                };
                let (vertices, label_at, _) = line_at(foot, span);
                (vertices, label_at)
            }
        };
        let label = at(label_at);
        let mut text = Text::with_value(rib.name.clone(), label).with_height(height);
        text.style = "Arial".to_owned();
        text.width_factor = 0.9;
        text.horizontal_alignment = TextHorizontalAlignment::Center;
        text.vertical_alignment = TextVerticalAlignment::Baseline;
        text.alignment_point = Some(label);
        text.rotation = rotation;
        text.normal = normal;
        // The stored start of a centred, baseline-aligned text is AutoCAD's, as the
        // thickness mark's attribute keeps it (horizontal 1 = centre, vertical 0 = baseline).
        if let Some(start) = crate::entities::text_start::text_start(
            "Arial",
            &text.value,
            text.height,
            text.width_factor,
            text.oblique_angle,
            text.rotation,
            1,
            0,
            label,
        )
        .map_err(|message| StructError::Style(message.to_owned()))?
        {
            text.insertion_point = start;
        }
        pieces.push((PieceKind::RibMark, EntityType::Text(text)));
        // One open polyline of four vertices with no bulge: tick, shaft, tick.
        let mut line = LwPolyline::new();
        line.vertices = vertices
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point.x, point.y)))
            .collect();
        line.is_closed = false;
        line.normal = normal;
        line.elevation = mark_at.z;
        pieces.push((PieceKind::RibMark, EntityType::LwPolyline(line)));
    }
    Ok(pieces)
}

/// How far above the thickness mark's centre the level mark's default place is, and how far
/// below it (past the rib type's line), in metres: the mark's circle, a gap and the level
/// mark's cross (0.2694 + 0.10 + 0.30), and that and the rib line's 0.649.
const LEVEL_ABOVE_M: f64 = 0.67;
const LEVEL_BELOW_M: f64 = 1.32;

/// What a level adds to a slab.
struct LevelPieces {
    /// The sunk hatch of a solid or flat slab, drawn under everything else.
    sunk: Vec<(PieceKind, EntityType)>,
    /// The level mark: circle, cross, the two solid quadrants and the level.
    mark: Vec<(PieceKind, EntityType)>,
    notices: Vec<String>,
}

/// The pieces a slab's `level` calls for: the hatch of a sunk solid or flat slab, and the level
/// mark. The mark stands at the place the engineer picked ([`MarkSpot::At`], found again from
/// the slab's own shape, [`LevelFrame`]), or, by default and when a picked place has drifted more
/// than [`LEVEL_NEAR_CM`] from the slab, above the thickness mark at `mark_at`: the first of
/// above it and below it where the whole mark is inside the slab and clear of its openings, else
/// on the thickness mark itself with a notice.
fn level_pieces(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    elevation: f64,
    slab_type: SlabType,
    level: &SlabLevel,
    mark_at: Vector3,
    drawn: &Drawn,
    slab: Handle,
    opening_notices: &mut Vec<OpeningNotice>,
) -> Result<LevelPieces, StructError> {
    let mut notices = Vec::new();
    let sunk = if matches!(slab_type, SlabType::Solid | SlabType::Flat) {
        sunk_hatch(units, outline, normal, elevation, drawn, slab, opening_notices)?
    } else {
        Vec::new()
    };
    let tolerance = units.cm(TOLERANCE_CM)?;
    let picked = match level.spot {
        MarkSpot::Centre => None,
        MarkSpot::At { u, v, edge } => {
            let near = units.cm(LEVEL_NEAR_CM)?;
            let place = LevelFrame::restored(outline, edge).map(|frame| frame.point_of(u, v));
            match place {
                Some(place)
                    if level::distance_from_slab(outline, place, tolerance)
                        .is_some_and(|distance| distance <= near + tolerance) =>
                {
                    Some(place)
                }
                _ => {
                    let who = if slab.is_null() {
                        "The new slab".to_owned()
                    } else {
                        format!("Slab {slab}")
                    };
                    notices.push(format!(
                        "{who}: the level mark's place is too far from the slab now; it is drawn at its usual place."
                    ));
                    None
                }
            }
        }
    };
    let centre = match picked {
        Some(place) => place,
        None => default_level_spot(
            units,
            outline,
            elevation,
            &level_text(level.cm),
            mark_at,
            drawn,
            slab,
            opening_notices,
        )?,
    };
    let mark = level::mark_pieces(units, centre, normal, elevation, level.cm)?;
    Ok(LevelPieces {
        sunk,
        mark,
        notices,
    })
}

/// The default place of a level mark: above the thickness mark at `mark_at`, else below it, the
/// first where the circle, the ends of the cross and the corners of the text are all inside the
/// slab and outside its openings; else on the thickness mark, which the notice says.
fn default_level_spot(
    units: Units,
    outline: &[DVec2],
    elevation: f64,
    text: &str,
    mark_at: Vector3,
    drawn: &Drawn,
    slab: Handle,
    opening_notices: &mut Vec<OpeningNotice>,
) -> Result<DVec2, StructError> {
    let base = DVec2::new(mark_at.x, mark_at.y);
    let metre = units.metre()?;
    let size = level::MarkSize::of(units)?;
    for offset in [LEVEL_ABOVE_M, -LEVEL_BELOW_M] {
        let candidate = base + DVec2::new(0.0, offset * metre);
        // The openings' own notices were given by the thickness mark.
        let mut scratch = Vec::new();
        let mut free = true;
        for sample in level::mark_samples(&size, text, candidate) {
            let point = Vector3::new(sample.x, sample.y, elevation);
            if !is_free_point(units, outline, drawn, point, slab, &mut scratch)? {
                free = false;
                break;
            }
        }
        if free {
            return Ok(candidate);
        }
    }
    if !opening_notices.contains(&OpeningNotice::LevelCovered) {
        opening_notices.push(OpeningNotice::LevelCovered);
    }
    Ok(base)
}

/// The hatch of a sunk slab: the slab's rings outside its openings and clear of its supports'
/// faces, one hatch for every outer ring with the islands the openings leave in it. Not associative (it is not bound to the
/// outline), on the sunk layer, in the sunk slab's pattern.
fn sunk_hatch(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    elevation: f64,
    drawn: &Drawn,
    slab: Handle,
    opening_notices: &mut Vec<OpeningNotice>,
) -> Result<Vec<(PieceKind, EntityType)>, StructError> {
    let pattern = sunk_pattern();
    let metre = units.metre()?;
    let rings = hatch_rings(units, outline, drawn, slab, opening_notices)?;
    ring_hatches(units, &rings, PieceKind::SlabSunk, |vertices| {
        let mut hatch = rib_hatch(vertices, normal, elevation, pattern, metre)?;
        hatch.is_associative = false;
        Ok(hatch)
    })
}

/// The pick area of a slab: a solid fill over the slab's rings outside its openings and clear of
/// its supports' faces, so that a click anywhere inside the slab, and not only on its outline, finds it. One hatch for every
/// outer ring with the islands the openings leave in it, on the pick-area layer. It is built
/// first among a slab's pieces, so it is added, and drawn, under the rest.
///
/// The area is there for the pick: when the supports cannot be cut out it is the rings outside the
/// openings alone, and when the openings cannot be cut out of the outline either (the polygon
/// boolean refuses) it is the whole outline with no islands and the slab is drawn as it would
/// have been. A slab the supports cover wholly has no area. A refusal the openings cause is reported by the pieces that need the cut (the
/// marks, the ribs), not here.
fn area_hatches(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    elevation: f64,
    drawn: &Drawn,
    slab: Handle,
) -> Result<Vec<(PieceKind, EntityType)>, StructError> {
    // The openings' own notices are given by the thickness mark.
    let mut scratch = Vec::new();
    let rings = match hatch_rings(units, outline, drawn, slab, &mut scratch) {
        Ok(rings) => rings,
        Err(_) => {
            let mut ring: Vec<[f64; 2]> = outline.iter().map(|point| point.to_array()).collect();
            if signed_area(&ring) < 0.0 {
                ring.reverse();
            }
            vec![ring]
        }
    };
    ring_hatches(units, &rings, PieceKind::SlabArea, |vertices| {
        Ok(area_hatch(vertices, normal, elevation))
    })
}

/// The rings a hatch of the slab fills: the slab outside its openings and outside the faces of
/// the beams, walls and columns it sits on (the boundary stays on their centre lines, the hatch
/// stops at their faces). When the supports cannot be cut out (the polygon boolean or a
/// support's own line refuses) the hatch keeps to the openings alone, as it did before the
/// supports were cut out. No rings is not an error: the supports cover the whole slab.
fn hatch_rings(
    units: Units,
    outline: &[DVec2],
    drawn: &Drawn,
    slab: Handle,
    opening_notices: &mut Vec<OpeningNotice>,
) -> Result<Vec<Vec<[f64; 2]>>, StructError> {
    let tolerance = units.cm(TOLERANCE_CM)?;
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let cuts = opening_cuts(units, outline, drawn, 0.0, opening_notices)?;
    // The arc walls' notices are the band's to give.
    let mut scratch = Vec::new();
    let faces = support_face_cuts(units, outline, drawn, 0.0, &mut scratch).and_then(|mut faces| {
        retain_near(&mut faces, outline, tolerance)?;
        Ok(faces)
    });
    let cut_out = match faces {
        Ok(faces) if !faces.is_empty() => {
            let boundary: Vec<_> = outline.iter().map(|point| point.to_array()).collect();
            let union: Vec<_> = cuts
                .iter()
                .map(|(_, ring)| ring.clone())
                .chain(faces)
                .collect();
            subtract_polygon_union(&boundary, &union, slack).ok()
        }
        _ => None,
    };
    let mut rings = match cut_out {
        Some(rings) => rings,
        None => rings_outside_openings(outline, &cuts, slack, slab)?,
    };
    rings.retain(|ring| signed_area(ring).abs() > perimeter_of(ring) * tolerance);
    for ring in &mut rings {
        if let Some(first) = (0..ring.len()).min_by(|&a, &b| {
            left_to_right(DVec2::from(ring[a]), DVec2::from(ring[b]), tolerance)
        }) {
            ring.rotate_left(first);
        }
    }
    Ok(rings)
}

/// One hatch of `part` for every outer ring of `rings` (left to right), made by `make` from the
/// ring's corners, with the islands inside that ring added to it as inner loops.
fn ring_hatches(
    units: Units,
    rings: &[Vec<[f64; 2]>],
    part: PieceKind,
    make: impl Fn(&[Vector2]) -> Result<Hatch, StructError>,
) -> Result<Vec<(PieceKind, EntityType)>, StructError> {
    let tolerance = units.cm(TOLERANCE_CM)?;
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let (mut outers, mut islands): (Vec<_>, Vec<_>) = rings
        .iter()
        .cloned()
        .partition(|ring| signed_area(ring) > 0.0);
    outers.sort_by(|a, b| left_to_right(DVec2::from(a[0]), DVec2::from(b[0]), tolerance));
    islands.sort_by(|a, b| left_to_right(DVec2::from(a[0]), DVec2::from(b[0]), tolerance));
    let curves: Vec<_> = outers
        .iter()
        .map(|ring| closed_curve(&ring.iter().copied().map(DVec2::from).collect::<Vec<_>>()))
        .collect();
    let owners: Vec<Option<usize>> = islands
        .iter()
        .map(|island| {
            outers
                .iter()
                .enumerate()
                .filter(|(index, _)| {
                    contains(std::slice::from_ref(&curves[*index]), island[0], slack)
                })
                .min_by(|(_, a), (_, b)| signed_area(a).total_cmp(&signed_area(b)))
                .map(|(index, _)| index)
        })
        .collect();
    let mut pieces = Vec::new();
    for (index, outer) in outers.iter().enumerate() {
        let vertices: Vec<_> = outer.iter().map(|p| Vector2::new(p[0], p[1])).collect();
        let mut hatch = make(&vertices)?;
        for (ring, owner) in islands.iter().zip(&owners) {
            if *owner != Some(index) {
                continue;
            }
            let vertices: Vec<_> = ring.iter().map(|p| Vector2::new(p[0], p[1])).collect();
            let mut path = BoundaryPath::with_flags(BoundaryPathFlags::from_bits(
                crate::scene::loop_path_bits(1, false),
            ));
            path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(vertices, true)));
            hatch.paths.push(path);
        }
        hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
        pieces.push((part, EntityType::Hatch(hatch)));
    }
    Ok(pieces)
}

/// Whether the drawing already has the block `block` of a thickness mark and the text
/// style its texts are written in.
pub(crate) fn mark_style_is_ready(doc: &CadDocument, block: &str) -> bool {
    doc.block_records.contains(block) && doc.text_styles.contains("Arial")
}

/// The thickness mark block `piece` is an insert of, when it is one.
fn mark_block_of(piece: &EntityType) -> Option<&'static str> {
    let EntityType::Insert(insert) = piece else {
        return None;
    };
    [MARK_BLOCK, HOLLOW_MARK_BLOCK]
        .into_iter()
        .find(|block| insert.block_name.eq_ignore_ascii_case(block))
}

/// Whether binding `piece` would write the block or text style of a thickness mark that
/// the drawing does not have yet: such a step is more than an entity delta, so only the
/// structure image takes it back.
pub(crate) fn mark_style_is_missing(doc: &CadDocument, piece: &EntityType) -> bool {
    mark_block_of(piece).is_some_and(|block| !mark_style_is_ready(doc, block))
}

/// The definition of the hollow mark block: the circle, a horizontal diameter, a vertical
/// radius from the centre down, and one attribute definition in each of the three parts
/// (`SLAB` the total above, `TOPPING` lower right, `RIB` lower left), centred at the
/// centroid of the part, in block units.
fn hollow_mark_definition(doc: &CadDocument) -> Result<Vec<EntityType>, String> {
    let layer = piece_layer(PieceKind::SlabMark);
    let radius = 3.1676931331219946;
    let centroid = radius * MARK_CENTROID;
    // The mark's scale is 0.08505 m per block unit.
    let unit = 0.08505;
    let parts = [
        ("SLAB", "000", "TOTAL", DVec2::new(0.0, centroid), MARK_TEXT_HEIGHT_M),
        (
            "TOPPING",
            "00",
            "TOPPING",
            DVec2::new(centroid, -centroid),
            MARK_TEXT_HEIGHT_M * MARK_LOWER_SHARE * 0.75,
        ),
        (
            "RIB",
            "000",
            "RIB",
            DVec2::new(-centroid, -centroid),
            MARK_TEXT_HEIGHT_M * MARK_LOWER_SHARE * 0.75,
        ),
    ];
    let mut entities = Vec::new();
    for (tag, default, prompt, at, height) in parts {
        let mut definition = AttributeDefinition::new(tag.into(), prompt.into(), default.into());
        definition.common.layer = layer.to_owned();
        definition.common.color = codec::types::Color::Index(3);
        definition.alignment_point = Vector3::new(at.x, at.y, 0.0);
        definition.insertion_point = definition.alignment_point;
        definition.height = height / unit;
        definition.width_factor = MARK_WIDTH_FACTOR;
        definition.text_style = "Arial".to_owned();
        definition.horizontal_alignment = HorizontalAlignment::Center;
        definition.vertical_alignment = VerticalAlignment::Middle;
        // The stored start is where AutoCAD puts the tag, as the save pass would store it.
        let font = crate::entities::text_support::resolve_text_style(&definition.text_style, doc)
            .font_name;
        if let Some(start) = crate::entities::text_start::text_start(
            &font,
            &definition.tag,
            definition.height,
            definition.width_factor,
            definition.oblique_angle,
            definition.rotation,
            definition.horizontal_alignment.to_value(),
            definition.vertical_alignment.to_value(),
            definition.alignment_point,
        )? {
            definition.insertion_point = start;
        }
        entities.push(EntityType::AttributeDefinition(definition));
    }
    let mut circle = Circle::from_center_radius(Vector3::ZERO, radius);
    circle.common.layer = layer.to_owned();
    entities.push(EntityType::Circle(circle));
    for (from, to) in [
        (Vector3::new(-radius, 0.0, 0.0), Vector3::new(radius, 0.0, 0.0)),
        (Vector3::ZERO, Vector3::new(0.0, -radius, 0.0)),
    ] {
        let mut line = codec::entities::Line::new();
        line.start = from;
        line.end = to;
        line.common.layer = layer.to_owned();
        entities.push(EntityType::Line(line));
    }
    Ok(entities)
}

/// Bind a mark inside its owner's transaction; an existing definition is untouched.
pub(crate) fn bind_mark(scene: &mut Scene, entity: &mut EntityType) -> Result<(), String> {
    let Some(block) = mark_block_of(entity) else {
        return Ok(());
    };
    let EntityType::Insert(insert) = entity else {
        return Ok(());
    };
    if !mark_style_is_ready(&scene.document, block) && scene.is_recording_undo() {
        scene.poison_undo_recording();
    }
    if !scene.document.text_styles.contains("Arial") {
        let mut style = codec::tables::TextStyle::new("Arial");
        style.handle = scene.document.allocate_handle();
        style.font_file = "arial.ttf".to_owned();
        scene
            .document
            .text_styles
            .add(style)
            .map_err(|error| error.to_string())?;
    }
    if block == HOLLOW_MARK_BLOCK && !scene.document.block_records.contains(block) {
        let entities = hollow_mark_definition(&scene.document)?;
        let mut added = scene.define_block_from_owned_entities(entities, block, DVec3::ZERO)?;
        if let Some(record) = scene.document.block_records.get_mut(block) {
            record.flags.has_attributes = true;
            added.extend([record.block_entity_handle, record.block_end_handle]);
        }
        // As for the solid mark below: the definition joins the open undo step as new.
        if scene.is_recording_undo() {
            for handle in added {
                scene.record_undo_before(handle, None);
            }
        }
    }
    if block == MARK_BLOCK && !scene.document.block_records.contains(MARK_BLOCK) {
        if !scene.document.text_styles.contains("ROMANS") {
            let mut style = codec::tables::TextStyle::new("ROMANS");
            style.handle = scene.document.allocate_handle();
            style.font_file = "romans.shx".to_owned();
            scene
                .document
                .text_styles
                .add(style)
                .map_err(|error| error.to_string())?;
        }
        let mut definition = AttributeDefinition::new("SLAB".into(), "S-NO".into(), "000".into());
        definition.common.layer = piece_layer(PieceKind::SlabMark).to_owned();
        definition.common.color = codec::types::Color::Index(3);
        // AutoCAD's start for the tag in romans.shx (logs/ac2/mlprobe/attdef-res.txt), kept when that
        // font is not found and only a stand-in could measure it.
        definition.insertion_point = Vector3::new(-3.619047619106043, -1.2500000000198952, 0.0);
        definition.alignment_point = Vector3::new(
            -0.00000000000022737367544323206,
            0.00000000000028421709430404007,
            0.0,
        );
        definition.height = 2.500000000040359;
        definition.width_factor = 0.8;
        definition.text_style = "ROMANS".to_owned();
        definition.horizontal_alignment = HorizontalAlignment::Center;
        definition.vertical_alignment = VerticalAlignment::Middle;
        // The stored start is where AutoCAD puts the tag, as the save pass would store it.
        let font = crate::entities::text_support::resolve_text_style(
            &definition.text_style,
            &scene.document,
        )
        .font_name;
        if let Some(start) = crate::entities::text_start::text_start(
            &font,
            &definition.tag,
            definition.height,
            definition.width_factor,
            definition.oblique_angle,
            definition.rotation,
            definition.horizontal_alignment.to_value(),
            definition.vertical_alignment.to_value(),
            definition.alignment_point,
        )? {
            definition.insertion_point = start;
        }
        let mut circle = Circle::from_center_radius(Vector3::ZERO, 3.1676931331219946);
        circle.common.layer = piece_layer(PieceKind::SlabMark).to_owned();
        let mut added = scene.define_block_from_owned_entities(
            vec![
                EntityType::AttributeDefinition(definition),
                EntityType::Circle(circle),
            ],
            MARK_BLOCK,
            DVec3::ZERO,
        )?;
        if let Some(block) = scene.document.block_records.get_mut(MARK_BLOCK) {
            block.flags.has_attributes = true;
            added.extend([block.block_entity_handle, block.block_end_handle]);
        }
        // The definition is added straight to the document; its entities join
        // the open undo step as new, so one undo removes them with the record.
        if scene.is_recording_undo() {
            for handle in added {
                scene.record_undo_before(handle, None);
            }
        }
    }
    for attribute in &mut insert.attributes {
        let Some(definition) = scene
            .document
            .entities_in_block(block)
            .find_map(|entity| match entity {
                EntityType::AttributeDefinition(definition)
                    if definition.tag.eq_ignore_ascii_case(&attribute.tag) =>
                {
                    Some(definition)
                }
                _ => None,
            })
        else {
            continue;
        };
        attribute.attdef_handle = definition.common.handle;
        let font = crate::entities::text_support::resolve_text_style(
            &attribute.text_style,
            &scene.document,
        ).font_name;
        if let Some(start) = crate::entities::text_start::attribute_text_start(attribute, &font)? {
            attribute.insertion_point = start;
        }
    }
    Ok(())
}

/// The drawing-only pieces of one slab, before they are added to a drawing.
pub(crate) struct SlabPieces {
    /// For each hollow region, its outer and island bands then its ribs, followed
    /// by one slab mark and, for a hollow slab with a rib type, for each direction of
    /// its type one label of that rib type and the Z line (an open four-vertex
    /// polyline: tick, shaft, tick) beneath it. A failed subtraction leaves only the
    /// marks. Pieces carry no record or handle yet: the caller links each rib path
    /// to the corresponding band loop once they have handles.
    pub(crate) pieces: Vec<(PieceKind, EntityType)>,
    /// What the drawing should say about this slab, with a failed subtraction first.
    pub(crate) notices: Vec<String>,
    band_error: Option<kernel::geom2d::InsetError>,
    opening_notices: Vec<OpeningNotice>,
}

/// The cuts that the supports of `drawn` (beams, walls, their solid bands grown `band` past their
/// faces) and its columns (grown `band` too) make in a slab with `outline`, as the rings to take
/// away from it, and the arc walls that get no cut named in `notices`. With `band` 0 they are the
/// supports' own faces: what every hatch of the slab stops at, while the slab's boundary stays on
/// their centre lines. One place for the hollow slab's solid band and for every hatch.
///
/// A column that a support with a solid band runs on (a dropped or inverted beam, a wall: its body
/// on the column, passing it or ending in it) takes no band of its own: the band there stays the
/// support's, `band` from its face, with no step around the column, and only the column itself is
/// cut. A column on hidden beams alone, which carry no solid band, and a column no support runs on
/// keep the band around them (the engineer, 2026-11-20).
fn support_face_cuts(
    units: Units,
    outline: &[DVec2],
    drawn: &Drawn,
    band: f64,
    notices: &mut Vec<String>,
) -> Result<Vec<Vec<[f64; 2]>>, StructError> {
    let tolerance = units.cm(TOLERANCE_CM)?;
    let bounds = |ring: &[[f64; 2]]| {
        ring.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), point| (low.min(DVec2::from(*point)), high.max(DVec2::from(*point))),
        )
    };
    let boundary: Vec<_> = outline.iter().map(|point| point.to_array()).collect();
    let (low, high) = bounds(&boundary);
    let (low, high) = (
        low - DVec2::splat(tolerance),
        high + DVec2::splat(tolerance),
    );
    if !(low.is_finite() && high.is_finite()) {
        return Err(StructError::Malformed);
    }
    let touches = |bounds: [DVec2; 2]| {
        bounds[1].x >= low.x
            && bounds[0].x <= high.x
            && bounds[1].y >= low.y
            && bounds[0].y <= high.y
    };
    let mut cuts = Vec::new();
    let mut arc_walls = Vec::new();
    for (handle, bounds, half_cm) in &drawn.wall_arcs {
        let reach = DVec2::splat(units.cm(*half_cm)? + band);
        if !arc_walls.contains(handle) && touches([bounds[0] - reach, bounds[1] + reach]) {
            arc_walls.push(*handle);
            notices.push(format!(
                "Wall {handle}: its arc segments get no solid band."
            ));
        }
    }
    let mut bases = Vec::with_capacity(drawn.supports.len());
    for support in &drawn.supports {
        let half = units.cm(support.half_width_cm)?;
        let end = if support.solid_band { band } else { 0.0 };
        let width = half + end;
        let mut rings = Vec::new();
        let (rectangles, free) =
            support_cuts(&support.points, width, [end; 2], tolerance, &mut rings)?;
        bases.push((
            support.handle,
            rings.into_iter().take(rectangles).collect::<Vec<_>>(),
            free,
        ));
    }
    // The bodies of the supports that carry a solid band, each with its box, a hair inside their faces
    // so that a support that only lies against a column's face does not count as running on it.
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    let mut banded: Vec<([DVec2; 2], [DVec2; 4])> = Vec::new();
    if band > 0.0 {
        for support in drawn.supports.iter().filter(|support| support.solid_band) {
            let half = (units.cm(support.half_width_cm)? - 3.0 * tolerance).max(0.0);
            for pair in support.points.windows(2) {
                let (a, b) = (plan(pair[0]), plan(pair[1]));
                let span = b - a;
                let length = span.length();
                if !(length.is_finite() && length >= tolerance) {
                    continue;
                }
                let normal = span.perp() * (half / length);
                let body = [a + normal, b + normal, b - normal, a - normal];
                let (low, high) = body.iter().fold(
                    (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
                    |(low, high), point| (low.min(*point), high.max(*point)),
                );
                banded.push(([low, high], body));
            }
        }
    }
    let mut end_columns = Vec::new();
    for (column, column_bounds) in drawn
        .columns
        .iter()
        .zip(&drawn.column_bounds)
    {
        // The grown ring reaches a band past the column.
        if !touches([column_bounds[0] - DVec2::splat(band), column_bounds[1] + DVec2::splat(band)]) {
            continue;
        }
        let mut ring: Vec<DVec2> = Vec::with_capacity(column.len());
        for point in column.iter().map(|point| plan(*point)) {
            if ring.last().is_none_or(|last| (point - *last).length() >= tolerance) {
                ring.push(point);
            }
        }
        if ring.len() > 1 && (ring[ring.len() - 1] - ring[0]).length() < tolerance {
            ring.pop();
        }
        let raw: Vec<_> = ring.iter().map(|point| point.to_array()).collect();
        let area = signed_area(&raw);
        if !area.is_finite() {
            return Err(StructError::Malformed);
        }
        let grown = (|| {
            let mut grown = Vec::with_capacity(ring.len());
            for index in 0..ring.len() {
                let point = ring[index];
                let before = point - ring[(index + ring.len() - 1) % ring.len()];
                let after = ring[(index + 1) % ring.len()] - point;
                let (first, second) = (before.length(), after.length());
                if !(first.is_finite() && second.is_finite() && first > 0.0 && second > 0.0) {
                    return None;
                }
                let (incoming, outgoing) = (before / first, after / second);
                let n1 = DVec2::new(incoming.y, -incoming.x) * area.signum();
                let n2 = DVec2::new(outgoing.y, -outgoing.x) * area.signum();
                let denominator = 1.0 + n1.dot(n2);
                if !denominator.is_finite() {
                    return None;
                }
                // A corner sharper than the four-band mitre limit is bevelled,
                // as the supports' joints are squared.
                let corners = if denominator >= 0.125 || (n1 - n2).length() * band < tolerance {
                    vec![point + (n1 + n2) * (band / denominator.max(0.125))]
                } else {
                    vec![point + n1 * band, point + n2 * band]
                };
                for point in corners {
                    if !point.is_finite() {
                        return None;
                    }
                    grown.push(point.to_array());
                }
            }
            Some(grown)
        })();
        let grown = grown.ok_or(StructError::Malformed)?;
        // A column a banded support runs on is inside that support's band already: no band is grown
        // around it, only the column itself is cut.
        let on_band = ring.len() >= 3
            && banded.iter().any(|(bounds, body)| {
                bounds[1].x >= column_bounds[0].x - tolerance
                    && bounds[0].x <= column_bounds[1].x + tolerance
                    && bounds[1].y >= column_bounds[0].y - tolerance
                    && bounds[0].y <= column_bounds[1].y + tolerance
                    && attach::polygons_touch(body, &ring, slack)
            });
        // A free end that reaches the column still fills through to a band past its far face.
        end_columns.push(grown.clone());
        cuts.push(if on_band { raw } else { grown });
    }
    for (support, (_, _, free)) in drawn.supports.iter().zip(&bases) {
        let end = if support.solid_band { band } else { 0.0 };
        let width = units.cm(support.half_width_cm)? + end;
        // A free end that meets another support (or a column) is a joint: its
        // pieces fill that cut up to its far face, and no cap of its own pokes
        // past it. An end that meets nothing keeps its cap.
        let mut ends = [end; 2];
        for (index, (point, dir)) in free.iter().flatten().enumerate() {
            // A support meets another one it crosses at 30 degrees or more;
            // along a near-parallel one the ray would run the other's whole
            // length, so that end keeps its own cap. A rectangle's first edge
            // runs along its segment.
            let crossing = |ring: &&Vec<[f64; 2]>| {
                let axis = (DVec2::from(ring[1]) - DVec2::from(ring[0])).normalize_or_zero();
                dir.perp_dot(axis).abs() >= 0.5
            };
            for ring in bases
                .iter()
                .filter(|(handle, _, _)| *handle != support.handle)
                .flat_map(|(_, rings, _)| rings)
                .filter(crossing)
                .chain(&end_columns)
            {
                if let Some(piece) = meeting_piece(*point, *dir, width, ring, tolerance)? {
                    cuts.push(piece);
                    ends[index] = 0.0;
                }
            }
        }
        support_cuts(&support.points, width, ends, tolerance, &mut cuts)?;
    }
    Ok(cuts)
}

/// Drops the cuts whose box misses the box of `outline` (grown by the tolerance): they cannot touch it.
fn retain_near(
    cuts: &mut Vec<Vec<[f64; 2]>>,
    outline: &[DVec2],
    tolerance: f64,
) -> Result<(), StructError> {
    let bounds = |ring: &[[f64; 2]]| {
        ring.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), point| (low.min(DVec2::from(*point)), high.max(DVec2::from(*point))),
        )
    };
    let boundary: Vec<_> = outline.iter().map(|point| point.to_array()).collect();
    let (low, high) = bounds(&boundary);
    let (low, high) = (low - DVec2::splat(tolerance), high + DVec2::splat(tolerance));
    if !(low.is_finite() && high.is_finite()) {
        return Err(StructError::Malformed);
    }
    cuts.retain(|ring| {
        let (cut_low, cut_high) = bounds(ring);
        cut_high.x >= low.x && cut_low.x <= high.x && cut_high.y >= low.y && cut_low.y <= high.y
    });
    Ok(())
}

/// Rectangular segment cuts and convex outer mitre wedges for one support.
/// Squared joints extend each rectangle by its width; free ends use `ends`.
/// Returns the rectangle count and the free ends' outward rays, if any.
fn support_cuts(
    points: &[DVec3],
    width: f64,
    ends: [f64; 2],
    tolerance: f64,
    cuts: &mut Vec<Vec<[f64; 2]>>,
) -> Result<(usize, Option<[(DVec2, DVec2); 2]>), StructError> {
    let mut path: Vec<DVec2> = Vec::with_capacity(points.len());
    for point in points {
        let point = plan(*point);
        if !point.is_finite() {
            return Err(StructError::Malformed);
        }
        if path
            .last()
            .is_none_or(|last| (point - *last).length() >= 3.0 * tolerance)
        {
            path.push(point);
        }
    }
    // Three tolerances: a shorter segment's rectangle would be a sliver the
    // kernel refuses (area <= perimeter x tolerance), voiding the whole slab.
    let closed = path.len() > 3 && (path[path.len() - 1] - path[0]).length() < tolerance * 3.0;
    if closed {
        path.pop();
    }
    let segments = if closed {
        path.len()
    } else {
        path.len().saturating_sub(1)
    };
    if segments == 0 {
        return Ok((0, None));
    }
    let mut dirs = Vec::with_capacity(segments);
    for index in 0..segments {
        let span = path[(index + 1) % path.len()] - path[index];
        let length = span.length();
        if !length.is_finite() || length < tolerance {
            return Err(StructError::Malformed);
        }
        dirs.push(span / length);
    }
    let squared = |incoming: DVec2, outgoing: DVec2| -> Result<bool, StructError> {
        let denominator = 1.0 + incoming.dot(outgoing);
        if !denominator.is_finite() {
            return Err(StructError::Malformed);
        }
        Ok(denominator < 0.125)
    };
    for segment in 0..segments {
        let start = if !closed && segment == 0 {
            ends[0]
        } else if squared(dirs[(segment + segments - 1) % segments], dirs[segment])? {
            width
        } else {
            0.0
        };
        let finish = if !closed && segment + 1 == segments {
            ends[1]
        } else if squared(dirs[segment], dirs[(segment + 1) % segments])? {
            width
        } else {
            0.0
        };
        let dir = dirs[segment];
        let a = path[segment] - dir * start;
        let b = path[(segment + 1) % path.len()] + dir * finish;
        let normal = dir.perp() * width;
        let quad = [a - normal, b - normal, b + normal, a + normal];
        if quad.iter().any(|point| !point.is_finite()) {
            return Err(StructError::Malformed);
        }
        cuts.push(quad.map(|point| point.to_array()).to_vec());
    }
    for vertex in (if closed { 0 } else { 1 })..segments {
        let incoming = dirs[(vertex + segments - 1) % segments];
        let outgoing = dirs[vertex];
        if squared(incoming, outgoing)? {
            continue;
        }
        let turn = incoming.perp_dot(outgoing);
        let denominator = 1.0 + incoming.dot(outgoing);
        let at = path[vertex];
        let n1 = incoming.perp() * (-turn.signum() * width);
        let n2 = outgoing.perp() * (-turn.signum() * width);
        let mitre = (n1 + n2) / denominator;
        if !(turn.is_finite() && mitre.is_finite()) {
            return Err(StructError::Malformed);
        }
        // The wedge is a kite of area width x t and perimeter 2(width + t), t
        // its tip's distance from either face offset. One the kernel would
        // call a sliver (with a margin of two) is a straight joint.
        let t = (mitre - n1).length();
        if width * t <= 4.0 * tolerance * (width + t) {
            continue;
        }
        let (t, _) = line_line(
            n1.to_array(),
            incoming.to_array(),
            n2.to_array(),
            outgoing.to_array(),
        )
        .ok_or(StructError::Malformed)?;
        let tip = DVec2::from(
            Curve::XLine(kernel::geom2d::XLine {
                base: (at + n1).to_array(),
                direction: incoming.to_array(),
            })
            .point_at(t),
        );
        let quad = [at, at + n1, tip, at + n2];
        if quad.iter().any(|point| !point.is_finite()) {
            return Err(StructError::Malformed);
        }
        cuts.push(quad.map(|point| point.to_array()).to_vec());
    }
    let free = (!closed).then(|| [(path[0], -dirs[0]), (path[segments], dirs[segments - 1])]);
    Ok((segments, free))
}

/// Where an outward ray starting inside a convex cut leaves its boundary: the
/// distance along the ray and the face it leaves by (its start, its direction
/// and the sign that makes the cut's side of it positive).
fn cut_exit(
    point: DVec2,
    dir: DVec2,
    ring: &[[f64; 2]],
    tolerance: f64,
) -> Result<Option<(f64, DVec2, DVec2, f64)>, StructError> {
    let area = signed_area(ring);
    if !area.is_finite() || area == 0.0 {
        return Err(StructError::Malformed);
    }
    let mut exit: Option<(f64, DVec2, DVec2, f64)> = None;
    for index in 0..ring.len() {
        let a = DVec2::from(ring[index]);
        let edge = DVec2::from(ring[(index + 1) % ring.len()]) - a;
        let length = edge.length();
        if !length.is_finite() || length == 0.0 {
            return Err(StructError::Malformed);
        }
        let distance = area.signum() * edge.perp_dot(point - a) / length;
        let slope = area.signum() * edge.perp_dot(dir) / length;
        if !(distance.is_finite() && slope.is_finite()) {
            return Err(StructError::Malformed);
        }
        if distance < -tolerance {
            return Ok(None);
        }
        if slope < 0.0 {
            let Some((at, _)) = line_line(
                point.to_array(),
                dir.to_array(),
                a.to_array(),
                edge.to_array(),
            ) else {
                // A parallel face is not an exit, even if slope has negative roundoff.
                continue;
            };
            let at = at.max(0.0);
            if exit.is_none_or(|(known, ..)| at < known) {
                exit = Some((at, a, edge, area.signum()));
            }
        }
    }
    Ok(exit)
}

/// The band a support's free end carries into another support's cut that it
/// ends inside: its own strip, from the end along its direction, as far as the
/// face its centreline leaves that cut by and never past it.
fn meeting_piece(
    point: DVec2,
    dir: DVec2,
    width: f64,
    ring: &[[f64; 2]],
    tolerance: f64,
) -> Result<Option<Vec<[f64; 2]>>, StructError> {
    let Some((exit, a, edge, sign)) = cut_exit(point, dir, ring, tolerance)? else {
        return Ok(None);
    };
    let reach = ring
        .iter()
        .map(|vertex| (DVec2::from(*vertex) - point).dot(dir))
        .fold(exit, f64::max);
    let normal = dir.perp() * width;
    let strip = [
        point - normal,
        point - normal + dir * reach,
        point + normal + dir * reach,
        point + normal,
    ];
    // Clip the convex strip to the cut's side of the exit face.
    let side = |p: DVec2| sign * edge.perp_dot(p - a);
    let mut piece = Vec::with_capacity(5);
    for index in 0..strip.len() {
        let (p, q) = (strip[index], strip[(index + 1) % strip.len()]);
        let (at_p, at_q) = (side(p), side(q));
        if at_p >= 0.0 {
            piece.push(p);
        }
        if (at_p > 0.0 && at_q < 0.0) || (at_p < 0.0 && at_q > 0.0) {
            if let Some((t, _)) =
                line_line(p.to_array(), (q - p).to_array(), a.to_array(), edge.to_array())
            {
                piece.push(along(line_between(p, q), t));
            }
        }
    }
    if piece.iter().any(|point| !point.is_finite()) {
        return Err(StructError::Malformed);
    }
    let piece: Vec<[f64; 2]> = piece.into_iter().map(|point| point.to_array()).collect();
    if piece.len() < 3 || signed_area(&piece).abs() <= 4.0 * perimeter_of(&piece) * tolerance {
        return Ok(None);
    }
    Ok(Some(piece))
}

/// The pieces of a slab with `outline` in its frame (`normal`, `elevation`), its
/// type and thickness, and the drawing it lies in: the solid band and ribs of a
/// hollow block and one mark for every slab kind, and the label and Z lines of the
/// slab's `rib` type when it is hollow and has one. A slab with a `level` also gets its level
/// mark, and a sunk solid or flat slab the hatch that shows it ([`level_pieces`]).
pub(crate) fn build_pieces(
    units: Units,
    outline: &[DVec2],
    normal: Vector3,
    elevation: f64,
    slab_type: SlabType,
    thickness_cm: f64,
    topping_cm: f64,
    band_cm: f64,
    rib: Option<&RibSpec>,
    level: Option<&SlabLevel>,
    drawn: &Drawn,
    handle: Handle,
) -> Result<SlabPieces, StructError> {
    let mut opening_notices = Vec::new();
    let mark = mark(
        units,
        outline,
        normal,
        elevation,
        slab_type,
        thickness_cm,
        topping_cm,
        drawn,
        handle,
        &mut opening_notices,
    )?;
    let Some(pattern) = rib_pattern(slab_type) else {
        // A solid or flat slab: the pick area and the sunk hatch under everything, then its mark,
        // then the level.
        let mut notices = Vec::new();
        let mut pieces = area_hatches(units, outline, normal, elevation, drawn, handle)?;
        let mut level_mark = Vec::new();
        if let Some(level) = level {
            let built = level_pieces(
                units,
                outline,
                normal,
                elevation,
                slab_type,
                level,
                mark.insert_point,
                drawn,
                handle,
                &mut opening_notices,
            )?;
            pieces.extend(built.sunk);
            level_mark = built.mark;
            notices = built.notices;
        }
        pieces.push((PieceKind::SlabMark, EntityType::Insert(mark)));
        pieces.extend(level_mark);
        return Ok(SlabPieces {
            pieces,
            notices,
            band_error: None,
            opening_notices,
        });
    };
    let tolerance = units.cm(TOLERANCE_CM)?;
    let band = units.cm(band_cm)?;
    let boundary: Vec<_> = outline.iter().map(|point| point.to_array()).collect();
    let mut notices = Vec::new();
    let mut cuts = support_face_cuts(units, outline, drawn, band, &mut notices)?;
    let openings = opening_cuts(units, outline, drawn, band, &mut opening_notices)?;
    let opening_took_part = !openings.is_empty();
    cuts.extend(openings.into_iter().map(|(_, ring)| ring));
    retain_near(&mut cuts, outline, tolerance)?;
    // The pick area goes first: under the bands, the ribs and the marks.
    let mut pieces = area_hatches(units, outline, normal, elevation, drawn, handle)?;
    let mut band_error = None;
    let slack = Tolerance::try_new(tolerance).ok_or(StructError::Malformed)?;
    match subtract_polygon_union(&boundary, &cuts, slack) {
        Ok(mut loops) => {
            loops.retain(|ring| signed_area(ring).abs() > perimeter_of(ring) * tolerance);
            for ring in &mut loops {
                if let Some(first) = (0..ring.len()).min_by(|&a, &b| {
                    left_to_right(DVec2::from(ring[a]), DVec2::from(ring[b]), tolerance)
                }) {
                    ring.rotate_left(first);
                }
            }
            let (mut outers, mut islands): (Vec<_>, Vec<_>) =
                loops.into_iter().partition(|ring| signed_area(ring) > 0.0);
            outers.sort_by(|a, b| left_to_right(DVec2::from(a[0]), DVec2::from(b[0]), tolerance));
            islands.sort_by(|a, b| left_to_right(DVec2::from(a[0]), DVec2::from(b[0]), tolerance));
            let curves: Vec<_> = outers
                .iter()
                .map(|ring| {
                    closed_curve(&ring.iter().copied().map(DVec2::from).collect::<Vec<_>>())
                })
                .collect();
            let owners: Vec<_> = islands
                .iter()
                .map(|island| {
                    outers
                        .iter()
                        .enumerate()
                        .filter(|(index, _)| {
                            contains(
                                std::slice::from_ref(&curves[*index]),
                                island[0],
                                slack,
                            )
                        })
                        .min_by(|(_, a), (_, b)| signed_area(a).total_cmp(&signed_area(b)))
                        .map(|(index, _)| index)
                })
                .collect();
            if outers.is_empty() {
                if opening_took_part {
                    opening_notices.push(OpeningNotice::HollowCovered);
                } else {
                    let slab = if handle.is_null() {
                        "The new slab".to_owned()
                    } else {
                        format!("Slab {handle}")
                    };
                    notices.push(format!(
                        "{slab}: beams, walls and columns cover the whole slab; no ribs are drawn."
                    ));
                }
            }
            for (index, outer) in outers.iter().enumerate() {
                let vertices: Vec<_> = outer.iter().map(|p| Vector2::new(p[0], p[1])).collect();
                let mut hatch = rib_hatch(&vertices, normal, elevation, pattern, units.metre()?)?;
                hatch.paths.clear();
                for (depth, boundary) in std::iter::once((0, outer)).chain(
                    islands
                        .iter()
                        .zip(&owners)
                        .filter_map(|(ring, owner)| (*owner == Some(index)).then_some((1, ring))),
                ) {
                    let vertices: Vec<_> =
                        boundary.iter().map(|p| Vector2::new(p[0], p[1])).collect();
                    let mut ring = LwPolyline::new();
                    ring.vertices = vertices.iter().map(|v| LwVertex::new(*v)).collect();
                    ring.is_closed = true;
                    ring.normal = normal;
                    ring.elevation = elevation;
                    pieces.push((PieceKind::SolidBand, EntityType::LwPolyline(ring)));
                    let mut path = BoundaryPath::with_flags(BoundaryPathFlags::from_bits(
                        crate::scene::loop_path_bits(depth, false),
                    ));
                    path.add_edge(BoundaryEdge::Polyline(PolylineEdge::new(vertices, true)));
                    hatch.paths.push(path);
                }
                hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
                pieces.push((PieceKind::Ribs, EntityType::Hatch(hatch)));
            }
        }
        Err(reason) => {
            band_error = Some(reason);
            notices.insert(0, StructError::BandNotDrawn(reason.to_string()).to_string());
        }
    }
    let mark_at = mark.insert_point;
    pieces.push((PieceKind::SlabMark, EntityType::Insert(mark)));
    // The rib type goes after the mark: the mark's own add is what creates the Arial
    // style the label is set in.
    if let Some(rib) = rib {
        pieces.extend(rib_mark(
            units,
            outline,
            normal,
            slab_type,
            rib,
            mark_at,
            drawn,
            handle,
            &mut opening_notices,
        )?);
    }
    // The level mark of a hollow slab (it has no sunk hatch: its ribs show the slab).
    if let Some(level) = level {
        let built = level_pieces(
            units,
            outline,
            normal,
            elevation,
            slab_type,
            level,
            mark_at,
            drawn,
            handle,
            &mut opening_notices,
        )?;
        pieces.extend(built.mark);
        notices.extend(built.notices);
    }
    Ok(SlabPieces {
        pieces,
        notices,
        band_error,
        opening_notices,
    })
}

/// The slab object for `poly`, already in its frame with its outline set: closed,
/// on its layer, carrying its record, with the pieces its outline needs and the
/// notices they leave. A hollow slab's record carries the rib type [`automatic_rib`]
/// names from `drawn`, and its pieces draw it.
pub(crate) fn slab_commit(
    units: Units,
    mut poly: LwPolyline,
    settings: SlabSettings,
    drawn: &Drawn,
    replaces: Option<Handle>,
) -> Result<(StructuralCommit, Vec<String>), StructError> {
    poly.is_closed = true;
    poly.common.layer = settings.layer();
    // A hollow slab is born with its rib type, named from the drawing; a solid or flat
    // slab has no ribs and so no rib type.
    let rib = match settings.slab_type {
        SlabType::HollowX | SlabType::HollowY | SlabType::HollowXY => Some(automatic_rib(
            settings.thickness_cm,
            drawn.ribs.iter().map(|(thickness_cm, rib)| (*thickness_cm, rib)),
        )),
        SlabType::Solid | SlabType::Flat => None,
    };
    let mut structure = settings.structure();
    if let StructKind::Slab { rib: slot, .. } = &mut structure {
        slot.clone_from(&rib);
    }
    StructRecord::Object(structure).write_xdata(&mut poly.common.extended_data)?;
    let built = build_pieces(
        units,
        &outline_of(&poly)?,
        poly.normal,
        poly.elevation,
        settings.slab_type,
        settings.thickness_cm,
        settings.topping_cm,
        settings.band_cm,
        rib.as_ref(),
        // The SLAB tool and SLAB All draw no level: a new slab starts at 0, and STRLEVEL or the
        // selection palette gives it one.
        None,
        drawn,
        replaces.unwrap_or(Handle::NULL),
    )?;
    Ok((
        StructuralCommit {
            object: EntityType::LwPolyline(poly),
            replaces,
            pieces: built.pieces,
        },
        built.notices,
    ))
}

/// The pieces a slab's record change calls for, planned from the drawing as it
/// is: the pieces to remove and the new ones, built with their records and
/// layers. Planning writes nothing.
pub(crate) struct SlabRegeneration {
    pub(crate) remove: Vec<Handle>,
    pub(crate) add: Vec<(PieceKind, EntityType)>,
    pub(crate) notices: Vec<String>,
}

/// Plans the pieces the slab `handle` takes from `record`, from the drawing as it
/// is. `None` when the entity is not a slab's polyline, which needs nothing.
/// Nothing in `doc` changes: a change the drawing cannot take is refused here,
/// before any piece is written.
pub(crate) fn plan_regenerate(
    source: &impl crate::structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<SlabRegeneration>, StructError> {
    plan_pieces(source, handle, record, false)
}

/// Plans only the level mark and the sunk hatch of the slab `handle` from `record`: a slab that
/// came with its pieces (copied or pasted, even mirrored or rotated, which turn a SOLID quadrant
/// and a text with them) keeps all of them but these two kinds, which are built again from the
/// slab as it stands. Nothing else is rebuilt, refused or said. `None` when the slab has no
/// level piece to take out or to put in.
pub(crate) fn plan_level_only(
    source: &impl crate::structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<Option<SlabRegeneration>, StructError> {
    Ok(plan_pieces(source, handle, record, true)?
        .filter(|plan| !(plan.remove.is_empty() && plan.add.is_empty())))
}

fn plan_pieces(
    source: &impl crate::structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
    only_level: bool,
) -> Result<Option<SlabRegeneration>, StructError> {
    let doc = source.structural_document();
    let StructRecord::Object(StructKind::Slab {
        slab_type,
        thickness_cm,
        band_cm,
        topping_cm,
        rib,
        level,
    }) = record
    else {
        return Ok(None);
    };
    let poly = match doc.get_entity(handle) {
        Some(EntityType::LwPolyline(poly)) => poly,
        _ => return Ok(None),
    };
    // A slab with no level and no level piece has nothing to rebuild here: it is left alone
    // whatever its outline is (a copy of an old drawing's slab, with its pieces, is not examined). The pick
    // area is not a level piece: a slab that has only it, and no level, is left alone as well.
    if only_level
        && level.is_none()
        && !pieces_of(source, handle).into_iter().any(|piece| {
            matches!(
                StructRecord::read(doc, piece),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::SlabLevelMark | PieceKind::SlabSunk,
                    ..
                }))
            )
        })
    {
        return Ok(None);
    }
    let units = Units::of(doc)?;
    let outline = outline_of(poly)?;
    let mut drawn = collect_from(source, Some(poly.common.owner_handle))?;
    drawn.owner = poly.common.owner_handle;
    let remove: Vec<Handle> = pieces_of(source, handle)
        .into_iter()
        .filter(|piece| {
            matches!(
                StructRecord::read(doc, *piece),
                Ok(Some(StructRecord::Piece { part, .. }))
                    if matches!(
                        part,
                        PieceKind::SlabLevelMark | PieceKind::SlabSunk | PieceKind::SlabArea
                    ) || (!only_level
                            && matches!(
                                part,
                                PieceKind::SolidBand
                                    | PieceKind::Ribs
                                    | PieceKind::SlabMark
                                    | PieceKind::RibMark
                            ))
            )
        })
        .collect();
    let mut built = build_pieces(
        units,
        &outline,
        poly.normal,
        poly.elevation,
        *slab_type,
        *thickness_cm,
        *topping_cm,
        *band_cm,
        rib.as_ref(),
        level.as_ref(),
        &drawn,
        handle,
    )?;
    if only_level {
        built
            .pieces
            .retain(|(part, _)| {
                matches!(
                    part,
                    PieceKind::SlabLevelMark | PieceKind::SlabSunk | PieceKind::SlabArea
                )
            });
        built.notices.clear();
        built.opening_notices.clear();
        built.band_error = None;
    }
    // A slab that has its band would lose it; one created without a band (its
    // creation notice said so) stays as it is.
    if let Some(reason) = built.band_error {
        let had_band = remove.iter().any(|piece| {
            matches!(
                StructRecord::read(doc, *piece),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::SolidBand | PieceKind::Ribs,
                    ..
                }))
            )
        });
        if had_band {
            return Err(StructError::Polygon(reason.to_string()));
        }
    }
    if built
        .opening_notices
        .contains(&OpeningNotice::HollowCovered)
    {
        let existing = pieces_of(source, handle);
        let had_mark = existing.iter().any(|piece| {
            matches!(
                StructRecord::read(doc, *piece),
                Ok(Some(StructRecord::Piece {
                    part: PieceKind::SlabMark,
                    ..
                }))
            )
        });
        let old_bands: Vec<_> = existing
            .iter()
            .filter_map(|piece| {
                if !matches!(
                    StructRecord::read(doc, *piece),
                    Ok(Some(StructRecord::Piece {
                        part: PieceKind::SolidBand,
                        ..
                    }))
                ) {
                    return None;
                }
                match doc.get_entity(*piece) {
                    Some(EntityType::LwPolyline(poly)) => {
                        Some((&poly.vertices, poly.elevation, poly.normal))
                    }
                    _ => None,
                }
            })
            .collect();
        let new_bands: Vec<_> = built
            .pieces
            .iter()
            .filter_map(|(part, entity)| match (part, entity) {
                (PieceKind::SolidBand, EntityType::LwPolyline(poly)) => {
                    Some((&poly.vertices, poly.elevation, poly.normal))
                }
                _ => None,
            })
            .collect();
        if had_mark && old_bands == new_bands {
            built
                .opening_notices
                .retain(|notice| *notice != OpeningNotice::HollowCovered);
        }
    }
    let mut add = Vec::with_capacity(built.pieces.len());
    for (part, mut entity) in built.pieces {
        // Structural parts take the look of their layer, as every committed one does.
        entity.common_mut().layer = piece_layer(part).to_owned();
        crate::structural::take_layer_look(entity.common_mut(), units.metre()?);
        StructRecord::Piece {
            part,
            parent: handle,
        }
        .write_xdata(&mut entity.common_mut().extended_data)?;
        add.push((part, entity));
    }
    Ok(Some(SlabRegeneration {
        remove,
        add,
        notices: {
            built.notices.extend(
                built
                    .opening_notices
                    .into_iter()
                    .map(|notice| notice.text(handle)),
            );
            built.notices
        },
    }))
}

/// New slabs acquire their handle only at commit. Opening notices wait for that
/// handle; regeneration already has it and returns them in its normal report.
pub(crate) fn committed_opening_notices(
    doc: &CadDocument,
    handle: Handle,
) -> Result<Vec<String>, StructError> {
    let Some(StructRecord::Object(StructKind::Slab {
        slab_type,
        thickness_cm,
        band_cm,
        topping_cm,
        rib,
        level,
    })) = StructRecord::read(doc, handle)?
    else {
        return Ok(Vec::new());
    };
    let Some(EntityType::LwPolyline(poly)) = doc.get_entity(handle) else {
        return Ok(Vec::new());
    };
    let mut drawn = collect_in(doc, Some(poly.common.owner_handle))?;
    if drawn.openings.is_empty() {
        return Ok(Vec::new());
    }
    drawn.owner = poly.common.owner_handle;
    let built = build_pieces(
        Units::of(doc)?,
        &outline_of(poly)?,
        poly.normal,
        poly.elevation,
        slab_type,
        thickness_cm,
        topping_cm,
        band_cm,
        rib.as_ref(),
        level.as_ref(),
        &drawn,
        handle,
    )?;
    Ok(built
        .opening_notices
        .into_iter()
        .map(|notice| notice.text(handle))
        .collect())
}

/// Rebuilds the pieces of the slab `handle` from the drawing as it is now, through the
/// scene's own record change path: the pieces are planned, then applied, and a refused
/// one changes nothing. A handle that is not a slab needs nothing. The report lists the
/// pieces added and removed, for the scene to refresh, and the notices the band left.
pub fn regenerate_slab(scene: &mut Scene, handle: Handle) -> Result<ChangeReport, StructError> {
    match StructRecord::read(&scene.document, handle)? {
        Some(StructRecord::Object(StructKind::Slab { .. })) => {
            crate::structural::on_record_changed_report(scene, handle)
        }
        _ => Ok(ChangeReport::default()),
    }
}

/// Strips out-and-back spurs from a traced face ring. A dangling stub is traced
/// out to its open end and back again, so the tip is a corner whose two
/// neighbours are the same corner. Returns the ring without the spurs and the
/// open ends taken out.
fn strip_spurs(ring: &[[f64; 2]], tolerance: f64) -> (Vec<[f64; 2]>, Vec<[f64; 2]>) {
    let mut ring = ring.to_vec();
    let mut tips = Vec::new();
    loop {
        let count = ring.len();
        if count < 3 {
            break;
        }
        let tip = (0..count).find(|&index| {
            let before = ring[(index + count - 1) % count];
            let after = ring[(index + 1) % count];
            (before[0] - after[0]).hypot(before[1] - after[1]) <= tolerance
        });
        let Some(tip) = tip else {
            break;
        };
        tips.push(ring[tip]);
        let next = (tip + 1) % count;
        ring = ring
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != tip && *index != next)
            .map(|(_, corner)| *corner)
            .collect();
    }
    (ring, tips)
}

/// The first point where two non-adjacent edges of the closed `ring` cross or
/// overlap, if any.
fn self_crossing(ring: &[[f64; 2]], tolerance: f64) -> Option<[f64; 2]> {
    let count = ring.len();
    if count < 4 {
        return None;
    }
    let tolerance = Tolerance::try_new(tolerance)?;
    for first in 0..count {
        for second in (first + 2)..count {
            if first == 0 && second == count - 1 {
                continue;
            }
            let a = Line {
                start: ring[first],
                end: ring[(first + 1) % count],
            };
            let b = Line {
                start: ring[second],
                end: ring[(second + 1) % count],
            };
            let along = match segment_crossing(a, b, tolerance) {
                SegmentCrossing::None => continue,
                SegmentCrossing::Point { a: t, .. } => t,
                SegmentCrossing::Overlap { a: range, .. } => range[0],
            };
            return Some(Curve::Line(a).point_at(along));
        }
    }
    None
}

/// `text` as a type name, or `None`.
fn parse_type(text: &str) -> Option<SlabType> {
    match text.trim().to_ascii_uppercase().as_str() {
        "X" | "HOLLOW X" => Some(SlabType::HollowX),
        "Y" | "HOLLOW Y" => Some(SlabType::HollowY),
        "XY" | "HOLLOW XY" => Some(SlabType::HollowXY),
        "SOLID" => Some(SlabType::Solid),
        "FLAT" => Some(SlabType::Flat),
        _ => None,
    }
}

/// A typed thickness in centimetres: from 1 to 1000 cm, in steps of 0.1 cm
/// (`checked_size`).
fn parse_thickness(text: &str) -> Result<f64, String> {
    let value = parse_number(text).ok_or_else(|| {
        format!(
            "Thickness must be a number in cm (got \"{}\").",
            text.trim()
        )
    })?;
    checked_size("Thickness", value).map_err(|error| error.to_string())
}

/// A typed topping in centimetres for a slab of the `settings` thickness: more than 0 and
/// less than that thickness, in steps of 0.1 cm ([`checked_topping`]).
fn parse_topping(text: &str, settings: &SlabSettings) -> Result<f64, String> {
    let value = parse_number(text).ok_or_else(|| {
        format!("Topping must be a number in cm (got \"{}\").", text.trim())
    })?;
    checked_topping(value, settings.thickness_cm, true).map_err(|error| error.to_string())
}

fn parse_band(text: &str) -> Result<f64, String> {
    let value = parse_number(text).ok_or_else(|| {
        format!("Band must be a number in cm (got \"{}\").", text.trim())
    })?;
    crate::structural::record::checked_band(value).map_err(|error| error.to_string())
}

/// The corners of `points` in plan, with repeated and closing corners dropped.
fn distinct_corners(points: &[DVec3], tolerance: f64) -> Vec<DVec3> {
    let mut corners: Vec<DVec3> = Vec::with_capacity(points.len());
    for point in points {
        if corners
            .last()
            .is_none_or(|last| (plan(*last) - plan(*point)).length() > tolerance)
        {
            corners.push(*point);
        }
    }
    while corners.len() > 1
        && (plan(corners[corners.len() - 1]) - plan(corners[0])).length() <= tolerance
    {
        corners.pop();
    }
    corners
}

/// The corners of a closed polyline for Convert, or why it cannot be a slab.
fn convert_corners(poly: &LwPolyline) -> Result<Vec<Vector2>, String> {
    if poly.vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return Err("polylines with arcs (bulges)".to_owned());
    }
    let mut corners: Vec<Vector2> = poly.vertices.iter().map(|v| v.location).collect();
    if !poly.is_closed {
        let closes = corners.len() >= 2
            && corners
                .first()
                .zip(corners.last())
                .is_some_and(|(first, last)| (first.x - last.x).hypot(first.y - last.y) <= 1.0e-9);
        if !closes {
            return Err("not a closed polyline".to_owned());
        }
        corners.pop();
    }
    corners.dedup_by(|later, kept| (later.x - kept.x).hypot(later.y - kept.y) <= 1.0e-12);
    if corners.len() < 3 {
        return Err("with fewer than three corners".to_owned());
    }
    Ok(corners)
}

/// The skipped objects of a Convert, counted by reason, as one note.
fn skipped_note(skipped: &[String]) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let mut reasons: Vec<(&str, usize)> = Vec::new();
    for reason in skipped {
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
        skipped.len(),
        parts.join(", ")
    ))
}

/// The result of a commit: the structural commit, with its notes when present.
fn commit_result(commit: StructuralCommit, mut notes: Vec<String>) -> CmdResult {
    let mut seen = HashSet::new();
    notes.retain(|note| seen.insert(note.clone()));
    let result = CmdResult::CommitStructural(vec![commit]);
    if notes.is_empty() {
        result
    } else {
        CmdResult::Noted {
            result: Box::new(result),
            note: notes.join(" "),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Start,
    Next,
    Type,
    Thickness,
    /// The topping of a hollow slab over its ribs.
    Topping,
    Band,
    Pick,
    Convert,
    /// `SLAB All` waits for its type: Auto or Solid.
    AllType,
}

/// A face picked inside the drawing's centrelines: its corners and what was left
/// out of it.
struct PickedFace {
    corners: Vec<DVec3>,
    notes: Vec<String>,
}

/// The share of a bay that existing slabs must cover for `SLAB All` to leave it alone as
/// one that already has a slab. A neighbour drawn a beam's half width over the centreline
/// covers a few per cent of the bay and does not hold it.
const HELD_SHARE: f64 = 0.10;

/// A face traced from the drawing's centrelines, with a point well inside it.
pub(crate) struct TracedFace {
    pub(crate) ring: Vec<[f64; 2]>,
    pub(crate) corners: Vec<DVec2>,
    pub(crate) curve: Curve,
    pub(crate) area: f64,
    pub(crate) inner: DVec2,
}

/// One bay `SLAB All` gives a slab: its corners and the notes of its framing.
struct Bay {
    corners: Vec<DVec3>,
    notes: Vec<String>,
}

/// What `SLAB All` found: the bays to give a slab, how many faces already hold one, and
/// how many closed loops joined to nothing (shafts) it left out.
#[derive(Default)]
struct Bays {
    bays: Vec<Bay>,
    held: usize,
    shafts: usize,
}

/// How much larger than a column its own interior face may read (the traced corners
/// carry rounding), as a share of the column's area.
const COLUMN_FACE_SLACK: f64 = 0.01;

/// The line `SLAB All` prints when it is done.
fn all_summary(created: usize, held: usize) -> String {
    format!("SLAB: {created} slabs created, {held} bays skipped (already have a slab)")
}

/// A point well inside the closed `ring`: the middle of the widest stretch of the
/// ring's interior on any of a few horizontal lines through its box. `None` for a ring
/// with no width.
fn interior_point(ring: &[[f64; 2]]) -> Option<DVec2> {
    let (low, high) = ring.iter().fold(
        (f64::INFINITY, f64::NEG_INFINITY),
        |(low, high), p| (low.min(p[1]), high.max(p[1])),
    );
    if !(low.is_finite() && high.is_finite() && high > low) {
        return None;
    }
    let mut best: Option<(f64, DVec2)> = None;
    for share in [0.5, 0.37, 0.63, 0.25, 0.75, 0.13, 0.87, 0.06, 0.94] {
        let y = low + share * (high - low);
        let mut crossings: Vec<f64> = (0..ring.len())
            .filter_map(|index| {
                let (a, b) = (ring[index], ring[(index + 1) % ring.len()]);
                ((a[1] <= y) != (b[1] <= y)).then(|| a[0] + (y - a[1]) / (b[1] - a[1]) * (b[0] - a[0]))
            })
            .collect();
        crossings.sort_by(f64::total_cmp);
        for pair in crossings.chunks_exact(2) {
            let width = pair[1] - pair[0];
            if best.is_none_or(|(widest, _)| width > widest) {
                best = Some((width, DVec2::new((pair[0] + pair[1]) / 2.0, y)));
            }
        }
    }
    best.filter(|(width, _)| *width > 0.0).map(|(_, point)| point)
}

/// The faces the centrelines `lines` close, as `bounded_faces` traces them: each with its ring, its corners, its curve, its
/// area and a point well inside it. A face with no such point is left out. Shared by `SLAB All` and the solid slab plan read.
pub(crate) fn traced_faces(lines: &[Line], slack: Tolerance) -> Vec<TracedFace> {
    bounded_faces(lines, slack)
        .into_iter()
        .filter_map(|ring| {
            let inner = interior_point(&ring)?;
            let corners: Vec<DVec2> = ring.iter().map(|corner| DVec2::from(*corner)).collect();
            Some(TracedFace {
                curve: closed_curve(&corners),
                area: signed_area(&ring).abs(),
                corners,
                ring,
                inner,
            })
        })
        .collect()
}

/// Whether face `index` of `faces` is a shaft: a closed loop inside a larger face that touches none of its corners.
pub(crate) fn is_shaft(faces: &[TracedFace], index: usize, tolerance: f64, slack: Tolerance) -> bool {
    let inner = &faces[index];
    faces.iter().enumerate().any(|(other, outer)| {
        other != index
            && outer.area > inner.area
            && contains(std::slice::from_ref(&outer.curve), inner.inner.to_array(), slack)
            && !inner
                .corners
                .iter()
                .any(|corner| on_ring(&outer.corners, *corner, tolerance))
    })
}

/// The corners of a traced face `ring` with its out-and-back spurs and its straight joints taken out, and the tips of the
/// spurs. `None` when fewer than three corners are left.
pub(crate) fn face_corners(
    ring: &[[f64; 2]],
    tolerance: f64,
) -> Result<Option<(Vec<DVec2>, Vec<[f64; 2]>)>, String> {
    let (corners, tips) = strip_spurs(ring, tolerance);
    if corners.len() < 3 {
        return Ok(None);
    }
    let mut pieces = Vec::with_capacity(corners.len());
    for index in 0..corners.len() {
        let start = DVec2::from(corners[index]);
        let step = DVec2::from(corners[(index + 1) % corners.len()]) - start;
        let length = step.length();
        if !(length.is_finite() && length > tolerance) {
            return Err(StructError::Malformed.to_string());
        }
        pieces.push(Piece {
            start,
            dir: step / length,
        });
    }
    drop_straight_joints(&mut pieces, tolerance);
    Ok(Some((
        pieces.into_iter().map(|piece| piece.start).collect(),
        tips,
    )))
}

/// Whether the slabs `slabs` already hold the bay `ring`: they cover [`HELD_SHARE`] of
/// its area or more. A slab outline the polygon operation refuses is left out of the
/// sum, and when the sum itself is refused each slab stands alone.
pub(crate) fn held_by(ring: &[[f64; 2]], slabs: &[Vec<[f64; 2]>], tolerance: Tolerance) -> bool {
    let whole = signed_area(ring).abs();
    if !(whole > 0.0) {
        return false;
    }
    let near: Vec<Vec<[f64; 2]>> = near_slabs(ring, slabs)
        .into_iter()
        .map(|(_, slab)| slab.clone())
        .collect();
    if near.is_empty() {
        return false;
    }
    let covered = match uncovered(ring, &near, tolerance) {
        Some(left) => (whole - left).max(0.0),
        None => near
            .iter()
            .filter_map(|slab| uncovered(ring, std::slice::from_ref(slab), tolerance))
            .map(|left| (whole - left).max(0.0))
            .fold(0.0, f64::max),
    };
    covered >= HELD_SHARE * whole
}

/// The slab of `slabs` that alone covers the largest share of `ring`, the first on a
/// tie; None with none near. A slab outline the polygon operation refuses covers
/// nothing here.
fn holder(ring: &[[f64; 2]], slabs: &[Vec<[f64; 2]>], tolerance: Tolerance) -> Option<usize> {
    let whole = signed_area(ring).abs();
    let mut best: Option<(usize, f64)> = None;
    for (index, slab) in near_slabs(ring, slabs) {
        let covered = uncovered(ring, std::slice::from_ref(slab), tolerance)
            .map_or(0.0, |left| (whole - left).max(0.0));
        if best.is_none_or(|(_, most)| covered > most) {
            best = Some((index, covered));
        }
    }
    best.map(|(index, _)| index)
}

/// The slabs of `slabs` whose plan boxes overlap the box of `ring`, with their index.
fn near_slabs<'a>(ring: &[[f64; 2]], slabs: &'a [Vec<[f64; 2]>]) -> Vec<(usize, &'a Vec<[f64; 2]>)> {
    let bounds = |points: &[[f64; 2]]| {
        points.iter().fold(
            (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
            |(low, high), p| (low.min(DVec2::from(*p)), high.max(DVec2::from(*p))),
        )
    };
    let (low, high) = bounds(ring);
    slabs
        .iter()
        .enumerate()
        .filter(|(_, slab)| {
            let (slab_low, slab_high) = bounds(slab);
            slab_low.x < high.x && slab_high.x > low.x && slab_low.y < high.y && slab_high.y > low.y
        })
        .collect()
}

/// The area of `ring` that `cuts` leave uncovered; None when the polygon operation
/// refuses them.
fn uncovered(ring: &[[f64; 2]], cuts: &[Vec<[f64; 2]>], tolerance: Tolerance) -> Option<f64> {
    subtract_polygon_union(ring, cuts, tolerance)
        .ok()
        .map(|loops| loops.iter().map(|ring| signed_area(ring)).sum::<f64>())
}

/// A failed Pick names the loose ends nearest its click, in drawing units.
fn no_closed_region(drawn: &Drawn, units: Units, point: DVec2, tolerance: f64) -> String {
    let Some(slack) = Tolerance::try_new(tolerance) else {
        return StructError::Malformed.to_string();
    };
    let columns: Vec<_> = drawn
        .columns
        .iter()
        .map(|column| closed_curve(&column.iter().map(|p| plan(*p)).collect::<Vec<_>>()))
        .collect();
    let targets = match framing_targets(drawn, units) {
        Ok(targets) => targets,
        Err(error) => return error.to_string(),
    };
    let mut ends: Vec<(DVec2, Handle, Option<attach::FramedEnd>)> = Vec::new();
    for (index, support) in drawn.supports.iter().enumerate() {
        if support.points.len() < 2 || support.points.first() == support.points.last() {
            continue;
        }
        let last = support.points.len() - 1;
        for (at, other) in [(0, 1), (last, last - 1)] {
            let end = plan(support.points[at]);
            let in_column = columns
                .iter()
                .any(|column| contains(std::slice::from_ref(column), end.to_array(), slack));
            let on_other = drawn.supports.iter().enumerate().any(|(other, support)| {
                other != index
                    && support.points.windows(2).any(|pair| {
                        distance_to_segment(end, plan(pair[0]), plan(pair[1])) <= tolerance
                    })
            });
            if !in_column
                && !on_other
                && !ends
                    .iter()
                    .any(|(known, _, _)| (*known - end).length() <= tolerance)
            {
                let framed = match units.cm(support.half_width_cm).and_then(|half| {
                    attach::frame_end(
                        &targets,
                        support.points[other],
                        support.points[at],
                        half,
                        support.handle,
                        tolerance,
                        true,
                    )
                }) {
                    Ok(framed) => framed,
                    Err(error) => return error.to_string(),
                };
                ends.push((end, support.handle, framed));
            }
        }
    }
    // Ends that the framing rule carries on are not what keeps the bay open.
    ends.retain(|(_, _, framed)| framed.is_none());
    if ends.is_empty() {
        return "No closed region of beams, walls and columns encloses that point.".to_owned();
    }
    ends.sort_by(|a, b| (a.0 - point).length().total_cmp(&(b.0 - point).length()));
    let mut list = ends
        .iter()
        .take(6)
        .map(|(end, handle, _)| {
            format!("Beam {handle} ({:.2}, {:.2}): does not reach a column or another beam", end.x, end.y)
        })
        .collect::<Vec<_>>()
        .join(", ");
    if ends.len() > 6 {
        list.push_str(" …");
    }
    crate::tf!(
        "No closed bay here: these beam or wall ends do not reach a column or another beam: {list}.",
        list = list
    ).into_owned()
}

/// The SLAB command: a boundary drawn corner by corner, picked inside beams,
/// walls and columns, made in every such bay at once (All), or converted from closed polylines.
pub struct SlabCommand {
    pub(crate) style: crate::structural::style::StructStyle,
    settings: SlabSettings,
    /// The drawing's INSUNITS, handed in before each input; the units are read
    /// from it at each use.
    insunits: i16,
    plane: WorkingPlane,
    read_error: Option<String>,
    /// The `SLAB All` summary, held until the commit that makes those slabs has gone
    /// through (see [`CadCommand::take_commit_note`]).
    commit_note: Option<String>,
    drawn: Drawn,
    points: Vec<DVec3>,
    selection: Vec<SelectionEntity>,
    chosen: Vec<Handle>,
    /// Whether Convert moves the edges that run inside a beam's or wall's width
    /// onto its centreline. Off whenever Convert starts: nothing moves unasked.
    centrelines: bool,
    step: Step,
    /// Bays committed since this Pick began; Enter in Pick ends SLAB once there is one.
    picks: usize,
    ribbon_step: Option<Step>,
    notice: Option<String>,
}

impl SlabCommand {
    pub(crate) fn set_owner(&mut self, owner: Handle) {
        self.drawn.owner = owner;
    }
    /// Start SLAB in `doc`. A drawing without length units cannot hold a
    /// thickness or a band, so it is refused.
    pub fn begin(doc: &CadDocument, settings: SlabSettings) -> Result<Self, StructError> {
        let style = crate::structural::style::StructStyle::read(
            doc,
            crate::structural::style::StructStyle::builtin(),
        )
        .map_err(StructError::Style)?;
        Self::begin_with_style(doc, settings, style)
    }

    pub(crate) fn begin_with_style(
        doc: &CadDocument,
        settings: SlabSettings,
        style: crate::structural::style::StructStyle,
    ) -> Result<Self, StructError> {
        Units::of(doc)?;
        Self::begin_with_drawn(doc, settings, style, collect(doc)?)
    }

    pub(crate) fn begin_in_scene(
        scene: &Scene,
        settings: SlabSettings,
        style: crate::structural::style::StructStyle,
    ) -> Result<Self, StructError> {
        Units::of(&scene.document)?;
        Self::begin_with_drawn(
            &scene.document,
            settings,
            style,
            collect_in(&scene.document, scene.block_edit_block)?,
        )
    }

    fn begin_with_drawn(
        doc: &CadDocument,
        settings: SlabSettings,
        style: crate::structural::style::StructStyle,
        drawn: Drawn,
    ) -> Result<Self, StructError> {
        Ok(Self {
            style,
            settings,
            insunits: doc.header.insertion_units,
            plane: WorkingPlane::default(),
            read_error: None,
            commit_note: None,
            drawn,
            points: Vec::new(),
            selection: Vec::new(),
            chosen: Vec::new(),
            centrelines: false,
            step: Step::Start,
            picks: 0,
            ribbon_step: None,
            notice: None,
        })
    }

    /// The drawing's units now, from the INSUNITS the command was given.
    fn units(&self) -> Result<Units, String> {
        Units::for_insunits(self.insunits).map_err(|error| error.to_string())
    }

    fn tolerance(&self) -> Result<f64, String> {
        self.units()?
            .cm(TOLERANCE_CM)
            .map_err(|error| error.to_string())
    }

    /// Refuses a boundary that crosses itself, saying where.
    fn ensure_simple(&self, ring: &[[f64; 2]]) -> Result<(), String> {
        let units = self.units()?;
        match self_crossing(ring, self.tolerance()?) {
            Some(point) => Err(format!(
                "The boundary crosses itself at {}: draw its corners in order around the slab.",
                at_metres(units, DVec2::new(point[0], point[1]))
                    .map_err(|error| error.to_string())?
            )),
            None => Ok(()),
        }
    }

    /// Remembers the slab `commit` writes, as the drawing will hold it once it is
    /// committed: its outline, so a later `SLAB All` in this same command leaves that bay
    /// alone, and its rib type with its thickness among those the drawing has, so a
    /// slab committed later in this run is named with it in mind. A refused commit makes
    /// the command read the drawing again, which drops both.
    fn remember_slab(&mut self, commit: &StructuralCommit) {
        let EntityType::LwPolyline(poly) = &commit.object else {
            return;
        };
        if let Ok(Some(StructRecord::Object(StructKind::Slab {
            thickness_cm, rib, ..
        }))) = StructRecord::from_xdata(&poly.common.extended_data)
        {
            if let Some(ring) = slab_outline(poly) {
                self.drawn.slabs.push(ring);
                self.drawn.slab_handles.push(poly.common.handle);
            }
            if let Some(rib) = rib {
                self.drawn.ribs.push((thickness_cm, rib));
            }
        }
    }

    /// The slab that already holds the bay through `corners` by `SLAB All`'s rule (it
    /// covers [`HELD_SHARE`] of the bay or more, with the others), named by the slab that
    /// alone covers the most of it; None when the bay is free.
    fn holding_slab(&self, corners: &[DVec3]) -> Result<Option<Handle>, String> {
        let slack = Tolerance::try_new(self.tolerance()?)
            .ok_or_else(|| StructError::Malformed.to_string())?;
        let outline: Vec<[f64; 2]> = corners.iter().map(|p| [p.x, p.y]).collect();
        if !held_by(&outline, &self.drawn.slabs, slack) {
            return Ok(None);
        }
        holder(&outline, &self.drawn.slabs, slack)
            .and_then(|index| self.drawn.slab_handles.get(index).copied())
            .map(Some)
            .ok_or_else(|| StructError::Malformed.to_string())
    }

    /// The options of the Start prompt, as one bracketed text: Topping only for a
    /// hollow slab.
    fn start_words(&self) -> &'static str {
        if self.settings.slab_type.is_hollow() {
            "Type/Thickness/Topping/Band/Pick/All/Convert"
        } else {
            "Type/Thickness/Band/Pick/All/Convert"
        }
    }

    /// The options the Start step offers.
    fn start_options(&self) -> Vec<CmdOption> {
        let mut options = vec![
            CmdOption::new("Type", "T"),
            CmdOption::new("Thickness", "TH"),
        ];
        // Only a hollow slab has a topping.
        if self.settings.slab_type.is_hollow() {
            options.push(CmdOption::new("Topping", "TO"));
        }
        options.extend([
            CmdOption::new("Band", "B"),
            CmdOption::new("Pick", "P"),
            CmdOption::new("All", "A"),
            CmdOption::new("Convert", "C"),
        ]);
        options
    }

    /// The slab for a boundary through `points` (world), or why it is refused.
    fn boundary_commit(
        &mut self,
        points: &[DVec3],
    ) -> Result<(StructuralCommit, Vec<String>), String> {
        self.boundary_commit_with(points, self.settings)
    }

    /// The slab for a boundary through `points` (world) drawn with `settings` instead of the
    /// tool's own, or why it is refused.
    fn boundary_commit_with(
        &mut self,
        points: &[DVec3],
        settings: SlabSettings,
    ) -> Result<(StructuralCommit, Vec<String>), String> {
        let units = self.units()?;
        let tolerance = self.tolerance()?;
        let corners = distinct_corners(points, tolerance);
        if corners.len() < 3 {
            return Err("A slab needs at least three corners.".to_owned());
        }
        let ring: Vec<[f64; 2]> = corners.iter().map(|p| [p.x, p.y]).collect();
        self.ensure_simple(&ring)?;
        let perimeter = perimeter_of(&ring);
        if !(signed_area(&ring).abs() > tolerance * perimeter) {
            return Err(StructError::NoArea.to_string());
        }
        let EntityType::LwPolyline(placed) = self.boundary_entity(&corners)
            .ok_or_else(|| StructError::Malformed.to_string())?
        else {
            return Err(StructError::Malformed.to_string());
        };
        let (commit, notes) = slab_commit(units, placed, settings, &self.drawn, None)
            .map_err(|error| error.to_string())
            .and_then(|(mut commit, notes)| {
                self.style.apply_commit(&mut commit, self.insunits)?;
                Ok((commit, notes))
            })?;
        self.remember_slab(&commit);
        Ok((commit, notes))
    }

    fn boundary_entity(&self, corners: &[DVec3]) -> Option<EntityType> {
        let first = *corners.first()?;
        let local: Vec<LwVertex> = corners
            .iter()
            .map(|point| {
                let local = self.plane.to_local(*point);
                LwVertex::new(Vector2::new(local.x, local.y))
            })
            .collect();
        let mut poly = LwPolyline::new();
        poly.vertices = local;
        poly.is_closed = true;
        poly.elevation = self.plane.to_local(first).z;
        Some(self.plane.place_entity(EntityType::LwPolyline(poly)))
    }

    /// The boundary of the innermost closed region of beam, wall and column
    /// centrelines that encloses `point`, in plan, with its open ends left out.
    /// A point inside a column is refused: the column is not a bay.
    fn pick_face(&self, point: DVec3) -> Result<PickedFace, String> {
        let units = self.units()?;
        let tolerance = self.tolerance()?;
        let tolerance_value = Tolerance::try_new(tolerance)
            .ok_or_else(|| StructError::Malformed.to_string())?;
        let plan_point = [point.x, point.y];
        for column in &self.drawn.columns {
            let outline = Polyline {
                vertices: column
                    .iter()
                    .map(|corner| PolylineVertex::straight([corner.x, corner.y]))
                    .collect(),
                closed: true,
            };
            if contains(&[Curve::Polyline(outline)], plan_point, tolerance_value) {
                return Err(
                    "The point lies inside a column: pick the region around it, not the column."
                        .to_owned(),
                );
            }
        }
        let (lines, carried, extended) =
            pick_lines(&self.drawn, units, tolerance).map_err(|error| error.to_string())?;
        let face = bounded_faces(&lines, tolerance_value)
            .into_iter()
            .filter(|ring| {
                let outline = Polyline {
                    vertices: ring
                        .iter()
                        .map(|corner| PolylineVertex::straight(*corner))
                        .collect(),
                    closed: true,
                };
                contains(&[Curve::Polyline(outline)], plan_point, tolerance_value)
            })
            .min_by(|a, b| signed_area(a).abs().total_cmp(&signed_area(b).abs()));
        let no_region = || no_closed_region(&self.drawn, units, plan(point), tolerance);
        let ring = face.ok_or_else(no_region)?;
        self.face_boundary(&ring, point.z, &carried, extended, units, tolerance)?
            .ok_or_else(no_region)
    }

    /// The slab boundary of the traced face `ring`, at height `z`: the notices of the
    /// framing extensions that belong to it, its corners with the out-and-back spurs and
    /// the straight joints taken out, and a note for each open end left out. `None` when
    /// fewer than three corners are left.
    fn face_boundary(
        &self,
        ring: &[[f64; 2]],
        z: f64,
        carried: &[(Line, DVec2, usize)],
        extended: Vec<Extended>,
        units: Units,
        tolerance: f64,
    ) -> Result<Option<PickedFace>, String> {
        let mut framing_notices = extensions_of(
            extended,
            &ring.iter().map(|corner| DVec2::from(*corner)).collect::<Vec<_>>(),
            tolerance,
        );
        let Some((corners, tips)) = face_corners(ring, tolerance)? else {
            return Ok(None);
        };
        let mut open_ends: Vec<DVec2> = Vec::new();
        for tip in tips {
            let tip = DVec2::from(tip);
            let mut sources: Vec<DVec2> = carried
                .iter()
                .filter(|(line, _, _)| {
                    distance_to_segment(tip, DVec2::from(line.start), DVec2::from(line.end))
                        <= tolerance
                })
                .map(|(_, end, _)| *end)
                .collect();
            if sources.is_empty() {
                sources.push(tip);
            }
            for end in sources {
                if !open_ends
                    .iter()
                    .any(|known| (*known - end).length() <= tolerance)
                {
                    open_ends.push(end);
                }
            }
        }
        let notes = open_ends
            .iter()
            .map(|end| {
                at_metres(units, *end)
                    .map(|at| {
                        format!(
                            "The face has an open end at {at}: the stub is left out of the boundary."
                        )
                    })
                    .map_err(|error| error.to_string())
            })
            .collect::<Result<Vec<String>, String>>()?;
        framing_notices.extend(notes);
        Ok(Some(PickedFace {
            corners: corners
                .into_iter()
                .map(|corner| DVec3::new(corner.x, corner.y, z))
                .collect(),
            notes: framing_notices,
        }))
    }

    /// The world height of the working plane above the plan point (`x`, `y`): where a
    /// boundary corner stands that no click gave a height to.
    fn plane_height(&self, x: f64, y: f64) -> f64 {
        let plane = self.plane;
        if plane.z.z.abs() < 1.0e-9 {
            return plane.origin.z;
        }
        plane.origin.z
            - (plane.z.x * (x - plane.origin.x) + plane.z.y * (y - plane.origin.y)) / plane.z.z
    }

    /// The bays `SLAB All` gives a slab: every closed face of beam, wall and column
    /// centrelines, read as Pick reads one, in rows from the bottom and left to right
    /// in each row. Left out: the interior of a column; a closed loop inside another
    /// face that touches none of its corners or edges (a shaft), counted in `shafts`;
    /// and a face that existing slabs already hold (they cover [`HELD_SHARE`] of it or
    /// more), counted in `held`.
    fn find_bays(&self) -> Result<Bays, String> {
        let units = self.units()?;
        let tolerance = self.tolerance()?;
        let slack = Tolerance::try_new(tolerance)
            .ok_or_else(|| StructError::Malformed.to_string())?;
        let (lines, carried, extended) =
            pick_lines(&self.drawn, units, tolerance).map_err(|error| error.to_string())?;
        // Each column outline with its area: a face is a column interior only when it is
        // no larger than the column, so a bay with a free column inside it is not one.
        let columns: Vec<(Curve, f64)> = self
            .drawn
            .columns
            .iter()
            .map(|column| {
                let corners: Vec<DVec2> = column.iter().map(|p| plan(*p)).collect();
                let ring: Vec<[f64; 2]> = corners.iter().map(|p| [p.x, p.y]).collect();
                (closed_curve(&corners), signed_area(&ring).abs())
            })
            .collect();
        let faces = traced_faces(&lines, slack);
        let mut found = Bays::default();
        for (index, face) in faces.iter().enumerate() {
            if columns.iter().any(|(column, area)| {
                face.area <= area * (1.0 + COLUMN_FACE_SLACK)
                    && contains(std::slice::from_ref(column), face.inner.to_array(), slack)
            }) {
                continue;
            }
            if is_shaft(&faces, index, tolerance, slack) {
                found.shafts += 1;
                continue;
            }
            let Some(picked) = self.face_boundary(
                &face.ring,
                0.0,
                &carried,
                extended.clone(),
                units,
                tolerance,
            )?
            else {
                continue;
            };
            let outline: Vec<[f64; 2]> = picked.corners.iter().map(|p| [p.x, p.y]).collect();
            if held_by(&outline, &self.drawn.slabs, slack) {
                found.held += 1;
                continue;
            }
            found.bays.push(Bay {
                corners: picked
                    .corners
                    .iter()
                    .map(|p| DVec3::new(p.x, p.y, self.plane_height(p.x, p.y)))
                    .collect(),
                notes: picked.notes,
            });
        }
        let row = units.cm(1.0).map_err(|error| error.to_string())?;
        let low = |bay: &Bay| {
            bay.corners
                .iter()
                .fold(DVec2::splat(f64::INFINITY), |low, p| low.min(plan(*p)))
        };
        found.bays.sort_by(|a, b| {
            let (a, b) = (low(a), low(b));
            (a.y / row)
                .round()
                .total_cmp(&(b.y / row).round())
                .then(a.x.total_cmp(&b.x))
                .then(a.y.total_cmp(&b.y))
        });
        Ok(found)
    }

    /// `SLAB All` as the keyword is typed: finds the bays and asks for the type, or says
    /// why there is nothing to make.
    fn begin_all(&mut self) -> CmdResult {
        match self.find_bays() {
            Ok(found) if !found.bays.is_empty() => {
                self.step = Step::AllType;
                CmdResult::NeedPoint
            }
            Ok(found) if found.held > 0 => CmdResult::Noted {
                result: Box::new(CmdResult::NeedPoint),
                note: all_summary(0, found.held),
            },
            Ok(_) => {
                self.notice = Some(
                    "No closed region of beams, walls and columns is waiting for a slab."
                        .to_owned(),
                );
                CmdResult::NeedPoint
            }
            Err(message) => {
                self.notice = Some(message);
                CmdResult::NeedPoint
            }
        }
    }

    /// `SLAB All` after its type is answered: a slab in every bay, in one commit (one
    /// undo step). `solid` makes each of them a solid slab of the tool's thickness; else
    /// each is hollow with the tool's thickness and band and the direction
    /// [`rib_rule`] gives its bay. The tool's own type is left as it was.
    fn create_all(&mut self, solid: bool) -> CmdResult {
        self.step = Step::Start;
        self.notice = None;
        self.commit_note = None;
        let found = match self.find_bays() {
            Ok(found) => found,
            Err(message) => {
                self.notice = Some(message);
                return CmdResult::NeedPoint;
            }
        };
        let units = match self.units() {
            Ok(units) => units,
            Err(message) => {
                self.notice = Some(message);
                return CmdResult::NeedPoint;
            }
        };
        let mut commits = Vec::new();
        let mut notes = Vec::new();
        for bay in found.bays {
            let slab_type = if solid {
                SlabType::Solid
            } else {
                let metres: Result<Vec<[f64; 2]>, StructError> = bay
                    .corners
                    .iter()
                    .map(|p| Ok([units.to_cm(p.x)? / 100.0, units.to_cm(p.y)? / 100.0]))
                    .collect();
                metres
                    .ok()
                    .and_then(|ring| rib_rule(&ring))
                    .map_or(SlabType::HollowX, |rule| rule.direction)
            };
            let settings = SlabSettings {
                slab_type,
                ..self.settings
            };
            match self.boundary_commit_with(&bay.corners, settings) {
                Ok((commit, found_notes)) => {
                    commits.push(commit);
                    notes.extend(bay.notes);
                    notes.extend(found_notes);
                }
                Err(reason) => notes.push(
                    at_metres(units, plan(bay.corners[0]))
                        .map(|at| format!("The bay at {at} got no slab: {reason}"))
                        .unwrap_or(reason),
                ),
            }
        }
        if found.shafts > 0 {
            notes.push(format!(
                "{} closed {} of walls or beams joined to nothing (a shaft) got no slab of {}.",
                found.shafts,
                if found.shafts == 1 { "loop" } else { "loops" },
                if found.shafts == 1 { "its own" } else { "their own" },
            ));
        }
        let mut seen = HashSet::new();
        notes.retain(|note| seen.insert(note.clone()));
        let summary = all_summary(commits.len(), found.held);
        let mut result = if commits.is_empty() {
            // Nothing is committed, so nothing can be refused: say it now.
            CmdResult::Noted {
                result: Box::new(CmdResult::NeedPoint),
                note: summary,
            }
        } else {
            // Said by the driver once the commit has gone through, not before.
            self.commit_note = Some(summary);
            CmdResult::CommitStructural(commits)
        };
        if !notes.is_empty() {
            result = CmdResult::Noted {
                result: Box::new(result),
                note: notes.join(" "),
            };
        }
        result
    }

    /// Commits the boundary of the corners drawn so far, if they make a slab.
    /// A refused boundary keeps its corners and the command at its prompt.
    fn close_boundary(&mut self) -> CmdResult {
        let points = self.points.clone();
        match self.boundary_commit(&points) {
            Ok((commit, notes)) => {
                self.points.clear();
                self.step = Step::Start;
                self.notice = None;
                commit_result(commit, notes)
            }
            Err(message) => {
                self.notice = Some(message);
                CmdResult::NeedPoint
            }
        }
    }

    /// One object converted: the closed polyline's corners as its boundary,
    /// keeping its handle and the rest of its drawing data. With Centrelines on, the
    /// edges that run inside a beam's or wall's width are first moved onto its
    /// centreline; how many moved is returned with the commit. A polyline whose
    /// edges cannot all move is refused whole, with the reason, and left untouched.
    fn convert_one(
        &self,
        handle: Handle,
        selection: &[SelectionEntity],
    ) -> Result<(StructuralCommit, Vec<String>, usize), String> {
        let item = selection
            .iter()
            .find(|item| item.handle == handle)
            .ok_or_else(|| "not in the selection".to_owned())?;
        let EntityType::LwPolyline(poly) = &item.entity else {
            return Err("not a closed polyline".to_owned());
        };
        match StructRecord::from_xdata(&poly.common.extended_data) {
            Ok(None) => {}
            Ok(Some(_)) => return Err("already a structural object".to_owned()),
            // The decode error says what is wrong with the record (a size, a newer
            // format, a damaged payload); its closing full stop is the note's.
            Err(error) => {
                return Err(format!(
                    "whose structural record cannot be read: {}",
                    error.to_string().trim_end_matches('.')
                ))
            }
        }
        let mut corners = convert_corners(poly)?;
        let ring: Vec<[f64; 2]> = corners.iter().map(|c| [c.x, c.y]).collect();
        self.ensure_simple(&ring)?;
        let units = self.units()?;
        let mut moved = 0;
        if self.centrelines {
            let outline: Vec<DVec2> = corners.iter().map(|c| DVec2::new(c.x, c.y)).collect();
            let found = onto_centrelines(units, &outline, &self.drawn).map_err(|reason| {
                format!("whose edges cannot all be moved onto their centrelines: {reason}")
            })?;
            if found.moved > 0 {
                moved = found.moved;
                corners = found
                    .ring
                    .iter()
                    .map(|corner| Vector2::new(corner.x, corner.y))
                    .collect();
            }
        }
        let mut converted = poly.clone();
        converted.vertices = corners.into_iter().map(LwVertex::new).collect();
        let (mut commit, notes) =
            slab_commit(units, converted, self.settings, &self.drawn, Some(handle))
                .map_err(|error| error.to_string())?;
        self.style.apply_commit(&mut commit, self.insunits)?;
        Ok((commit, notes, moved))
    }

    /// Converts the chosen closed polylines, one undo step for the batch.
    fn finish_convert(&mut self) -> CmdResult {
        self.step = Step::Start;
        let chosen = std::mem::take(&mut self.chosen);
        let selection = std::mem::take(&mut self.selection);
        let centrelines = self.centrelines;
        if chosen.is_empty() {
            self.centrelines = false;
            return CmdResult::NeedPoint;
        }
        let mut seen = HashSet::new();
        let mut commits = Vec::new();
        let mut notes = Vec::new();
        let mut skipped = Vec::new();
        let mut moved = 0;
        for handle in chosen.into_iter().filter(|handle| seen.insert(*handle)) {
            match self.convert_one(handle, &selection) {
                Ok((commit, found, edges)) => {
                    self.remember_slab(&commit);
                    commits.push(commit);
                    notes.extend(found);
                    moved += edges;
                }
                Err(reason) => skipped.push(reason),
            }
        }
        // The option is for this Convert only: the next one starts with it off.
        self.centrelines = false;
        if let Some(note) = skipped_note(&skipped) {
            notes.push(note);
        }
        if centrelines && !commits.is_empty() {
            notes.push(format!(
                "{moved} {} moved onto beam/wall centrelines.",
                if moved == 1 { "edge" } else { "edges" }
            ));
        }
        if commits.is_empty() {
            return CmdResult::ReportError(
                skipped_note(&skipped).unwrap_or_else(|| "No closed polyline was selected.".into()),
            );
        }
        let result = CmdResult::CommitStructural(commits);
        if notes.is_empty() {
            result
        } else {
            CmdResult::Noted {
                result: Box::new(result),
                note: notes.join(" "),
            }
        }
    }
}

impl CadCommand for SlabCommand {
    fn rubber_band_origin(&self) -> Option<DVec3> {
        if self.step == Step::Next {
            self.points.last().copied()
        } else {
            None
        }
    }

    fn set_structure_style(&mut self, style: &crate::structural::style::StructStyle) {
        self.style = style.clone();
    }

    fn structure_panel(&self) -> Option<super::ribbon::StructurePanel> {
        let mut panel = super::ribbon::StructurePanel::of(&self.settings.structure())?;
        panel.creating = true;
        Some(panel)
    }

    fn structure_control_keys(
        &mut self,
        control: &super::ribbon::StructureControl,
    ) -> Option<Vec<String>> {
        let keys = control.keys(super::ribbon::StructureKind::Slab)?;
        self.ribbon_step = Some(self.step);
        self.step = Step::Start;
        Some(keys)
    }

    fn finish_structure_control(&mut self) {
        if let Some(step) = self.ribbon_step.take() {
            self.step = step;
        }
    }

    fn name(&self) -> &'static str {
        "SLAB"
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn prompt(&self) -> String {
        let notice = self
            .notice
            .as_ref()
            .map(|value| format!("{value}\n"))
            .unwrap_or_default();
        let body = match self.step {
            Step::Start => format!(
                "Slab {} {}. Specify boundary point or [{}]:",
                self.settings.prefix(),
                size_text(self.settings.thickness_cm),
                self.start_words()
            ),
            Step::Next => "Specify next point or [Close/Undo] (Enter closes):".to_owned(),
            Step::Type => format!(
                "Enter type [X/Y/XY/Solid/Flat] <{}>:",
                self.settings.type_word()
            ),
            Step::Thickness => format!(
                "Enter thickness in cm <{}>:",
                size_text(self.settings.thickness_cm)
            ),
            Step::Topping => format!(
                "Enter topping thickness in cm <{}>:",
                size_text(self.settings.topping_cm)
            ),
            Step::Band => format!(
                "Solid band width (cm) <{}>:",
                self.settings.band_cm
            ),
            // After a bay is made, Pick stays for the next one and offers Start's options.
            Step::Pick if self.picks > 0 => format!(
                "Pick a point inside the next region or [{}] (Enter ends):",
                self.start_words()
            ),
            Step::Pick => {
                "Pick a point inside the region enclosed by beams, walls and columns:".to_owned()
            }
            Step::AllType => "Type [Auto/Solid] <Auto>:".to_owned(),
            Step::Convert => format!(
                "Select closed polylines to convert to slabs ({} selected) or [Centrelines: {}], then press Enter:",
                self.chosen.len(),
                if self.centrelines { "on" } else { "off" }
            ),
        };
        format!("{notice}{body}")
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Start => self.start_options(),
            Step::Pick if self.picks > 0 => self.start_options(),
            Step::Next => vec![CmdOption::new("Close", "C"), CmdOption::new("Undo", "U")],
            Step::Type => vec![
                CmdOption::new("X", "X"),
                CmdOption::new("Y", "Y"),
                CmdOption::new("XY", "XY"),
                CmdOption::new("Solid", "SOLID"),
                CmdOption::new("Flat", "FLAT"),
            ],
            Step::AllType => vec![CmdOption::new("Auto", "A"), CmdOption::new("Solid", "S")],
            Step::Convert => vec![CmdOption::new("Centrelines", "CL")],
            Step::Thickness | Step::Topping | Step::Band | Step::Pick => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            // Pick takes a point, typed or picked; typed text is only an option there.
            Step::Pick => InputKind::Point,
            _ => InputKind::SingleToken,
        }
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::Start | Step::Next)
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

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if let Some(error) = &self.read_error {
            return Some(CmdResult::ReportError(error.clone()));
        }
        let token = text.trim();
        let upper = token.to_ascii_uppercase();
        self.notice = None;
        match self.step {
            Step::Start => match upper.as_str() {
                "T" | "TYPE" => self.step = Step::Type,
                "TH" | "THICKNESS" => self.step = Step::Thickness,
                "TO" | "TOPPING" if self.settings.slab_type.is_hollow() => {
                    self.step = Step::Topping
                }
                "TO" | "TOPPING" => {
                    return Some(CmdResult::ReportError(format!(
                        "Topping applies to hollow slabs (X, Y or XY); the type is {}.",
                        self.settings.type_word()
                    )))
                }
                "B" | "BAND" => self.step = Step::Band,
                "P" | "PICK" => {
                    self.step = Step::Pick;
                    self.picks = 0;
                }
                "A" | "ALL" => return Some(self.begin_all()),
                "C" | "CONVERT" => {
                    self.step = Step::Convert;
                    self.centrelines = false;
                }
                _ => {
                    self.notice = Some(format!(
                        "\"{token}\" is not a boundary point or an option: Type, Thickness, Topping, Band, Pick, All or Convert."
                    ))
                }
            },
            Step::Next => match upper.as_str() {
                "C" | "CLOSE" => return Some(self.close_boundary()),
                "U" | "UNDO" => {
                    self.points.pop();
                    if self.points.is_empty() {
                        self.step = Step::Start;
                    }
                }
                _ => {
                    self.notice = Some(
                        "Enter a point, C to close, U to undo the last point, or Enter to close."
                            .into(),
                    )
                }
            },
            Step::Type => match parse_type(token) {
                Some(slab_type) => {
                    // A hollow type needs a topping thinner than the thickness the tool
                    // has; the type is refused, and the step kept, when it is not.
                    if slab_type.is_hollow() {
                        if let Err(error) = checked_topping(
                            self.settings.topping_cm,
                            self.settings.thickness_cm,
                            true,
                        ) {
                            return Some(CmdResult::ReportError(error.to_string()));
                        }
                    }
                    self.settings.slab_type = slab_type;
                    self.step = Step::Start;
                }
                None => self.notice = Some("Enter X, Y, XY, Solid or Flat.".into()),
            },
            Step::Thickness => match parse_thickness(token) {
                Ok(thickness_cm) => {
                    // A hollow slab's thickness must stay over its topping.
                    if self.settings.slab_type.is_hollow() {
                        if let Err(error) =
                            checked_topping(self.settings.topping_cm, thickness_cm, true)
                        {
                            return Some(CmdResult::ReportError(error.to_string()));
                        }
                    }
                    self.settings.thickness_cm = thickness_cm;
                    self.step = Step::Start;
                }
                Err(message) => self.notice = Some(message),
            },
            Step::Topping => match parse_topping(token, &self.settings) {
                Ok(topping_cm) => {
                    self.settings.topping_cm = topping_cm;
                    self.step = Step::Start;
                }
                // Told on the command line's error line, which is where the palette reads it.
                Err(message) => return Some(CmdResult::ReportError(message)),
            },
            Step::Band => match parse_band(token) {
                Ok(band_cm) => {
                    self.settings.band_cm = band_cm;
                    self.step = Step::Start;
                }
                Err(message) => self.notice = Some(message),
            },
            // After a bay is made, a typed option is Start's: it leaves Pick.
            Step::Pick if self.picks > 0 && !token.is_empty() => {
                self.step = Step::Start;
                return self.on_text_input(text);
            }
            Step::Pick => {
                self.notice = Some("Pick a point inside the region, or press Enter to return.".into())
            }
            Step::AllType => match upper.as_str() {
                "" | "A" | "AUTO" => return Some(self.create_all(false)),
                "S" | "SOLID" => return Some(self.create_all(true)),
                _ => self.notice = Some("Enter Auto or Solid.".into()),
            },
            Step::Convert => match upper.as_str() {
                "CL" | "CENTRELINES" | "CENTERLINES" => self.centrelines = !self.centrelines,
                _ => {
                    self.notice = Some(
                        "Select the objects to convert, CL to switch Centrelines, then press Enter."
                            .into(),
                    )
                }
            },
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if let Some(error) = &self.read_error {
            return CmdResult::ReportError(error.clone());
        }
        if !point.is_finite() {
            return CmdResult::NeedPoint;
        }
        match self.step {
            Step::Start | Step::Next => {
                if self
                    .points
                    .last()
                    .is_some_and(|last| last.distance_squared(point) <= 1.0e-20)
                {
                    return CmdResult::NeedPoint;
                }
                self.points.push(point);
                self.step = Step::Next;
                self.notice = None;
                CmdResult::NeedPoint
            }
            Step::Pick => match self.pick_face(point) {
                // A bay that a slab already holds gets no second one.
                Ok(picked) => match self.holding_slab(&picked.corners) {
                    Ok(Some(handle)) => {
                        // A slab made earlier in this command has no handle until the
                        // drawing is read again, so it is named by where it came from.
                        self.notice = Some(if handle.is_null() {
                            "This bay already has a slab made in this command.".to_owned()
                        } else {
                            format!(
                                "This bay already has slab {}.",
                                crate::structural::model::tag(handle)
                            )
                        });
                        CmdResult::NeedPoint
                    }
                    Err(message) => {
                        self.notice = Some(message);
                        CmdResult::NeedPoint
                    }
                    Ok(None) => match self.boundary_commit(&picked.corners) {
                        Ok((commit, notices)) => {
                            // Pick stays for the next bay until Enter.
                            self.picks += 1;
                            self.notice = None;
                            let mut notes = picked.notes;
                            notes.extend(notices);
                            commit_result(commit, notes)
                        }
                        Err(message) => {
                            self.notice = Some(message);
                            CmdResult::NeedPoint
                        }
                    },
                },
                Err(message) => {
                    self.notice = Some(message);
                    CmdResult::NeedPoint
                }
            },
            Step::Type
            | Step::Thickness
            | Step::Topping
            | Step::Band
            | Step::Convert
            | Step::AllType => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        if let Some(error) = &self.read_error {
            return CmdResult::ReportError(error.clone());
        }
        match self.step {
            Step::Start => CmdResult::Cancel,
            Step::Next => self.close_boundary(),
            Step::AllType => self.create_all(false),
            // Once Pick has made a bay, Enter ends SLAB as it does at Start.
            Step::Pick if self.picks > 0 => CmdResult::Cancel,
            Step::Type | Step::Thickness | Step::Topping | Step::Band | Step::Pick => {
                self.notice = None;
                self.step = Step::Start;
                CmdResult::NeedPoint
            }
            Step::Convert => self.finish_convert(),
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Start => CmdResult::Cancel,
            Step::Next => {
                self.points.clear();
                self.step = Step::Start;
                self.notice = None;
                CmdResult::NeedPoint
            }
            Step::Type
            | Step::Thickness
            | Step::Topping
            | Step::Band
            | Step::Pick
            | Step::Convert
            | Step::AllType => {
                self.chosen.clear();
                self.selection.clear();
                self.centrelines = false;
                self.step = Step::Start;
                self.notice = None;
                CmdResult::NeedPoint
            }
        }
    }

    fn on_undo_step(&mut self) -> Option<CmdResult> {
        if self.step != Step::Next {
            return None;
        }
        self.points.pop();
        if self.points.is_empty() {
            self.step = Step::Start;
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_mouse_move(&mut self, point: DVec3) -> Option<WireModel> {
        if self.step != Step::Next || !point.is_finite() {
            return None;
        }
        let mut corners = self.points.clone();
        if corners
            .last()
            .is_none_or(|last| last.distance_squared(point) > 1.0e-20)
        {
            corners.push(point);
        }
        let tolerance = self.tolerance().ok()?;
        let entity = self.boundary_entity(&distinct_corners(&corners, tolerance))?;
        let planar = crate::entities::curve::entity_curve(&entity)?;
        let Curve::Polyline(ring) = &planar.curve else {
            return None;
        };
        let mut points: Vec<_> = ring
            .vertices
            .iter()
            .map(|vertex| planar.plane.point_at(vertex.position))
            .collect();
        points.push(*points.first()?);
        Some(WireModel::solid_f64(
            "slab_preview".into(),
            points,
            WireModel::PREVIEW,
            false,
        ))
    }

    fn slab_settings_setting(&self) -> Option<SlabSettings> {
        Some(self.settings)
    }

    fn on_document_undone(&mut self, document: &CadDocument) {
        let owner = self.drawn.owner;
        self.read_error = match collect_in(document, Some(owner)) {
            Ok(drawn) => {
                self.drawn = drawn;
                None
            }
            Err(error) => Some(error.to_string()),
        };
        self.drawn.owner = owner;
    }

    fn on_document_extended(&mut self, document: &CadDocument) {
        self.on_document_undone(document);
    }

    fn on_structural_committed(&mut self, document: &CadDocument) {
        self.on_document_undone(document);
    }

    fn on_structural_refused(&mut self, document: &CadDocument) {
        self.commit_note = None;
        self.on_document_undone(document);
    }

    fn take_commit_note(&mut self) -> Option<String> {
        self.commit_note.take()
    }

    fn set_insunits(&mut self, insunits: i16) {
        self.insunits = insunits;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_name_their_layer_and_prompt_word() {
        let hollow = SlabSettings::default();
        assert_eq!(hollow.layer(), "STR X-DIR");
        assert_eq!(hollow.prefix(), "X-DIR");
        let solid = SlabSettings {
            slab_type: SlabType::Solid,
            thickness_cm: 15.0,
            topping_cm: DEFAULT_TOPPING_CM,
            band_cm: SOLID_BAND_CM,
        };
        assert_eq!(solid.layer(), "STR SOLID 15");
        assert_eq!(solid.prefix(), "Solid");
        assert_eq!(parse_type("hollow xy"), Some(SlabType::HollowXY));
        assert_eq!(parse_type("Bogus"), None);
    }

    #[test]
    fn a_column_on_a_banded_support_takes_no_band_of_its_own_and_one_on_a_hidden_beam_keeps_it() {
        // Metres. A 6 x 4 m slab, a 30 cm beam along y, a 40 x 40 cm column at (3, 2).
        let units = Units::for_insunits(6).unwrap();
        let outline = [
            DVec2::new(0.0, 0.0),
            DVec2::new(6.0, 0.0),
            DVec2::new(6.0, 4.0),
            DVec2::new(0.0, 4.0),
        ];
        let column: Vec<DVec3> = [(2.8, 1.8), (3.2, 1.8), (3.2, 2.2), (2.8, 2.2)]
            .iter()
            .map(|(x, y)| DVec3::new(*x, *y, 0.0))
            .collect();
        let has = |cuts: &[Vec<[f64; 2]>], low: (f64, f64), high: (f64, f64)| {
            cuts.iter().any(|ring| {
                let (ring_low, ring_high) = ring.iter().fold(
                    (DVec2::splat(f64::INFINITY), DVec2::splat(f64::NEG_INFINITY)),
                    |(a, b), point| (a.min(DVec2::from(*point)), b.max(DVec2::from(*point))),
                );
                (ring_low - DVec2::new(low.0, low.1)).length() < 1.0e-9
                    && (ring_high - DVec2::new(high.0, high.1)).length() < 1.0e-9
            })
        };
        // The beam's line in y, whether it carries a solid band, and whether the column then keeps
        // the 30 cm band around it: on the column and dropped, no; on the column and hidden, yes; a
        // dropped beam that only lies against the column's face (2.20 = 2.35 - 0.15), yes.
        for (y, solid_band, keeps) in [(2.0, true, false), (2.0, false, true), (2.35, true, true)] {
            let drawn = Drawn {
                supports: vec![Support {
                    handle: Handle::new(0x10),
                    points: vec![DVec3::new(0.0, y, 0.0), DVec3::new(6.0, y, 0.0)],
                    half_width_cm: 15.0,
                    solid_band,
                }],
                columns: vec![column.clone()],
                column_handles: vec![Handle::new(0x11)],
                column_bounds: vec![[DVec2::new(2.8, 1.8), DVec2::new(3.2, 2.2)]],
                ..Drawn::default()
            };
            let mut notices = Vec::new();
            let cuts = support_face_cuts(units, &outline, &drawn, 0.30, &mut notices).unwrap();
            assert_eq!(has(&cuts, (2.5, 1.5), (3.5, 2.5)), keeps, "y {y} band {solid_band}: grown");
            assert_eq!(has(&cuts, (2.8, 1.8), (3.2, 2.2)), !keeps, "y {y} band {solid_band}: own");
            // The faces every hatch stops at are the column's own in every case.
            let faces = support_face_cuts(units, &outline, &drawn, 0.0, &mut notices).unwrap();
            assert!(has(&faces, (2.8, 1.8), (3.2, 2.2)), "y {y} band {solid_band}: faces");
        }
    }

    #[test]
    fn distinct_corners_drop_repeats_and_the_closing_corner() {
        let corners = distinct_corners(
            &[
                DVec3::new(0.0, 0.0, 0.0),
                DVec3::new(0.0, 0.0, 0.0),
                DVec3::new(6.0, 0.0, 0.0),
                DVec3::new(6.0, 4.0, 0.0),
                DVec3::new(0.0, 0.0, 0.0),
            ],
            1.0e-6,
        );
        assert_eq!(corners.len(), 3);
    }

    #[test]
    fn an_out_and_back_stub_is_stripped_and_its_tip_reported() {
        // The bay with a stub traced out from (0, 2) to (3, 2) and back.
        let ring = [
            [0.0, 0.0],
            [6.0, 0.0],
            [6.0, 4.0],
            [0.0, 4.0],
            [0.0, 2.0],
            [3.0, 2.0],
            [0.0, 2.0],
        ];
        let (corners, tips) = strip_spurs(&ring, 1.0e-9);
        assert_eq!(tips, vec![[3.0, 2.0]]);
        assert_eq!(corners.len(), 5, "the bay and its junction at (0, 2)");
    }

    #[test]
    fn a_bow_tie_crosses_itself_at_its_middle() {
        let bow_tie = [[0.0, 0.0], [6.0, 4.0], [6.0, 0.0], [0.0, 4.0]];
        let at = self_crossing(&bow_tie, 1.0e-9).expect("the edges cross");
        assert!(
            (at[0] - 3.0).abs() < 1e-9 && (at[1] - 2.0).abs() < 1e-9,
            "{at:?}"
        );
        let square = [[0.0, 0.0], [6.0, 0.0], [6.0, 4.0], [0.0, 4.0]];
        assert_eq!(self_crossing(&square, 1.0e-9), None);
    }

    #[test]
    fn a_straight_joint_between_equal_pieces_is_not_a_corner() {
        let mut pieces = vec![
            Piece {
                start: DVec2::new(0.0, 0.0),
                dir: DVec2::X,
            },
            Piece {
                start: DVec2::new(3.0, 0.0),
                dir: DVec2::X,
            },
            Piece {
                start: DVec2::new(6.0, 0.0),
                dir: DVec2::Y,
            },
            Piece {
                start: DVec2::new(6.0, 4.0),
                dir: DVec2::NEG_X,
            },
        ];
        drop_straight_joints(&mut pieces, 1.0e-9);
        assert_eq!(pieces.len(), 3, "the joint at x = 3 goes, the corner stays");
        assert_eq!(pieces[0].start, DVec2::new(0.0, 0.0));
        assert_eq!(pieces[1].start, DVec2::new(6.0, 0.0));
    }
}
