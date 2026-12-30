//! STRAXISDIM, the Axis Dimensions command of the AutoCAD plugin: the dimensions that set a
//! column out from its nearest grid axes.
//!
//! The plugin writes a copy of the drawing and names the selected columns, the layers of the grid
//! axes and the text height of the current dimension style. This reads the copy and answers with
//! the dimensions to draw, the earlier ones to erase and the lines to print; the plugin draws
//! them in one transaction, so the command is one undo step. It is drafting, not design: no
//! ACI 318-25 clause applies to it.
//!
//! The axes are the grid's, and only the grid's: the lines in use of the floor whose boundary holds
//! the column's centre, as [`super::grid`] reads them (the same reading as Read Grid, with the
//! engineer's decisions carried over: the axes layers in model space and inside blocks, a floor's
//! own window, the stray lines out, the lines he took out left out), each taken as the infinite
//! line through its drawn ends. With no floors table the drawing is one floor, the floor of every
//! column; a column that stands on no floor of the table is not dimensioned, and is said so. The
//! search and the parallel rule are [`super::grid::nearest`]'s. A column has its width along its
//! local X (`u`) and its depth along its local Y (`v`); the pair is turned by a half turn if need be so that `u` points
//! right (up when it is vertical), and `v` is `u` turned a quarter turn left. Then:
//! - the X setting out uses the nearest axis parallel to `v` (within 1 degree), at most 3 m from
//!   the column's centre, measured perpendicular to the axis; its dimensions go below the column;
//! - the Y setting out uses the nearest axis parallel to `u` the same way; its dimensions go to
//!   the left of the column;
//! - an axis through the column gives two dimensions, from the axis to each face; an axis outside
//!   it gives a chain, from the axis to the nearest face and from that face to the far one;
//! - the dimensions of a direction share one line, at twice the dimension text height from the
//!   column's face, and are measured along the perpendicular of the axis;
//! - the text of a dimension is the length in the drawing's label unit (marks catalogue code
//!   72: whole millimetres, centimetres or metres, as the plan labels write a section), and when
//!   it does not fit between the extension lines it is placed outside, beside the end away from
//!   the dimension's chain neighbour (for a single dimension, away from the column's centre),
//!   on the side of the dimension line away from the column;
//! - the label of each dimensioned column that already has one is placed again by the
//!   free-corner rule of `modules::structure::labels`, which counts these dimensions as
//!   occupied, so it moves to a corner they leave free.

use std::collections::HashSet;

use codec::entities::{Dimension, EntityCommon};
use codec::xdata::XDataValue;
use codec::{CadDocument, EntityType, Handle};
use glam::{DVec2, DVec3};

use crate::modules::structure::column;
use crate::modules::structure::labels::{self, Quad};
use crate::structural::floors::{self, PlacedFloor};
use crate::structural::grid::{self, nearest, Axis, FloorGrid, PlanGrid, ReadRequest, SEARCH_CM, TOLERANCE_CM};
use crate::structural::marks::{self, LabelUnit, MarkKey, Marks};
use crate::structural::units::{cm_to_drawing, drawing_to_metres, drawing_unit_mm};
use crate::structural::{StructKind, StructRecord};

/// The layer the dimensions are drawn on.
pub const LAYER: &str = "STR COL DIM";

/// The application name that tags each dimension with the handle of its column.
pub const APP: &str = "TYREX_AXDIM";

/// The text height of the dimensions, in cm: the height of the plan labels, so a
/// dimension reads like them whatever the drawing unit and dimension style.
pub const TEXT_HEIGHT_CM: f64 = 25.0;

/// How far from the column's face the dimension line is, in dimension text heights.
const OFFSET_HEIGHTS: f64 = 2.0;

/// The width of one character of a dimension text, in text heights (a digit or a point of a
/// plain dimension font is about 0.8).
const CHAR_WIDTH_HEIGHTS: f64 = 0.8;

/// The room a text keeps clear between the extension lines, in text heights, and the gap an
/// outside text keeps from the extension line it stands beside.
const TEXT_GAP_HEIGHTS: f64 = 0.5;

/// How far an outside text's middle stands off the dimension line, in text heights: half the text
/// and a clearance.
const OUTSIDE_DROP_HEIGHTS: f64 = 0.8;

/// How far an extension line runs past the dimension line, in text heights.
const EXTENSION_HEIGHTS: f64 = 0.5;

/// The length of an arrow, in text heights: a dimension shorter than two of them has its arrows
/// outside.
const ARROW_HEIGHTS: f64 = 1.0;

/// The half-thickness of a line's box, in text heights.
const LINE_HALF_HEIGHTS: f64 = 0.02;

/// The half-height of a text's box, in text heights.
const TEXT_HALF_HEIGHTS: f64 = 0.6;

/// Which setting out a dimension belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// Along the column's local X, from an axis parallel to its local Y.
    X,
    /// Along the column's local Y, from an axis parallel to its local X.
    Y,
}

impl Direction {
    /// The letter the command line names it by.
    pub fn letter(self) -> &'static str {
        match self {
            Self::X => "X",
            Self::Y => "Y",
        }
    }
}

/// One rotated linear dimension to draw.
#[derive(Debug, Clone, PartialEq)]
pub struct Dim {
    /// The column it sets out.
    pub column: Handle,
    pub direction: Direction,
    /// The two definition points (extension line origins), in drawing units.
    pub from: DVec2,
    pub to: DVec2,
    /// A point of the dimension line.
    pub line: DVec2,
    /// The direction of the dimension line, in radians within [0, pi): the perpendicular of the axis.
    pub angle: f64,
    /// The elevation of the column.
    pub z: f64,
    /// The text of the dimension: its length in the drawing's label unit.
    pub text: String,
    /// Where the text goes (its middle) when it does not fit between the extension lines; `None`
    /// when it fits and stays at the middle of the dimension line.
    pub text_at: Option<DVec2>,
}

impl Dim {
    /// The boxes the dimension occupies on the plan for a text `height` high: its two extension
    /// lines, its dimension line (with its arrows when they sit outside) and its text.
    pub(crate) fn footprint(&self, height: f64) -> Vec<Quad> {
        let centre = self
            .text_at
            .unwrap_or_else(|| middle_on_line(self.from, self.to, self.line, self.angle));
        footprint(
            self.from,
            self.to,
            self.line,
            self.angle,
            centre,
            self.text.chars().count(),
            height,
        )
    }
}

/// One column label to move.
#[derive(Debug, Clone, PartialEq)]
pub struct LabelMove {
    /// The label Text.
    pub label: Handle,
    /// The column it belongs to.
    pub column: Handle,
    /// Where its text starts (left, baseline) once moved.
    pub at: DVec3,
    /// The text it writes.
    pub text: String,
}

