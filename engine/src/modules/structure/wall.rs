//! The WALL tool and the wall object (S1: shear walls and cores).
//!
//! A wall is drawn by its centreline: an open LWPOLYLINE, or a closed one for a
//! core (Close, or a click on the start point). The centreline is the object. It
//! carries the `TYREX_STRUCT` record (thickness, state) and sits on the layer
//! `STR WALL {t}`. Its drawing-only pieces are the outline, one closed LWPOLYLINE per
//! boundary ring of the band of its thickness around the centreline (on `STR WALL OUTLINE`;
//! a closed core has an outer and an inner ring), and the state hatch on
//! `STR COL HATCH`, one path per ring, associative to the outlines. The band and its
//! mitred corners come from the kernel.
//!
//! Three rules the drawing keeps:
//! - Points lie on one plane: every point of a wall is projected onto the plane
//!   through its first point, parallel to the working plane, and the wall's
//!   elevation is that first point's Z.
//! - Corners are refused, not drawn as spikes: a corner whose mitre would be longer
//!   than four times the thickness, or a segment too short for the inner rails of
//!   its corners, has no outline. A closed core thicker than its clear inside is
//!   refused for the same reason.
//! - Arcs are not straightened: a centreline with a bulge (from FILLET or PEDIT)
//!   cannot be regenerated, and attach uses only its straight runs.
//!
//! The same functions build the preview, the commit and the regeneration after a
//! Properties edit, so they agree.

use codec::entities::hatch::{BoundaryEdge, BoundaryPathFlags, PolylineEdge};
use codec::entities::{Hatch, LwPolyline, LwVertex, MLineJustification};
use codec::types::{Handle, Vector2, Vector3};
use codec::{CadDocument, EntityType};
use glam::{DVec2, DVec3};
use kernel::geom2d::band::{polyline_band_boundary, BandBoundaryEdge};
use kernel::geom2d::{
    closest_point, contains, line_line, signed_area, Curve, Line, Polyline, PolylineVertex, Tolerance,
    Vec2,
};
use kernel::tessellation::DEFAULT_ANGLE;

use crate::command::{CadCommand, CmdOption, CmdResult, WorkingPlane};
use crate::modules::structure::column;
use crate::scene::model::hatch_model::HatchModel;
use crate::scene::model::wire_model::WireModel;
use crate::scene::Scene;
use crate::structural::units::{cm_to_drawing_for, metre_for, mm_per_unit, parse_number};
use crate::structural::{
    self, checked_wall_thickness, size_text, ColumnState, HatchRings, PieceKind, RingPiece,
    StructError, StructKind, StructRecord, StructuralCommit,
};

inventory::submit!(crate::command::CommandRegistration { names: &["WALL"] });

/// The thickness a wall is drawn with until the engineer types another, in cm.
const DEFAULT_THICKNESS_CM: f64 = 25.0;

/// Two outline joins closer than this, relative to the coordinates, are one point.
const JOIN_TOLERANCE: f64 = 1.0e-9;

/// The longest mitre a corner may take, as a multiple of the wall's thickness.
pub(crate) const MAX_MITRE: f64 = 4.0;

/// The thickness, state and face justification the next wall is drawn with.
/// Kept per drawing tab for the session.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WallSettings {
    pub thickness_cm: f64,
    pub state: ColumnState,
    pub justification: MLineJustification,
}

impl Default for WallSettings {
    fn default() -> Self {
        Self {
            thickness_cm: DEFAULT_THICKNESS_CM,
            state: ColumnState::Continuous,
            justification: MLineJustification::Zero,
        }
    }
}

