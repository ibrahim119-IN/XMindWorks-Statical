//! The BEAM tool (S1). A beam is an MLINE on its centreline, two elements at
//! +0.5 and -0.5 of the section width (so its outline is the beam's faces), on the
//! layer its data names, with its `TYREX_STRUCT` record. Each run commits as one
//! undo step, which also creates the beam style the first time a beam is
//! committed. Beam ends attach exactly to the beams and columns they meet
//! (`attach`), and a Convert option turns existing lines, polylines and multilines
//! into beams.

use std::collections::{HashMap, HashSet};

use codec::entities::{MLine, MLineFlags, MLineJustification};
use codec::objects::{Dictionary, MLineStyle, MLineStyleElement, ObjectType};
use codec::types::Vector3;
use codec::{CadDocument, EntityType, Handle};
use glam::{DVec2, DVec3};
use kernel::geom2d::{
    analytic_curve_bounds, closest_point, contains, inside_spans, line_line, Curve, Line,
    Polyline, PolylineVertex, Tolerance,
};

use crate::command::{CadCommand, CmdOption, CmdResult, WorkingPlane};
use crate::modules::draw::draw::mline::{build_mline, sync_mline_element_parameters};
use crate::modules::structure::attach::{self, AttachTargets, Centreline};
use crate::scene::model::wire_model::WireModel;
use crate::structural::plan_text::parse_size;
use crate::structural::units::{cm_to_drawing, cm_to_drawing_for, mm_per_unit, parse_number};
use crate::structural::{
    checked_size, layer_for, size_text, BeamKind, StructError, StructKind, StructRecord, UNKNOWN_DEPTH_CM,
    StructuralCommit, DEFAULT_INVERTED_UPPER_CM,
};

/// The multiline style every beam uses. Created on first use with elements at +0.5
/// and -0.5, whatever the user has done to STANDARD.
pub const STYLE_NAME: &str = "TYREX BEAM";

/// The offsets of the beam style's two elements: the faces of the section.
const BEAM_OFFSETS: [f64; 2] = [0.5, -0.5];

const DEFAULT_WIDTH_CM: f64 = 30.0;
const DEFAULT_DEPTH_CM: f64 = 70.0;

/// The section, kind and face justification of the next beam. Kept per drawing
/// tab for the session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BeamSettings {
    pub width_cm: f64,
    pub depth_cm: f64,
    pub kind: BeamKind,
    /// The upper height of an inverted beam, in cm; kept while another kind is set,
    /// and used only for the inverted kind.
    pub upper_cm: f64,
    pub justification: MLineJustification,
}

impl Default for BeamSettings {
    fn default() -> Self {
        Self {
            width_cm: DEFAULT_WIDTH_CM,
            depth_cm: DEFAULT_DEPTH_CM,
            kind: BeamKind::Dropped,
            upper_cm: DEFAULT_INVERTED_UPPER_CM,
            justification: MLineJustification::Zero,
        }
    }
}

impl BeamSettings {
    fn kind_structure(self) -> StructKind {
        StructKind::Beam {
            width_cm: self.width_cm,
            depth_cm: self.depth_cm,
            kind: self.kind,
            // Only an inverted beam has an upper height.
            upper_cm: if self.kind == BeamKind::Inverted {
                self.upper_cm
            } else {
                0.0
            },
            rebar: None,
        }
    }

    /// The layer a beam with these settings draws on, e.g. `STR B 30x70`.
    fn layer(self) -> String {
        layer_for(&self.kind_structure())
    }

    fn kind_word(self) -> &'static str {
        match self.kind {
            BeamKind::Dropped => "dropped",
            BeamKind::Hidden => "hidden",
            BeamKind::RibUnderWall => "rib under wall",
            BeamKind::Inverted => "inverted",
            BeamKind::Strap => "strap",
        }
    }

    /// The kind as the Start prompt names it: an inverted beam also gives its upper height.
    fn kind_text(self) -> String {
        match self.kind {
            BeamKind::Inverted => format!("{}, upper {}", self.kind_word(), size_text(self.upper_cm)),
            _ => self.kind_word().to_owned(),
        }
    }

    fn justification_word(self) -> &'static str {
        match self.justification {
            MLineJustification::Top => "Top",
            MLineJustification::Zero => "Zero",
            MLineJustification::Bottom => "Bottom",
        }
    }
}

/// The beam style as a beam draws with it: elements at the section faces.
fn style_template() -> MLineStyle {
    let mut style = MLineStyle::new(STYLE_NAME);
    style.elements = BEAM_OFFSETS
        .into_iter()
        .map(MLineStyleElement::new)
        .collect();
    style
}

/// The drawing's own TYREX BEAM style, with its handle, when it has one.
fn style_in(doc: &CadDocument) -> Option<(Handle, MLineStyle)> {
    doc.objects
        .iter()
        .find_map(|(handle, object)| match object {
            ObjectType::MLineStyle(style) if style.name.eq_ignore_ascii_case(STYLE_NAME) => {
                Some((*handle, style.clone()))
            }
            _ => None,
        })
}

/// Whether a style has exactly the beam's two elements.
fn style_is_exact(style: &MLineStyle) -> bool {
    style.elements.len() == BEAM_OFFSETS.len()
        && style
            .elements
            .iter()
            .zip(BEAM_OFFSETS)
            .all(|(element, offset)| element.offset == offset)
}

/// Whether the drawing already has the beam style exactly as beams draw with it.
/// A beam committed then changes nothing about the style, so it needs no
/// structure image for undo.
pub fn style_is_ready(doc: &CadDocument) -> bool {
    style_in(doc).is_some_and(|(_, style)| style_is_exact(&style))
}

/// Find the beam style in the drawing, or create it, and return it with exactly
/// its two elements at +0.5 and -0.5.
pub fn ensure_beam_style(doc: &mut CadDocument) -> (Handle, MLineStyle) {
    let handle = style_in(doc).map(|(handle, _)| handle).unwrap_or_else(|| {
        let handle = doc.allocate_handle();
        let mut style = style_template();
        style.handle = handle;
        doc.objects.insert(handle, ObjectType::MLineStyle(style));
        handle
    });
    let dictionary = beam_style_dictionary(doc);
    let name = match doc.objects.get(&handle) {
        Some(ObjectType::MLineStyle(style)) => style.name.clone(),
        _ => STYLE_NAME.to_owned(),
    };
    if let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get_mut(&dictionary) {
        if let Some(entry) = dictionary
            .entries
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case(&name))
        {
            entry.1 = handle;
        } else {
            dictionary.add_entry(name, handle);
        }
    }
    if let Some(ObjectType::MLineStyle(style)) = doc.objects.get_mut(&handle) {
        style.owner = dictionary;
        if !style_is_exact(style) {
            style.elements = BEAM_OFFSETS
                .into_iter()
                .map(MLineStyleElement::new)
                .collect();
        }
    }
    let style = match doc.objects.get(&handle) {
        Some(ObjectType::MLineStyle(style)) => style.clone(),
        _ => style_template(),
    };
    (handle, style)
}

fn beam_style_dictionary(doc: &mut CadDocument) -> Handle {
    let root = crate::scene::annotative::root_named_dict_handle(doc);
    if let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get(&root) {
        if let Some(handle) = dictionary.get("ACAD_MLINESTYLE") {
            if matches!(doc.objects.get(&handle), Some(ObjectType::Dictionary(_))) {
                return handle;
            }
        }
    }
    let handle = doc.allocate_handle();
    let mut dictionary = Dictionary::new();
    dictionary.handle = handle;
    dictionary.owner = root;
    doc.objects
        .insert(handle, ObjectType::Dictionary(dictionary));
    if let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get_mut(&root) {
        if let Some(entry) = dictionary
            .entries
            .iter_mut()
            .find(|(key, _)| key.eq_ignore_ascii_case("ACAD_MLINESTYLE"))
        {
            entry.1 = handle;
        } else {
            dictionary.add_entry("ACAD_MLINESTYLE", handle);
        }
    }
    doc.header.acad_mlinestyle_dict_handle = handle;
    handle
}

/// Whether `entity` is a beam: an MLINE that draws with the beam style.
pub(crate) fn is_beam_entity(entity: &EntityType) -> bool {
    matches!(
        entity,
        EntityType::MLine(mline) if mline.style_name.eq_ignore_ascii_case(STYLE_NAME)
    )
}

/// Point a beam's MLINE at the drawing's TYREX BEAM style, creating the style when
/// the drawing has none. The caller makes the change inside its undo step. Other
/// entities are left alone.
pub fn bind_style(doc: &mut CadDocument, entity: &mut EntityType) {
    if !is_beam_entity(entity) {
        return;
    }
    let (handle, style) = ensure_beam_style(doc);
    if let EntityType::MLine(mline) = entity {
        mline.style_handle = Some(handle);
        mline.style_name = style.name.clone();
        sync_mline_element_parameters(mline, &style);
    }
}

/// The MLINE a beam record change regenerates: its scale follows the record's
/// width, and its geometry is rebuilt on its centreline. Read from the drawing and
/// nothing written; the style is bound when the change is applied.
pub(crate) fn plan_regenerate(
    doc: &CadDocument,
    handle: Handle,
    record: &StructRecord,
) -> Result<Vec<(Handle, EntityType)>, StructError> {
    let StructRecord::Object(StructKind::Beam { width_cm, .. }) = record else {
        return Ok(Vec::new());
    };
    let Some(EntityType::MLine(current)) = doc.get_entity(handle) else {
        return Ok(Vec::new());
    };
    let scale = cm_to_drawing(doc, *width_cm)?;
    let style = style_in(doc)
        .map(|(_, style)| style)
        .unwrap_or_else(style_template);
    let mut mline = current.clone();
    mline.scale_factor = scale;
    mline.style_name = style.name.clone();
    crate::entities::mline::rebuild_mline_geometry(&mut mline);
    sync_mline_element_parameters(&mut mline, &style);
    Ok(vec![(handle, EntityType::MLine(mline))])
}

/// Drawing-only targets, separated by the object's space; walls cut beams at their quads.
pub(crate) fn cut_targets(
    doc: &CadDocument,
) -> Result<HashMap<Handle, AttachTargets>, StructError> {
    let mut spaces: HashMap<Handle, AttachTargets> = HashMap::new();
    let targets = attach::collect_targets(doc)?;
    for line in targets.centrelines {
        if let Some(entity) = doc.get_entity(line.handle) {
            if matches!(
                StructRecord::from_xdata(&entity.common().extended_data),
                Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
            ) {
                spaces
                    .entry(space_of(doc, entity.common().owner_handle))
                    .or_default()
                    .centrelines
                    .push(line);
            }
        }
    }
    for outline in targets.outlines {
        if let Some(entity) = doc.get_entity(outline.handle) {
            spaces
                .entry(space_of(doc, entity.common().owner_handle))
                .or_default()
                .outlines
                .push(outline);
        }
    }
    for quad in targets.walls {
        if let Some(entity) = doc.get_entity(quad.handle) {
            spaces
                .entry(space_of(doc, entity.common().owner_handle))
                .or_default()
                .walls
                .push(quad);
        }
    }
    Ok(spaces)
}