/// What the plugin asks for.
pub struct Request<'a> {
    /// The selected objects; any that is not a model-space column is left out.
    pub columns: &'a [Handle],
    /// The text height of the current dimension style, in drawing units.
    pub text_height: f64,
}

/// What the plugin draws and prints.
#[derive(Debug, Default, PartialEq)]
pub struct Plan {
    pub dims: Vec<Dim>,
    /// The earlier dimensions of these columns, to erase first.
    pub erase: Vec<Handle>,
    /// How many columns got at least one dimension.
    pub dimensioned: usize,
    /// How many had no axis for the X setting out, and for the Y.
    pub without_x: usize,
    pub without_y: usize,
    /// The labels of the dimensioned columns that move clear of the dimensions.
    pub labels: Vec<LabelMove>,
    /// The lines to print: each column left without an axis, then the summary.
    pub lines: Vec<String>,
}

/// A column's frame in the plan.
struct Frame {
    handle: Handle,
    name: String,
    centre: DVec2,
    u: DVec2,
    v: DVec2,
    half_width: f64,
    half_depth: f64,
    z: f64,
}

/// The dimensions that set the selected columns out, and the earlier ones to erase.
pub fn plan(doc: &CadDocument, request: &Request) -> Result<Plan, String> {
    if !(request.text_height.is_finite() && request.text_height > 0.0) {
        return Err(
            "STRAXISDIM: the text height of the current dimension style is not usable.".to_owned(),
        );
    }
    let units = |cm: f64| cm_to_drawing(doc, cm).map_err(|error| error.to_string());
    let (search, tolerance) = (units(SEARCH_CM)?, units(TOLERANCE_CM)?);
    let model: HashSet<Handle> = doc
        .model_space_entities()
        .map(|entity| entity.common().handle)
        .collect();
    let catalogue = marks::read(doc).ok().flatten();
    let mut frames = Vec::new();
    let mut lines = Vec::new();
    let mut left_out = 0_usize;
    let mut seen = HashSet::new();
    for &handle in request.columns {
        if !seen.insert(handle) {
            continue;
        }
        match frame_of(doc, handle, &model, catalogue.as_ref()) {
            Ok(Some(frame)) => frames.push(frame),
            Ok(None) => left_out += 1,
            Err(message) => lines.push(format!("STRAXISDIM: {message}")),
        }
    }
    if left_out != 0 {
        let plural = if left_out == 1 { "" } else { "s" };
        lines.push(format!(
            "STRAXISDIM: {left_out} selected object{plural} that {} not a column left out.",
            if left_out == 1 { "is" } else { "are" }
        ));
    }
    if frames.is_empty() {
        lines.push("STRAXISDIM: no column selected.".to_owned());
        return Err(lines.join("\n"));
    }
    // The axes are the grid's: read as Read Grid reads them, with the engineer's decisions carried
    // over, under the header's unit: STRAXISDIM works on our own drawing, whose header Read Plan's
    // Apply has set. Its refusal is STRAXISDIM's.
    let refused = |reason: String| format!("STRAXISDIM: {reason}");
    let header = ReadRequest { unit: Some(doc.header.insertion_units), ..ReadRequest::default() };
    let grid = grid::read_plan(doc, &header).map_err(refused)?;
    // The floors of the table in metres, as the connection model holds a column to its floor; a
    // drawing with no floors table is one floor (see `floor_grid`).
    let placed = match floors::read(doc).map_err(refused)? {
        Some(table) => {
            table.placed(drawing_to_metres(doc, 1.0).map_err(|error| refused(error.to_string()))?)
        }
        None => Vec::new(),
    };
    let offset = OFFSET_HEIGHTS * request.text_height;
    let unit = marks::label_unit(doc);
    let mut dimensioned: Vec<Handle> = Vec::new();
    let mut plan = Plan {
        erase: earlier_dims(doc, &frames.iter().map(|frame| frame.handle).collect()),
        ..Default::default()
    };
    for frame in &frames {
        let Some(floor) = floor_grid(doc, &placed, &grid, frame.centre).map_err(refused)? else {
            lines.push(off_floor_line(doc, frame)?);
            continue;
        };
        let axes: Vec<Axis> = floor.axes();
        let before = plan.dims.len();
        for direction in [Direction::X, Direction::Y] {
            let across = match direction {
                Direction::X => frame.v,
                Direction::Y => frame.u,
            };
            let Some(hit) = nearest(&axes, frame.centre, across, search) else {
                match direction {
                    Direction::X => plan.without_x += 1,
                    Direction::Y => plan.without_y += 1,
                }
                lines.push(missing_line(doc, frame, direction, search)?);
                continue;
            };
            // The dimensions run along the perpendicular of the axis; the column's faces are
            // where its outline reaches along it.
            let measure = hit.perpendicular;
            let half = frame.half_width * frame.u.dot(measure).abs()
                + frame.half_depth * frame.v.dot(measure).abs();
            // The definition points sit on the column's bottom face for X and its left face for
            // Y; the dimension line is `offset` further out.
            let (face, line) = match direction {
                Direction::X => (
                    frame.centre - frame.v * frame.half_depth,
                    frame.centre - frame.v * (frame.half_depth + offset),
                ),
                Direction::Y => (
                    frame.centre - frame.u * frame.half_width,
                    frame.centre - frame.u * (frame.half_width + offset),
                ),
            };
            let angle = measure.y.atan2(measure.x);
            let outward = (line - face).normalize_or_zero();
            let pairs = chain(hit.offset, half, tolerance);
            for (index, &(a, b)) in pairs.iter().enumerate() {
                let (from, to) = (face + (measure * a), face + (measure * b));
                // Which way an outside text goes along the line: away from the neighbour in a
                // chain (the pairs meet at the end of the first and the start of the second), a
                // single dimension away from the column's centre (the positive end if it
                // straddles it).
                let away = match (pairs.len(), index) {
                    (2, 0) => a - b,
                    (2, _) => b - a,
                    _ => (a + b) / 2.0,
                };
                let away = if away < -tolerance { -1.0 } else { 1.0 };
                let text = length_text(doc, (b - a).abs(), unit)?;
                let text_at = outside_text(
                    from,
                    to,
                    line,
                    measure,
                    outward,
                    text.chars().count(),
                    away,
                    request.text_height,
                );
                // The X dimensions are below the column and the Y ones on its left, so an outside
                // Y text past the lower end would land on the X texts in that corner: it stands
                // beside its own dimension instead, centred on it just off the line.
                let text_at = match (direction, text_at) {
                    (Direction::Y, Some(_)) if (measure * away).dot(-frame.v) > 0.5 => {
                        let mid = ((from - line).dot(measure) + (to - line).dot(measure)) / 2.0;
                        Some(line + measure * mid + outward * (OUTSIDE_DROP_HEIGHTS * request.text_height))
                    }
                    (_, at) => at,
                };
                plan.dims.push(Dim {
                    column: frame.handle,
                    direction,
                    from,
                    to,
                    line,
                    angle,
                    z: frame.z,
                    text,
                    text_at,
                });
            }
        }
        if plan.dims.len() > before {
            plan.dimensioned += 1;
            dimensioned.push(frame.handle);
        }
    }
    // The label of each dimensioned column that has one moves to a corner the dimensions leave
    // free: placed again with the old dimensions gone and these in.
    let boxes: Vec<Quad> = plan
        .dims
        .iter()
        .flat_map(|dim| dim.footprint(request.text_height))
        .collect();
    let erased: HashSet<Handle> = plan.erase.iter().copied().collect();
    match labels::column_label_moves(doc, &dimensioned, &erased, &boxes) {
        Ok(moves) => {
            plan.labels = moves
                .into_iter()
                .map(|moved| LabelMove {
                    label: moved.label,
                    column: moved.column,
                    at: moved.anchor,
                    text: moved.text,
                })
                .collect();
        }
        Err(error) => lines.push(format!(
            "STRAXISDIM: the column labels were left where they are: {error}"
        )),
    }
    if !plan.labels.is_empty() {
        let plural = if plan.labels.len() == 1 { "" } else { "s" };
        lines.push(format!(
            "STRAXISDIM: {} column label{plural} moved clear of the dimensions.",
            plan.labels.len()
        ));
    }
    let plural = if plan.dimensioned == 1 { "" } else { "s" };
    lines.push(format!(
        "STRAXISDIM: {} column{plural} dimensioned, {} without an X axis, {} without a Y axis.",
        plan.dimensioned, plan.without_x, plan.without_y
    ));
    plan.lines = lines;
    Ok(plan)
}