impl WallSettings {
    fn kind(self) -> StructKind {
        StructKind::Wall {
            thickness_cm: self.thickness_cm,
            state: self.state,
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

/// The boundary rings of the band `thickness` wide around the centreline `points`,
/// in the centreline's own 2-D frame. An open centreline has one ring; a closed one
/// has an outer and an inner ring. Every ring runs counter-clockwise, and the
/// largest (the outer one) comes first.
pub(crate) fn outline_rings(
    points: &[DVec2],
    closed: bool,
    thickness: f64,
) -> Result<Vec<Vec<DVec2>>, StructError> {
    let minimum = if closed { 3 } else { 2 };
    if points.len() < minimum
        || points.iter().any(|point| !point.is_finite())
        || has_zero_segment(points, closed)
    {
        return Err(StructError::BadCentreline);
    }
    if !(thickness.is_finite() && thickness > 0.0) {
        return Err(StructError::NoOutline);
    }
    check_corners(points, closed, thickness / 2.0)?;
    check_self_clearance(points, closed, thickness)?;
    let source = Polyline {
        vertices: points
            .iter()
            .map(|point| PolylineVertex {
                position: [point.x, point.y],
                bulge: 0.0,
            })
            .collect(),
        closed,
    };
    let segments = if closed {
        points.len()
    } else {
        points.len() - 1
    };
    let widths = vec![[thickness, thickness]; segments];
    let boundary = polyline_band_boundary(&source, &widths, DEFAULT_ANGLE);
    let mut rings = chain_rings(&boundary.edges).ok_or(StructError::UnmitredCorner)?;
    if rings.is_empty()
        || rings
            .iter()
            .flatten()
            .flatten()
            .any(|value| !value.is_finite())
    {
        return Err(StructError::NoOutline);
    }
    for ring in &mut rings {
        if signed_area(ring.as_slice()) < 0.0 {
            ring.reverse();
        }
        // The band's hash-map traversal does not choose a stable first edge.
        // Commit and regeneration use the same first vertex of each CCW ring.
        if let Some(first) = (0..ring.len()).min_by(|&a, &b| {
            ring[a][0]
                .total_cmp(&ring[b][0])
                .then_with(|| ring[a][1].total_cmp(&ring[b][1]))
        }) {
            ring.rotate_left(first);
        }
    }
    rings.sort_by(|a, b| signed_area(b.as_slice()).total_cmp(&signed_area(a.as_slice())));
    if closed {
        check_core(&rings, points)?;
    }
    Ok(rings
        .into_iter()
        .map(|ring| {
            ring.into_iter()
                .map(|point| DVec2::new(point[0], point[1]))
                .collect()
        })
        .collect())
}

/// Whether two consecutive points of the centreline coincide.
fn has_zero_segment(points: &[DVec2], closed: bool) -> bool {
    let count = points.len();
    let segments = if closed { count } else { count - 1 };
    (0..segments)
        .any(|index| (points[(index + 1) % count] - points[index]).length_squared() <= 1.0e-20)
}

/// Refuses a centreline whose band cannot be mitred cleanly. A corner whose mitre
/// would be longer than [`MAX_MITRE`] times the thickness is refused, and so is a
/// segment too short for the inner rails of its corners, which would fold back. For a
/// closed centreline the fold is the core's inner side, so it is refused as a core
/// thicker than its clear inside.
fn check_corners(points: &[DVec2], closed: bool, half: f64) -> Result<(), StructError> {
    let count = points.len();
    let segments = if closed { count } else { count - 1 };
    // The inner-rail reach of each vertex along its adjacent segments: [left, right]
    // for a left turn and a right turn, as the rail on that side is the inner one.
    let mut reach = vec![[0.0_f64; 2]; count];
    for (index, reach) in reach.iter_mut().enumerate() {
        if !closed && (index == 0 || index + 1 == count) {
            continue;
        }
        let before = (points[index] - points[(index + count - 1) % count]).normalize();
        let after = (points[(index + 1) % count] - points[index]).normalize();
        let dot = before.dot(after);
        let half_cos = ((1.0 + dot) / 2.0).max(0.0).sqrt();
        if half_cos < 1.0 / (2.0 * MAX_MITRE) {
            return Err(StructError::UnmitredCorner);
        }
        let turn = before.perp_dot(after);
        let consumed = half * turn.abs() / (1.0 + dot);
        if turn > 0.0 {
            reach[0] = consumed;
        } else {
            reach[1] = consumed;
        }
    }
    for segment in 0..segments {
        let (start, end) = (segment, (segment + 1) % count);
        let length = (points[end] - points[start]).length();
        for side in 0..2 {
            if reach[start][side] + reach[end][side] >= length {
                return Err(if closed {
                    StructError::InvertedCore
                } else {
                    StructError::UnmitredCorner
                });
            }
        }
    }
    Ok(())
}

/// Refuses a centreline whose non-adjacent parts come closer than the thickness: their
/// bands would overlap. The kernel outlines such an overlap wrongly where it encloses
/// a hole (the hole's outline is lost), so it is refused rather than filled in.
fn check_self_clearance(points: &[DVec2], closed: bool, thickness: f64) -> Result<(), StructError> {
    let count = points.len();
    let segments = if closed { count } else { count - 1 };
    for first in 0..segments {
        for second in (first + 2)..segments {
            // The first and last segments of a closed centreline meet at its vertex.
            if closed && first == 0 && second == segments - 1 {
                continue;
            }
            let distance = segment_distance(
                points[first],
                points[(first + 1) % count],
                points[second],
                points[(second + 1) % count],
            );
            if distance < thickness {
                return Err(StructError::SelfOverlap);
            }
        }
    }
    Ok(())
}

/// The distance between two non-degenerate segments: zero where they cross.
fn segment_distance(a0: DVec2, a1: DVec2, b0: DVec2, b1: DVec2) -> f64 {
    if line_line(
        a0.to_array(),
        (a1 - a0).to_array(),
        b0.to_array(),
        (b1 - b0).to_array(),
    )
    .is_some_and(|(a, b)| (0.0..=1.0).contains(&a) && (0.0..=1.0).contains(&b))
    {
        return 0.0;
    }
    point_segment_distance(a0, b0, b1)
        .min(point_segment_distance(a1, b0, b1))
        .min(point_segment_distance(b0, a0, a1))
        .min(point_segment_distance(b1, a0, a1))
}

/// The distance from `point` to the segment from `start` to `end`.
fn point_segment_distance(point: DVec2, start: DVec2, end: DVec2) -> f64 {
    if start == end {
        return point.distance(start);
    }
    closest_point(
        &Curve::Line(Line {
            start: start.to_array(),
            end: end.to_array(),
        }),
        point.to_array(),
    )
    .distance
}

/// A closed core's band is an outer ring and an inner ring: the inner inside the
/// outer, and the centreline between them. A band that comes out otherwise is a
/// thickness greater than the core's clear inside, and is refused.
fn check_core(rings: &[Vec<[f64; 2]>], centre: &[DVec2]) -> Result<(), StructError> {
    let [outer, inner] = rings else {
        return Err(StructError::InvertedCore);
    };
    if signed_area(inner).abs() >= signed_area(outer).abs() {
        return Err(StructError::InvertedCore);
    }
    let reach = rings
        .iter()
        .flatten()
        .flatten()
        .fold(1.0_f64, |largest, value| largest.max(value.abs()));
    let tolerance = Tolerance::try_new(JOIN_TOLERANCE * reach).ok_or(StructError::InvertedCore)?;
    let curve = |ring: &[[f64; 2]]| {
        Curve::Polyline(Polyline {
            vertices: ring.iter().copied().map(PolylineVertex::straight).collect(),
            closed: true,
        })
    };
    let outer_curve = [curve(outer)];
    let inner_curve = [curve(inner)];
    let inner_inside_outer = inner
        .iter()
        .all(|point| contains(&outer_curve, *point, tolerance));
    let centre_between = centre.iter().all(|point| {
        let at = [point.x, point.y];
        contains(&outer_curve, at, tolerance) && !contains(&inner_curve, at, tolerance)
    });
    if inner_inside_outer && centre_between {
        Ok(())
    } else {
        Err(StructError::InvertedCore)
    }
}

/// The index of the vertex within `tolerance` of `point`, adding it when none is.
fn vertex_index(vertices: &mut Vec<[f64; 2]>, point: [f64; 2], tolerance: f64) -> usize {
    if let Some(index) = vertices
        .iter()
        .position(|known| Vec2::from(*known).distance(Vec2::from(point)) <= tolerance)
    {
        return index;
    }
    vertices.push(point);
    vertices.len() - 1
}

/// The closed rings the boundary edges join into, each as its points in order.
/// Zero-length edges carry no outline and are dropped. `None` when the edges do not
/// close into rings at every point.
fn chain_rings(edges: &[BandBoundaryEdge]) -> Option<Vec<Vec<[f64; 2]>>> {
    let reach = edges
        .iter()
        .flat_map(|edge| edge.points)
        .flatten()
        .fold(1.0_f64, |largest, value| largest.max(value.abs()));
    let tolerance = JOIN_TOLERANCE * reach;
    let mut vertices: Vec<[f64; 2]> = Vec::new();
    let mut segments: Vec<[usize; 2]> = Vec::new();
    for edge in edges {
        let start = vertex_index(&mut vertices, edge.points[0], tolerance);
        let end = vertex_index(&mut vertices, edge.points[1], tolerance);
        if start != end {
            segments.push([start, end]);
        }
    }
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); vertices.len()];
    for (index, [start, end]) in segments.iter().enumerate() {
        incident[*start].push(index);
        incident[*end].push(index);
    }
    if incident.iter().any(|list| list.len() != 2) {
        return None;
    }
    let mut used = vec![false; segments.len()];
    let mut rings = Vec::new();
    for first in 0..segments.len() {
        if used[first] {
            continue;
        }
        let mut ring = Vec::new();
        let mut segment = first;
        let mut vertex = segments[first][0];
        loop {
            used[segment] = true;
            ring.push(vertices[vertex]);
            let [start, end] = segments[segment];
            let next = if start == vertex { end } else { start };
            let following = incident[next]
                .iter()
                .copied()
                .find(|&other| other != segment)?;
            if following == first {
                break;
            }
            if used[following] {
                return None;
            }
            segment = following;
            vertex = next;
        }
        if ring.len() < 3 {
            return None;
        }
        rings.push(ring);
    }
    Some(rings)
}

fn vertices_of(ring: &[DVec2]) -> Vec<Vector2> {
    ring.iter()
        .map(|point| Vector2::new(point.x, point.y))
        .collect()
}

/// One outline ring as a closed LWPOLYLINE in the centreline's frame.
pub(crate) fn outline_polyline(ring: &[DVec2], centre: &LwPolyline) -> LwPolyline {
    LwPolyline {
        vertices: ring
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point.x, point.y)))
            .collect(),
        elevation: centre.elevation,
        normal: centre.normal,
        is_closed: true,
        ..Default::default()
    }
}