/// The space an entity is drawn in: its owner, or model space for an entity
/// read without one.
pub(crate) fn space_of(doc: &CadDocument, owner: Handle) -> Handle {
    if owner.is_null() {
        doc.block_records
            .get("*Model_Space")
            .map_or(Handle::NULL, |block| block.handle)
    } else {
        owner
    }
}

fn cut_geometry_error() -> StructError {
    StructError::Polygon(
        crate::t!("Beam face cuts require finite straight geometry in the drawing plane.")
            .into_owned(),
    )
}

pub(crate) fn cut_boundary(points: &[DVec2]) -> Result<Vec<Curve>, StructError> {
    if points.len() < 3 || points.iter().any(|point| !point.is_finite()) {
        return Err(cut_geometry_error());
    }
    points
        .iter()
        .zip(points.iter().cycle().skip(1))
        .take(points.len())
        .map(|(a, b)| {
            if !(*b - *a).is_finite() || !(*b - *a).length().is_finite() {
                return Err(cut_geometry_error());
            }
            Ok(Curve::Line(Line {
                start: a.to_array(),
                end: b.to_array(),
            }))
        })
        .collect()
}

pub(crate) fn cut_line(a: DVec2, b: DVec2) -> Result<Curve, StructError> {
    let delta = b - a;
    if !a.is_finite()
        || !b.is_finite()
        || !delta.is_finite()
        || !delta.length().is_finite()
        || delta.length() == 0.0
    {
        return Err(cut_geometry_error());
    }
    Ok(Curve::Line(Line {
        start: a.to_array(),
        end: b.to_array(),
    }))
}

fn source_boxes_meet(points: &[DVec2], other: &[DVec2], reach: f64) -> Result<bool, StructError> {
    let bound = |points: &[DVec2]| {
        let curve = Curve::Polyline(Polyline {
            vertices: points
                .iter()
                .map(|point| PolylineVertex::straight(point.to_array()))
                .collect(),
            closed: false,
        });
        analytic_curve_bounds(&[curve])
            .map(|(low, high)| (DVec2::from(low), DVec2::from(high)))
            .ok_or_else(cut_geometry_error)
    };
    let (low, high) = bound(points)?;
    let (other_low, other_high) = bound(other)?;
    let (low, high) = (low - DVec2::splat(reach), high + DVec2::splat(reach));
    if !low.is_finite() || !high.is_finite() {
        return Err(cut_geometry_error());
    }
    Ok(low.x <= other_high.x
        && high.x >= other_low.x
        && low.y <= other_high.y
        && high.y >= other_low.y)
}

/// Source-centreline intersection, also used after the dependent bbox pre-test.
pub(crate) fn meets_column(
    points: &[DVec2],
    outline: &[DVec2],
    tolerance: f64,
) -> Result<bool, StructError> {
    let slack = Tolerance::try_new(tolerance).ok_or_else(cut_geometry_error)?;
    if !source_boxes_meet(points, outline, tolerance)? {
        return Ok(false);
    }
    let boundary = cut_boundary(outline)?;
    for pair in points.windows(2) {
        let curve = cut_line(pair[0], pair[1])?;
        if contains(&boundary, pair[0].to_array(), slack)
            || contains(&boundary, pair[1].to_array(), slack)
            || !inside_spans(&boundary, &curve, slack).is_empty()
        {
            return Ok(true);
        }
    }
    Ok(false)
}

/// How far the beam's face lines reach from its vertices: the longest distance an
/// element is stored along a vertex's miter. The dependents' bbox pre-test widens
/// the beam's vertex bounds by it before `body_meets_column`.
pub(crate) fn body_reach(mline: &MLine) -> f64 {
    mline
        .vertices
        .iter()
        .flat_map(|vertex| {
            let miter = DVec2::new(vertex.miter.x, vertex.miter.y).length();
            vertex.segments.iter().filter_map(move |segment| {
                segment
                    .parameters
                    .first()
                    .map(|along| (along * miter).abs())
            })
        })
        .fold(0.0, f64::max)
}

/// Whether a column outline meets the beam's body: its centreline, or one of its
/// face lines as the MLINE stores them (the side of a wide beam can pass through a
/// column its centreline misses). A column cuts the faces of every beam it meets
/// so; the cut and the dependents lookup both ask this. A face line that cannot
/// be read meets nothing.
pub(crate) fn body_meets_column(
    mline: &MLine,
    points: &[DVec2],
    outline: &[DVec2],
    tolerance: f64,
) -> Result<bool, StructError> {
    if meets_column(points, outline, tolerance)? {
        return Ok(true);
    }
    for vertex in 0..mline.vertices.len().saturating_sub(1) {
        for element in 0..BEAM_OFFSETS.len() {
            let Some((a, b)) =
                crate::entities::mline::mline_element_endpoints(mline, vertex, element)
            else {
                continue;
            };
            let (a, b) = (a.to_array(), b.to_array());
            let face = [DVec2::new(a[0], a[1]), DVec2::new(b[0], b[1])];
            if matches!(meets_column(&face, outline, tolerance), Ok(true)) {
                return Ok(true);
            }
        }
    }
    Ok(false)
}

/// How a beam end meets a through span it ends on.
#[derive(Debug, Clone, Copy, PartialEq)]
struct EndMeeting {
    /// The end point's distance from the through span's centreline.
    distance: f64,
    /// Whether the crossing is at least `attach::MIN_CROSSING_SINE`, so the end can
    /// be turned onto the through span without its face lines running away.
    skews: bool,
}

/// A T has an end on the centreline, on the interior of the through span; an X
/// and an end-to-end meeting do not cut either beam.
pub(crate) fn tee_on_span(
    points: &[DVec2],
    a: DVec2,
    b: DVec2,
    tolerance: f64,
) -> Result<bool, StructError> {
    rests_on_span(points, a, b, 0.0, tolerance)
}

/// Whether an end of the beam on `points` rests in the body of the through span
/// `a`..`b`, which reaches `half_width` either side of its centreline: the end
/// point is inside the body, with its foot on the interior of the span. The
/// ordinary T (the end on the centreline) is the case of no distance. The cut
/// of that end and the dependents lookup both ask this.
pub(crate) fn rests_on_span(
    points: &[DVec2],
    a: DVec2,
    b: DVec2,
    half_width: f64,
    tolerance: f64,
) -> Result<bool, StructError> {
    if points.len() < 2 {
        return Ok(false);
    }
    for (end, neighbour) in [(0, 1), (points.len() - 1, points.len() - 2)] {
        if end_meets_span(points[end], points[neighbour], a, b, half_width, tolerance)?.is_some() {
            return Ok(true);
        }
    }
    Ok(false)
}

fn end_meets_span(
    point: DVec2,
    neighbour: DVec2,
    a: DVec2,
    b: DVec2,
    half_width: f64,
    tolerance: f64,
) -> Result<Option<EndMeeting>, StructError> {
    let span = cut_line(a, b)?;
    cut_line(neighbour, point)?;
    if !(half_width.is_finite() && half_width >= 0.0) {
        return Err(cut_geometry_error());
    }
    if line_line(
        neighbour.to_array(),
        (point - neighbour).to_array(),
        a.to_array(),
        (b - a).to_array(),
    )
    .is_none()
    {
        return Ok(None);
    }
    let nearest = closest_point(&span, point.to_array());
    let length = span.length();
    let along = nearest.t * length;
    if !along.is_finite() || !nearest.distance.is_finite() {
        return Err(cut_geometry_error());
    }
    if !(along > tolerance && along < length - tolerance) {
        return Ok(None);
    }
    let (Some(beam), Some(through)) = ((point - neighbour).try_normalize(), (b - a).try_normalize())
    else {
        return Err(cut_geometry_error());
    };
    let skews = beam.perp_dot(through).abs() >= attach::MIN_CROSSING_SINE;
    // On the centreline it is a T whatever the angle; off it, the end must be
    // inside the body and cross it at an angle that can be turned.
    let rests = nearest.distance <= tolerance
        || (skews && nearest.distance <= half_width + tolerance);
    Ok(rests.then_some(EndMeeting {
        distance: nearest.distance,
        skews,
    }))
}

/// Set the miter of an end vertex of an open plan beam, and each element's
/// distance along it, so that every element keeps its offset from the
/// centreline. `beam` is the unit direction of the beam's end segment, towards
/// the end for the last vertex and away from it for the first. With `through`
/// (the direction of the span the end rests in) the miter lies along that span,
/// on the side of the beam's normal, so the face lines meet the end on a line
/// parallel to it; without, the miter is square to the beam. A miter already along
/// the wanted line (the sign aside) is left as stored. Whether it was rewritten.
fn settle_end_miter(
    mline: &mut MLine,
    vertex: usize,
    beam: DVec2,
    through: Option<DVec2>,
) -> bool {
    const SAME: f64 = 1e-9;
    let side = if mline.normal.z < 0.0 { -1.0 } else { 1.0 };
    let normal = beam.perp() * side;
    let wanted = match through {
        Some(direction) if direction.dot(normal) < 0.0 => -direction,
        Some(direction) => direction,
        None => normal,
    };
    let old = mline.vertices[vertex].miter;
    let old_xy = DVec2::new(old.x, old.y);
    let Some(old_unit) = old_xy.try_normalize() else {
        return false;
    };
    if old_unit.perp_dot(wanted).abs() <= SAME && old.z.abs() <= SAME {
        return false;
    }
    // Perpendicular offset of the element from the centreline, before and after.
    let before = old_xy.dot(normal);
    let after = wanted.dot(normal);
    if !after.is_finite() || after.abs() <= SAME {
        return false;
    }
    for segment in &mut mline.vertices[vertex].segments {
        if let Some(distance) = segment.parameters.first_mut() {
            *distance = *distance * before / after;
        }
    }
    mline.vertices[vertex].miter = Vector3::new(wanted.x, wanted.y, 0.0);
    true
}