/// The pairs of positions along the measuring direction (from the column's centre) that are
/// dimensioned: an axis at `axis` through a column of half-extent `half` is dimensioned to each
/// face; one outside it, to the near face and from there to the far one. A pair shorter than
/// `tolerance` is left out.
fn chain(axis: f64, half: f64, tolerance: f64) -> Vec<(f64, f64)> {
    if axis.abs() < half - tolerance {
        return vec![(-half, axis), (axis, half)];
    }
    let near = half.copysign(axis);
    let mut pairs = Vec::new();
    if (axis - near).abs() > tolerance {
        pairs.push((axis, near));
    }
    pairs.push((near, -near));
    pairs
}

/// `length` drawing units written in the drawing's label unit (marks catalogue code 72), as the
/// plan labels write a section: whole millimetres (`150`), centimetres (`15`) or metres (`0.15`).
fn length_text(doc: &CadDocument, length: f64, unit: LabelUnit) -> Result<String, String> {
    let mm = length * drawing_unit_mm(doc).map_err(|error| error.to_string())?;
    Ok(unit.length(mm.round().max(0.0) as u32))
}

/// The width of a text of `chars` characters, in drawing units.
fn text_width(chars: usize, height: f64) -> f64 {
    CHAR_WIDTH_HEIGHTS * height * chars as f64
}

/// The point of the dimension line half way between the feet of the two definition points.
fn middle_on_line(from: DVec2, to: DVec2, line: DVec2, angle: f64) -> DVec2 {
    let along = DVec2::new(angle.cos(), angle.sin());
    line + along * (((from - line).dot(along) + (to - line).dot(along)) / 2.0)
}

/// Where the text of a dimension goes when it does not fit between its extension lines, `None`
/// when it does: `chars` characters wide plus [`TEXT_GAP_HEIGHTS`] must go inside the length.
/// Outside, the text stands beside the end of the dimension at `sign` (+1 the end that is further
/// along `along`, -1 the other) with [`TEXT_GAP_HEIGHTS`] of room between it and the extension
/// line, and [`OUTSIDE_DROP_HEIGHTS`] off the dimension line toward `outward`, the side away from
/// the column.
#[allow(clippy::too_many_arguments)]
fn outside_text(
    from: DVec2,
    to: DVec2,
    line: DVec2,
    along: DVec2,
    outward: DVec2,
    chars: usize,
    sign: f64,
    height: f64,
) -> Option<DVec2> {
    let (a, b) = ((from - line).dot(along), (to - line).dot(along));
    let width = text_width(chars, height);
    if (b - a).abs() >= width + TEXT_GAP_HEIGHTS * height {
        return None;
    }
    let end = if sign > 0.0 { a.max(b) } else { a.min(b) };
    let at = end + sign * (width / 2.0 + TEXT_GAP_HEIGHTS * height);
    Some(line + along * at + outward * (OUTSIDE_DROP_HEIGHTS * height))
}

/// The boxes of a rotated dimension on the plan: an extension line from each definition point
/// to [`EXTENSION_HEIGHTS`] past the dimension line, the dimension line (a text height of arrow
/// further either way when it is shorter than two arrows), and the text of `chars` characters
/// centred at `text`. `angle` is the direction of the dimension line, `line` a point of it.
fn footprint(
    from: DVec2,
    to: DVec2,
    line: DVec2,
    angle: f64,
    text: DVec2,
    chars: usize,
    height: f64,
) -> Vec<Quad> {
    let along = DVec2::new(angle.cos(), angle.sin());
    let across = along.perp();
    let thin = LINE_HALF_HEIGHTS * height;
    let mut boxes = Vec::with_capacity(4);
    for point in [from, to] {
        let to_line = (line - point).dot(across);
        let reach = to_line + EXTENSION_HEIGHTS * height * if to_line < 0.0 { -1.0 } else { 1.0 };
        boxes.push(Quad::new(
            point + across * (reach / 2.0),
            across.y.atan2(across.x),
            reach.abs() / 2.0,
            thin,
        ));
    }
    let (a, b) = ((from - line).dot(along), (to - line).dot(along));
    let (mut low, mut high) = (a.min(b), a.max(b));
    if high - low < 2.0 * ARROW_HEIGHTS * height {
        low -= ARROW_HEIGHTS * height;
        high += ARROW_HEIGHTS * height;
    }
    boxes.push(Quad::new(
        line + along * ((low + high) / 2.0),
        angle,
        (high - low) / 2.0,
        thin,
    ));
    boxes.push(Quad::new(
        text,
        angle,
        text_width(chars, height) / 2.0,
        TEXT_HALF_HEIGHTS * height,
    ));
    boxes
}

/// The handle of the column a dimension is tagged with by this command (XData application
/// [`APP`]), if it is.
fn tagged_column(common: &EntityCommon) -> Option<Handle> {
    let Some(XDataValue::String(text)) = common.extended_data.get_record(APP)?.values.first()
    else {
        return None;
    };
    Some(Handle::new(u64::from_str_radix(text.trim(), 16).ok()?))
}