/// The state hatch over the region the rings enclose: one path per ring. A ring
/// inside another is an island of it, flagged by the nesting the drawing's hatches
/// use, so a closed core is hatched between its outer and inner rings.
pub(crate) fn wall_hatch(
    rings: &[Vec<DVec2>],
    normal: Vector3,
    elevation: f64,
    state: ColumnState,
    metre: f64,
) -> Result<Hatch, StructError> {
    let first = rings.first().ok_or(StructError::NoOutline)?;
    let mut hatch =
        structural::hatch::state_hatch(&vertices_of(first), normal, elevation, state, metre)?;
    let template = hatch.paths.first().cloned().ok_or(StructError::NoOutline)?;
    let arrays: Vec<Vec<[f64; 2]>> = rings
        .iter()
        .map(|ring| ring.iter().map(|point| [point.x, point.y]).collect())
        .collect();
    let depths = kernel::geom2d::ring_nesting_depths(&arrays);
    hatch.paths = rings
        .iter()
        .zip(depths)
        .map(|(ring, depth)| {
            let mut path = template.clone();
            // The polyline bit comes with a polyline edge, as `add_edge` sets it.
            let mut flags = BoundaryPathFlags::from_bits(crate::scene::loop_path_bits(depth, false));
            flags.set_polyline(true);
            path.flags = flags;
            path.edges = vec![BoundaryEdge::Polyline(PolylineEdge::new(
                vertices_of(ring),
                true,
            ))];
            path
        })
        .collect();
    hatch.seed_points = Scene::hatch_seed_points(&hatch.paths);
    Ok(hatch)
}