fn subtract_face_spans(
    ranges: &mut Vec<(f64, f64)>,
    boundary: &[Curve],
    line: &Curve,
    length: f64,
    tolerance: Tolerance,
) {
    for [first, last] in inside_spans(boundary, line, tolerance) {
        let (first, last) = (first * length, last * length);
        *ranges = ranges
            .iter()
            .flat_map(|&(start, end)| {
                if last <= start || first >= end {
                    return vec![(start, end)];
                }
                let mut kept = Vec::new();
                if start < first {
                    kept.push((start, first));
                }
                if last < end {
                    kept.push((last, end));
                }
                kept
            })
            .collect();
    }
}

fn through_band(through: &Centreline, segment: usize) -> Result<Vec<Curve>, StructError> {
    // Centreline stores half the width; MLINE scale is twice that half width.
    let scale = through.half_width * 2.0;
    if !scale.is_finite() || scale <= 0.0 {
        return Err(cut_geometry_error());
    }
    let EntityType::MLine(geometry) = build_mline(
        &through.points,
        scale,
        MLineJustification::Zero,
        false,
        &style_template(),
        None,
    ) else {
        return Err(cut_geometry_error());
    };
    let (a, b) = crate::entities::mline::mline_element_endpoints(&geometry, segment, 0)
        .ok_or_else(cut_geometry_error)?;
    let (c, d) = crate::entities::mline::mline_element_endpoints(&geometry, segment, 1)
        .ok_or_else(cut_geometry_error)?;
    let points: Vec<_> = [a, b, d, c]
        .into_iter()
        .map(|point| {
            let point = point.to_array();
            DVec2::new(point[0], point[1])
        })
        .collect();
    cut_boundary(&points)
}

/// Rebuild the native element ranges from source outlines and offsets, and settle
/// the miters of the two ends (`settle_end_miter`): an end that rests in the body
/// of a through beam is turned onto that beam, so its face lines stop exactly at
/// that beam's faces at any angle. Preview, commit, Convert and dependents all
/// use this construction. Whether anything changed, and whether the beam lies
/// inside columns.
pub(crate) fn regenerate_cuts(
    mline: &mut MLine,
    targets: &AttachTargets,
    tolerance: f64,
) -> Result<(bool, bool), StructError> {
    let slack = Tolerance::try_new(tolerance).ok_or_else(cut_geometry_error)?;
    let points: Vec<_> = mline
        .vertices
        .iter()
        .map(|v| DVec2::new(v.position.x, v.position.y))
        .collect();
    if mline.vertices.iter().any(|v| {
        !(v.position.x.is_finite() && v.position.y.is_finite() && v.position.z.is_finite())
            || v.segments
                .iter()
                .any(|segment| segment.parameters.iter().any(|value| !value.is_finite()))
    }) {
        return Err(cut_geometry_error());
    }
    // Faces are cut in plan. A beam drawn in a tilted working plane keeps its
    // lines whole: the columns and beams it meets are plan outlines.
    if mline
        .vertices
        .iter()
        .any(|v| v.position.z != mline.start_point.z)
    {
        return Ok((false, false));
    }
    for pair in points.windows(2) {
        cut_line(pair[0], pair[1])?;
    }
    // Walls cut a beam's faces where an axis segment crosses them. A segment
    // lying along a wall (a rib under it, straight or turning under an L or T of
    // walls) takes no wall cut from any wall. A wall quad that cannot be read is
    // skipped, as a column is.
    let walls: Vec<_> = targets
        .walls
        .iter()
        .filter_map(|quad| {
            let polygon: Vec<_> = quad
                .vertices
                .iter()
                .map(|point| DVec2::new(point.x, point.y))
                .collect();
            let direction = [(0, 1), (3, 2)].into_iter().find_map(|(from, to)| {
                (*polygon.get(to)? - *polygon.get(from)?).try_normalize()
            })?;
            let boundary = cut_boundary(&polygon).ok()?;
            Some((polygon, direction, boundary))
        })
        .collect();
    let wall_cuts: Vec<Vec<&Vec<Curve>>> = points
        .windows(2)
        .map(|pair| {
            let Some(along) = (pair[1] - pair[0]).try_normalize() else {
                return Vec::new();
            };
            let middle = (pair[0] + pair[1]) / 2.0;
            let lies_along = walls.iter().any(|(_, direction, boundary)| {
                along.perp_dot(*direction).abs() <= attach::MIN_CROSSING_SINE
                    && contains(boundary, middle.to_array(), slack)
            });
            if lies_along {
                return Vec::new();
            }
            walls
                .iter()
                .filter(|(polygon, direction, _)| {
                    along.perp_dot(*direction).abs() > attach::MIN_CROSSING_SINE
                        && matches!(meets_column(pair, polygon, tolerance), Ok(true))
                })
                .map(|(_, _, boundary)| boundary)
                .collect()
        })
        .collect();
    // An end that rests in the body of a through beam (on its centreline, or off it
    // inside the body) is cut by that beam's band. The span nearest the end's
    // centreline point, when the crossing is not shallow, is also the one the end
    // is turned onto, so the face lines meet it exactly at any angle.
    let mut bands = Vec::new();
    let mut turned_onto: [Option<(f64, DVec2)>; 2] = [None, None];
    for through in &targets.centrelines {
        if !mline.common.handle.is_null() && through.handle == mline.common.handle {
            continue;
        }
        for (span, pair) in through.points.windows(2).enumerate() {
            let (a, b) = (pair[0].truncate(), pair[1].truncate());
            if !source_boxes_meet(&points, &[a, b], tolerance + through.half_width)
                .unwrap_or(false)
            {
                continue;
            }
            let Some(last_segment) = points.len().checked_sub(2) else {
                continue;
            };
            for (slot, (end, segment)) in [(0, 0), (points.len() - 1, last_segment)]
                .into_iter()
                .enumerate()
            {
                let neighbour = if end == 0 { 1 } else { last_segment };
                let Ok(Some(meeting)) = end_meets_span(
                    points[end],
                    points[neighbour],
                    a,
                    b,
                    through.half_width,
                    tolerance,
                ) else {
                    continue;
                };
                if let Ok(band) = through_band(through, span) {
                    bands.push((segment, band));
                }
                if meeting.skews
                    && turned_onto[slot].is_none_or(|(nearest, _)| meeting.distance < nearest)
                {
                    if let Some(direction) = (b - a).try_normalize() {
                        turned_onto[slot] = Some((meeting.distance, direction));
                    }
                }
            }
        }
    }
    // The end miters are settled before the face lines are read from them: skew
    // onto the span an end rests in, square otherwise (after the carrying beam
    // moved away, say). A beam off the plan, or a closed one, has no such ends.
    let mut changed = false;
    let plan_beam = mline.normal.x.abs() <= 1e-9
        && mline.normal.y.abs() <= 1e-9
        && mline.normal.z.abs() > 1e-9;
    if plan_beam && !mline.is_closed() {
        if let Some(last) = points.len().checked_sub(1).filter(|last| *last >= 1) {
            for (slot, (vertex, beam)) in [
                (0, points[1] - points[0]),
                (last, points[last] - points[last - 1]),
            ]
            .into_iter()
            .enumerate()
            {
                let Some(beam) = beam.try_normalize() else {
                    return Err(cut_geometry_error());
                };
                changed |= settle_end_miter(
                    mline,
                    vertex,
                    beam,
                    turned_onto[slot].map(|(_, direction)| direction),
                );
            }
        }
    }
    // A column cuts the faces of every beam whose body it meets
    // (`body_meets_column`), read from the face lines as the ends now stand. A
    // column or beam elsewhere that cannot be read does not stop this beam: it is
    // skipped, as attach skips it.
    let mut columns = Vec::new();
    for outline in &targets.outlines {
        let polygon: Vec<_> = outline
            .vertices
            .iter()
            .map(|point| DVec2::new(point.x, point.y))
            .collect();
        if let (Ok(true), Ok(boundary)) = (
            body_meets_column(mline, &points, &polygon, tolerance),
            cut_boundary(&polygon),
        ) {
            columns.push(boundary);
        }
    }
    let mut planned = Vec::new();
    let mut outside_columns = false;
    for vertex in 0..mline.vertices.len().saturating_sub(1) {
        cut_line(points[vertex], points[vertex + 1])?;
        for element in 0..BEAM_OFFSETS.len() {
            let (a, b) = crate::entities::mline::mline_element_endpoints(mline, vertex, element)
                .ok_or_else(cut_geometry_error)?;
            let (a, b) = (a.to_array(), b.to_array());
            if a.iter().chain(&b).any(|value| !value.is_finite())
                || a[2] != mline.start_point.z
                || b[2] != mline.start_point.z
            {
                return Err(cut_geometry_error());
            }
            let (a, b) = (DVec2::new(a[0], a[1]), DVec2::new(b[0], b[1]));
            let line = cut_line(a, b)?;
            let length = a.distance(b);
            let mut ranges = vec![(0.0, length)];
            for boundary in &columns {
                subtract_face_spans(&mut ranges, boundary, &line, length, slack);
            }
            outside_columns |= !ranges.is_empty();
            let column_ranges = ranges.clone();
            for boundary in &wall_cuts[vertex] {
                subtract_face_spans(&mut ranges, boundary, &line, length, slack);
            }
            planned.push((vertex, element, line, length, column_ranges, ranges));
        }
    }
    // Walls never erase a beam: one lying wholly inside a wall crossing is drawn
    // as the columns alone cut it.
    let walls_erase = planned.iter().all(|(.., ranges)| ranges.is_empty())
        && planned
            .iter()
            .any(|(_, _, _, _, column_ranges, _)| !column_ranges.is_empty());
    let inside_columns = !columns.is_empty() && !outside_columns;
    for (vertex, element, line, length, column_ranges, ranges) in planned {
        let mut ranges = if walls_erase { column_ranges } else { ranges };
        for (segment, boundary) in &bands {
            if *segment == vertex {
                subtract_face_spans(&mut ranges, boundary, &line, length, slack);
            }
        }
        if inside_columns {
            ranges = vec![(0.0, length)];
        }
        let parameters = &mut mline.vertices[vertex].segments[element].parameters;
        let before = crate::entities::mline::mline_drawn_ranges(parameters, length);
        // Rounding of a re-built outline is not a change: the stored cuts stay.
        let same = before.len() == ranges.len()
            && before
                .iter()
                .zip(&ranges)
                .all(|(old, new)| (old.0 - new.0).abs() <= 1e-9 && (old.1 - new.1).abs() <= 1e-9);
        if !same {
            crate::entities::mline::store_mline_drawn_ranges(parameters, length, &ranges);
            changed = true;
        }
    }
    Ok((changed, inside_columns))
}