/// The boxes an axis dimension already in the drawing occupies (see [`Dim::footprint`]), read
/// from the dimension itself: empty for anything that is not a rotated dimension of this command
/// (layer [`LAYER`], tagged with a column under [`APP`]). The text is the dimension's own, or
/// its measurement in the drawing's label unit when it has none.
pub(crate) fn existing_footprint(doc: &CadDocument, dimension: &Dimension) -> Vec<Quad> {
    let Dimension::Linear(dim) = dimension else {
        return Vec::new();
    };
    let common = &dim.base.common;
    if !common.layer.eq_ignore_ascii_case(LAYER) || tagged_column(common).is_none() {
        return Vec::new();
    }
    let Ok(height) = cm_to_drawing(doc, TEXT_HEIGHT_CM) else {
        return Vec::new();
    };
    let own = [dim.base.user_text.as_deref(), Some(dim.base.text.as_str())]
        .into_iter()
        .flatten()
        .find(|text| !text.is_empty() && *text != "<>");
    let chars = match own {
        Some(text) => text.chars().count(),
        None => length_text(doc, dim.measurement(), marks::label_unit(doc))
            .map_or(0, |text| text.chars().count()),
    };
    let point = |point: codec::types::Vector3| DVec2::new(point.x, point.y);
    footprint(
        point(dim.first_point),
        point(dim.second_point),
        point(dim.definition_point),
        dim.rotation,
        point(dim.base.text_middle_point),
        chars,
        height,
    )
}

/// The grid of the floor that holds a column's `centre`: the first floor of the table, in level
/// order, whose boundary holds it (the rule of the connection model). With no floors table, the
/// grid of the drawing's one floor; `None` when no floor of the table holds the centre.
fn floor_grid<'g>(
    doc: &CadDocument,
    placed: &[PlacedFloor],
    grid: &'g PlanGrid,
    centre: DVec2,
) -> Result<Option<&'g FloorGrid>, String> {
    if placed.is_empty() {
        return Ok(grid.floor(""));
    }
    let point = [
        drawing_to_metres(doc, centre.x).map_err(|error| error.to_string())?,
        drawing_to_metres(doc, centre.y).map_err(|error| error.to_string())?,
    ];
    Ok(placed
        .iter()
        .find(|floor| floor.contains(point))
        .and_then(|floor| grid.floor(&floor.name)))
}

/// A column's name and centre in metres, as the lines of the command name it.
fn named_at(doc: &CadDocument, frame: &Frame) -> Result<String, String> {
    let metres = |value: f64| drawing_to_metres(doc, value).map_err(|error| error.to_string());
    Ok(format!(
        "{} at ({:.2}, {:.2}) m",
        frame.name,
        metres(frame.centre.x)?,
        metres(frame.centre.y)?,
    ))
}

/// The line that says a column has no axis for `direction`.
fn missing_line(
    doc: &CadDocument,
    frame: &Frame,
    direction: Direction,
    search: f64,
) -> Result<String, String> {
    let metres = |value: f64| drawing_to_metres(doc, value).map_err(|error| error.to_string());
    Ok(format!(
        "STRAXISDIM: {} has no {} axis within {:.1} m.",
        named_at(doc, frame)?,
        direction.letter(),
        metres(search)?,
    ))
}

/// The line that says a column stands on no floor of the floors table, so it is not dimensioned.
fn off_floor_line(doc: &CadDocument, frame: &Frame) -> Result<String, String> {
    Ok(format!(
        "STRAXISDIM: {} stands on no floor of the floors table, so it is not dimensioned.",
        named_at(doc, frame)?
    ))
}

/// The frame of `handle` if it is a column in model space; `None` for any other object; an
/// error if it is a column whose outline cannot be read.
fn frame_of(
    doc: &CadDocument,
    handle: Handle,
    model: &HashSet<Handle>,
    catalogue: Option<&Marks>,
) -> Result<Option<Frame>, String> {
    let Some(EntityType::Insert(insert)) = doc.get_entity(handle) else {
        return Ok(None);
    };
    let Ok(Some(StructRecord::Object(kind @ StructKind::Column { width_cm, depth_cm, .. }))) =
        StructRecord::from_xdata(&insert.common.extended_data)
    else {
        return Ok(None);
    };
    if !model.contains(&handle) {
        return Ok(None);
    }
    let tag = crate::structural::model::tag(handle);
    let corners = column::nominal_outline_for(doc, insert, width_cm, depth_cm)
        .map_err(|error| format!("column {tag} left out: {error}"))?;
    let centre = (corners[0] + corners[1] + corners[2] + corners[3]) / 4.0;
    let (width, depth) = ((corners[1] - corners[0]).length(), (corners[3] - corners[0]).length());
    let mut u = (corners[1] - corners[0]) / width;
    // Right, or up when it is vertical.
    const EPS: f64 = 1e-9;
    if u.x < -EPS || (u.x.abs() <= EPS && u.y < 0.0) {
        u = -u;
    }
    let name = MarkKey::of(&kind)
        .and_then(|key| catalogue.and_then(|marks| marks.mark(&key)))
        .map_or_else(|| format!("column {tag}"), |mark| format!("{mark} ({tag})"));
    Ok(Some(Frame {
        handle,
        name,
        centre,
        u,
        v: DVec2::new(-u.y, u.x),
        half_width: width / 2.0,
        half_depth: depth / 2.0,
        z: insert.insert_point.z,
    }))
}