/// Offsets a picked face path (`Top` = left face, `Bottom` = right face in the
/// direction of travel, matching `BEAM`) to an exact mitred wall centreline.
fn offset_face_to_centreline(
    local: &mut [DVec3],
    closed: bool,
    thickness: f64,
    justification: MLineJustification,
) -> Result<(), StructError> {
    if justification == MLineJustification::Zero {
        return Ok(());
    }
    let count = local.len();
    let minimum = if closed { 3 } else { 2 };
    if count < minimum {
        return Err(StructError::BadCentreline);
    }
    let offset = if justification == MLineJustification::Top {
        thickness / 2.0
    } else {
        -thickness / 2.0
    };
    let bad_corner = || {
        if closed {
            StructError::InvertedCore
        } else {
            StructError::UnmitredCorner
        }
    };
    let seg_count = if closed { count } else { count - 1 };
    let mut normals = Vec::with_capacity(seg_count);
    for index in 0..seg_count {
        let delta = local[(index + 1) % count] - local[index];
        let length = delta.x.hypot(delta.y);
        if !delta.is_finite() || !(length.is_finite() && length > 0.0) {
            return Err(StructError::BadCentreline);
        }
        normals.push(DVec3::new(delta.y / length, -delta.x / length, 0.0));
    }
    let faces = local.to_vec();
    for (index, point) in local.iter_mut().enumerate() {
        let shift = if !closed && index == 0 {
            normals[0] * offset
        } else if !closed && index == count - 1 {
            normals[seg_count - 1] * offset
        } else {
            let before = normals[(index + seg_count - 1) % seg_count];
            let after = normals[index];
            let divisor = 1.0 + before.dot(after);
            if !(divisor.is_finite() && divisor > 0.0) {
                return Err(bad_corner());
            }
            (before + after) * (offset / divisor)
        };
        if !shift.is_finite() || shift.length() > MAX_MITRE * thickness {
            return Err(bad_corner());
        }
        *point += shift;
        if !point.is_finite() {
            return Err(bad_corner());
        }
    }
    for index in 0..seg_count {
        let next = (index + 1) % count;
        let centre_dir = local[next] - local[index];
        let face_dir = faces[next] - faces[index];
        if centre_dir.x * face_dir.x + centre_dir.y * face_dir.y <= 0.0 {
            return Err(bad_corner());
        }
    }
    Ok(())
}

/// The wall for the picked `points` (world points, drawn on `plane`): the
/// centreline object with its record and layer, its outline rings and its state
/// hatch. Preview and commit both build it here. Every point keeps its position in
/// the plane of the first point (see the module notes).
pub(crate) fn wall_commit(
    points: &[DVec3],
    closed: bool,
    settings: WallSettings,
    insunits: i16,
    plane: WorkingPlane,
) -> Result<StructuralCommit, StructError> {
    let thickness = cm_to_drawing_for(insunits, checked_wall_thickness(settings.thickness_cm)?)?;
    let mut local: Vec<DVec3> = points.iter().map(|point| plane.to_local(*point)).collect();
    offset_face_to_centreline(&mut local, closed, thickness, settings.justification)?;
    let drawn = LwPolyline {
        vertices: local
            .iter()
            .map(|point| LwVertex::new(Vector2::new(point.x, point.y)))
            .collect(),
        elevation: local.first().map_or(0.0, |point| point.z),
        is_closed: closed,
        ..Default::default()
    };
    let EntityType::LwPolyline(mut centre) = plane.place_entity(EntityType::LwPolyline(drawn))
    else {
        return Err(StructError::Malformed);
    };
    let rings = outline_rings(&column::positions(&centre), closed, thickness)?;
    let kind = settings.kind();
    centre.common.layer = structural::layer_for(&kind);
    StructRecord::Object(kind).write_xdata(&mut centre.common.extended_data)?;
    let mut pieces: Vec<(PieceKind, EntityType)> = rings
        .iter()
        .map(|ring| {
            (
                PieceKind::WallOutline,
                EntityType::LwPolyline(outline_polyline(ring, &centre)),
            )
        })
        .collect();
    let hatch = wall_hatch(
        &rings,
        centre.normal,
        centre.elevation,
        settings.state,
        metre_for(insunits)?,
    )?;
    pieces.push((PieceKind::ColumnHatch, EntityType::Hatch(hatch)));
    Ok(StructuralCommit {
        object: EntityType::LwPolyline(centre),
        replaces: None,
        pieces,
    })
}