pub(crate) fn inside_columns_notice(handle: Handle) -> String {
    crate::tf!(
        "Beam {handle} lies inside columns; its lines are not cut.",
        handle = crate::structural::model::tag(handle)
    )
    .into_owned()
}

/// What Convert does with one selected entity: its centreline, or why it is not one.
#[derive(Debug, Clone, PartialEq)]
enum ConvertSource {
    /// A line or open polyline centreline (may also pair with a parallel face line).
    Centreline(Vec<DVec3>),
    /// A multiline whose true geometric centreline was computed from its outer element lines.
    MLineCentreline(Vec<DVec3>),
    Beam(EntityType),
    Skip(&'static str),
    /// A structural record that cannot be read, with the reason it gives.
    Unreadable(String),
}

/// Computes the true geometric centreline of an AutoCAD/DXF `MLine` by taking
/// the midpoint between its outermost element lines at every vertex.
///
/// AutoCAD defaults `MLINE` to `Top` justification (`0`), where `vertex.position`
/// lies on the top face rather than the centreline. Using `vertex.position`
/// directly shifts converted beams sideways by `width / 2` off their columns.
fn mline_geometric_centreline(doc: &CadDocument, mline: &MLine) -> Vec<DVec3> {
    let style = crate::entities::mline::resolved_mline_style(mline, doc);
    let style_offsets: Vec<f64> = match style {
        Some(style) if !style.elements.is_empty() => {
            style.elements.iter().map(|element| element.offset).collect()
        }
        _ => vec![0.5, -0.5],
    };
    let style_lo = style_offsets
        .iter()
        .copied()
        .fold(f64::INFINITY, f64::min);
    let style_hi = style_offsets
        .iter()
        .copied()
        .fold(f64::NEG_INFINITY, f64::max);
    let justification_shift = match mline.justification {
        MLineJustification::Top => -style_hi,
        MLineJustification::Bottom => -style_lo,
        MLineJustification::Zero => 0.0,
    };
    let normal = DVec3::new(mline.normal.x, mline.normal.y, mline.normal.z)
        .normalize_or(DVec3::Z);

    mline
        .vertices
        .iter()
        .map(|vertex| {
            let pos = DVec3::new(vertex.position.x, vertex.position.y, vertex.position.z);
            let miter = DVec3::new(vertex.miter.x, vertex.miter.y, vertex.miter.z);
            if !miter.is_finite() || miter.length_squared() <= 1.0e-18 {
                return pos;
            }
            let stored_offsets: Vec<f64> = vertex
                .segments
                .iter()
                .filter_map(|segment| segment.parameters.first().copied())
                .filter(|value| value.is_finite())
                .collect();
            let (min_off, max_off) = if stored_offsets.len() >= 2 {
                let lo = stored_offsets.iter().copied().fold(f64::INFINITY, f64::min);
                let hi = stored_offsets
                    .iter()
                    .copied()
                    .fold(f64::NEG_INFINITY, f64::max);
                (lo, hi)
            } else {
                let direction = DVec3::new(
                    vertex.direction.x,
                    vertex.direction.y,
                    vertex.direction.z,
                )
                .normalize_or(DVec3::X);
                let miter_unit = miter.normalize_or(DVec3::Y);
                let factor = miter_unit
                    .dot(normal.cross(direction))
                    .abs()
                    .max(1.0e-9);
                let scale = mline.scale_factor;
                let lo = (style_lo + justification_shift) * scale / factor;
                let hi = (style_hi + justification_shift) * scale / factor;
                (lo.min(hi), lo.max(hi))
            };
            let mid_off = 0.5 * (min_off + max_off);
            let shifted = pos + miter * mid_off;
            if shifted.is_finite() {
                shifted
            } else {
                pos
            }
        })
        .collect()
}

/// Pairs two parallel straight 2-point lines/polylines separated by the active
/// beam width (typical CAD double-line beam drafting) into a single centred
/// beam run so converting them keeps the beam in place without shifting outside
/// the supporting columns.
fn pair_parallel_face_lines(
    candidates: &[(Handle, DVec3, DVec3)],
    expected_width: f64,
) -> (Vec<(Handle, Handle, Vec<DVec3>)>, HashSet<Handle>) {
    let mut paired = Vec::new();
    let mut used = HashSet::new();
    if candidates.len() < 2 || !(expected_width.is_finite() && expected_width > 0.0) {
        return (paired, used);
    }
    let width_tol = (expected_width * 0.05).max(expected_width * 0.02).max(1.0e-3);
    // Score every valid parallel pair: (width_error, -overlap_ratio, i, j, midline)
    let mut matches: Vec<(f64, f64, usize, usize, Vec<DVec3>)> = Vec::new();
    for i in 0..candidates.len() {
        let (_, a0, a1) = candidates[i];
        let va = DVec2::new(a1.x - a0.x, a1.y - a0.y);
        let la = va.length();
        if la <= 1.0e-6 {
            continue;
        }
        let da = va / la;
        let na = DVec2::new(-da.y, da.x);
        for j in (i + 1)..candidates.len() {
            let (_, mut b0, mut b1) = candidates[j];
            if (a0.z - b0.z).abs() > 1.0e-3 || (a1.z - b1.z).abs() > 1.0e-3 {
                continue;
            }
            let vb_raw = DVec2::new(b1.x - b0.x, b1.y - b0.y);
            let lb = vb_raw.length();
            if lb <= 1.0e-6 {
                continue;
            }
            let mut db = vb_raw / lb;
            if da.dot(db) < 0.0 {
                std::mem::swap(&mut b0, &mut b1);
                db = -db;
            }
            // Parallel within ~1.1 degrees.
            if da.perp_dot(db).abs() > 0.02 {
                continue;
            }
            // Perpendicular distance between the two face lines.
            let mid_b = DVec2::new(0.5 * (b0.x + b1.x), 0.5 * (b0.y + b1.y));
            let origin_a = DVec2::new(a0.x, a0.y);
            let sep = (mid_b - origin_a).dot(na).abs();
            let err = (sep - expected_width).abs();
            if err > width_tol {
                continue;
            }
            // Longitudinal overlap along da.
            let s0 = (DVec2::new(b0.x, b0.y) - origin_a).dot(da);
            let s1 = (DVec2::new(b1.x, b1.y) - origin_a).dot(da);
            let (b_min, b_max) = (s0.min(s1), s0.max(s1));
            let overlap = la.min(b_max) - 0.0_f64.max(b_min);
            let shorter = la.min(lb);
            if overlap < 0.5 * shorter {
                continue;
            }
            let end_shift_limit = (expected_width * 2.0).max(0.25 * shorter);
            if b_min.abs() > end_shift_limit || (b_max - la).abs() > end_shift_limit {
                continue;
            }
            let mid_start = (a0 + b0) * 0.5;
            let mid_end = (a1 + b1) * 0.5;
            if mid_start.distance_squared(mid_end) <= 1.0e-12 {
                continue;
            }
            matches.push((err, -(overlap / shorter), i, j, vec![mid_start, mid_end]));
        }
    }
    matches.sort_by(|x, y| x.0.total_cmp(&y.0).then_with(|| x.1.total_cmp(&y.1)));
    for (_, _, i, j, midline) in matches {
        let ha = candidates[i].0;
        let hb = candidates[j].0;
        if used.contains(&ha) || used.contains(&hb) {
            continue;
        }
        used.insert(ha);
        used.insert(hb);
        paired.push((ha, hb, midline));
    }
    (paired, used)
}

/// The entities Convert can take, by handle, read from the drawing when the
/// command starts (and again after an undo).
fn collect_convert_sources(doc: &CadDocument) -> HashMap<Handle, ConvertSource> {
    let mut sources = HashMap::new();
    for entity in crate::structural::drawing_entities(doc) {
        // Existing beams keep their geometry and record; other structural
        // objects and pieces are skipped with their reason.
        let source = match StructRecord::from_xdata(&entity.common().extended_data) {
            Ok(Some(StructRecord::Object(StructKind::Beam { .. })))
                if matches!(entity, EntityType::MLine(_)) =>
            {
                ConvertSource::Beam(entity.clone())
            }
            Ok(Some(StructRecord::Object(_))) => ConvertSource::Skip("already a structural object"),
            Ok(Some(StructRecord::Piece { .. })) => {
                ConvertSource::Skip("a structural drawing piece")
            }
            Err(error) => ConvertSource::Unreadable(format!(
                "with an unreadable structural record: {}",
                error.to_string().trim_end_matches('.')
            )),
            Ok(None) => match entity {
                EntityType::Line(line) => ConvertSource::Centreline(vec![
                    DVec3::new(line.start.x, line.start.y, line.start.z),
                    DVec3::new(line.end.x, line.end.y, line.end.z),
                ]),
                EntityType::LwPolyline(polyline) if polyline.is_closed => {
                    ConvertSource::Skip("closed polylines are not beam runs")
                }
                EntityType::LwPolyline(polyline)
                    if polyline.vertices.iter().any(|vertex| vertex.bulge != 0.0) =>
                {
                    ConvertSource::Skip("polylines with arcs (bulges)")
                }
                EntityType::LwPolyline(polyline) => ConvertSource::Centreline(
                    polyline
                        .vertices
                        .iter()
                        .map(|vertex| {
                            DVec3::new(vertex.location.x, vertex.location.y, polyline.elevation)
                        })
                        .collect(),
                ),
                EntityType::MLine(mline) if mline.flags.contains(MLineFlags::CLOSED) => {
                    ConvertSource::Skip("closed multilines are not beam runs")
                }
                EntityType::MLine(mline) => {
                    ConvertSource::MLineCentreline(mline_geometric_centreline(doc, mline))
                }
                EntityType::Arc(_) => ConvertSource::Skip("arcs are not straight centrelines"),
                _ => continue,
            },
        };
        sources.insert(entity.common().handle, source);
    }
    sources
}

/// Drop consecutive repeated points: a zero-length step has no direction.
fn without_repeats(points: &[DVec3]) -> Vec<DVec3> {
    let mut out: Vec<DVec3> = Vec::with_capacity(points.len());
    for point in points {
        if out
            .last()
            .is_none_or(|last| last.distance_squared(*point) > 1.0e-20)
        {
            out.push(*point);
        }
    }
    out
}

/// A size typed as `WxD` in centimetres (`30x70`, `30X70`, `30,5x70`, `30*70`, `٣٠×٧٠`), read
/// by the one size reader ([`parse_size`]). `None` when the text is not a size (no sign, or a
/// side that is not a number), so it can be an option.
fn parse_section(token: &str) -> Option<Result<(f64, f64), StructError>> {
    let [width, depth] = parse_size(token)?;
    let (width, depth) = (width.ok()?, depth.ok()?);
    Some(
        checked_size("Width", width)
            .and_then(|width| checked_size("Depth", depth).map(|depth| (width, depth))),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Start,
    Next,
    Width,
    Depth,
    Kind,
    /// The upper height of an inverted beam.
    Upper,
    Justify,
    Convert,
}

/// The BEAM command: runs of centreline points, each committed as one beam.
pub struct BeamCommand {
    settings: BeamSettings,
    /// The drawing's INSUNITS, handed in before each input (see `set_insunits`).
    insunits: i16,
    style: MLineStyle,
    plane: WorkingPlane,
    targets: AttachTargets,
    cut_targets: HashMap<Handle, AttachTargets>,
    owner: Handle,
    sources: HashMap<Handle, ConvertSource>,
    points: Vec<DVec3>,
    selected: Vec<Handle>,
    step: Step,
    ribbon_step: Option<Step>,
    notice: Option<String>,
    cut_notice: Option<String>,
    read_error: Option<String>,
}

impl BeamCommand {
    /// The block record the beams are drawn in (model space or the layout).
    pub(crate) fn set_owner(&mut self, owner: Handle) {
        self.owner = owner;
    }

    /// Start BEAM in `doc`. Reads the beams, columns and convertible objects the
    /// attach and Convert use; changes nothing in the drawing. The beam style is
    /// created by the first beam committed. A drawing without length units cannot
    /// hold a section, so it is refused.
    ///
    /// The tool starts from the settings its last run left, except the Strap kind: the
    /// strap of the foundation is asked for each time (the Strap Beam tool answers Kind
    /// ahead of the prompts), so a run that follows a strap starts as a dropped beam.
    /// Kept, the kind turned every beam of a floor drawn afterwards into a strap, which
    /// a slab gives no solid band.
    pub fn begin(doc: &CadDocument, mut settings: BeamSettings) -> Result<Self, StructError> {
        let insunits = doc.header.insertion_units;
        mm_per_unit(insunits)?;
        if settings.kind == BeamKind::Strap {
            settings.kind = BeamKind::Dropped;
        }
        Ok(Self {
            settings,
            insunits,
            style: style_template(),
            plane: WorkingPlane::default(),
            targets: attach::collect_targets(doc)?,
            cut_targets: cut_targets(doc)?,
            owner: Handle::NULL,
            sources: collect_convert_sources(doc),
            points: Vec::new(),
            selected: Vec::new(),
            step: Step::Start,
            ribbon_step: None,
            notice: None,
            cut_notice: None,
            read_error: None,
        })
    }

    /// Half the section width of `settings`, in drawing units, in the drawing's
    /// units as they are now.
    fn half_width(&self, settings: &BeamSettings) -> Result<f64, StructError> {
        Ok(cm_to_drawing_for(self.insunits, settings.width_cm)? / 2.0)
    }

    /// The planned beam for `points_world`, placed in the working plane, with
    /// its section, layer and face cuts. Preview and commit both build it here.
    fn plan_beam(
        &self,
        points_world: &[DVec3],
        settings: BeamSettings,
    ) -> Result<StructuralCommit, StructError> {
        let width_cm = checked_size("Width", settings.width_cm)?;
        import_depth(settings.depth_cm)?;
        let scale = cm_to_drawing_for(self.insunits, width_cm)?;
        let mut local: Vec<DVec3> = points_world
            .iter()
            .map(|point| self.plane.to_local(*point))
            .collect();
        if settings.justification != MLineJustification::Zero {
            let offset = if settings.justification == MLineJustification::Top {
                scale / 2.0
            } else {
                -scale / 2.0
            };
            let bad_corner = || {
                StructError::Polygon(
                    "The beam face line cannot be offset to an exact mitred centreline. Move that point."
                        .to_owned(),
                )
            };
            let normals = local
                .windows(2)
                .map(|pair| {
                    let delta = pair[1] - pair[0];
                    let length = delta.x.hypot(delta.y);
                    if !delta.is_finite() || !(length.is_finite() && length > 0.0) {
                        return Err(bad_corner());
                    }
                    Ok(DVec3::new(delta.y / length, -delta.x / length, 0.0))
                })
                .collect::<Result<Vec<_>, _>>()?;
            if normals.is_empty() {
                return Err(bad_corner());
            }
            let last = local.len() - 1;
            let faces = local.clone();
            for (index, point) in local.iter_mut().enumerate() {
                let shift = if index == 0 {
                    normals[0] * offset
                } else if index == last {
                    normals[index - 1] * offset
                } else {
                    let before = normals[index - 1];
                    let after = normals[index];
                    let divisor = 1.0 + before.dot(after);
                    if !(divisor.is_finite() && divisor > 0.0) {
                        return Err(bad_corner());
                    }
                    // This vector projects to offset on both face normals.
                    (before + after) * (offset / divisor)
                };
                // A sharp turn would throw the mitre far out: refused past four
                // section widths, as a wall's corner is past four thicknesses.
                if shift.length() > 4.0 * scale {
                    return Err(bad_corner());
                }
                *point += shift;
                if !point.is_finite() {
                    return Err(bad_corner());
                }
            }
            // A face segment too short for its corners would reverse.
            for (centre, face) in local.windows(2).zip(faces.windows(2)) {
                if (centre[1] - centre[0]).dot(face[1] - face[0]) <= 0.0 {
                    return Err(bad_corner());
                }
            }
            // An end clicked or typed exactly on another beam's face is a T: its
            // centreline end goes on along its own segment to that beam's
            // centreline. Any other end stays where it was put.
            let tolerance =
                cm_to_drawing_for(self.insunits, crate::modules::structure::slab::TOLERANCE_CM)?;
            let offset_ends = local.clone();
            for (end, neighbour) in [(0, 1), (last, last - 1)] {
                let cursor = self.plane.to_world(offset_ends[end]);
                let previous = self.plane.to_world(offset_ends[neighbour]);
                if !attach::on_a_face(&self.targets, cursor, tolerance) {
                    continue;
                }
                if let Some(hit) =
                    attach::attach_point(&self.targets, cursor, Some(previous), tolerance)
                {
                    local[end] = self.plane.to_local(hit);
                }
            }
        }
        let mut entity = build_mline(
            &local,
            scale,
            MLineJustification::Zero,
            false,
            &self.style,
            None,
        );
        StructRecord::Object(settings.kind_structure())
            .write_xdata(&mut entity.common_mut().extended_data)?;
        entity.common_mut().layer = settings.layer();
        let mut entity = self.plane.place_entity(entity);
        if let EntityType::MLine(mline) = &mut entity {
            let tolerance =
                cm_to_drawing_for(self.insunits, crate::modules::structure::slab::TOLERANCE_CM)?;
            regenerate_cuts(
                mline,
                self.cut_targets
                    .get(&self.owner)
                    .unwrap_or(&AttachTargets::default()),
                tolerance,
            )?;
        }
        Ok(StructuralCommit {
            object: entity,
            replaces: None,
            pieces: Vec::new(),
        })
    }

    /// The beam over `points` with `settings` as a commit, its centreline added to
    /// the attach targets at its own width. `replaces` is the entity a Convert
    /// takes the place of; the beam carries its handle so the commit checks that
    /// entity's layer.
    fn beam_commit(
        &mut self,
        points: Vec<DVec3>,
        replaces: Option<Handle>,
        settings: BeamSettings,
    ) -> Result<StructuralCommit, StructError> {
        let mut settings = settings;
        if replaces.is_some() {
            settings.justification = MLineJustification::Zero;
        }
        // An inverted beam's upper height is at most its depth; nothing is drawn otherwise.
        // Only the commit asks: the rubber-band preview still draws while the engineer
        // works out the section.
        settings.kind_structure().validate()?;
        let mut commit = self.plan_beam(&points, settings)?;
        commit.replaces = replaces;
        let object = &mut commit.object;
        let half_width = self.half_width(&settings)?;
        object.common_mut().handle = replaces.unwrap_or(Handle::NULL);
        self.targets.centrelines.push(Centreline {
            handle: Handle::NULL,
            points: match &*object {
                EntityType::MLine(mline) => mline
                    .vertices
                    .iter()
                    .map(|vertex| {
                        DVec3::new(vertex.position.x, vertex.position.y, vertex.position.z)
                    })
                    .collect(),
                _ => points,
            },
            half_width,
        });
        if let Some(line) = self.targets.centrelines.last() {
            let mut line = line.clone();
            line.handle = object.common().handle;
            self.cut_targets
                .entry(self.owner)
                .or_default()
                .centrelines
                .push(line);
        }
        Ok(commit)
    }

    fn commit_run(&mut self, closed: bool) -> CmdResult {
        let mut points = self.points.clone();
        if closed {
            if let Some(first) = points.first().copied() {
                if points.last() != Some(&first) {
                    points.push(first);
                }
            }
        }
        match self.beam_commit(points, None, self.settings) {
            Ok(commit) => {
                self.points.clear();
                self.step = Step::Start;
                CmdResult::CommitStructural(vec![commit])
            }
            // The run stays as it was, to undo a point or change the option.
            Err(error) => {
                let mut notice = error.to_string();
                if matches!(error, StructError::UpperTooHigh { .. }) {
                    notice.push_str(" Type Upper or Depth to change it, then Enter again.");
                }
                self.notice = Some(notice);
                CmdResult::NeedPoint
            }
        }
    }

    /// The step an option returns to: the run in progress, or the start.
    fn resume_step(&self) -> Step {
        if self.points.is_empty() {
            Step::Start
        } else {
            Step::Next
        }
    }

    fn set_section(&mut self, width_cm: f64, depth_cm: f64) {
        self.settings.width_cm = width_cm;
        self.settings.depth_cm = depth_cm;
        self.step = Step::Start;
    }

    /// Convert the selected objects, one undo step for the batch.
    fn convert_selection(&mut self) -> CmdResult {
        let selected = std::mem::take(&mut self.selected);
        self.step = Step::Start;
        let mut seen = HashSet::new();
        let unique: Vec<Handle> = selected
            .into_iter()
            .filter(|handle| seen.insert(*handle))
            .collect();
        let mut commits = Vec::new();
        let mut extra_erase: Vec<Handle> = Vec::new();
        let mut converted: Vec<Handle> = Vec::new();
        let mut skipped: Vec<(std::borrow::Cow<'static, str>, usize)> = Vec::new();
        let mut ignored = 0usize;
        let mut cut = 0usize;
        let mut notices = Vec::new();

        // Pair parallel 2-line CAD beam faces separated by the beam's width into
        // one centred beam so double-line beams convert in place without shifting.
        let expected_width = cm_to_drawing_for(self.insunits, self.settings.width_cm).unwrap_or(0.0);
        let straight_candidates: Vec<(Handle, DVec3, DVec3)> = unique
            .iter()
            .filter_map(|handle| match self.sources.get(handle) {
                Some(ConvertSource::Centreline(points)) => {
                    let clean = without_repeats(points);
                    (clean.len() == 2).then(|| (*handle, clean[0], clean[1]))
                }
                _ => None,
            })
            .collect();
        let (face_pairs, paired_handles) =
            pair_parallel_face_lines(&straight_candidates, expected_width);
        let mut pair_map: HashMap<Handle, (Handle, Vec<DVec3>)> = HashMap::new();
        let mut consumed_second: HashSet<Handle> = HashSet::new();
        for (ha, hb, midline) in face_pairs {
            pair_map.insert(ha, (hb, midline));
            consumed_second.insert(hb);
        }

        for handle in unique {
            if consumed_second.contains(&handle) {
                continue;
            }
            if let Some((second, midline)) = pair_map.remove(&handle) {
                match self.beam_commit(midline, Some(handle), self.settings) {
                    Ok(commit) => {
                        commits.push(commit);
                        converted.push(handle);
                        extra_erase.push(second);
                        continue;
                    }
                    Err(error) => {
                        self.notice = Some(error.to_string());
                        continue;
                    }
                }
            }
            let _ = &paired_handles;
            let reason: std::borrow::Cow<'static, str> = match self.sources.get(&handle).cloned() {
                None => {
                    ignored += 1;
                    continue;
                }
                Some(ConvertSource::Skip(reason)) => reason.into(),
                Some(ConvertSource::Unreadable(reason)) => reason.into(),
                Some(ConvertSource::Beam(object)) => {
                    commits.push(StructuralCommit {
                        object,
                        replaces: Some(handle),
                        pieces: Vec::new(),
                    });
                    continue;
                }
                Some(ConvertSource::Centreline(points))
                | Some(ConvertSource::MLineCentreline(points)) => {
                    let points = without_repeats(&points);
                    if points.len() < 2 {
                        "zero-length lines".into()
                    } else {
                        match self.beam_commit(points, Some(handle), self.settings) {
                            Ok(commit) => {
                                commits.push(commit);
                                converted.push(handle);
                                continue;
                            }
                            Err(error) => {
                                self.notice = Some(error.to_string());
                                continue;
                            }
                        }
                    }
                }
            };
            match skipped.iter_mut().find(|(known, _)| *known == reason) {
                Some((_, count)) => *count += 1,
                None => skipped.push((reason, 1)),
            }
        }
        // All converted centrelines are targets before their final cuts are built.
        commits.retain_mut(|commit| {
            let Some(handle) = commit.replaces else {
                return true;
            };
            let EntityType::MLine(mline) = &mut commit.object else {
                return true;
            };
            let existing = matches!(self.sources.get(&handle), Some(ConvertSource::Beam(_)));
            let owner = if existing {
                mline.common.owner_handle
            } else {
                self.owner
            };
            let result =
                cm_to_drawing_for(self.insunits, crate::modules::structure::slab::TOLERANCE_CM)
                    .and_then(|tolerance| {
                        regenerate_cuts(
                            mline,
                            self.cut_targets
                                .get(&owner)
                                .unwrap_or(&AttachTargets::default()),
                            tolerance,
                        )
                    });
            match result {
                Ok((changed, inside_columns)) => {
                    if inside_columns && existing && !changed {
                        notices.push(inside_columns_notice(handle));
                    }
                    let has_cuts = mline.vertices.iter().any(|vertex| {
                        vertex.segments.iter().any(|segment| {
                            segment.parameters.len() > 2
                                || segment.parameters.get(1).is_some_and(|start| *start != 0.0)
                        })
                    });
                    if (existing && changed) || (!existing && has_cuts) {
                        cut += 1;
                    }
                    !existing || changed
                }
                Err(error) => {
                    self.notice = Some(error.to_string());
                    false
                }
            }
        });
        converted.retain(|handle| {
            commits
                .iter()
                .any(|commit| commit.replaces == Some(*handle))
        });
        for handle in converted.iter().chain(&extra_erase) {
            self.sources.remove(handle);
            self.targets
                .centrelines
                .retain(|line| line.handle != *handle);
        }
        for commit in &commits {
            if let Some(handle) = commit.replaces {
                if matches!(self.sources.get(&handle), Some(ConvertSource::Beam(_))) {
                    self.sources
                        .insert(handle, ConvertSource::Beam(commit.object.clone()));
                }
            }
        }
        let mut note = if converted.is_empty() {
            "BEAM Convert: nothing converted.".to_owned()
        } else {
            format!("BEAM Convert: {} converted to beams.", converted.len())
        };
        if cut > 0 {
            if converted.is_empty() {
                note.clear();
            }
            self.cut_notice =
                Some(crate::tf!("{n} beam(s) cut at column and beam faces.", n = cut).into_owned());
        }
        for notice in notices {
            note.push(' ');
            note.push_str(&notice);
        }
        for (reason, count) in &skipped {
            note.push_str(&format!(" {count} skipped ({reason})."));
        }
        if ignored > 0 {
            note.push_str(&format!(
                " {ignored} ignored (not a line, polyline or multiline)."
            ));
        }
        let result = if commits.is_empty() {
            CmdResult::NeedPoint
        } else if extra_erase.is_empty() {
            CmdResult::CommitStructural(commits)
        } else {
            CmdResult::CommitStructuralReplacing(commits, extra_erase)
        };
        if note.is_empty() {
            result
        } else {
            CmdResult::Noted {
                result: Box::new(result),
                note,
            }
        }
    }
}

/// A beam's depth for a planned or imported beam: a size through `checked_size`, or the unknown depth
/// ([`UNKNOWN_DEPTH_CM`], 0): a plan beam whose depth nothing in the drawing gives is converted with its depth unknown and
/// completed later (the engineer, 2026-11-21). Typed sizes of the BEAM tool never come here as 0 (its input checks them).
fn import_depth(depth_cm: f64) -> Result<f64, StructError> {
    if depth_cm == UNKNOWN_DEPTH_CM {
        Ok(UNKNOWN_DEPTH_CM)
    } else {
        checked_size("Depth", depth_cm)
    }
}

/// The preview wire of the constructed beam.
fn preview_wire(entity: &EntityType, style: &MLineStyle) -> Option<WireModel> {
    let EntityType::MLine(mline) = entity else {
        return None;
    };
    let mut points = Vec::new();
    for (line_index, line) in crate::entities::mline::mline_lines_with_style(mline, style)
        .into_iter()
        .enumerate()
    {
        if line_index > 0 {
            points.push([f64::NAN; 3]);
        }
        points.extend(line.points);
    }
    let (points, points_low) = crate::scene::convert::tessellate::points_to_ds(points);
    let mut wire = WireModel::solid("beam_preview".into(), points, WireModel::PREVIEW, false);
    wire.points_low = points_low;
    (wire.fill_tris, wire.fill_tris_low) = crate::scene::convert::tessellate::points_to_ds(
        crate::entities::mline::mline_fill_triangles_with_style(mline, style),
    );
    wire.fill_is_2d_solid = true;
    Some(wire)
}

impl CadCommand for BeamCommand {
    fn rubber_band_origin(&self) -> Option<DVec3> {
        if self.step == Step::Next {
            self.points.last().copied()
        } else {
            None
        }
    }

    fn structure_panel(&self) -> Option<super::ribbon::StructurePanel> {
        let mut panel = super::ribbon::StructurePanel::of(&self.settings.kind_structure())?;
        panel.creating = true;
        panel.beam_justification = Some(self.settings.justification);
        Some(panel)
    }

    fn structure_control_keys(
        &mut self,
        control: &super::ribbon::StructureControl,
    ) -> Option<Vec<String>> {
        let keys = control.keys(super::ribbon::StructureKind::Beam)?;
        self.ribbon_step = Some(self.step);
        self.step = Step::Start;
        Some(keys)
    }

    fn finish_structure_control(&mut self) {
        if let Some(step) = self.ribbon_step.take() {
            self.step = step;
        }
    }

    fn set_working_plane(&mut self, plane: WorkingPlane) {
        self.plane = plane;
    }

    fn set_insunits(&mut self, insunits: i16) {
        self.insunits = insunits;
    }

    fn name(&self) -> &'static str {
        "BEAM"
    }

    fn prompt(&self) -> String {
        let mut notice = self
            .notice
            .as_ref()
            .map(|value| format!("{value}\n"))
            .unwrap_or_default();
        if let Some(value) = &self.cut_notice {
            notice.push_str(value);
            notice.push('\n');
        }
        let body = match self.step {
            Step::Start => format!(
                "Beam {} ({}, {}). Specify start point or [Width/Depth/Kind/{}Justify/Convert]:",
                crate::structural::etabs_name(&self.settings.kind_structure()),
                self.settings.kind_text(),
                self.settings.justification_word(),
                if self.settings.kind == BeamKind::Inverted {
                    "Upper/"
                } else {
                    ""
                }
            ),
            Step::Next if self.points.len() >= 3 => {
                "Specify next point or [Close/Justify/Undo]:".to_owned()
            }
            Step::Next => "Specify next point or [Justify/Undo]:".to_owned(),
            Step::Width => format!(
                "Enter width in cm <{}>:",
                size_text(self.settings.width_cm)
            ),
            Step::Depth => format!(
                "Enter depth in cm <{}>:",
                size_text(self.settings.depth_cm)
            ),
            Step::Upper => format!(
                "Upper height above the slab top (cm) <{}>:",
                size_text(self.settings.upper_cm)
            ),
            Step::Kind => format!(
                "Enter kind [Dropped/Hidden/RibUnderWall/Inverted/Strap] <{}>:",
                self.settings.kind_word()
            ),
            Step::Justify => format!(
                "Enter justification [Top/Zero/Bottom] <{}>:",
                self.settings.justification_word()
            ),
            Step::Convert => format!(
                "Select lines, open polylines or multilines to convert ({} selected), then press Enter:",
                self.selected.len()
            ),
        };
        format!("{notice}{body}")
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Start => {
                let mut options = vec![
                    CmdOption::new("Width", "W"),
                    CmdOption::new("Depth", "D"),
                    CmdOption::new("Kind", "K"),
                ];
                // The upper height belongs to the inverted kind alone.
                if self.settings.kind == BeamKind::Inverted {
                    options.push(CmdOption::new("Upper", "U"));
                }
                options.push(CmdOption::new("Justify", "J"));
                options.push(CmdOption::new("Convert", "C"));
                options
            }
            Step::Next => {
                let mut options = Vec::new();
                // Close makes a frame: three points at least, as PLINE asks.
                if self.points.len() >= 3 {
                    options.push(CmdOption::new("Close", "C"));
                }
                options.push(CmdOption::new("Justify", "J"));
                options.push(CmdOption::new("Undo", "U"));
                options
            }
            Step::Justify => vec![
                CmdOption::new("Top", "T"),
                CmdOption::new("Zero", "Z"),
                CmdOption::new("Bottom", "B"),
            ],
            Step::Kind => vec![
                CmdOption::new("Dropped", "D"),
                CmdOption::new("Hidden", "H"),
                CmdOption::new("RibUnderWall", "R"),
                CmdOption::new("Inverted", "I"),
                CmdOption::new("Strap", "S"),
            ],
            Step::Width | Step::Depth | Step::Upper | Step::Convert => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::Start | Step::Next)
    }