/// The handles of the dimensions in model space that earlier runs tagged with one of `columns`.
fn earlier_dims(doc: &CadDocument, columns: &HashSet<Handle>) -> Vec<Handle> {
    doc.model_space_entities()
        .filter_map(|entity| {
            let EntityType::Dimension(dimension) = entity else {
                return None;
            };
            let common = &dimension.base().common;
            let owner = tagged_column(common)?;
            columns.contains(&owner).then_some(common.handle)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::plan_layers::{self, PlanLayers, Role};
    use crate::structural::{ColumnState, PieceKind};
    use codec::entities::{DimensionLinear, Insert, Line, LwPolyline, LwVertex, Text, XLine};
    use codec::tables::BlockRecord;
    use codec::types::{Vector2, Vector3};
    use codec::xdata::ExtendedDataRecord;

    const AXES: &str = "AXES";
    const TEXT: f64 = 0.1;

    /// A drawing in metres whose grid axes are on the test layer (the `axes` role of the plan layers).
    fn drawing() -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec![AXES.to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        doc
    }

    /// A column of `width_cm` by `depth_cm` centred at `at`, turned `degrees`.
    fn column(
        doc: &mut CadDocument,
        at: (f64, f64),
        width_cm: f64,
        depth_cm: f64,
        degrees: f64,
    ) -> Handle {
        let mut insert = Insert::new("COL", Vector3::new(at.0, at.1, 0.0))
            .with_rotation(degrees.to_radians());
        StructRecord::Object(StructKind::Column {
            width_cm,
            depth_cm,
            state: ColumnState::Continuous,
            rebar: None,
        })
        .write_xdata(&mut insert.common.extended_data)
        .unwrap();
        doc.add_entity(EntityType::Insert(insert)).unwrap()
    }

    /// A LINE of layer `layer` from `from` to `to`.
    fn axis(doc: &mut CadDocument, layer: &str, from: (f64, f64), to: (f64, f64)) -> Handle {
        let mut line = Line::from_coords(from.0, from.1, 0.0, to.0, to.1, 0.0);
        line.common.layer = layer.to_owned();
        doc.add_entity(EntityType::Line(line)).unwrap()
    }

    /// A vertical axis at `x` and a horizontal one at `y`, 10 m long about `(x, y)`.
    fn vertical(doc: &mut CadDocument, x: f64) -> Handle {
        axis(doc, AXES, (x, -50.0), (x, 50.0))
    }

    fn horizontal(doc: &mut CadDocument, y: f64) -> Handle {
        axis(doc, AXES, (-50.0, y), (50.0, y))
    }

    fn run(doc: &CadDocument, columns: &[Handle]) -> Result<Plan, String> {
        plan(
            doc,
            &Request {
                columns,
                text_height: TEXT,
            },
        )
    }

    fn near(actual: f64, expected: f64) {
        assert!((actual - expected).abs() < 1e-9, "{actual} != {expected}");
    }

    fn near_point(actual: DVec2, expected: (f64, f64)) {
        near(actual.x, expected.0);
        near(actual.y, expected.1);
    }

    /// The length each dimension measures: the projection of its two points on its direction.
    fn measured(dim: &Dim) -> f64 {
        let along = DVec2::new(dim.angle.cos(), dim.angle.sin());
        (dim.to - dim.from).dot(along).abs()
    }

    fn of_direction(plan: &Plan, direction: Direction) -> Vec<&Dim> {
        plan.dims
            .iter()
            .filter(|dim| dim.direction == direction)
            .collect()
    }

    #[test]
    fn an_axis_through_the_column_is_dimensioned_to_each_face() {
        // 40 wide by 60 deep at (10, 10); the vertical axis x = 10.1 passes 10 cm right of the
        // centre (faces at 9.8 and 10.2), the horizontal axis y = 9.9 passes 10 cm below it.
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 10.1);
        horizontal(&mut doc, 9.9);
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 2);
        near(measured(x[0]), 0.3);
        near(measured(x[1]), 0.1);
        // Below the column: on its bottom face (y = 9.7), the line 2 x 0.1 further down.
        for dim in &x {
            near(dim.from.y, 9.7);
            near(dim.to.y, 9.7);
            near_point(dim.line, (10.0, 9.7 - 0.2));
            near(dim.angle, 0.0);
        }
        near_point(x[0].from, (9.8, 9.7));
        near_point(x[0].to, (10.1, 9.7));
        near_point(x[1].to, (10.2, 9.7));
        let y = of_direction(&plan, Direction::Y);
        assert_eq!(y.len(), 2);
        near(measured(y[0]), 0.2);
        near(measured(y[1]), 0.4);
        // To the left: on the left face (x = 9.8), the line 0.2 further out; measured vertically.
        for dim in &y {
            near(dim.from.x, 9.8);
            near_point(dim.line, (9.8 - 0.2, 10.0));
            near(dim.angle, std::f64::consts::FRAC_PI_2);
        }
        assert_eq!(
            (plan.dimensioned, plan.without_x, plan.without_y),
            (1, 0, 0)
        );
        assert_eq!(
            plan.lines.last().unwrap(),
            "STRAXISDIM: 1 column dimensioned, 0 without an X axis, 0 without a Y axis."
        );
    }

    #[test]
    fn an_axis_outside_the_column_is_a_chain_to_its_near_face_then_across_the_column() {
        // The axis x = 11 is 1 m right of the centre: 0.8 to the near face, then 0.4 across.
        // The axis y = 9.0 is 1 m below: 0.7 to the near face (the bottom, 9.7), then 0.6 across.
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 11.0);
        horizontal(&mut doc, 9.0);
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 2);
        near(measured(x[0]), 0.8);
        near(measured(x[1]), 0.4);
        near_point(x[0].from, (11.0, 9.7));
        near_point(x[0].to, (10.2, 9.7));
        near_point(x[1].from, (10.2, 9.7));
        near_point(x[1].to, (9.8, 9.7));
        let y = of_direction(&plan, Direction::Y);
        assert_eq!(y.len(), 2);
        near(measured(y[0]), 0.7);
        near(measured(y[1]), 0.6);
        near_point(y[0].from, (9.8, 9.0));
        near_point(y[0].to, (9.8, 9.7));
        near_point(y[1].to, (9.8, 10.3));
    }

    #[test]
    fn an_axis_on_a_face_gives_the_one_dimension_across_the_column() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 10.2);
        horizontal(&mut doc, 9.7);
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 1);
        near(measured(x[0]), 0.4);
        assert_eq!(of_direction(&plan, Direction::Y).len(), 1);
    }

    #[test]
    fn the_nearest_parallel_axis_is_used_and_a_non_parallel_one_is_not() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 12.0);
        vertical(&mut doc, 10.5);
        vertical(&mut doc, 8.0);
        // Nearer than any of them, but 2 degrees off the column's local Y: not parallel.
        axis(&mut doc, AXES, (10.1, 0.0), (10.1 + 20.0 * 2f64.to_radians().tan(), 20.0));
        horizontal(&mut doc, 10.0);
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        near(measured(x[0]), 0.3);
        near_point(x[0].from, (10.5, 9.7));
    }

    #[test]
    fn an_axis_within_a_degree_is_parallel_and_one_beyond_is_not() {
        let tilted = |degrees: f64| {
            let mut doc = drawing();
            let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
            let run_up = 20.0;
            axis(
                &mut doc,
                AXES,
                (11.0, 0.0),
                (11.0 + run_up * degrees.to_radians().tan(), run_up),
            );
            let plan = run(&doc, &[column]).unwrap();
            plan.without_x
        };
        assert_eq!(tilted(0.9), 0);
        assert_eq!(tilted(1.1), 1);
    }

    #[test]
    fn an_axis_further_than_three_metres_from_the_centre_is_not_looked_at() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 13.2);
        horizontal(&mut doc, 12.9);
        let plan = run(&doc, &[column]).unwrap();
        assert_eq!(
            (plan.dimensioned, plan.without_x, plan.without_y),
            (1, 1, 0)
        );
        assert!(plan.dims.iter().all(|dim| dim.direction == Direction::Y));
        let report = plan
            .lines
            .iter()
            .find(|line| line.contains("has no X axis"))
            .expect("the column is reported");
        assert!(report.contains("column "), "{report}");
        assert!(report.contains("(10.00, 10.00) m"), "{report}");
        assert_eq!(
            plan.lines.last().unwrap(),
            "STRAXISDIM: 1 column dimensioned, 1 without an X axis, 0 without a Y axis."
        );
        // Just inside 3 m it is found.
        vertical(&mut doc, 12.99);
        assert_eq!(run(&doc, &[column]).unwrap().without_x, 0);
    }

    #[test]
    fn a_column_with_no_axis_in_either_direction_gets_nothing_and_is_named_twice() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        axis(&mut doc, AXES, (30.0, 0.0), (30.0, 20.0));
        axis(&mut doc, AXES, (0.0, 30.0), (20.0, 30.0));
        let plan = run(&doc, &[column]).unwrap();
        assert!(plan.dims.is_empty());
        assert_eq!(
            (plan.dimensioned, plan.without_x, plan.without_y),
            (0, 1, 1)
        );
        assert_eq!(plan.lines.len(), 3);
        assert_eq!(
            plan.lines.last().unwrap(),
            "STRAXISDIM: 0 columns dimensioned, 1 without an X axis, 1 without a Y axis."
        );
    }

    #[test]
    fn a_column_turned_thirty_degrees_is_set_out_from_axes_turned_with_it() {
        // 40 by 60, turned 30 degrees: u = (cos 30, sin 30), v = (-sin 30, cos 30). One axis
        // parallel to v, 1 m out along u; one parallel to u, 0.1 m along v (through the column).
        let mut doc = drawing();
        let centre = DVec2::new(10.0, 10.0);
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 30.0);
        let angle = 30f64.to_radians();
        let u = DVec2::new(angle.cos(), angle.sin());
        let v = DVec2::new(-angle.sin(), angle.cos());
        let on_x = centre + u * 1.0;
        axis(
            &mut doc,
            AXES,
            (on_x.x - v.x * 20.0, on_x.y - v.y * 20.0),
            (on_x.x + v.x * 20.0, on_x.y + v.y * 20.0),
        );
        let on_y = centre + v * 0.1;
        axis(
            &mut doc,
            AXES,
            (on_y.x - u.x * 20.0, on_y.y - u.y * 20.0),
            (on_y.x + u.x * 20.0, on_y.y + u.y * 20.0),
        );
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 2);
        // Dimension lines turned 30 degrees, measuring 0.8 to the near face and 0.4 across.
        for dim in &x {
            near(dim.angle, angle);
        }
        near(measured(x[0]), 0.8);
        near(measured(x[1]), 0.4);
        // On the column's bottom face, below it on the plan.
        near_point(x[0].to, (centre + u * 0.2 - v * 0.3).into());
        near_point(x[0].from, (centre + u * 1.0 - v * 0.3).into());
        near_point(x[0].line, (centre - v * (0.3 + 0.2)).into());
        assert!(x[0].line.y < centre.y);
        let y = of_direction(&plan, Direction::Y);
        assert_eq!(y.len(), 2);
        for dim in &y {
            near(dim.angle, angle + std::f64::consts::FRAC_PI_2);
        }
        // The axis is 0.1 above the centre along v: 0.4 to the bottom face, 0.2 to the top.
        near(measured(y[0]), 0.4);
        near(measured(y[1]), 0.2);
        // Left of the column.
        near_point(y[0].line, (centre - u * (0.2 + 0.2)).into());
        assert!(y[0].line.x < centre.x);
    }

    #[test]
    fn a_polyline_segment_and_an_xline_are_axes_and_another_layer_is_not() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        // A polyline of the axes layer: a horizontal segment, then a vertical one at x = 11.
        let mut poly = LwPolyline::new();
        poly.vertices = vec![
            LwVertex::new(Vector2::new(0.0, 20.0)),
            LwVertex::new(Vector2::new(11.0, 20.0)),
            LwVertex::new(Vector2::new(11.0, 0.0)),
        ];
        poly.common.layer = AXES.to_owned();
        doc.add_entity(EntityType::LwPolyline(poly)).unwrap();
        let mut xline = XLine::new(Vector3::new(0.0, 9.0, 0.0), Vector3::new(1.0, 0.0, 0.0));
        xline.common.layer = AXES.to_owned();
        doc.add_entity(EntityType::XLine(xline)).unwrap();
        // Nearer, but on another layer.
        axis(&mut doc, "WALLS", (10.05, 0.0), (10.05, 20.0));
        axis(&mut doc, "WALLS", (0.0, 10.0), (20.0, 10.0));
        let plan = run(&doc, &[column]).unwrap();
        let x = of_direction(&plan, Direction::X);
        near(measured(x[0]), 0.8);
        let y = of_direction(&plan, Direction::Y);
        near(measured(y[0]), 0.7);
    }

    #[test]
    fn a_rerun_erases_the_earlier_dimensions_of_the_columns_it_dimensions_and_only_theirs() {
        let mut doc = drawing();
        let first = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        let second = column(&mut doc, (20.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 11.0);
        horizontal(&mut doc, 9.0);
        let tagged = |doc: &mut CadDocument, owner: Option<Handle>| {
            let mut dimension = DimensionLinear::new(Vector3::ZERO, Vector3::new(1.0, 0.0, 0.0));
            if let Some(owner) = owner {
                let mut record = ExtendedDataRecord::new(APP);
                record.add_value(XDataValue::String(format!("{:X}", owner.value())));
                dimension.base.common.extended_data.add_record(record);
            }
            doc.add_entity(EntityType::Dimension(Dimension::Linear(dimension)))
                .unwrap()
        };
        let old = tagged(&mut doc, Some(first));
        let old_too = tagged(&mut doc, Some(first));
        let of_the_other = tagged(&mut doc, Some(second));
        let by_hand = tagged(&mut doc, None);
        let plan = run(&doc, &[first]).unwrap();
        assert_eq!(plan.erase, vec![old, old_too]);
        assert!(!plan.erase.contains(&of_the_other) && !plan.erase.contains(&by_hand));
        // Both columns: both columns' dimensions go.
        let plan = run(&doc, &[first, second]).unwrap();
        assert_eq!(plan.erase, vec![old, old_too, of_the_other]);
    }

    #[test]
    fn what_is_not_a_column_is_left_out_and_nothing_to_dimension_is_refused() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        let other = vertical(&mut doc, 11.0);
        horizontal(&mut doc, 9.0);
        let plan = run(&doc, &[other, column]).unwrap();
        assert_eq!(plan.dimensioned, 1);
        assert!(plan
            .lines
            .iter()
            .any(|line| line.contains("1 selected object that is not a column left out")));
        let refused = run(&doc, &[other]).unwrap_err();
        assert!(refused.contains("no column selected"), "{refused}");
        // An unusable text height.
        let refused = plan_with(&doc, column, 0.0).unwrap_err();
        assert!(refused.contains("text height"), "{refused}");
        // An axes layer that holds no line, and no axes layer at all: refused with the grid's reason.
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["NOPE".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        let refused = run(&doc, &[column]).unwrap_err();
        assert!(
            refused.contains("STRAXISDIM: No line, polyline or xline is on the axes layers (\"NOPE\")"),
            "{refused}"
        );
        plan_layers::write(&mut doc, &PlanLayers::default()).unwrap();
        let refused = run(&doc, &[column]).unwrap_err();
        assert!(refused.contains("STRAXISDIM: No layer is named for the grid axes"), "{refused}");
    }

    fn plan_with(doc: &CadDocument, column: Handle, text_height: f64) -> Result<Plan, String> {
        plan(
            doc,
            &Request {
                columns: &[column],
                text_height,
            },
        )
    }

    #[test]
    fn the_dimension_line_sits_two_text_heights_from_the_face_whatever_the_style() {
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        vertical(&mut doc, 11.0);
        horizontal(&mut doc, 9.0);
        for height in [0.05, 0.1, 0.25] {
            let planned = plan_with(&doc, column, height).unwrap();
            let x = of_direction(&planned, Direction::X);
            near(9.7 - x[0].line.y, 2.0 * height);
            let y = of_direction(&planned, Direction::Y);
            near(9.8 - y[0].line.x, 2.0 * height);
        }
    }

    /// The drawing's label unit set to `unit` (marks catalogue code 72).
    fn in_unit(doc: &mut CadDocument, unit: LabelUnit) {
        let mut catalogue = Marks::default();
        catalogue.set_label_unit(unit);
        marks::write(doc, &catalogue).expect("the drawing has a Model layout");
    }

    #[test]
    fn the_text_of_a_dimension_is_its_length_in_the_label_unit() {
        // A 30 cm wide column with the vertical axis through its centre: two 150 mm dimensions.
        let texts = |unit: Option<LabelUnit>| {
            let mut doc = drawing();
            let column = column(&mut doc, (10.0, 10.0), 30.0, 60.0, 0.0);
            vertical(&mut doc, 10.0);
            horizontal(&mut doc, 9.0);
            if let Some(unit) = unit {
                in_unit(&mut doc, unit);
            }
            let plan = run(&doc, &[column]).unwrap();
            let x = of_direction(&plan, Direction::X);
            let y = of_direction(&plan, Direction::Y);
            (
                x.iter().map(|dim| dim.text.clone()).collect::<Vec<_>>(),
                y.iter().map(|dim| dim.text.clone()).collect::<Vec<_>>(),
            )
        };
        // No catalogue is millimetres, as the plan labels are.
        let (x, y) = texts(None);
        assert_eq!(x, ["150", "150"]);
        // The horizontal axis y = 9.0 is 1 m below: 0.7 m to the bottom face, 0.6 m across.
        assert_eq!(y, ["700", "600"]);
        let (x, y) = texts(Some(LabelUnit::Millimetres));
        assert_eq!((x, y), (texts(None).0, texts(None).1));
        let (x, y) = texts(Some(LabelUnit::Centimetres));
        assert_eq!(x, ["15", "15"]);
        assert_eq!(y, ["70", "60"]);
        let (x, y) = texts(Some(LabelUnit::Metres));
        assert_eq!(x, ["0.15", "0.15"]);
        assert_eq!(y, ["0.70", "0.60"]);
    }

    #[test]
    fn the_lower_y_text_stands_beside_its_dimension_clear_of_the_x_texts_in_the_corner() {
        // A 30 x 30 cm column on both axes: two 150 / 150 chains, every text outside. The Y
        // dimension line is 0.2 left of the left face (9.65); the upper Y text goes past the upper
        // end, the lower one stands beside its own dimension (centre 9.925), 0.08 off the line.
        let mut doc = drawing();
        let square = column(&mut doc, (10.0, 10.0), 30.0, 30.0, 0.0);
        vertical(&mut doc, 10.0);
        horizontal(&mut doc, 10.0);
        let plan = run(&doc, &[square]).unwrap();
        let y = of_direction(&plan, Direction::Y);
        assert_eq!(y.len(), 2);
        let low = |dim: &Dim| dim.from.y.min(dim.to.y) < 10.0 - 1e-9;
        let lower = y.iter().find(|dim| low(dim)).expect("a lower Y dimension");
        let upper = y.iter().find(|dim| !low(dim)).expect("an upper Y dimension");
        near_point(lower.text_at.expect("outside"), (9.65 - 0.08, 9.925));
        near_point(upper.text_at.expect("outside"), (9.65 - 0.08, 10.15 + 0.17));
    }

    #[test]
    fn a_text_that_does_not_fit_goes_outside_away_from_its_neighbour_and_one_that_fits_stays() {
        // Text height 0.1: "150" is 0.24 wide, with a gap of 0.05 it needs 0.29 between the
        // extension lines. A 150 / 150 chain (the axis through the middle of a 30 cm column) does
        // not have it; the 700 and 600 dimensions of the horizontal axis 1 m below do.
        let mut doc = drawing();
        let wide = column(&mut doc, (10.0, 10.0), 30.0, 60.0, 0.0);
        vertical(&mut doc, 10.0);
        horizontal(&mut doc, 9.0);
        let plan = run(&doc, &[wide]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 2);
        // The dimension line is 0.2 under the bottom face (9.5). Each text stands beside the end
        // away from the other: the end (9.85) less half the text (0.12) and the gap (0.05), and
        // 0.08 under the line, on the side away from the column.
        near_point(x[0].text_at.expect("the left text is outside"), (9.85 - 0.17, 9.5 - 0.08));
        near_point(x[1].text_at.expect("the right text is outside"), (10.15 + 0.17, 9.5 - 0.08));
        // Beside each other, not on each other: the two texts clear one another.
        let width = 0.24;
        let (left, right) = (x[0].text_at.unwrap(), x[1].text_at.unwrap());
        assert!(right.x - left.x > width);
        for dim in of_direction(&plan, Direction::Y) {
            assert_eq!(dim.text_at, None, "{}", dim.text);
        }
        // A single dimension (the axis on the face of a 20 cm column: 200 does not fit either)
        // goes away from the column's centre: the positive end when it straddles it.
        let mut doc = drawing();
        let narrow = column(&mut doc, (10.0, 10.0), 20.0, 60.0, 0.0);
        vertical(&mut doc, 10.1);
        horizontal(&mut doc, 9.0);
        let plan = run(&doc, &[narrow]).unwrap();
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 1);
        assert_eq!(x[0].text, "200");
        near_point(x[0].text_at.expect("outside"), (10.1 + 0.17, 9.5 - 0.08));
        // Its text height is the request's: twice the height, twice the room.
        let planned = plan_with(&doc, narrow, 0.2).unwrap();
        let x = of_direction(&planned, Direction::X);
        near_point(x[0].text_at.expect("outside"), (10.1 + 0.34, 9.3 - 0.16));
    }

    /// A column's label as the plan writes it: a Text of the label style carrying a piece record.
    fn write_label(doc: &mut CadDocument, column: Handle, at: DVec3, text: &str) -> Handle {
        let mut label = Text::with_value(text, Vector3::new(at.x, at.y, at.z)).with_height(0.25);
        label.style = labels::LABEL_STYLE.to_owned();
        label.common.layer = crate::structural::piece_layer(PieceKind::ColumnMark).to_owned();
        StructRecord::Piece {
            part: PieceKind::ColumnMark,
            parent: column,
        }
        .write_xdata(&mut label.common.extended_data)
        .unwrap();
        doc.add_entity(EntityType::Text(label)).unwrap()
    }

    #[test]
    fn a_labelled_column_whose_lower_corners_are_taken_by_its_dimensions_gets_an_upper_corner() {
        use crate::structural::schedule::test_support::beam;
        use crate::structural::BeamKind;
        let mut doc = drawing();
        let labelled = column(&mut doc, (10.0, 10.0), 30.0, 60.0, 0.0);
        let bare = column(&mut doc, (14.0, 10.0), 30.0, 60.0, 0.0);
        // A beam over the upper right of both, from the middle of the first on: its label corner
        // is taken, so the free-corner rule goes on to the lower right.
        beam(
            &mut doc,
            &[[10.0, 10.45], [18.0, 10.45]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let mut catalogue = Marks::default();
        for key in marks::types_in(&doc).unwrap() {
            catalogue.mark_for(key).unwrap();
        }
        marks::write(&mut doc, &catalogue).unwrap();
        let before = labels::plan_objects_on(&doc, &[labelled])
            .unwrap()
            .remove(0)
            .1
            .add
            .remove(0);
        near(before.anchor.x, 10.2);
        near(before.anchor.y, 10.0 - 0.5475);
        let text = catalogue.label_text(&before.key).unwrap();
        let label = write_label(&mut doc, labelled, before.anchor, &text);
        // A vertical axis through each column's centre only: a 150 / 150 chain below each, whose
        // texts stand outside, beside both ends, over the lower corners.
        vertical(&mut doc, 10.0);
        vertical(&mut doc, 14.0);
        let plan = run(&doc, &[labelled, bare]).unwrap();
        // The labelled column's label is taken to an upper corner, the bare column gets none.
        assert_eq!(plan.labels.len(), 1, "{:?}", plan.labels);
        let moved = &plan.labels[0];
        assert_eq!((moved.label, moved.column, moved.text.as_str()), (label, labelled, text.as_str()));
        assert!(moved.at.y > 10.0, "{:?}", moved.at);
        assert!(moved.at.x < 10.0, "{:?}", moved.at);
        near(moved.at.y, 10.35);
        assert!(plan
            .lines
            .iter()
            .any(|line| line == "STRAXISDIM: 1 column label moved clear of the dimensions."));
        // Without its dimensions' boxes the same drawing leaves the label at the lower right.
        let none = labels::column_label_moves(&doc, &[labelled], &HashSet::new(), &[]).unwrap();
        assert!(none.is_empty(), "{none:?}");
    }

    #[test]
    fn the_axes_of_a_block_set_the_column_out_and_a_stray_line_of_their_layer_does_not() {
        // The grid is drawn inside a block: a vertical and a horizontal axis through the centre of a
        // 40 by 60 column at (10, 10). A short line of the same layer far away in model space is
        // not an axis of this column.
        let mut doc = drawing();
        let column = column(&mut doc, (10.0, 10.0), 40.0, 60.0, 0.0);
        let handle = doc.allocate_handle();
        let mut record = BlockRecord::new("AXGRID");
        record.handle = handle;
        doc.block_records.add(record).unwrap();
        for (from, to) in [((10.0, -50.0), (10.0, 50.0)), ((-50.0, 10.0), (50.0, 10.0))] {
            let mut member = Line::from_coords(from.0, from.1, 0.0, to.0, to.1, 0.0);
            member.common.layer = AXES.to_owned();
            member.common.owner_handle = handle;
            doc.add_entity(EntityType::Line(member)).unwrap();
        }
        doc.add_entity(EntityType::Insert(Insert::new("AXGRID", Vector3::ZERO)))
            .unwrap();
        axis(&mut doc, AXES, (40.0, 40.0), (40.0, 41.0));
        // Both block axes pass through the centre: each face is 0.2 from the X axis and 0.3 from the
        // Y axis, with no offset.
        let plan = run(&doc, &[column]).unwrap();
        assert_eq!((plan.dimensioned, plan.without_x, plan.without_y), (1, 0, 0));
        let x = of_direction(&plan, Direction::X);
        assert_eq!(x.len(), 2);
        near(measured(x[0]), 0.2);
        near(measured(x[1]), 0.2);
        let y = of_direction(&plan, Direction::Y);
        assert_eq!(y.len(), 2);
        near(measured(y[0]), 0.3);
        near(measured(y[1]), 0.3);
        // The engineer takes the block's vertical axis out of the stored grid: it sets nothing out,
        // and the column has no X axis (the stray line is 30 m away).
        let header = ReadRequest { unit: Some(doc.header.insertion_units), ..ReadRequest::default() };
        let mut read = grid::read_plan(&doc, &header).unwrap();
        let taken = read.floors[0]
            .families
            .iter_mut()
            .flat_map(|family| family.lines.iter_mut())
            .find(|line| (line.from[0] - 10.0).abs() < 1e-9 && (line.to[0] - 10.0).abs() < 1e-9)
            .expect("the block's vertical axis is in the grid");
        taken.off = true;
        grid::write(&mut doc, &read).unwrap();
        let plan = run(&doc, &[column]).unwrap();
        assert_eq!((plan.without_x, plan.without_y), (1, 0));
        assert!(of_direction(&plan, Direction::X).is_empty());
    }

    #[test]
    fn a_column_without_a_label_stays_without_one() {
        let mut doc = drawing();
        let bare = column(&mut doc, (10.0, 10.0), 30.0, 60.0, 0.0);
        let mut catalogue = Marks::default();
        for key in marks::types_in(&doc).unwrap() {
            catalogue.mark_for(key).unwrap();
        }
        marks::write(&mut doc, &catalogue).unwrap();
        vertical(&mut doc, 10.0);
        let plan = run(&doc, &[bare]).unwrap();
        assert!(plan.labels.is_empty());
    }
}