/// The state a typed name or its first letter names.
fn state_from(text: &str) -> Option<ColumnState> {
    let typed = text.trim();
    ColumnState::ALL.iter().copied().find(|state| {
        state.label().eq_ignore_ascii_case(typed)
            || (typed.len() == 1 && state.label()[..1].eq_ignore_ascii_case(typed))
    })
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Step {
    Start,
    Next,
    Thickness,
    Justify,
    State,
}

/// The WALL command: runs of centreline points, each committed as one wall.
pub struct WallCommand {
    pub(crate) style: structural::style::StructStyle,
    settings: WallSettings,
    /// The drawing's INSUNITS, handed over before each input (`set_insunits`), so the
    /// sizes are converted in the units the drawing has when they are used.
    insunits: i16,
    plane: WorkingPlane,
    points: Vec<DVec3>,
    cursor: Option<DVec3>,
    step: Step,
    ribbon_step: Option<Step>,
    notice: Option<String>,
}

impl WallCommand {
    /// Start WALL in `doc`. A
    /// drawing without length units cannot hold a thickness, so it is refused.
    pub fn begin(doc: &CadDocument, settings: WallSettings) -> Result<Self, StructError> {
        let style = structural::style::StructStyle::read(doc, structural::style::StructStyle::builtin())
            .map_err(StructError::Style)?;
        Self::begin_with_style(doc, settings, style)
    }

    pub(crate) fn begin_with_style(
        doc: &CadDocument,
        settings: WallSettings,
        style: structural::style::StructStyle,
    ) -> Result<Self, StructError> {
        let insunits = doc.header.insertion_units;
        mm_per_unit(insunits)?;
        Ok(Self {
            style,
            settings,
            insunits,
            plane: WorkingPlane::default(),
            points: Vec::new(),
            cursor: None,
            step: Step::Start,
            ribbon_step: None,
            notice: None,
        })
    }

    fn styled_commit(&self, mut commit: StructuralCommit) -> Result<StructuralCommit, StructError> {
        self.style
            .apply_commit(&mut commit, self.insunits)
            .map_err(StructError::Style)?;
        Ok(commit)
    }

    /// The points a preview of the run through the pointer `pt` is built from.
    fn preview_points(&self, pt: DVec3) -> Vec<DVec3> {
        let mut points = self.points.clone();
        if points
            .last()
            .is_none_or(|last| last.distance_squared(pt) > 1.0e-20)
        {
            points.push(pt);
        }
        points
    }

    fn resume_step(&self) -> Step {
        if self.points.is_empty() {
            Step::Start
        } else {
            Step::Next
        }
    }

    /// Commits the run as one wall, closed for a core. A run that cannot be drawn
    /// keeps its points, so the engineer can undo a point and go on. The attach
    /// targets take the committed centreline, read as the drawing reads it.
    fn commit_run(&mut self, closed: bool) -> CmdResult {
        match wall_commit(
            &self.points,
            closed,
            self.settings,
            self.insunits,
            self.plane,
        )
        .and_then(|commit| self.styled_commit(commit))
        {
            Ok(commit) => {
                self.points.clear();
                self.step = Step::Start;
                self.notice = None;
                CmdResult::CommitStructural(vec![commit])
            }
            Err(error) => CmdResult::ReportError(error.to_string()),
        }
    }
}

impl CadCommand for WallCommand {
    fn rubber_band_origin(&self) -> Option<DVec3> {
        if self.step == Step::Next {
            self.points.last().copied()
        } else {
            None
        }
    }

    fn set_structure_style(&mut self, style: &structural::style::StructStyle) {
        self.style = style.clone();
    }

    fn structure_panel(&self) -> Option<super::ribbon::StructurePanel> {
        let mut panel = super::ribbon::StructurePanel::of(&self.settings.kind())?;
        panel.creating = true;
        panel.beam_justification = Some(self.settings.justification);
        Some(panel)
    }

    fn structure_control_keys(
        &mut self,
        control: &super::ribbon::StructureControl,
    ) -> Option<Vec<String>> {
        let keys = control.keys(super::ribbon::StructureKind::Wall)?;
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

    fn name(&self) -> &'static str {
        "WALL"
    }

    fn prompt(&self) -> String {
        let notice = self
            .notice
            .as_ref()
            .map(|value| format!("{value}\n"))
            .unwrap_or_default();
        let body = match self.step {
            Step::Start => format!(
                "Wall {} {} ({}). Specify start point or [Thickness/Justify/State]:",
                size_text(self.settings.thickness_cm),
                self.settings.state.label(),
                self.settings.justification_word()
            ),
            Step::Next => "Specify next point or [Justify/Undo/Close]:".to_owned(),
            Step::Thickness => format!(
                "Enter thickness in cm <{}>:",
                size_text(self.settings.thickness_cm)
            ),
            Step::Justify => format!(
                "Enter justification [Top/Zero/Bottom] <{}>:",
                self.settings.justification_word()
            ),
            Step::State => format!(
                "Enter state [Continuous/Stopped/Planted/Rotated] <{}>:",
                self.settings.state.label()
            ),
        };
        format!("{notice}{body}")
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            Step::Start => vec![
                CmdOption::new("Thickness", "T"),
                CmdOption::new("Justify", "J"),
                CmdOption::new("State", "S"),
            ],
            Step::Next => vec![
                CmdOption::new("Justify", "J"),
                CmdOption::new("Undo", "U"),
                CmdOption::new("Close", "C"),
            ],
            Step::Justify => vec![
                CmdOption::new("Top", "T"),
                CmdOption::new("Zero", "Z"),
                CmdOption::new("Bottom", "B"),
            ],
            Step::State => ColumnState::ALL
                .iter()
                .map(|state| CmdOption::new(state.label(), &state.label().to_ascii_uppercase()))
                .collect(),
            Step::Thickness => Vec::new(),
        }
    }

    fn wants_text_input(&self) -> bool {
        true
    }

    fn point_step_accepts_keywords(&self) -> bool {
        matches!(self.step, Step::Start | Step::Next)
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        let token = text.trim();
        let upper = token.to_ascii_uppercase();
        self.notice = None;
        let result = match self.step {
            Step::Start => match upper.as_str() {
                "T" | "THICKNESS" => {
                    self.step = Step::Thickness;
                    CmdResult::NeedPoint
                }
                "J" | "JUSTIFY" | "B" | "BASE" | "BASEPOINT" => {
                    self.step = Step::Justify;
                    CmdResult::NeedPoint
                }
                "S" | "STATE" => {
                    self.step = Step::State;
                    CmdResult::NeedPoint
                }
                _ => {
                    match parse_number(token) {
                        Some(value) => match checked_wall_thickness(value) {
                            Ok(cm) => self.settings.thickness_cm = cm,
                            Err(error) => self.notice = Some(error.to_string()),
                        },
                        None => {
                            self.notice = Some(format!(
                                "\"{token}\" is not a thickness in centimetres (such as 25) or an option."
                            ))
                        }
                    }
                    CmdResult::NeedPoint
                }
            },
            Step::Next => match upper.as_str() {
                "J" | "JUSTIFY" | "B" | "BASE" | "BASEPOINT" => {
                    self.step = Step::Justify;
                    CmdResult::NeedPoint
                }
                "U" | "UNDO" => {
                    self.points.pop();
                    if self.points.is_empty() {
                        self.step = Step::Start;
                    }
                    CmdResult::NeedPoint
                }
                "C" | "CLOSE" if self.points.len() >= 3 => self.commit_run(true),
                "C" | "CLOSE" => {
                    self.notice = Some("A closed wall needs at least three points.".into());
                    CmdResult::NeedPoint
                }
                _ => {
                    self.notice = Some(
                        "Enter a point, J to justify, U to undo the last point, C to close the core, or Enter to end the wall."
                            .into(),
                    );
                    CmdResult::NeedPoint
                }
            },
            Step::Thickness => {
                match parse_number(token) {
                    Some(value) => match checked_wall_thickness(value) {
                        Ok(cm) => {
                            self.settings.thickness_cm = cm;
                            self.step = self.resume_step();
                        }
                        Err(error) => self.notice = Some(error.to_string()),
                    },
                    None => {
                        self.notice = Some(format!(
                            "Thickness must be a number in centimetres (got \"{token}\")."
                        ))
                    }
                }
                CmdResult::NeedPoint
            }
            Step::Justify => {
                let value = match upper.as_str() {
                    "T" | "TOP" | "L" | "LEFT" => Some(MLineJustification::Top),
                    "Z" | "ZERO" | "C" | "CENTER" | "CENTRE" => Some(MLineJustification::Zero),
                    "B" | "BOTTOM" | "R" | "RIGHT" => Some(MLineJustification::Bottom),
                    _ => None,
                };
                if let Some(value) = value {
                    self.settings.justification = value;
                    self.step = self.resume_step();
                } else {
                    self.notice = Some("Enter Top, Zero or Bottom.".into());
                }
                CmdResult::NeedPoint
            }
            Step::State => {
                match state_from(token) {
                    Some(state) => {
                        self.settings.state = state;
                        self.step = self.resume_step();
                    }
                    None => {
                        self.notice = Some(format!(
                        "\"{token}\" is not a wall state: Continuous, Stopped, Planted or Rotated."
                    ))
                    }
                }
                CmdResult::NeedPoint
            }
        };
        Some(result)
    }

    fn on_point(&mut self, point: DVec3) -> CmdResult {
        if !matches!(self.step, Step::Start | Step::Next) || !point.is_finite() {
            return CmdResult::NeedPoint;
        }
        // A click on the start point of a run of three or more points closes it, as
        // CLOSE does. With fewer points the point is taken as any other.
        if self.step == Step::Next
            && self.points.len() >= 3
            && self
                .points
                .first()
                .is_some_and(|first| first.distance_squared(point) <= 1.0e-20)
        {
            return self.commit_run(true);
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
        CmdResult::NeedPoint
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            Step::Start => CmdResult::Cancel,
            Step::Next if self.points.len() >= 2 => self.commit_run(false),
            Step::Next => {
                self.points.clear();
                self.step = Step::Start;
                CmdResult::NeedPoint
            }
            Step::Thickness | Step::Justify | Step::State => {
                self.step = self.resume_step();
                CmdResult::NeedPoint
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
            Step::Thickness | Step::Justify | Step::State => {
                self.step = self.resume_step();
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

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        self.cursor = Some(pt);
        None
    }

    /// The centreline and outline of the run through the pointer, the same wall the
    /// commit draws. A corner that cannot be drawn shows no outline.
    fn preview_entities(&self, pt: DVec3) -> Vec<EntityType> {
        if self.step != Step::Next {
            return Vec::new();
        }
        match wall_commit(
            &self.preview_points(pt),
            false,
            self.settings,
            self.insunits,
            self.plane,
        )
        .and_then(|commit| self.styled_commit(commit))
        {
            Ok(commit) => {
                let mut ghosts = vec![commit.object];
                ghosts.extend(
                    commit
                        .pieces
                        .into_iter()
                        .filter(|(part, _)| *part == PieceKind::WallOutline)
                        .map(|(_, piece)| piece),
                );
                ghosts
            }
            Err(_) => Vec::new(),
        }
    }

    fn hatch_preview_models(&self) -> Option<Vec<HatchModel>> {
        if self.step != Step::Next {
            return None;
        }
        let cursor = self.cursor?;
        let commit = wall_commit(
            &self.preview_points(cursor),
            false,
            self.settings,
            self.insunits,
            self.plane,
        )
        .and_then(|commit| self.styled_commit(commit))
        .ok()?;
        commit
            .pieces
            .iter()
            .find_map(|(_, piece)| match piece {
                EntityType::Hatch(hatch) => Scene::hatch_model_from_dxf(hatch, WireModel::PREVIEW),
                _ => None,
            })
            .map(|model| vec![model])
    }

    fn wall_settings_setting(&self) -> Option<WallSettings> {
        Some(self.settings)
    }

    fn set_insunits(&mut self, insunits: i16) {
        self.insunits = insunits;
    }

}

/// What a wall's regeneration changes in the drawing, planned from its new record and
/// its centreline before anything is written. Nothing here reads the drawing after
/// planning: the caller applies the plan through the scene.
pub(crate) struct WallPlan {
    /// The existing outline pieces and the hatch, with their new form. A hatch path's
    /// outline is bound by `hatch_rings`, once the added pieces have handles.
    pub(crate) replacements: Vec<(Handle, EntityType)>,
    /// Outline pieces for the rings the wall did not have, with their record.
    pub(crate) additions: Vec<EntityType>,
    /// Outline pieces the wall no longer has.
    pub(crate) removals: Vec<Handle>,
    /// The outline each hatch path fills, when the wall has a hatch piece.
    pub(crate) hatch_rings: Option<HatchRings>,
}

impl WallPlan {
    /// The plan of an entity that needs no regeneration.
    fn nothing() -> Self {
        Self {
            replacements: Vec::new(),
            additions: Vec::new(),
            removals: Vec::new(),
            hatch_rings: None,
        }
    }
}

/// The regeneration of the wall `handle` for `record` (the record it is changing to,
/// not yet written) and its centreline in `doc`. Pure: the drawing is only read. A
/// record that is not a wall, or an entity that is not a centreline, needs nothing.
/// Outline rings are rebuilt in place, added when the wall has more than it had, and
/// erased when it has fewer; the hatch takes the new state.
pub(crate) fn plan_regenerate(
    source: &impl structural::RecordSource,
    handle: Handle,
    record: &StructRecord,
) -> Result<WallPlan, StructError> {
    let doc = source.structural_document();
    let StructRecord::Object(StructKind::Wall {
        thickness_cm,
        state,
    }) = record
    else {
        return Ok(WallPlan::nothing());
    };
    let centre = match doc.get_entity(handle) {
        Some(EntityType::LwPolyline(centre)) => centre.clone(),
        Some(EntityType::Line(line)) => {
            let normal = (line.normal.x, line.normal.y, line.normal.z);
            let local = |point: Vector3| crate::scene::view::transform::wcs_point_to_ocs(
                (point.x, point.y, point.z), normal,
            );
            let a = local(line.start);
            let b = local(line.end);
            LwPolyline {
                vertices: vec![
                    LwVertex::new(Vector2::new(a.0, a.1)),
                    LwVertex::new(Vector2::new(b.0, b.1)),
                ],
                elevation: a.2,
                normal: line.normal,
                ..Default::default()
            }
        }
        _ => return Ok(WallPlan::nothing()),
    };
    if centre.vertices.iter().any(|vertex| vertex.bulge != 0.0) {
        return Err(StructError::CurvedCentreline);
    }
    let insunits = doc.header.insertion_units;
    let thickness = cm_to_drawing_for(insunits, checked_wall_thickness(*thickness_cm)?)?;
    let rings = outline_rings(&column::positions(&centre), centre.is_closed, thickness)?;

    let mut outlines: Vec<Handle> = Vec::new();
    let mut hatches: Vec<Handle> = Vec::new();
    for piece in column::pieces_of(source, handle) {
        match StructRecord::read(doc, piece) {
            Ok(Some(StructRecord::Piece {
                part: PieceKind::WallOutline,
                ..
            })) => outlines.push(piece),
            Ok(Some(StructRecord::Piece {
                part: PieceKind::ColumnHatch,
                ..
            })) => hatches.push(piece),
            _ => {}
        }
    }
    outlines.sort_by_key(|piece| piece.value());
    hatches.sort_by_key(|piece| piece.value());

    let mut replacements: Vec<(Handle, EntityType)> = Vec::new();
    let mut additions: Vec<EntityType> = Vec::new();
    for (index, ring) in rings.iter().enumerate() {
        let outline = outline_polyline(ring, &centre);
        match outlines.get(index) {
            Some(&piece) => {
                let common = doc
                    .get_entity(piece)
                    .ok_or(StructError::NoEntity)?
                    .common()
                    .clone();
                let mut next = outline;
                next.common = common;
                replacements.push((piece, EntityType::LwPolyline(next)));
            }
            None => {
                let mut added = outline;
                added.common.layer = structural::piece_layer(PieceKind::WallOutline).to_owned();
                StructRecord::Piece {
                    part: PieceKind::WallOutline,
                    parent: handle,
                }
                .write_xdata(&mut added.common.extended_data)?;
                additions.push(EntityType::LwPolyline(added));
            }
        }
    }
    let removals: Vec<Handle> = outlines.iter().skip(rings.len()).copied().collect();
    let hatch_rings = match hatches.first() {
        Some(&piece) => {
            let common = doc
                .get_entity(piece)
                .ok_or(StructError::NoEntity)?
                .common()
                .clone();
            let mut next = wall_hatch(
                &rings,
                centre.normal,
                centre.elevation,
                *state,
                metre_for(insunits)?,
            )?;
            next.common = common;
            replacements.push((piece, EntityType::Hatch(next)));
            let bound = (0..rings.len())
                .map(|index| match outlines.get(index) {
                    Some(&outline) => RingPiece::Existing(outline),
                    None => RingPiece::Added(index - outlines.len()),
                })
                .collect();
            Some(HatchRings {
                hatch: piece,
                rings: bound,
            })
        }
        None => {
            let mut next = wall_hatch(
                &rings, centre.normal, centre.elevation, *state, metre_for(insunits)?,
            )?;
            next.common.layer = structural::piece_layer(PieceKind::ColumnHatch).to_owned();
            StructRecord::Piece { part: PieceKind::ColumnHatch, parent: handle }
                .write_xdata(&mut next.common.extended_data)?;
            additions.push(EntityType::Hatch(next));
            Some(HatchRings {
                hatch: Handle::NULL,
                rings: (0..rings.len()).map(|index| match outlines.get(index) {
                    Some(&outline) => RingPiece::Existing(outline),
                    None => RingPiece::Added(index - outlines.len()),
                }).collect(),
            })
        }
    };
    Ok(WallPlan {
        replacements,
        additions,
        removals,
        hatch_rings,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(x: f64, y: f64) -> DVec2 {
        DVec2::new(x, y)
    }

    fn near(actual: DVec2, expected: DVec2) -> bool {
        (actual - expected).length() < 1.0e-9
    }

    fn contains(ring: &[DVec2], point: DVec2) -> bool {
        ring.iter().any(|vertex| near(*vertex, point))
    }

    fn arrays(ring: &[DVec2]) -> Vec<[f64; 2]> {
        ring.iter().map(|point| [point.x, point.y]).collect()
    }

    /// The point `length` from `from` in the direction turned `degrees` from +X.
    fn turned(from: DVec2, length: f64, degrees: f64) -> DVec2 {
        let angle = degrees.to_radians();
        from + DVec2::new(angle.cos(), angle.sin()) * length
    }

    #[test]
    fn an_open_l_has_one_ring_with_mitred_corners() {
        let rings =
            outline_rings(&[at(0.0, 0.0), at(5.0, 0.0), at(5.0, 3.0)], false, 0.25).unwrap();
        assert_eq!(rings.len(), 1);
        let ring = &rings[0];
        assert_eq!(
            ring.len(),
            6,
            "two vertices per centreline vertex: {ring:?}"
        );
        for corner in [
            at(0.0, 0.125),
            at(4.875, 0.125),
            at(4.875, 3.0),
            at(5.125, 3.0),
            at(5.125, -0.125),
            at(0.0, -0.125),
        ] {
            assert!(contains(ring, corner), "{corner:?} is an outline vertex");
        }
        assert!(signed_area(&arrays(ring)) > 0.0, "counter-clockwise");
    }

    #[test]
    fn a_closed_core_has_an_outer_and_an_inner_ring() {
        let square = [at(0.0, 0.0), at(5.0, 0.0), at(5.0, 3.0), at(0.0, 3.0)];
        let rings = outline_rings(&square, true, 0.25).unwrap();
        assert_eq!(rings.len(), 2, "outer and inner");
        let outer = &rings[0];
        let inner = &rings[1];
        assert!(contains(outer, at(-0.125, -0.125)), "outer corner");
        assert!(contains(outer, at(5.125, 3.125)), "outer corner");
        assert!(contains(inner, at(0.125, 0.125)), "inner corner");
        assert!(contains(inner, at(4.875, 2.875)), "inner corner");
        assert!(signed_area(&arrays(outer)) > signed_area(&arrays(inner)));
    }

    #[test]
    fn a_centreline_that_turns_back_is_refused_and_too_short_is_bad() {
        assert_eq!(
            outline_rings(&[at(0.0, 0.0), at(5.0, 0.0), at(0.0, 0.0)], false, 0.25),
            Err(StructError::UnmitredCorner)
        );
        assert_eq!(
            outline_rings(&[at(0.0, 0.0)], false, 0.25),
            Err(StructError::BadCentreline)
        );
        assert_eq!(
            outline_rings(&[at(0.0, 0.0), at(0.0, 0.0)], false, 0.25),
            Err(StructError::BadCentreline),
            "consecutive points must differ"
        );
    }

    #[test]
    fn a_near_reversal_and_a_short_segment_are_refused_as_unmitreable() {
        assert_eq!(
            outline_rings(&[at(0.0, 0.0), at(5.0, 0.0), at(0.0, 0.01)], false, 0.25),
            Err(StructError::UnmitredCorner),
            "a mitre about 125 m long"
        );
        assert_eq!(
            outline_rings(&[at(0.0, 0.0), at(0.1, 0.0), at(0.1, 3.0)], false, 0.25),
            Err(StructError::UnmitredCorner),
            "the 90 degree corner at (0.1, 0) needs 0.125 of a 0.1 segment"
        );
    }

    #[test]
    fn a_mitre_longer_than_four_thicknesses_is_refused_and_a_shorter_one_is_drawn() {
        let run = |degrees: f64| {
            outline_rings(
                &[
                    at(0.0, 0.0),
                    at(10.0, 0.0),
                    turned(at(10.0, 0.0), 10.0, degrees),
                ],
                false,
                0.25,
            )
        };
        assert!(
            run(160.0).is_ok(),
            "a 160 degree turn has a mitre of about 2.9 thicknesses"
        );
        assert_eq!(run(170.0), Err(StructError::UnmitredCorner));
    }

    #[test]
    fn a_core_thicker_than_its_clear_inside_is_refused() {
        let square = [at(0.0, 0.0), at(5.0, 0.0), at(5.0, 3.0), at(0.0, 3.0)];
        assert_eq!(
            outline_rings(&square, true, 4.0),
            Err(StructError::InvertedCore),
            "4 m thick walls cannot fit the 3 m core"
        );
        assert!(outline_rings(&square, true, 0.25).is_ok());
    }

    #[test]
    fn a_band_that_draws_nothing_is_no_outline_rather_than_an_empty_ring() {
        let run = [at(0.0, 0.0), at(5.0, 0.0)];
        assert_eq!(
            outline_rings(&run, false, 1.0e-13),
            Err(StructError::NoOutline)
        );
        assert_eq!(outline_rings(&run, false, 0.0), Err(StructError::NoOutline));
        assert!(matches!(
            wall_hatch(
                &[],
                Vector3::new(0.0, 0.0, 1.0),
                0.0,
                ColumnState::Continuous,
                1000.0
            ),
            Err(StructError::NoOutline)
        ));
    }

    #[test]
    fn a_run_with_two_bends_is_one_ring_with_a_corner_per_side_per_vertex() {
        let rings = outline_rings(
            &[at(0.0, 0.0), at(4.0, 0.0), at(4.0, 4.0), at(8.0, 4.0)],
            false,
            0.2,
        )
        .unwrap();
        assert_eq!(rings.len(), 1);
        assert_eq!(rings[0].len(), 8, "a single ring for a stepped run");
    }

    #[test]
    fn a_run_whose_band_would_meet_itself_is_refused_and_a_thinner_one_is_drawn() {
        // The last segment ends 0.5 from the first, so a band 1.2 wide overlaps it.
        let run = [
            at(0.0, 0.0),
            at(10.0, 0.0),
            at(10.0, 10.0),
            at(0.0, 10.0),
            at(0.0, 0.5),
        ];
        assert_eq!(
            outline_rings(&run, false, 0.25).map(|rings| rings.len()),
            Ok(1)
        );
        assert_eq!(
            outline_rings(&run, false, 1.2).map(|rings| rings.len()),
            Err(StructError::SelfOverlap)
        );
    }
}