    fn is_selection_gathering(&self) -> bool {
        self.step == Step::Convert
    }

    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        self.selected = handles;
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        if let Some(error) = &self.read_error {
            return Some(CmdResult::ReportError(error.clone()));
        }
        let token = text.trim();
        let upper = token.to_ascii_uppercase();
        self.notice = None;
        self.cut_notice = None;
        match self.step {
            Step::Start => match upper.as_str() {
                "W" | "WIDTH" => self.step = Step::Width,
                "D" | "DEPTH" => self.step = Step::Depth,
                "K" | "KIND" => self.step = Step::Kind,
                "U" | "UPPER" if self.settings.kind == BeamKind::Inverted => {
                    self.step = Step::Upper
                }
                "U" | "UPPER" => {
                    self.notice = Some(
                        "Upper height belongs to an inverted beam: set Kind to Inverted first."
                            .into(),
                    )
                }
                "J" | "JUSTIFY" => self.step = Step::Justify,
                "C" | "CONVERT" => self.step = Step::Convert,
                _ => match parse_section(token) {
                    Some(Ok((width_cm, depth_cm))) => self.set_section(width_cm, depth_cm),
                    Some(Err(error)) => self.notice = Some(error.to_string()),
                    None => {
                        self.notice = Some(format!(
                            "\"{token}\" is not a section (WxD in cm, such as 30x70) or an option."
                        ))
                    }
                },
            },
            Step::Next => match upper.as_str() {
                "C" | "CLOSE" if self.points.len() >= 3 => return Some(self.commit_run(true)),
                "C" | "CLOSE" => self.notice = Some("Close needs at least three points.".into()),
                "J" | "JUSTIFY" => self.step = Step::Justify,
                // The options of the start step stay reachable while a run is drawn, so a
                // refused commit is mended without undoing the points. "U" is Undo here.
                "W" | "WIDTH" => self.step = Step::Width,
                "D" | "DEPTH" => self.step = Step::Depth,
                "K" | "KIND" => self.step = Step::Kind,
                "UPPER" if self.settings.kind == BeamKind::Inverted => self.step = Step::Upper,
                "UPPER" => {
                    self.notice = Some(
                        "Upper height belongs to an inverted beam: set Kind to Inverted first."
                            .into(),
                    )
                }
                "U" | "UNDO" => {
                    self.points.pop();
                    if self.points.is_empty() {
                        self.step = Step::Start;
                    }
                }
                _ => {
                    self.notice = Some(
                        "Enter a point, J to justify, U to undo the last point, or Enter to end the run.".into(),
                    )
                }
            },
            Step::Width | Step::Depth | Step::Upper => {
                let parsed = parse_number(token);
                let name = match self.step {
                    Step::Width => "Width",
                    Step::Depth => "Depth",
                    _ => "Upper height",
                };
                match parsed {
                    Some(value) => match checked_size(name, value) {
                        Ok(value) => {
                            match self.step {
                                Step::Width => self.settings.width_cm = value,
                                Step::Depth => self.settings.depth_cm = value,
                                _ => self.settings.upper_cm = value,
                            }
                            self.step = self.resume_step();
                        }
                        Err(error) => self.notice = Some(error.to_string()),
                    },
                    None => self.notice = Some(format!("{name} must be a size in cm.")),
                }
            }
            Step::Kind => match upper
                .split_whitespace()
                .collect::<String>()
                .as_str()
            {
                "D" | "DROPPED" => {
                    self.settings.kind = BeamKind::Dropped;
                    self.step = self.resume_step();
                }
                "H" | "HIDDEN" => {
                    self.settings.kind = BeamKind::Hidden;
                    self.step = self.resume_step();
                }
                "R" | "RIBUNDERWALL" => {
                    self.settings.kind = BeamKind::RibUnderWall;
                    self.step = self.resume_step();
                }
                "I" | "INVERTED" => {
                    self.settings.kind = BeamKind::Inverted;
                    self.step = self.resume_step();
                }
                "S" | "STRAP" => {
                    self.settings.kind = BeamKind::Strap;
                    self.step = self.resume_step();
                }
                _ => {
                    self.notice =
                        Some("Enter Dropped, Hidden, RibUnderWall, Inverted or Strap.".into())
                }
            },
            Step::Justify => {
                let value = match upper.as_str() {
                    "T" | "TOP" => Some(MLineJustification::Top),
                    "Z" | "ZERO" => Some(MLineJustification::Zero),
                    "B" | "BOTTOM" => Some(MLineJustification::Bottom),
                    _ => None,
                };
                if let Some(value) = value {
                    self.settings.justification = value;
                    self.step = if self.points.is_empty() {
                        Step::Start
                    } else {
                        Step::Next
                    };
                } else {
                    self.notice = Some("Enter Top, Zero or Bottom.".into());
                }
            }
            Step::Convert => {
                self.notice = Some("Select the objects to convert, then press Enter.".into());
            }
        }
        Some(CmdResult::NeedPoint)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if let Some(error) = &self.read_error {
            return CmdResult::ReportError(error.clone());
        }
        if !matches!(self.step, Step::Start | Step::Next) || !point.is_finite() {
            return CmdResult::NeedPoint;
        }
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
        self.cut_notice = None;
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        if let Some(error) = &self.read_error {
            return CmdResult::ReportError(error.clone());
        }
        match self.step {
            Step::Start => CmdResult::Cancel,
            Step::Next if self.points.len() >= 2 => self.commit_run(false),
            Step::Next => {
                self.points.clear();
                self.step = Step::Start;
                CmdResult::NeedPoint
            }
            Step::Width | Step::Depth | Step::Kind | Step::Upper | Step::Justify => {
                self.step = if self.points.is_empty() {
                    Step::Start
                } else {
                    Step::Next
                };
                CmdResult::NeedPoint
            }
            Step::Convert => {
                if self.selected.is_empty() {
                    self.step = Step::Start;
                    CmdResult::Noted {
                        result: Box::new(CmdResult::NeedPoint),
                        note: "BEAM Convert: nothing selected.".to_owned(),
                    }
                } else {
                    self.convert_selection()
                }
            }
        }
    }

    fn on_escape(&mut self) -> CmdResult {
        match self.step {
            Step::Start => CmdResult::Cancel,
            Step::Next => {
                self.points.clear();
                self.step = Step::Start;
                CmdResult::NeedPoint
            }
            Step::Width
            | Step::Depth
            | Step::Kind
            | Step::Upper
            | Step::Justify
            | Step::Convert => {
                self.selected.clear();
                self.step = if self.points.is_empty() {
                    Step::Start
                } else {
                    Step::Next
                };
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
        if self.step != Step::Next {
            return None;
        }
        let mut points = self.points.clone();
        if points
            .last()
            .is_none_or(|last| last.distance_squared(point) > 1.0e-20)
        {
            points.push(point);
        }
        if points.len() < 2 {
            return None;
        }
        // The upper height does not shape the face lines; a too tall one is clamped so the
        // preview still draws. The commit refuses it with the message.
        let mut settings = self.settings;
        settings.upper_cm = settings.upper_cm.min(settings.depth_cm);
        let planned = self.plan_beam(&points, settings).ok()?;
        preview_wire(&planned.object, &self.style)
    }

    fn beam_settings_setting(&self) -> Option<BeamSettings> {
        Some(self.settings)
    }

    fn on_document_undone(&mut self, document: &CadDocument) {
        self.cut_notice = None;
        self.read_error = match attach::collect_targets(document)
            .and_then(|targets| Ok((targets, cut_targets(document)?)))
        {
            Ok((targets, cuts)) => {
                self.targets = targets;
                self.cut_targets = cuts;
                None
            }
            Err(error) => Some(error.to_string()),
        };
        self.sources = collect_convert_sources(document);
    }

    fn on_document_extended(&mut self, document: &CadDocument) {
        self.on_document_undone(document);
    }

    fn on_structural_refused(&mut self, document: &CadDocument) {
        self.on_document_undone(document);
    }
}

inventory::submit!(crate::command::CommandRegistration { names: &["BEAM"] });

#[cfg(test)]
mod tests {
    use super::*;
    use codec::entities::Line;
    use codec::types::Vector3;
    use codec::xdata::XDataValue;

    fn assert_style_registration(doc: &CadDocument, handle: Handle) {
        let Some(ObjectType::Dictionary(root)) = doc.objects.get(&doc.header.named_objects_dict_handle)
        else {
            panic!("the named-object dictionary exists");
        };
        let dictionary_handle = root
            .get("ACAD_MLINESTYLE")
            .expect("the style dictionary is registered");
        let Some(ObjectType::Dictionary(dictionary)) = doc.objects.get(&dictionary_handle) else {
            panic!("the style dictionary exists");
        };
        assert_eq!(dictionary.owner, root.handle);
        assert_eq!(dictionary.get(STYLE_NAME), Some(handle));
        assert_eq!(
            dictionary
                .entries
                .iter()
                .filter(|(name, _)| name.eq_ignore_ascii_case(STYLE_NAME))
                .count(),
            1
        );
        let Some(ObjectType::MLineStyle(style)) = doc.objects.get(&handle) else {
            panic!("the beam style exists");
        };
        assert_eq!(style.owner, dictionary_handle);
    }

    #[test]
    fn beam_style_is_registered_once() {
        let mut doc = CadDocument::new();
        let (handle, style) = ensure_beam_style(&mut doc);
        assert_style_registration(&doc, handle);
        let objects = doc.objects.len();
        let next_handle = doc.next_handle();
        let second = ensure_beam_style(&mut doc);
        assert_eq!(second, (handle, style));
        assert_eq!(doc.objects.len(), objects);
        assert_eq!(doc.next_handle(), next_handle);
        assert_style_registration(&doc, handle);
    }

    #[test]
    fn beam_style_creates_an_owned_dictionary_when_the_root_is_missing() {
        let mut doc = CadDocument::new();
        doc.objects.clear();
        doc.header.named_objects_dict_handle = Handle::NULL;
        doc.header.acad_mlinestyle_dict_handle = Handle::NULL;
        let (handle, style) = ensure_beam_style(&mut doc);
        assert!(!doc.header.named_objects_dict_handle.is_null());
        assert!(!style.owner.is_null());
        assert_eq!(doc.header.acad_mlinestyle_dict_handle, style.owner);
        assert_style_registration(&doc, handle);
    }

    #[test]
    fn beam_style_repairs_an_unregistered_style_without_changing_its_handle() {
        let mut doc = CadDocument::new();
        let handle = doc.allocate_handle();
        let mut style = style_template();
        style.handle = handle;
        assert_eq!(style.owner, Handle::NULL);
        doc.objects.insert(handle, ObjectType::MLineStyle(style));
        let objects = doc.objects.len();
        assert_eq!(ensure_beam_style(&mut doc).0, handle);
        assert_eq!(doc.objects.len(), objects);
        assert_style_registration(&doc, handle);
    }

    #[test]
    fn beam_style_registration_survives_ac1032() {
        struct Folder(std::path::PathBuf);
        impl Drop for Folder {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let folder =
            Folder(std::env::temp_dir().join(format!("ocs-beam-style-{}-{stamp}", std::process::id())));
        std::fs::create_dir(&folder.0).expect("the test folder is created");
        let path = folder.0.join("beam.dxf");
        let mut doc = CadDocument::new();
        let (handle, _) = ensure_beam_style(&mut doc);
        assert_style_registration(&doc, handle);
        crate::io::save_as_version(&doc, &path, codec::DxfVersion::AC1032).expect("the drawing saves");
        let (loaded, _) =
            crate::io::load_bytes_finalized(&path, std::fs::read(&path).expect("the drawing is read"))
                .expect("the drawing loads");
        assert_style_registration(&loaded, handle);
    }

    /// An inclined beam 1.004 wide between two columns 0.2 x 0.7, each with a
    /// beam 0.2 wide running into the column centre: the numbers (metres) of the
    /// plan that showed the faces running through the carrying beam.
    fn skew_case() -> (MLine, AttachTargets) {
        let EntityType::MLine(mline) = build_mline(
            &[DVec3::new(58.839, 52.218, 0.0), DVec3::new(64.428, 53.466, 0.0)],
            1.004,
            MLineJustification::Zero,
            false,
            &style_template(),
            None,
        ) else {
            panic!("a beam is an MLINE");
        };
        let column = |handle: u64, x: f64, y: f64| attach::Outline {
            handle: Handle::new(handle),
            vertices: vec![
                DVec3::new(x, y, 0.0),
                DVec3::new(x + 0.2, y, 0.0),
                DVec3::new(x + 0.2, y + 0.7, 0.0),
                DVec3::new(x, y + 0.7, 0.0),
            ],
        };
        let carrier = |handle: u64, x: f64, from: f64, to: f64| Centreline {
            handle: Handle::new(handle),
            points: vec![DVec3::new(x, from, 0.0), DVec3::new(x, to, 0.0)],
            half_width: 0.1,
        };
        let targets = AttachTargets {
            centrelines: vec![carrier(0x10, 58.758, 49.28, 52.58), carrier(0x11, 64.358, 49.33, 53.78)],
            outlines: vec![column(0x20, 58.658, 52.23), column(0x21, 64.258, 53.43)],
            ..Default::default()
        };
        (mline, targets)
    }

    /// The drawn pieces of an element as `(from, to)` points.
    fn pieces(mline: &MLine, element: u16) -> Vec<(DVec2, DVec2)> {
        crate::entities::mline::mline_faces(mline, 1.0)
            .into_iter()
            .filter(|face| face.element == element)
            .map(|face| (face.from, face.to))
            .collect()
    }

    #[test]
    fn skew_end_rests_in_through_beams_and_is_cut_at_their_faces() {
        let tolerance = 1.0e-6;
        let (mut mline, targets) = skew_case();
        // The end points are inside the carrying beams, off their centrelines.
        let through = &targets.centrelines;
        let (start, end) = (DVec2::new(58.839, 52.218), DVec2::new(64.428, 53.466));
        for (carrier, point) in [(&through[0], start), (&through[1], end)] {
            let (a, b) = (carrier.points[0].truncate(), carrier.points[1].truncate());
            let line = [point, DVec2::new(point.x + 1.0, point.y + 0.223)];
            assert!(!tee_on_span(&line, a, b, tolerance).unwrap());
            assert!(rests_on_span(&line, a, b, carrier.half_width, tolerance).unwrap());
        }
        let (changed, _) = regenerate_cuts(&mut mline, &targets, tolerance).unwrap();
        assert!(changed);
        // Every element keeps its offset from the centreline; both ends are
        // turned onto the carrying beams' direction.
        for vertex in &mline.vertices {
            assert!(vertex.miter.x.abs() <= 1e-12 && (vertex.miter.y - 1.0).abs() <= 1e-12);
        }
        let lower = pieces(&mline, 1);
        let upper = pieces(&mline, 0);
        assert_eq!(lower.len(), 1, "{lower:?}");
        assert_eq!(upper.len(), 1, "{upper:?}");
        // The lower side runs from the right face of the left carrying beam to the
        // left face of the right one; the upper side ends at the right column's face.
        // The left column's bottom edge, y 52.23, is 0.012 above the beam's end point
        // and the centreline never enters it, but the upper side starts inside it: the
        // column cuts by the beam's body, so the upper side starts at its right face.
        assert!((lower[0].0.x - 58.858).abs() <= 1e-9, "lower starts at {:?}", lower[0].0);
        assert!((lower[0].1.x - 64.258).abs() <= 1e-9, "lower ends at {:?}", lower[0].1);
        assert!((upper[0].0.x - 58.858).abs() <= 1e-9, "upper starts at {:?}", upper[0].0);
        assert!((upper[0].1.x - 64.258).abs() <= 1e-9, "upper ends at {:?}", upper[0].1);
        let column: Vec<DVec2> = targets.outlines[0].vertices.iter().map(|point| point.truncate()).collect();
        assert!(!meets_column(&[start, end], &column, tolerance).unwrap());
        assert!(body_meets_column(&mline, &[start, end], &column, tolerance).unwrap());
        // Each face line is still parallel to the axis at its offset: the width.
        let axis = (end - start).normalize();
        for (piece, offset) in [(lower[0], -0.502), (upper[0], 0.502)] {
            let direction = (piece.1 - piece.0).normalize();
            assert!(direction.perp_dot(axis).abs() <= 1e-9);
            assert!(((piece.0 - start).dot(axis.perp()) - offset).abs() <= 1e-9);
        }
        // Settled once: nothing changes the second time.
        assert!(!regenerate_cuts(&mut mline, &targets, tolerance).unwrap().0);
    }

    #[test]
    fn skew_end_orthogonal_tee_stays_square_and_a_skew_end_goes_square_without_its_carrier() {
        let tolerance = 1.0e-6;
        let square = |points: &[DVec3]| {
            let EntityType::MLine(mline) =
                build_mline(points, 0.3, MLineJustification::Zero, false, &style_template(), None)
            else {
                panic!("a beam is an MLINE");
            };
            mline
        };
        // A T on the centreline of a carrying beam at a right angle.
        let mut tee = square(&[DVec3::new(0.0, 0.0, 0.0), DVec3::new(5.0, 0.0, 0.0)]);
        let before = tee.vertices.clone();
        let across = AttachTargets {
            centrelines: vec![Centreline {
                handle: Handle::new(0x10),
                points: vec![DVec3::new(5.0, -3.0, 0.0), DVec3::new(5.0, 3.0, 0.0)],
                half_width: 0.1,
            }],
            ..Default::default()
        };
        regenerate_cuts(&mut tee, &across, tolerance).unwrap();
        for (now, old) in tee.vertices.iter().zip(&before) {
            assert_eq!(now.miter, old.miter);
            assert_eq!(now.direction, old.direction);
            for (new, old) in now.segments.iter().zip(&old.segments) {
                assert_eq!(new.parameters[0], old.parameters[0]);
            }
        }
        // The skew beam of the first test, once its carriers are gone.
        let (mut mline, targets) = skew_case();
        let square_vertices = mline.vertices.clone();
        regenerate_cuts(&mut mline, &targets, tolerance).unwrap();
        assert_ne!(mline.vertices[0].miter, square_vertices[0].miter);
        let (changed, _) = regenerate_cuts(&mut mline, &AttachTargets::default(), tolerance).unwrap();
        assert!(changed);
        for (now, old) in mline.vertices.iter().zip(&square_vertices) {
            assert!((now.miter.x - old.miter.x).abs() <= 1e-12);
            assert!((now.miter.y - old.miter.y).abs() <= 1e-12);
            for (new, old) in now.segments.iter().zip(&old.segments) {
                assert!((new.parameters[0] - old.parameters[0]).abs() <= 1e-12);
                assert_eq!(new.parameters.len(), 2, "whole lines again: {:?}", new.parameters);
            }
        }
    }

    #[test]
    fn convert_skips_an_unreadable_record_with_the_reason_the_record_gives() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let handle = doc
            .add_entity(EntityType::Line(Line::from_points(
                Vector3::ZERO,
                Vector3::new(5.0, 0.0, 0.0),
            )))
            .expect("the line is added");
        let mut values = StructRecord::Object(StructKind::Beam {
            width_cm: 30.0,
            depth_cm: 70.0,
            kind: BeamKind::Dropped,
            upper_cm: 0.0,
            rebar: None,
        })
        .encode()
        .expect("the record encodes");
        values[3] = XDataValue::Real(25.25);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut doc,
            handle,
            crate::structural::APP_NAME,
            Some(values),
        );
        let sources = collect_convert_sources(&doc);
        assert_eq!(
            sources.get(&handle),
            Some(&ConvertSource::Unreadable(
                "with an unreadable structural record: Width 25.25 cm is not a whole multiple of 0.1 cm: sizes are whole 0.1 cm steps"
                    .to_owned()
            ))
        );
    }
}
