//! Column and beam schedules, with concrete measured below the slabs above them.

use codec::{CadDocument, Handle};
use glam::DVec2;
use kernel::geom2d::{
    contains, signed_area, subtract_polygon_union, Curve, Polyline, PolylineVertex, Tolerance,
};
use serde::{Deserialize, Serialize};

use crate::modules::structure::attach::inside_outline;

use super::connect::{self, TOLERANCE_M};
use super::marks;
use super::model::{self, Kind, Member, Model, COINCIDENCE_M};
use super::{size_text, BeamKind, ColumnState, StructError, StructKind, StructRecord};

pub const HEIGHT_MESSAGE: &str = "Floor height must be more than 0 and at most 20 m.";

/// Reads the same typed height for the command and the AutoCAD bridge.
pub fn parse_floor_height(text: &str) -> Result<f64, String> {
    super::units::parse_number(text)
        .filter(|height| *height > 0.0 && *height <= 20.0)
        .ok_or_else(|| HEIGHT_MESSAGE.to_owned())
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnObject {
    pub handle: String,
    pub volume_m3: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ColumnType {
    pub mark: String,
    pub width_cm: f64,
    pub depth_cm: f64,
    pub state: String,
    pub count: usize,
    pub volume_m3: f64,
    pub objects: Vec<ColumnObject>,
    /// The reinforcement of the columns of this row, when they have it: two columns of one
    /// section with different bars are two rows (and two marks).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebar: Option<super::rebar::ColumnBars>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeamObject {
    pub handle: String,
    pub clear_length_m: f64,
    pub volume_m3: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BeamType {
    pub mark: String,
    pub width_cm: f64,
    pub depth_cm: f64,
    pub kind: String,
    pub count: usize,
    pub clear_length_m: f64,
    pub volume_m3: f64,
    pub objects: Vec<BeamObject>,
    /// The bars the beams of this type carry, when they state them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rebar: Option<super::rebar::BeamBars>,
}

/// Full precision quantities; the tables alone round their displayed values.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    /// The height the request gave, metres: the height of a column that no floor of the floors
    /// table holds, and of every column when the drawing has no floors table. 0 when the
    /// request gave none (every column took its floor's height).
    pub floor_height_m: f64,
    /// The distinct heights the scheduled columns took, metres, lowest first: one when every
    /// column has the same height, more when the floors differ.
    #[serde(default)]
    pub heights_m: Vec<f64>,
    pub columns: Vec<ColumnType>,
    pub beams: Vec<BeamType>,
    pub notices: Vec<String>,
}

/// A table's text and layout shared by ExtremeCAD and AutoCAD, in drawing units.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Table {
    pub title: String,
    pub header: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub total: Vec<String>,
    pub column_widths: Vec<f64>,
    pub row_height: f64,
    pub text_height: f64,
    /// The cell margins the widths and the row height were fitted inside:
    /// horizontal, then vertical, in drawing units.
    pub margins: [f64; 2],
    pub offset: [f64; 2],
}

impl Table {
    pub fn height(&self) -> f64 {
        (2 + self.rows.len() + 1) as f64 * self.row_height
    }

    /// Fits each column to its longest text and the rows to the text, inside
    /// the cell margins, so that neither program wraps a cell's text. No
    /// character of these texts is wider than its height in the fonts measured
    /// in AutoCAD (txt, monotxt, romans, simplex, isocp and Arial). The title
    /// spans every column and fits as well: the headers alone hold more
    /// characters than the longest title.
    fn fit(&mut self, metre_in_units: f64, (horizontal, vertical): (f64, f64)) {
        self.margins = [horizontal, vertical];
        let (horizontal, vertical) = (horizontal / metre_in_units, vertical / metre_in_units);
        let lines = || {
            std::iter::once(&self.header)
                .chain(self.rows.iter())
                .chain(std::iter::once(&self.total))
        };
        let widths = (0..self.header.len())
            .map(|column| {
                let chars = lines()
                    .map(|cells| cells[column].chars().count())
                    .max()
                    .unwrap_or(0);
                decimetres(chars as f64 * TEXT_HEIGHT_M + 2.0 * horizontal + SLACK_M)
                    * metre_in_units
            })
            .collect();
        self.column_widths = widths;
        self.row_height =
            ROW_HEIGHT_M.max(decimetres(TEXT_HEIGHT_M + 2.0 * vertical + SLACK_M)) * metre_in_units;
    }
}

/// The headers of the beam table's bars columns, in the order of `BeamBars::cells`.
const BEAM_BARS_HEADER: [&str; 5] = ["Bottom", "Top", "Over supports", "Side", "Stirrups"];

/// The text height of both tables and their least row height, in metres.
const TEXT_HEIGHT_M: f64 = 0.15;
const ROW_HEIGHT_M: f64 = 0.40;
/// Room kept beside a column's longest text and around a row's text, beyond
/// the cell margins, in metres.
const SLACK_M: f64 = 0.08;
/// The share of the text height that the schedule's own cell margins take.
const MARGIN_OF_TEXT: f64 = 0.4;

/// The cell margins of a schedule the program gives its tables itself, the
/// same in a millimetre, centimetre and metre drawing: [`MARGIN_OF_TEXT`] of
/// the text height, in drawing units. A table style's margins are
/// drawing units too, so a style written for millimetres (AutoCAD's default,
/// 1.5) would be 1.5 m in a metre drawing.
pub fn cell_margins(metre_in_units: f64) -> (f64, f64) {
    let margin = MARGIN_OF_TEXT * TEXT_HEIGHT_M * metre_in_units;
    (margin, margin)
}

/// `metres` rounded up to whole decimetres, as the decimal number it is (1.7,
/// not 17 * 0.1 = 1.7000000000000002). A length already on a decimetre, give
/// or take rounding, stays.
fn decimetres(metres: f64) -> f64 {
    (metres * 10.0 - 1e-9).ceil() / 10.0
}

/// AutoCAD's margin for a table style that sets none, as a new style has.
const DEFAULT_MARGIN: f64 = 0.06;

/// The cell styles of a table's title, header and data rows.
const ROW_CELL_STYLES: [&str; 3] = ["_TITLE", "_HEADER", "_DATA"];

/// The cell margins of the drawing's current table style (CTABLESTYLE), in
/// drawing units: horizontal, then vertical. Both programs give the tables
/// that style. Its title, header and data cell styles may set margins of
/// their own, so the widest of theirs and the style's own is taken, and no
/// row's text wraps. Margins that are missing, not finite or negative count
/// as AutoCAD's default, 0.06, as does a drawing that lacks the style.
pub fn table_margins(doc: &CadDocument) -> (f64, f64) {
    use codec::objects::{ObjectType, TableCellStyleData};
    let default = (DEFAULT_MARGIN, DEFAULT_MARGIN);
    let name = doc.header.current_table_style_name.trim();
    let Some(style) = doc.objects.iter().find_map(|(_, object)| match object {
        ObjectType::TableStyle(style) if style.name.eq_ignore_ascii_case(name) => Some(style),
        _ => None,
    }) else {
        return default;
    };
    let usable = |(horizontal, vertical): (f64, f64)| {
        [horizontal, vertical]
            .iter()
            .all(|margin| margin.is_finite() && *margin >= 0.0)
            .then_some((horizontal, vertical))
    };
    // A cell style holds margins only when its margin flags say so (unset
    // ones read as 0); each side is the larger of left and right, or of top
    // and bottom.
    let own = |cell: &TableCellStyleData| {
        (cell.margin_override_flags != 0).then(|| {
            (
                cell.horizontal_margin.max(cell.right_margin),
                cell.vertical_margin.max(cell.bottom_margin),
            )
        })
    };
    // A DWG keeps the style's own margins on its base cell style; a DXF, in
    // groups 40 and 41.
    let base = match &style.modern_style {
        Some(modern) => own(&modern.cell_style),
        None => Some((style.horizontal_margin, style.vertical_margin)),
    }
    .and_then(usable)
    .unwrap_or(default);
    style
        .modern_overrides
        .iter()
        .filter(|(_, cell)| {
            ROW_CELL_STYLES
                .iter()
                .any(|row| cell.name.eq_ignore_ascii_case(row))
        })
        .filter_map(|(_, cell)| own(&cell.cell_style).and_then(usable))
        .fold(base, |(horizontal, vertical), (h, v)| {
            (horizontal.max(h), vertical.max(v))
        })
}

/// A length or volume to two decimals. One that rounds to zero shows 0.00,
/// never -0.00: an empty sum is -0.0, and a beam within a slab can measure
/// a rounding error below zero.
fn quantity(value: f64) -> String {
    let text = format!("{value:.2}");
    match text.as_str() {
        "-0.00" => "0.00".to_owned(),
        _ => text,
    }
}

impl Schedule {
    /// The lines printed after both tables have been inserted.
    pub fn lines(&self) -> Vec<String> {
        let mut lines = vec![format!(
            "Schedule: {} columns in {} types ({} m3), {} beams in {} types ({} m3).",
            self.columns.iter().map(|row| row.count).sum::<usize>(),
            self.columns.len(),
            quantity(self.columns.iter().map(|row| row.volume_m3).sum()),
            self.beams.iter().map(|row| row.count).sum::<usize>(),
            self.beams.len(),
            quantity(self.beams.iter().map(|row| row.volume_m3).sum()),
        )];
        lines.extend(self.notices.iter().cloned());
        lines
    }

    /// Both tables in drawing units, fitted inside `margins`, the cell margins
    /// the tables will have: [`cell_margins`], or the drawing's current table
    /// style ([`table_margins`]) where the program lets the style decide.
    pub fn tables(&self, metre_in_units: f64, margins: (f64, f64)) -> [Table; 2] {
        let text = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        let section = |width, depth| format!("{}x{}", size_text(width), super::depth_text(depth));
        let mut columns = Table {
            // At most 38 characters: the title must fit the sum of the column widths.
            title: match self.heights_m.as_slice() {
                [] if self.floor_height_m > 0.0 => {
                    format!("COLUMN SCHEDULE (floor height {:.2} m)", self.floor_height_m)
                }
                [] => "COLUMN SCHEDULE".to_owned(),
                [height] => format!("COLUMN SCHEDULE (floor height {height:.2} m)"),
                _ => "COLUMN SCHEDULE (heights per floor)".to_owned(),
            },
            header: text(&["Mark", "Section (cm)", "State", "Count", "Concrete (m3)"]),
            rows: self
                .columns
                .iter()
                .map(|row| {
                    vec![
                        row.mark.clone(),
                        section(row.width_cm, row.depth_cm),
                        row.state.clone(),
                        row.count.to_string(),
                        quantity(row.volume_m3),
                    ]
                })
                .collect(),
            total: vec![
                "Total".to_owned(),
                String::new(),
                String::new(),
                self.columns
                    .iter()
                    .map(|row| row.count)
                    .sum::<usize>()
                    .to_string(),
                quantity(self.columns.iter().map(|row| row.volume_m3).sum()),
            ],
            column_widths: Vec::new(),
            row_height: 0.0,
            text_height: TEXT_HEIGHT_M * metre_in_units,
            margins: [0.0; 2],
            offset: [0.0, 0.0],
        };
        columns.fit(metre_in_units, margins);
        // The bars columns follow only when some type states its bars, so a schedule with no
        // beam bars keeps its table as it was; a type without bars shows "-" in each.
        let barred = self.beams.iter().any(|row| row.rebar.is_some());
        let mut beam_header = text(&[
            "Mark",
            "Section (cm)",
            "Kind",
            "Count",
            "Clear length (m)",
            "Concrete (m3)",
        ]);
        if barred {
            beam_header.extend(text(&BEAM_BARS_HEADER));
        }
        let mut beams = Table {
            title: "BEAM SCHEDULE".to_owned(),
            header: beam_header,
            rows: self
                .beams
                .iter()
                .map(|row| {
                    let mut cells = vec![
                        row.mark.clone(),
                        section(row.width_cm, row.depth_cm),
                        row.kind.clone(),
                        row.count.to_string(),
                        quantity(row.clear_length_m),
                        quantity(row.volume_m3),
                    ];
                    if barred {
                        match &row.rebar {
                            Some(bars) => cells.extend(bars.cells()),
                            None => cells.extend(BEAM_BARS_HEADER.map(|_| "-".to_owned())),
                        }
                    }
                    cells
                })
                .collect(),
            total: vec![
                "Total".to_owned(),
                String::new(),
                String::new(),
                self.beams
                    .iter()
                    .map(|row| row.count)
                    .sum::<usize>()
                    .to_string(),
                quantity(self.beams.iter().map(|row| row.clear_length_m).sum()),
                quantity(self.beams.iter().map(|row| row.volume_m3).sum()),
            ],
            column_widths: Vec::new(),
            row_height: 0.0,
            text_height: columns.text_height,
            margins: [0.0; 2],
            offset: [0.0, -(columns.height() + columns.row_height)],
        };
        if barred {
            beams.total.extend(BEAM_BARS_HEADER.map(|_| String::new()));
        }
        beams.fit(metre_in_units, margins);
        [columns, beams]
    }
}

#[derive(Debug, Clone)]
pub(super) struct Ring {
    pub(super) kind: Kind,
    pub(super) handle: Handle,
    pub(super) points: Vec<[f64; 2]>,
    pub(super) low: [f64; 2],
    pub(super) high: [f64; 2],
}

impl Ring {
    pub(super) fn new(points: Vec<[f64; 2]>, kind: Kind, handle: Handle) -> Result<Self, String> {
        let first = *points
            .first()
            .ok_or_else(|| StructError::NoOutline.to_string())?;
        let mut ring = Self {
            kind,
            handle,
            points,
            low: first,
            high: first,
        };
        for point in &ring.points {
            for axis in 0..2 {
                if !point[axis].is_finite() {
                    return Err(StructError::NoOutline.to_string());
                }
                ring.low[axis] = ring.low[axis].min(point[axis]);
                ring.high[axis] = ring.high[axis].max(point[axis]);
            }
        }
        Ok(ring)
    }

    pub(super) fn refusal(&self, error: impl std::fmt::Display) -> String {
        format!("{} {}: {error}", self.kind.label(), model::tag(self.handle))
    }

    pub(super) fn meets(&self, other: &Self) -> bool {
        (0..2).all(|axis| {
            self.low[axis] <= other.high[axis] + COINCIDENCE_M
                && other.low[axis] <= self.high[axis] + COINCIDENCE_M
        })
    }

    pub(super) fn contains(&self, point: [f64; 2]) -> bool {
        let curve = Curve::Polyline(Polyline {
            vertices: self
                .points
                .iter()
                .copied()
                .map(PolylineVertex::straight)
                .collect(),
            closed: true,
        });
        contains(&[curve], point, Tolerance::new(COINCIDENCE_M))
    }
}

pub(super) fn finite(value: f64) -> Result<f64, String> {
    value
        .is_finite()
        .then_some(value)
        .ok_or_else(|| StructError::NoOutline.to_string())
}

pub(super) fn difference(body: &[Ring], cuts: &[&Ring]) -> Result<f64, String> {
    let mut area = 0.0;
    for quad in body {
        let cuts: Vec<_> = cuts.iter().copied().filter(|cut| quad.meets(cut)).collect();
        let points: Vec<_> = cuts.iter().map(|cut| cut.points.clone()).collect();
        let tolerance = Tolerance::new(COINCIDENCE_M);
        let rings = subtract_polygon_union(&quad.points, &points, tolerance).map_err(|error| {
            // The union error has no ring index. On refusal, identify the bad
            // ring with the same kernel check: the ring that fails alone is the
            // one named, whatever it is (a bad body of a cut is not its subject's).
            for ring in std::iter::once(quad).chain(cuts.iter().copied()) {
                if let Err(reason) = subtract_polygon_union(&ring.points, &[], tolerance) {
                    return ring.refusal(reason);
                }
            }
            // Every ring is sound alone and the union of the cuts against the subject still pinches
            // (two bodies butting along a face): the subject and the cuts it meets are named together.
            let mut meeting: Vec<String> = Vec::new();
            for cut in &cuts {
                let name = format!("{} {}", cut.kind.label(), model::tag(cut.handle));
                if !meeting.contains(&name) {
                    meeting.push(name);
                }
            }
            quad.refusal(format!("{error} (where it meets {})", meeting.join(", ")))
        })?;
        for ring in rings {
            area = finite(area + signed_area(&ring)).map_err(|error| quad.refusal(error))?;
        }
    }
    Ok(area)
}

/// The outline owner's checks guard the same mitres used by these segment quads.
pub(super) fn body(member: &Member) -> Result<Vec<Ring>, String> {
    let points: Vec<_> = member.path.iter().copied().map(DVec2::from_array).collect();
    crate::modules::structure::wall::outline_rings(&points, member.closed, member.half_width * 2.0)
        .map_err(|error| error.to_string())?;
    let count = points.len();
    let segments = if member.closed { count } else { count - 1 };
    let mut directions = Vec::with_capacity(segments);
    for index in 0..segments {
        directions.push(
            (points[(index + 1) % count] - points[index])
                .try_normalize()
                .ok_or_else(|| StructError::BadCentreline.to_string())?,
        );
    }
    let mut rails = Vec::with_capacity(count);
    for index in 0..count {
        let offset = if !member.closed && index == 0 {
            directions[0].perp() * member.half_width
        } else if !member.closed && index + 1 == count {
            directions[segments - 1].perp() * member.half_width
        } else {
            let before = directions[(index + segments - 1) % segments];
            let after = directions[index % segments];
            // Intersect the two parallel-offset rails: the sum of the unit
            // normals divided by 1 + their dot product is the mitre offset.
            let denominator = 1.0 + before.dot(after);
            if !(denominator.is_finite() && denominator > 0.0) {
                return Err(StructError::UnmitredCorner.to_string());
            }
            (before.perp() + after.perp()) * (member.half_width / denominator)
        };
        let left = points[index] + offset;
        let right = points[index] - offset;
        if !(left.is_finite() && right.is_finite()) {
            return Err(StructError::NoOutline.to_string());
        }
        rails.push([left.to_array(), right.to_array()]);
    }
    (0..segments)
        .map(|index| {
            let next = (index + 1) % count;
            Ring::new(
                vec![
                    rails[index][1],
                    rails[next][1],
                    rails[next][0],
                    rails[index][0],
                ],
                member.kind,
                member.handle,
            )
        })
        .collect()
}

struct Slabs {
    groups: Vec<(f64, Vec<Ring>)>,
    openings: Vec<Ring>,
}

impl Slabs {
    fn deduction(&self, body: &[Ring], cuts: &[&Ring], cap: f64) -> Result<f64, String> {
        let mut union = cuts.to_vec();
        union.extend(self.openings.iter());
        let outside_openings = difference(body, &union)?;
        let mut depth = 0.0;
        for (index, (thickness, slabs)) in self.groups.iter().enumerate() {
            union.extend(slabs.iter());
            let next = self.groups.get(index + 1).map_or(0.0, |group| group.0);
            let covered = finite(outside_openings - difference(body, &union)?)?;
            depth = finite(depth + (thickness.min(cap) - next.min(cap)) * covered)?;
        }
        Ok(depth)
    }
}

pub(super) fn record(doc: &CadDocument, handle: Handle) -> Result<StructKind, String> {
    match StructRecord::read(doc, handle).map_err(|error| error.to_string())? {
        Some(StructRecord::Object(kind)) => Ok(kind),
        _ => Err(StructError::NoRecord.to_string()),
    }
}

pub(super) struct Beam<'a> {
    pub(super) member: &'a Member,
    pub(super) width_cm: f64,
    pub(super) depth_cm: f64,
    pub(super) kind: BeamKind,
    /// The upper height of an inverted beam, in cm; 0 for every other kind.
    pub(super) upper_cm: f64,
    /// The bars the record states, kept so a rebuilt record never drops them.
    pub(super) rebar: Option<super::rebar::BeamBars>,
    pub(super) body: Vec<Ring>,
}

/// Whether an end of the open axis of `first` is inside a body of `other` (the exact test every overlapping pair has always
/// had: an end that only comes within [`TOLERANCE_M`] of the far face of a body it runs through is not in it).
fn end_on(first: &Beam<'_>, other: &Beam<'_>) -> bool {
    !first.member.closed
        && first
            .member
            .path
            .first()
            .into_iter()
            .chain(first.member.path.last())
            .any(|point| other.body.iter().any(|quad| quad.contains(*point)))
}

/// Whether an end of `first`, whose bodies share no area with those of `other`, is drawn up to the body of `other`: its own
/// axis end comes within [`TOLERANCE_M`] of the body, the tolerance [`connect::bearing`] meets a column, wall or beam body
/// with (a beam drawn up to the face of its support rests on it, as one drawn up to the face of a column does; clear spans
/// are measured to faces). Three conditions keep it to a beam that is really met from the side: `other` passes there (the
/// end projects on its axis more than the tolerance from both its ends: at an end of its axis the two meet at a corner or
/// continue one another, and neither rests on the other); the end's axis runs across `other` (not along it, within
/// [`connect::PARALLEL_SINE`]), so two beams lying side by side touching along their sides are never paired; and the
/// point tested is the end of the axis, never a corner of the end edge of the body.
fn end_drawn_to(first: &Beam<'_>, other: &Beam<'_>) -> bool {
    let path = &first.member.path;
    if first.member.closed || path.len() < 2 {
        return false;
    }
    let last = path.len() - 1;
    let axis = connect::pieces(&other.member.path, other.member.closed);
    let length = connect::length_of(&axis);
    [(path[0], path[1]), (path[last], path[last - 1])].into_iter().any(|(end, inward)| {
        let outline = |quad: &Ring| quad.points.iter().copied().map(DVec2::from_array).collect::<Vec<_>>();
        let reaches = other
            .body
            .iter()
            .any(|quad| inside_outline(DVec2::from_array(end), &outline(quad), Tolerance::new(TOLERANCE_M)));
        let at = connect::project(&axis, end);
        let passing = other.member.closed || (at > TOLERANCE_M && at < length - TOLERANCE_M);
        let heading = [end[0] - inward[0], end[1] - inward[1]];
        let across = axis.iter().find(|piece| at >= piece.start && at <= piece.start + piece.len).is_none_or(|piece| {
            let along = [piece.b[0] - piece.a[0], piece.b[1] - piece.a[1]];
            let sine = (heading[0] * along[1] - heading[1] * along[0]) / (heading[0].hypot(heading[1]) * piece.len);
            sine.abs() > connect::PARALLEL_SINE
        });
        reaches && passing && across
    })
}

fn beam_rank(first: &Beam<'_>, other: &Beam<'_>) -> std::cmp::Ordering {
    first
        .depth_cm
        .total_cmp(&other.depth_cm)
        .then(first.width_cm.total_cmp(&other.width_cm))
        .then(
            other
                .member
                .handle
                .value()
                .cmp(&first.member.handle.value()),
        )
}

/// A wall of the model with its record and the quads of its body.
pub(super) struct Wall<'a> {
    pub(super) member: &'a Member,
    pub(super) thickness_cm: f64,
    pub(super) state: ColumnState,
    pub(super) body: Vec<Ring>,
}

/// The beams and walls of the model, each with the quads of its body (see [`body`]) and its
/// record, in member order. A member whose body cannot be built or whose record is not a beam's
/// or a wall's is refused, naming it.
pub(super) fn read_members<'a>(
    doc: &CadDocument,
    model: &'a Model,
) -> Result<(Vec<Beam<'a>>, Vec<Wall<'a>>), String> {
    let (beams, walls, left_out) = read_members_each(doc, model);
    match left_out.into_iter().next() {
        Some(reason) => Err(reason),
        None => Ok((beams, walls)),
    }
}

/// [`read_members`] member by member: a member whose body cannot be built or whose record is not a beam's or a wall's is LEFT
/// OUT and named, and every other member is read (the engineer's standing rule: something unknown is marked and never blocks
/// the work). For the readers that work with what the drawing gives (the connection model); a quantity must be exact and takes
/// [`read_members`].
pub(super) fn read_members_each<'a>(doc: &CadDocument, model: &'a Model) -> (Vec<Beam<'a>>, Vec<Wall<'a>>, Vec<String>) {
    let mut beams = Vec::new();
    let mut walls = Vec::new();
    let mut left_out = Vec::new();
    for member in &model.members {
        let named = |error: String| format!("{} {}: {error}", member.kind.label(), model::tag(member.handle));
        let rings = match body(member) {
            Ok(rings) => rings,
            Err(error) => {
                left_out.push(named(error));
                continue;
            }
        };
        let kind = match record(doc, member.handle) {
            Ok(kind) => kind,
            Err(error) => {
                left_out.push(named(error));
                continue;
            }
        };
        match kind {
            StructKind::Beam {
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                rebar,
            } => beams.push(Beam {
                member,
                width_cm,
                depth_cm,
                kind,
                upper_cm,
                rebar,
                body: rings,
            }),
            StructKind::Wall {
                thickness_cm,
                state,
            } => walls.push(Wall {
                member,
                thickness_cm,
                state,
                body: rings,
            }),
            _ => left_out.push(named(StructError::Malformed.to_string())),
        }
    }
    (beams, walls, left_out)
}

/// The area two beam bodies share, m2: the area of the first less what is left of it outside the second ([`difference`]); where
/// the union of the second's quads pinches against the first (bodies butting along a face) the overlaps of the quads, one
/// against one ([`convex_overlap`]: the quads of one body tile it, so their overlaps add up to the body's).
fn body_overlap(a: &Beam<'_>, b: &Beam<'_>) -> Result<f64, String> {
    let union = difference(&a.body, &[]).and_then(|whole| {
        let rest = difference(&a.body, &b.body.iter().collect::<Vec<_>>())?;
        finite(whole - rest)
    });
    let reason = match union {
        Ok(area) => return Ok(area),
        Err(reason) => reason,
    };
    let mut area = 0.0;
    for qa in &a.body {
        for qb in b.body.iter().filter(|qb| qa.meets(qb)) {
            match convex_overlap(qa, qb) {
                Some(shared) => area += shared,
                None => return Err(reason),
            }
        }
    }
    finite(area)
}

/// The area two convex quads share (the body quad of a straight piece of a beam is convex), m2, by clipping the first to each
/// edge of the second; `None` when either is not convex (then no overlap is claimed).
fn convex_overlap(first: &Ring, second: &Ring) -> Option<f64> {
    let oriented = |ring: &Ring| -> Option<Vec<DVec2>> {
        let mut points: Vec<DVec2> = ring.points.iter().copied().map(DVec2::from_array).collect();
        if signed_area(&ring.points) < 0.0 {
            points.reverse();
        }
        let count = points.len();
        let convex = (0..count).all(|at| {
            let (p, q, r) = (points[at], points[(at + 1) % count], points[(at + 2) % count]);
            (q - p).perp_dot(r - q) >= -COINCIDENCE_M * COINCIDENCE_M
        });
        convex.then_some(points)
    };
    let mut subject = oriented(first)?;
    let clip = oriented(second)?;
    for at in 0..clip.len() {
        let (from, to) = (clip[at], clip[(at + 1) % clip.len()]);
        let side = |point: DVec2| (to - from).perp_dot(point - from);
        let input = std::mem::take(&mut subject);
        for (index, &current) in input.iter().enumerate() {
            let previous = input[(index + input.len() - 1) % input.len()];
            let (now, before) = (side(current), side(previous));
            if (now >= 0.0) != (before >= 0.0) {
                let along = before / (before - now);
                subject.push(previous + (current - previous) * along);
            }
            if now >= 0.0 {
                subject.push(current);
            }
        }
        if subject.len() < 3 {
            return Some(0.0);
        }
    }
    let ring: Vec<[f64; 2]> = subject.iter().map(|point| point.to_array()).collect();
    Some(signed_area(&ring).abs())
}

/// Which beams stand on a column or wall, directly or through the beams their ends rest in. `pairs`
/// are the pairs `beam_supporters` found (bodies overlapping above COINCIDENCE_M * COINCIDENCE_M of area, or an end drawn up
/// to a face) and `ends` the ends of each: whether the first ends on the second and the second on the first.
/// A beam stands directly when it bears on a column or wall ring by the test the connection model reads supports with
/// ([`connect::bearing`]: its axis within [`TOLERANCE_M`] of the ring, else its body overlapping it by the least bearing),
/// so a beam drawn up to the face of a column stands as one drawn into it does. A beam that ends on a standing
/// beam stands through it, unless that beam also ends on it: two beams that end in each other meet
/// at a corner, where neither rests on the other.
fn grounded(
    beams: &[Beam<'_>],
    fixed: &[&Ring],
    pairs: &[(usize, usize)],
    ends: &[(bool, bool)],
) -> Result<Vec<bool>, String> {
    let mut grounded = Vec::with_capacity(beams.len());
    for beam in beams {
        let axis = connect::pieces(&beam.member.path, beam.member.closed);
        grounded.push(fixed.iter().any(|ring| {
            connect::bearing(&axis, beam.member.closed, &beam.body, std::slice::from_ref(*ring), None).is_some()
        }));
    }
    for _ in 0..beams.len() {
        let mut changed = false;
        for (&(first, second), &(first_end, second_end)) in pairs.iter().zip(ends) {
            for (x, y, x_end, y_end) in [(first, second, first_end, second_end), (second, first, second_end, first_end)] {
                if !grounded[x] && grounded[y] && x_end && !y_end {
                    grounded[x] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    Ok(grounded)
}

/// For each beam, the beams that cut it: those it rests on at a crossing or a T. Two beams whose
/// bodies overlap are ordered by [`end_on`] (a beam that ends on the other rests on it), then by
/// [`beam_rank`]; a cycle releases its highest-ranked beam first, so every pair has one
/// supporter. The schedule's cuts and the connection model's supports read this one rule.
///
/// `fixed` are the column and wall rings. Where an end of one beam of a pair rests in the other
/// and exactly one of the two stands on them (see [`grounded`]), the standing beam carries the
/// other even when it is the one that ends: a cantilever rooted on a column carries the edge beam
/// across its tip that stands on nothing else. Where both or neither stand, and where two beams
/// cross with no end in each other, the rule above holds unchanged.
///
/// The overlap of a pair is measured on the bodies' union ([`difference`]); two bodies that butt along a face (two beams
/// ending face to face, the edges equal but for a few micrometres) can pinch that union, and then the quads are measured
/// one against the other ([`convex_overlap`]). A pair that cannot be measured either way is `unmeasured` when the caller
/// takes notes (the pair is named, taken as not overlapping, and the work goes on), else a refusal naming the pair.
pub(super) fn beam_supporters(
    beams: &[Beam<'_>],
    fixed: &[&Ring],
    mut unmeasured: Option<&mut Vec<String>>,
) -> Result<Vec<Vec<usize>>, String> {
    let mut supporters = vec![Vec::new(); beams.len()];
    let mut overlaps = Vec::new();
    let mut ends = Vec::new();
    for first in 0..beams.len() {
        for second in (first + 1)..beams.len() {
            let (a, b) = (&beams[first], &beams[second]);
            let overlap = if a.body.iter().any(|qa| b.body.iter().any(|qb| qa.meets(qb))) {
                match body_overlap(a, b) {
                    Ok(area) => area,
                    Err(reason) => match unmeasured.as_deref_mut() {
                        Some(notes) => {
                            notes.push(format!(
                                "Beams {} and {}: where their bodies meet the overlap cannot be measured ({reason}); they are taken as not overlapping.",
                                model::tag(a.member.handle),
                                model::tag(b.member.handle)
                            ));
                            0.0
                        }
                        None => return Err(reason),
                    },
                }
            } else {
                0.0
            };
            if overlap > COINCIDENCE_M * COINCIDENCE_M {
                overlaps.push((first, second));
                ends.push((end_on(a, b), end_on(b, a)));
            } else {
                // The bodies share no area: an end drawn up to the face of a beam that passes rests on it.
                let reach = (end_drawn_to(a, b), end_drawn_to(b, a));
                if reach.0 || reach.1 {
                    overlaps.push((first, second));
                    ends.push(reach);
                }
            }
        }
    }
    let grounded = grounded(beams, fixed, &overlaps, &ends)?;
    for (&(first, second), &(a_end, b_end)) in overlaps.iter().zip(&ends) {
        let (a, b) = (&beams[first], &beams[second]);
        // A grounded beam carries one that stands on nothing else, whichever of the two ends;
        // a crossing with no end in the other keeps the rank.
        let a_supports = match (a_end, b_end, grounded[first], grounded[second]) {
            (true, false, true, false) => true,
            (false, true, false, true) => false,
            (true, true, true, false) => true,
            (true, true, false, true) => false,
            (true, false, ..) => false,
            (false, true, ..) => true,
            _ => beam_rank(a, b).is_gt(),
        };
        if a_supports {
            supporters[second].push(first);
        } else {
            supporters[first].push(second);
        }
    }
    let mut owned = vec![Vec::new(); beams.len()];
    for (index, supports) in supporters.iter().enumerate() {
        for support in supports {
            owned[*support].push(index);
        }
    }
    let mut incoming: Vec<_> = supporters.iter().map(Vec::len).collect();
    let mut remaining = vec![true; beams.len()];
    let mut order = vec![0; beams.len()];
    let mut position = 0;
    // Kahn's order keeps every acyclic pair relation. A cycle releases its
    // highest-ranked remaining beam before assigning any overlaps to cuts.
    while let Some(next) = (0..beams.len())
        .find(|index| remaining[*index] && incoming[*index] == 0)
        .or_else(|| {
            (0..beams.len())
                .filter(|index| remaining[*index])
                .max_by(|first, other| beam_rank(&beams[*first], &beams[*other]))
        })
    {
        order[next] = position;
        position += 1;
        remaining[next] = false;
        for index in &owned[next] {
            if remaining[*index] {
                incoming[*index] -= 1;
            }
        }
    }
    for supports in &mut supporters {
        supports.clear();
    }
    for (first, second) in overlaps {
        if order[first] < order[second] {
            supporters[second].push(first);
        } else {
            supporters[first].push(second);
        }
    }
    Ok(supporters)
}

/// Reads the source drawing without changing it. Any refusal leaves no quantities.
///
/// A drawing with a floors table gives each column the height of the floor it stands on;
/// `floor_height_m` is the height of a column outside every floor, and of every column when
/// the drawing has no floors table.
pub fn build(doc: &CadDocument, floor_height_m: f64) -> Result<Schedule, Vec<String>> {
    build_with(doc, Some(floor_height_m))
}

/// [`build`] where the request may give no height. With a floors table that is complete: a
/// column outside every floor is left out and named in the notices, never given a guessed
/// height. With no floors table a height is required.
pub fn build_with(doc: &CadDocument, floor_height_m: Option<f64>) -> Result<Schedule, Vec<String>> {
    let model = Model::read(doc).map_err(|error| vec![error.to_string()])?;
    if !model.unsupported.is_empty() {
        return Err(model.unsupported);
    }
    let open: Vec<_> = model.areas.iter().filter(|area| area.open && matches!(area.kind, Kind::Slab | Kind::Opening))
        .map(|area| format!("{} {} is not exported (unsupported: its boundary is open, its last vertex is not its first)",
            area.kind.label(), model::tag(area.handle))).collect();
    if !open.is_empty() {
        return Err(open);
    }
    if !model.areas.iter().any(|area| area.kind == Kind::Column)
        && !model.members.iter().any(|member| member.kind == Kind::Beam)
    {
        return Err(vec![if model.inserts > 0 {
            "No columns or beams to schedule (objects inside blocks or xrefs are not read)."
        } else {
            "No columns or beams to schedule."
        }
        .to_owned()]);
    }
    build_model(doc, &model, floor_height_m).map_err(|reason| vec![reason])
}

/// The centre of a plan outline, the point connect.rs puts an element on a floor by
/// (`connect::centroid`: the area centroid, the mean of the points for a degenerate ring).
fn plan_centre(points: &[[f64; 2]]) -> [f64; 2] {
    let count = points.len().max(1) as f64;
    let mean = [
        points.iter().map(|p| p[0]).sum::<f64>() / count,
        points.iter().map(|p| p[1]).sum::<f64>() / count,
    ];
    let (mut twice_area, mut x, mut y) = (0.0, 0.0, 0.0);
    for (index, p) in points.iter().enumerate() {
        let q = points[(index + 1) % points.len()];
        let cross = p[0] * q[1] - q[0] * p[1];
        twice_area += cross;
        x += (p[0] + q[0]) * cross;
        y += (p[1] + q[1]) * cross;
    }
    if twice_area.abs() < 1.0e-9 {
        mean
    } else {
        [x / (3.0 * twice_area), y / (3.0 * twice_area)]
    }
}

fn build_model(
    doc: &CadDocument,
    model: &Model,
    floor_height_m: Option<f64>,
) -> Result<Schedule, String> {
    // The floors in metres, lowest first, as connect.rs reads them; none when the drawing has
    // no table or an empty one.
    let floors = super::floors::read(doc)?
        .map(|table| table.placed(model.metres_per_unit))
        .unwrap_or_default();
    if floors.is_empty() && floor_height_m.is_none() {
        return Err(
            "The drawing has no floors table, so the floor height is needed (more than 0 and at most 20 m)."
                .to_owned(),
        );
    }
    let mut slabs = Slabs {
        groups: Vec::new(),
        openings: Vec::new(),
    };
    let mut columns = Vec::new();
    for area in &model.areas {
        let ring = Ring::new(area.points.clone(), area.kind, area.handle).map_err(|error| {
            format!("{} {}: {error}", area.kind.label(), model::tag(area.handle))
        })?;
        match area.kind {
            Kind::Opening => slabs.openings.push(ring),
            Kind::Slab => {
                let StructKind::Slab { thickness_cm, .. } = record(doc, area.handle)? else {
                    return Err(StructError::Malformed.to_string());
                };
                let thickness = thickness_cm / 100.0;
                if let Some(group) = slabs.groups.iter_mut().find(|group| group.0 == thickness) {
                    group.1.push(ring);
                } else {
                    slabs.groups.push((thickness, vec![ring]));
                }
            }
            Kind::Column => columns.push((area.handle, vec![ring])),
            _ => {}
        }
    }
    slabs.groups.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (beams, walls) = read_members(doc, model)?;
    let fixed: Vec<_> = columns
        .iter()
        .flat_map(|(_, rings)| rings)
        .chain(walls.iter().flat_map(|wall| wall.body.iter()))
        .collect();
    let supporters = beam_supporters(&beams, &fixed, None)?;
    let mut schedule = Schedule {
        floor_height_m: floor_height_m.unwrap_or(0.0),
        heights_m: Vec::new(),
        columns: Vec::new(),
        beams: Vec::new(),
        notices: Vec::new(),
    };
    // Columns outside every floor's boundary: given the request's height, or left out.
    let mut outside: Vec<String> = Vec::new();
    for (handle, outline) in &columns {
        let StructKind::Column {
            width_cm,
            depth_cm,
            state,
            rebar,
        } = record(doc, *handle)?
        else {
            return Err(StructError::Malformed.to_string());
        };
        let (width_cm, depth_cm) = (width_cm.min(depth_cm), width_cm.max(depth_cm));
        // The column stands on the floor whose boundary holds its centre (connect.rs's rule).
        let height_m = if floors.is_empty() {
            floor_height_m
        } else {
            let centre = plan_centre(&outline[0].points);
            let own = floors.iter().find(|floor| floor.contains(centre));
            if own.is_none() {
                outside.push(model::tag(*handle));
            }
            own.map(|floor| floor.height).or(floor_height_m)
        };
        let Some(height_m) = height_m else {
            continue;
        };
        if !schedule.heights_m.iter().any(|known| (known - height_m).abs() < 1.0e-9) {
            schedule.heights_m.push(height_m);
        }
        let volume_m3 = finite(
            height_m * difference(outline, &[])?
                - slabs.deduction(outline, &[], height_m)?,
        )?;
        let index = schedule.columns.iter().position(|row| {
            row.width_cm == width_cm
                && row.depth_cm == depth_cm
                && row.state == state.label()
                && row.rebar == rebar
        });
        let index = index.unwrap_or_else(|| {
            schedule.columns.push(ColumnType {
                mark: String::new(),
                width_cm,
                depth_cm,
                state: state.label().to_owned(),
                count: 0,
                volume_m3: 0.0,
                objects: Vec::new(),
                rebar,
            });
            schedule.columns.len() - 1
        });
        let row = &mut schedule.columns[index];
        row.count += 1;
        row.volume_m3 = finite(row.volume_m3 + volume_m3)?;
        row.objects.push(ColumnObject {
            handle: model::tag(*handle),
            volume_m3,
        });
    }
    schedule.heights_m.sort_by(f64::total_cmp);
    if !floors.is_empty() {
        schedule.notices.push(format!(
            "Column heights from the floors table: {}.",
            floors
                .iter()
                .map(|floor| format!("{} {:.2} m", floor.name, floor.height))
                .collect::<Vec<_>>()
                .join(", ")
        ));
    }
    if !outside.is_empty() {
        let plural = if outside.len() == 1 { "" } else { "s" };
        schedule.notices.push(match floor_height_m {
            Some(height) => format!(
                "{} column{plural} outside every floor's boundary take the floor height {height:.2} m: {}.",
                outside.len(),
                outside.join(", ")
            ),
            None => format!(
                "{} column{plural} outside every floor's boundary and no floor height given: left out of the schedule: {}.",
                outside.len(),
                outside.join(", ")
            ),
        });
    }
    // The kind, upper height and bars of each beam row, in step with `schedule.beams`.
    let mut row_keys: Vec<(BeamKind, f64, Option<super::rebar::BeamBars>)> = Vec::new();
    for (index, beam) in beams.iter().enumerate() {
        let mut cuts = fixed.clone();
        for support in &supporters[index] {
            cuts.extend(beams[*support].body.iter());
        }
        let area = difference(&beam.body, &cuts)?;
        let clear_length_m = finite(area / (beam.width_cm / 100.0))?;
        let depth = beam.depth_cm / 100.0;
        // A slab takes concrete only from the part of the beam below the slab top: the whole
        // depth for every kind but an inverted beam, whose upper part (0 for the others) stands
        // above the slab, so the slab thickness is capped at depth minus upper.
        let below_slab_top = (beam.depth_cm - beam.upper_cm) / 100.0;
        let volume_m3 = finite(
            depth * area - slabs.deduction(&beam.body, &cuts, below_slab_top)?,
        )?;
        // A row is a section, a kind, for an inverted beam an upper height, and the bars: two
        // inverted beams of one section with different uppers are two rows, and so are two
        // beams of one section with different bars (two types, two marks).
        let row_index = schedule.beams.iter().zip(&row_keys).position(|(row, key)| {
            row.width_cm == beam.width_cm
                && row.depth_cm == beam.depth_cm
                && *key == (beam.kind, beam.upper_cm, beam.rebar)
        });
        let row_index = row_index.unwrap_or_else(|| {
            row_keys.push((beam.kind, beam.upper_cm, beam.rebar));
            schedule.beams.push(BeamType {
                mark: String::new(),
                width_cm: beam.width_cm,
                depth_cm: beam.depth_cm,
                kind: match beam.kind {
                    BeamKind::Inverted => format!(
                        "{} (upper {})",
                        beam.kind.label(),
                        size_text(beam.upper_cm)
                    ),
                    kind => kind.label().to_owned(),
                },
                count: 0,
                clear_length_m: 0.0,
                volume_m3: 0.0,
                objects: Vec::new(),
                rebar: beam.rebar,
            });
            schedule.beams.len() - 1
        });
        let row = &mut schedule.beams[row_index];
        row.count += 1;
        row.clear_length_m = finite(row.clear_length_m + clear_length_m)?;
        row.volume_m3 = finite(row.volume_m3 + volume_m3)?;
        row.objects.push(BeamObject {
            handle: model::tag(beam.member.handle),
            clear_length_m,
            volume_m3,
        });
    }
    schedule.columns.sort_by(|a, b| {
        a.width_cm
            .total_cmp(&b.width_cm)
            .then(a.depth_cm.total_cmp(&b.depth_cm))
            .then_with(|| {
                ColumnState::ALL
                    .iter()
                    .position(|s| s.label() == a.state)
                    .cmp(&ColumnState::ALL.iter().position(|s| s.label() == b.state))
            })
    });
    // Rows in section order, then kind order, then upper height, then bars (none first).
    let mut order: Vec<usize> = (0..schedule.beams.len()).collect();
    order.sort_by(|&a, &b| {
        let (first, second) = (&schedule.beams[a], &schedule.beams[b]);
        let (first_key, second_key) = (&row_keys[a], &row_keys[b]);
        first
            .width_cm
            .total_cmp(&second.width_cm)
            .then(first.depth_cm.total_cmp(&second.depth_cm))
            .then_with(|| {
                BeamKind::ALL
                    .iter()
                    .position(|k| *k == first_key.0)
                    .cmp(&BeamKind::ALL.iter().position(|k| *k == second_key.0))
            })
            .then(first_key.1.total_cmp(&second_key.1))
            .then(first_key.2.cmp(&second_key.2))
    });
    let mut rows: Vec<Option<BeamType>> = std::mem::take(&mut schedule.beams)
        .into_iter()
        .map(Some)
        .collect();
    // The kind and upper height of each row, in the new row order; the mark catalogue reads the
    // bars from the row itself.
    let beam_keys: Vec<(BeamKind, f64)> = order
        .iter()
        .map(|&index| (row_keys[index].0, row_keys[index].1))
        .collect();
    schedule.beams = order.into_iter().filter_map(|index| rows[index].take()).collect();
    for (index, row) in schedule.columns.iter_mut().enumerate() {
        row.mark = format!("C{}", index + 1);
    }
    for (index, row) in schedule.beams.iter_mut().enumerate() {
        row.mark = format!("B{}", index + 1);
    }
    // A beam of unknown depth (`record::UNKNOWN_DEPTH_CM`) is listed with its depth as `?`; its concrete is not known, so the
    // volume of its row is short by it.
    let unknown: usize = schedule.beams.iter().filter(|row| !super::depth_known(row.depth_cm)).map(|row| row.count).sum();
    if unknown > 0 {
        schedule.notices.push(format!(
            "{unknown} beam(s) have an unknown depth: their concrete is not counted (Properties, Depth)."
        ));
    }
    // A drawing with a mark catalogue shows the stored marks instead of the positional
    // ones above; one with none keeps the positional marks.
    match marks::read(doc) {
        Ok(Some(catalogue)) => marks::apply_to_schedule(&catalogue, &mut schedule, &beam_keys),
        Ok(None) => {}
        Err(reason) => schedule
            .notices
            .push(format!("{reason} The schedule is numbered by position.")),
    }
    schedule
        .columns
        .iter()
        .try_fold(0.0, |sum, row| finite(sum + row.volume_m3))?;
    schedule
        .beams
        .iter()
        .try_fold(0.0, |sum, row| finite(sum + row.clear_length_m))?;
    schedule
        .beams
        .iter()
        .try_fold(0.0, |sum, row| finite(sum + row.volume_m3))?;
    if model.inserts > 0 {
        let plural = if model.inserts == 1 { "" } else { "s" };
        schedule.notices.push(format!("Objects inside {} block insert{plural} (blocks or xrefs) are not read and not counted.", model.inserts));
    }
    Ok(schedule)
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use crate::structural::model::test_support::{metre_doc, mline, place, polyline};
    use crate::structural::SlabType;

    pub(crate) fn column(
        doc: &mut CadDocument,
        centre: [f64; 2],
        width: f64,
        depth: f64,
        state: ColumnState,
    ) {
        let (x, y) = (centre[0], centre[1]);
        let (w, d) = (width / 200.0, depth / 200.0);
        let handle = polyline(
            doc,
            &[
                [x - w, y - d],
                [x + w, y - d],
                [x + w, y + d],
                [x - w, y + d],
            ],
            true,
        );
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Column {
                width_cm: width,
                depth_cm: depth,
                state,
                rebar: None,
            }),
        );
    }

    pub(crate) fn beam(
        doc: &mut CadDocument,
        path: &[[f64; 2]],
        width: f64,
        depth: f64,
        kind: BeamKind,
    ) -> Handle {
        let handle = mline(doc, path, false);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Beam {
                width_cm: width,
                depth_cm: depth,
                kind,
                upper_cm: if kind == BeamKind::Inverted {
                    crate::structural::DEFAULT_INVERTED_UPPER_CM.min(depth)
                } else {
                    0.0
                },
                rebar: None,
            }),
        );
        handle
    }

    /// A wall of `thickness` cm and `state` along the open centreline `path`.
    pub(crate) fn wall(
        doc: &mut CadDocument,
        path: &[[f64; 2]],
        thickness: f64,
        state: ColumnState,
    ) -> Handle {
        let handle = polyline(doc, path, false);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Wall {
                thickness_cm: thickness,
                state,
            }),
        );
        handle
    }

    /// An inverted beam with its upper height.
    pub(crate) fn inverted_beam(
        doc: &mut CadDocument,
        path: &[[f64; 2]],
        width: f64,
        depth: f64,
        upper: f64,
    ) -> Handle {
        let handle = mline(doc, path, false);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Beam {
                width_cm: width,
                depth_cm: depth,
                kind: BeamKind::Inverted,
                upper_cm: upper,
                rebar: None,
            }),
        );
        handle
    }

    pub(crate) fn slab(doc: &mut CadDocument, points: &[[f64; 2]], thickness: f64) -> Handle {
        let handle = polyline(doc, points, true);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::Solid,
                thickness_cm: thickness,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            }),
        );
        handle
    }

    pub(crate) fn span_drawing(slab_bottom: f64) -> CadDocument {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [5.30, 0.0], 30.0, 30.0, ColumnState::Continuous);
        beam(
            &mut doc,
            &[[0.0, 0.0], [5.30, 0.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        slab(
            &mut doc,
            &[
                [-1.0, slab_bottom],
                [6.0, slab_bottom],
                [6.0, 1.0],
                [-1.0, 1.0],
            ],
            12.0,
        );
        doc
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use crate::structural::model::test_support::{line, metre_doc, place, polyline};

    fn close(actual: f64, expected: f64) {
        assert!(
            (actual - expected).abs() <= COINCIDENCE_M,
            "{actual} != {expected}"
        );
    }

    #[test]
    fn rotated_sections_and_states_have_two_column_marks() {
        let mut doc = metre_doc();
        for (centre, width, depth, state) in [
            ([0.0, 0.0], 30.0, 60.0, ColumnState::Continuous),
            ([2.0, 0.0], 30.0, 60.0, ColumnState::Continuous),
            ([4.0, 0.0], 60.0, 30.0, ColumnState::Continuous),
            ([6.0, 0.0], 30.0, 60.0, ColumnState::Planted),
        ] {
            column(&mut doc, centre, width, depth, state);
        }
        let schedule = build(&doc, 3.20).unwrap();
        assert_eq!(schedule.columns.len(), 2);
        assert_eq!(
            (&*schedule.columns[0].mark, schedule.columns[0].count),
            ("C1", 3)
        );
        assert_eq!(
            (&*schedule.columns[1].mark, schedule.columns[1].count),
            ("C2", 1)
        );
        assert_eq!(schedule.columns[0].state, "Continuous");
        assert_eq!(schedule.columns[1].state, "Planted");
        // Each outline is .30*.60=.18 m2; .18*3.20=.576 m3.
        // Three Continuous instances therefore have 3*.576=1.728 m3.
        close(schedule.columns[0].volume_m3, 1.728);
        close(schedule.columns[1].volume_m3, 0.576);
        assert!(schedule.columns[0]
            .objects
            .iter()
            .all(|object| (object.volume_m3 - 0.576).abs() <= COINCIDENCE_M));
    }

    /// A 30x60 column at x = 0 on a 3.5 m floor `GF` and one at x = 30 on a 3.2 m floor `1F`
    /// (side by side in the plan), with the floors table in the drawing.
    fn two_floor_drawing() -> CadDocument {
        use crate::structural::floors::{self, tests::floor, Floors};
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        for x in [0.0, 30.0] {
            column(&mut doc, [x, 0.0], 30.0, 60.0, ColumnState::Continuous);
        }
        let table = Floors {
            founding: None,
            neck_top: None,
            foundation: None,
            floors: vec![floor("GF", 0.0, 3.5, 0.0, 20.0), floor("1F", 3.2, 3.2, 30.0, 50.0)],
        };
        floors::write(&mut doc, &table).expect("the floors table is stored");
        doc
    }

    #[test]
    fn each_column_takes_the_height_of_the_floor_it_stands_on() {
        // Drafting quantity, no ACI 318-25 clause. .30*.60 = .18 m2: GF .18*3.5 = .63 m3,
        // 1F .18*3.2 = .576 m3; one section, so one row of two columns holding both.
        let doc = two_floor_drawing();
        // The request's height (9 m) is ignored for columns inside a floor; none is needed.
        for schedule in [build(&doc, 9.0).unwrap(), build_with(&doc, None).unwrap()] {
            assert_eq!(schedule.columns.len(), 1);
            assert_eq!(schedule.columns[0].count, 2);
            let mut volumes: Vec<f64> =
                schedule.columns[0].objects.iter().map(|object| object.volume_m3).collect();
            volumes.sort_by(f64::total_cmp);
            close(volumes[0], 0.576);
            close(volumes[1], 0.63);
            close(schedule.columns[0].volume_m3, 1.206);
            assert_eq!(schedule.heights_m, [3.2, 3.5]);
            let [columns, _] = schedule.tables(1.0, (0.06, 0.06));
            assert_eq!(columns.title, "COLUMN SCHEDULE (heights per floor)");
            assert!(
                schedule.notices.iter().any(|note| note.contains("GF 3.50 m, 1F 3.20 m")),
                "{:?}",
                schedule.notices
            );
        }
    }

    #[test]
    fn a_column_outside_every_floor_takes_the_given_height_or_is_left_out_and_named() {
        let mut doc = two_floor_drawing();
        column(&mut doc, [60.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        // With a height: .18*2.5 = .45 m3 more, and the notice names the column.
        let given = build(&doc, 2.5).unwrap();
        assert_eq!(given.columns[0].count, 3);
        close(given.columns[0].volume_m3, 1.206 + 0.45);
        assert!(given.notices.iter().any(|note| note.contains("take the floor height 2.50 m")));
        // Without one: not scheduled with a guessed height, and the notice says so.
        let none = build_with(&doc, None).unwrap();
        assert_eq!(none.columns[0].count, 2);
        close(none.columns[0].volume_m3, 1.206);
        assert!(none.notices.iter().any(|note| note.contains("left out of the schedule")));
        // No floors table and no height: nothing to measure by.
        let mut bare = metre_doc();
        column(&mut bare, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        let refused = build_with(&bare, None).unwrap_err();
        assert!(refused[0].contains("no floors table"), "{refused:?}");
    }

    #[test]
    fn full_slab_and_column_faces_give_five_metres_and_point_six_cubic_metres() {
        let schedule = build(&span_drawing(-1.0), 3.20).unwrap();
        let beam = &schedule.beams[0];
        // Clear span = 5.30-.15-.15=5; concrete = .25*(.60-.12)*5=.60.
        close(beam.clear_length_m, 5.00);
        close(beam.volume_m3, 0.60);
        close(beam.objects[0].clear_length_m, 5.00);
        close(beam.objects[0].volume_m3, 0.60);
    }

    #[test]
    fn an_edge_beam_deducts_slab_from_only_its_inner_half() {
        let schedule = build(&span_drawing(0.0), 3.20).unwrap();
        // Each half is .125 m wide: (.125*.48+.125*.60)*5=.675 m3.
        close(schedule.beams[0].clear_length_m, 5.00);
        close(schedule.beams[0].volume_m3, 0.675);
    }

    #[test]
    fn an_opening_beside_a_beam_restores_full_depth_under_the_opening() {
        let mut doc = span_drawing(-1.0);
        let handle = polyline(
            &mut doc,
            &[[1.0, 0.0], [3.0, 0.0], [3.0, 1.0], [1.0, 1.0]],
            true,
        );
        place(&mut doc, handle, &StructRecord::Object(StructKind::Opening));
        // The opening covers 2*.125=.25 m2 of beam, restoring .25*.12=.03 m3.
        close(build(&doc, 3.20).unwrap().beams[0].volume_m3, 0.63);
    }

    #[test]
    fn a_secondary_beam_stops_at_the_main_beam_face() {
        let mut doc = metre_doc();
        beam(
            &mut doc,
            &[[0.0, 0.0], [5.0, 0.0]],
            40.0,
            70.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[2.5, 0.0], [2.5, 3.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let schedule = build(&doc, 3.20).unwrap();
        // The secondary loses half the main width: 3-.40/2=2.8 m.
        // Its volume is .25*.60*2.8=.42; the main retains .40*.70*5=1.4.
        close(schedule.beams[0].clear_length_m, 2.8);
        close(schedule.beams[0].volume_m3, 0.42);
        close(schedule.beams[1].clear_length_m, 5.0);
        close(schedule.beams[1].volume_m3, 1.4);
    }

    #[test]
    fn a_crossing_overlap_belongs_to_the_deeper_beam() {
        let mut doc = metre_doc();
        beam(
            &mut doc,
            &[[-2.0, 0.0], [2.0, 0.0]],
            30.0,
            70.0,
            BeamKind::Dropped,
        );
        beam(
            &mut doc,
            &[[0.0, -2.0], [0.0, 2.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let schedule = build(&doc, 3.20).unwrap();
        // The shallow beam loses .30 m: .25*.60*(4-.30)=.555 m3.
        // The deep beam keeps its whole length: .30*.70*4=.84 m3.
        close(schedule.beams[0].clear_length_m, 3.7);
        close(schedule.beams[0].volume_m3, 0.555);
        close(schedule.beams[1].clear_length_m, 4.0);
        close(schedule.beams[1].volume_m3, 0.84);
    }

    #[test]
    fn a_beam_stops_at_a_wall_face() {
        let mut doc = metre_doc();
        let wall = line(&mut doc, [0.0, -2.0], [0.0, 2.0]);
        place(
            &mut doc,
            wall,
            &StructRecord::Object(StructKind::Wall {
                thickness_cm: 30.0,
                state: ColumnState::Continuous,
            }),
        );
        beam(
            &mut doc,
            &[[0.0, 0.0], [3.0, 0.0]],
            25.0,
            60.0,
            BeamKind::Dropped,
        );
        let schedule = build(&doc, 3.20).unwrap();
        // Clear length = 3-.30/2=2.85; volume=.25*.60*2.85=.4275.
        close(schedule.beams[0].clear_length_m, 2.85);
        close(schedule.beams[0].volume_m3, 0.4275);
    }

    #[test]
    fn a_beam_face_a_few_micrometres_off_a_column_face_still_stops_at_the_column() {
        // Drawn by hand, the beam's lower face runs 7 micrometres below the column's lower face where it reaches the
        // column. The remnant left under the column, 7 micrometres thin, is the beam's concrete, never a refusal.
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.2], 20.0, 60.0, ColumnState::Continuous);
        beam(
            &mut doc,
            &[[2.6, 0.0], [0.0, -7.0e-6]],
            20.0,
            60.0,
            BeamKind::Dropped,
        );
        let schedule = build(&doc, 3.20).unwrap();
        // Clear of the column face at x = 0.10: 2.6 - 0.1 = 2.5 m.
        assert!((schedule.beams[0].clear_length_m - 2.5).abs() < 1.0e-4);
    }

    #[test]
    fn a_column_under_a_slab_corner_deducts_only_the_covered_quarter() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        slab(
            &mut doc,
            &[[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]],
            12.0,
        );
        // Area=.30*.60=.18, covered quarter=.045.
        // Concrete=3.20*.18-.12*.045=.576-.0054=.5706.
        close(build(&doc, 3.20).unwrap().columns[0].volume_m3, 0.5706);
    }

    #[test]
    fn slabs_meeting_at_a_beam_centreline_deduct_their_own_thicknesses() {
        let mut doc = span_drawing(0.0);
        slab(
            &mut doc,
            &[[-1.0, -1.0], [6.0, -1.0], [6.0, 0.0], [-1.0, 0.0]],
            15.0,
        );
        // Each half has area .125*5=.625: .625*(.60-.12)+.625*(.60-.15)=.58125.
        close(build(&doc, 3.20).unwrap().beams[0].volume_m3, 0.58125);
    }

    #[test]
    fn a_hidden_beam_at_slab_depth_keeps_its_length_and_has_zero_volume() {
        let mut doc = span_drawing(-1.0);
        let handle = Model::read(&doc).unwrap().members[0].handle;
        StructRecord::Object(StructKind::Beam {
            width_cm: 25.0,
            depth_cm: 12.0,
            kind: BeamKind::Hidden,
            upper_cm: 0.0,
            rebar: None,
        })
        .write(&mut doc, handle)
        .unwrap();
        let schedule = build(&doc, 3.20).unwrap();
        // The cap makes the effective depth .12-min(.12,.12)=0, over the same 5 m span.
        close(schedule.beams[0].volume_m3, 0.0);
        close(schedule.beams[0].clear_length_m, 5.0);
        assert_eq!(schedule.beams[0].kind, "Hidden");
    }

    #[test]
    fn inverted_beams_of_one_section_make_one_row_per_upper_height_and_a_rib_has_its_own_row() {
        let mut doc = metre_doc();
        inverted_beam(&mut doc, &[[0.0, 0.0], [5.0, 0.0]], 25.0, 80.0, 40.0);
        inverted_beam(&mut doc, &[[0.0, 2.0], [5.0, 2.0]], 25.0, 80.0, 50.0);
        inverted_beam(&mut doc, &[[0.0, 4.0], [5.0, 4.0]], 25.0, 80.0, 40.0);
        beam(
            &mut doc,
            &[[0.0, 6.0], [5.0, 6.0]],
            35.0,
            40.0,
            BeamKind::RibUnderWall,
        );
        let schedule = build(&doc, 3.20).unwrap();
        assert_eq!(
            schedule
                .beams
                .iter()
                .map(|row| (&*row.mark, row.width_cm, row.depth_cm, &*row.kind, row.count))
                .collect::<Vec<_>>(),
            vec![
                ("B1", 25.0, 80.0, "Inverted (upper 40)", 2),
                ("B2", 25.0, 80.0, "Inverted (upper 50)", 1),
                ("B3", 35.0, 40.0, "RibUnderWall", 1),
            ]
        );
        // The volume is the same section times clear length for every kind: the upper
        // height changes no quantity. .25 x .80 x 5 m is 1 m3 a beam.
        close(schedule.beams[0].volume_m3, 2.0);
        close(schedule.beams[1].volume_m3, 1.0);
        close(schedule.beams[2].clear_length_m, 5.0);
        close(schedule.beams[2].volume_m3, 0.35 * 0.40 * 5.0);
    }

    #[test]
    fn an_inverted_beam_loses_slab_concrete_only_from_the_part_below_the_slab_top() {
        // A 12 cm slab covers both beams over their whole 5 m length (area .25 x 5 = 1.25 m2).
        let mut doc = metre_doc();
        slab(
            &mut doc,
            &[[-1.0, -1.0], [6.0, -1.0], [6.0, 1.0], [-1.0, 1.0]],
            12.0,
        );
        // 25x30, upper 30: all of it stands above the slab, nothing below: .25 x .30 x 5 = .375.
        inverted_beam(&mut doc, &[[0.0, 0.0], [5.0, 0.0]], 25.0, 30.0, 30.0);
        close(build(&doc, 3.20).unwrap().beams[0].volume_m3, 0.375);
        // 25x60, upper 50: 10 cm below the slab top, under a 12 cm slab, so 10 cm is deducted:
        // 1.25 x (.60 - .10) = .625.
        let mut doc = metre_doc();
        slab(
            &mut doc,
            &[[-1.0, -1.0], [6.0, -1.0], [6.0, 1.0], [-1.0, 1.0]],
            12.0,
        );
        inverted_beam(&mut doc, &[[0.0, 0.0], [5.0, 0.0]], 25.0, 60.0, 50.0);
        close(build(&doc, 3.20).unwrap().beams[0].volume_m3, 0.625);
        // 25x80, upper 50: 30 cm below, deeper than the slab, so the full 12 cm is deducted:
        // 1.25 x (.80 - .12) = .85.
        let mut doc = metre_doc();
        slab(
            &mut doc,
            &[[-1.0, -1.0], [6.0, -1.0], [6.0, 1.0], [-1.0, 1.0]],
            12.0,
        );
        inverted_beam(&mut doc, &[[0.0, 0.0], [5.0, 0.0]], 25.0, 80.0, 50.0);
        close(build(&doc, 3.20).unwrap().beams[0].volume_m3, 0.85);
    }

    #[test]
    fn unsupported_open_and_empty_drawings_are_refused() {
        let mut doc = span_drawing(-1.0);
        let handle = Model::read(&doc)
            .unwrap()
            .areas
            .iter()
            .find(|area| area.kind == Kind::Slab)
            .unwrap()
            .handle;
        if let Some(codec::EntityType::LwPolyline(poly)) = doc.get_entity_mut(handle) {
            poly.vertices[0].bulge = 0.5;
        }
        let model = Model::read(&doc).unwrap();
        assert!(!model.unsupported.is_empty());
        assert_eq!(build(&doc, 3.20).unwrap_err(), model.unsupported);
        if let Some(codec::EntityType::LwPolyline(poly)) = doc.get_entity_mut(handle) {
            poly.vertices[0].bulge = 0.0;
            poly.is_closed = false;
        }
        assert!(build(&doc, 3.20).unwrap_err()[0].contains("boundary is open"));
        let mut empty = metre_doc();
        assert_eq!(
            build(&empty, 3.20).unwrap_err(),
            ["No columns or beams to schedule."]
        );
        empty.header.insertion_units = 0;
        assert_eq!(
            build(&empty, 3.20).unwrap_err(),
            [StructError::UnitlessDrawing.to_string()]
        );

        let mut doc = span_drawing(-1.0);
        let mut insert = doc
            .model_space_entities()
            .find(|entity| matches!(entity, codec::EntityType::Insert(_)))
            .unwrap()
            .clone();
        insert.common_mut().handle = Handle::NULL;
        insert.common_mut().extended_data.clear();
        doc.add_entity(insert.clone()).unwrap();
        assert_eq!(
            build(&doc, 3.20).unwrap().notices,
            ["Objects inside 1 block insert (blocks or xrefs) are not read and not counted."]
        );
        doc.add_entity(insert).unwrap();
        assert_eq!(
            build(&doc, 3.20).unwrap().notices,
            ["Objects inside 2 block inserts (blocks or xrefs) are not read and not counted."]
        );
        let handles: Vec<_> = doc
            .model_space_entities()
            .filter(|entity| {
                matches!(
                    StructRecord::from_xdata(&entity.common().extended_data),
                    Ok(Some(StructRecord::Object(_)))
                )
            })
            .map(|entity| entity.common().handle)
            .collect();
        for handle in handles {
            doc.remove_entity(handle);
        }
        assert_eq!(
            build(&doc, 3.20).unwrap_err(),
            ["No columns or beams to schedule (objects inside blocks or xrefs are not read)."]
        );
    }

    #[test]
    fn marks_follow_section_then_the_record_choice_order() {
        let mut doc = metre_doc();
        // Reverse insertion order must not determine marks; all four states count.
        for (index, state) in ColumnState::ALL.iter().rev().enumerate() {
            column(&mut doc, [index as f64 * 2.0, 0.0], 30.0, 60.0, *state);
        }
        column(&mut doc, [0.0, 3.0], 25.0, 60.0, ColumnState::Rotated);
        column(&mut doc, [2.0, 3.0], 30.0, 50.0, ColumnState::Rotated);
        for (index, (width, depth, kind)) in [
            (30.0, 60.0, BeamKind::Hidden),
            (30.0, 60.0, BeamKind::Dropped),
            (30.0, 50.0, BeamKind::Hidden),
            (25.0, 60.0, BeamKind::Hidden),
        ]
        .into_iter()
        .enumerate()
        {
            let y = 6.0 + index as f64 * 2.0;
            beam(&mut doc, &[[0.0, y], [5.0, y]], width, depth, kind);
        }
        let schedule = build(&doc, 3.20).unwrap();
        // Two smaller sections precede the four 30x60 states: C1,C2 then C3..C6.
        assert_eq!(
            schedule
                .columns
                .iter()
                .map(|row| (&*row.mark, row.width_cm, row.depth_cm, &*row.state))
                .collect::<Vec<_>>(),
            vec![
                ("C1", 25.0, 60.0, "Rotated"),
                ("C2", 30.0, 50.0, "Rotated"),
                ("C3", 30.0, 60.0, "Continuous"),
                ("C4", 30.0, 60.0, "Stopped"),
                ("C5", 30.0, 60.0, "Planted"),
                ("C6", 30.0, 60.0, "Rotated"),
            ]
        );
        assert_eq!(
            schedule
                .beams
                .iter()
                .map(|row| (&*row.mark, row.width_cm, row.depth_cm, &*row.kind))
                .collect::<Vec<_>>(),
            vec![
                ("B1", 25.0, 60.0, "Hidden"),
                ("B2", 30.0, 50.0, "Hidden"),
                ("B3", 30.0, 60.0, "Dropped"),
                ("B4", 30.0, 60.0, "Hidden"),
            ]
        );
    }

    #[test]
    fn a_self_crossing_slab_refusal_names_the_slab() {
        let mut doc = metre_doc();
        column(&mut doc, [0.0, 0.0], 30.0, 60.0, ColumnState::Continuous);
        // The diagonals from (-1,-1) to (1,1) and (1,-1) to (-1,1)
        // cross at (0,0), within the column's outline.
        let handle = slab(
            &mut doc,
            &[[-1.0, -1.0], [1.0, 1.0], [1.0, -1.0], [-1.0, 1.0]],
            12.0,
        );
        assert_eq!(
            build(&doc, 3.20).unwrap_err(),
            [format!(
                "Slab {}: {}",
                model::tag(handle),
                kernel::geom2d::InsetError::SelfIntersecting
            )]
        );
    }

    #[test]
    fn cyclic_beam_supports_count_the_union_and_each_pair_overlap_once() {
        let mut doc = metre_doc();
        column(&mut doc, [-0.5, 0.0], 30.0, 30.0, ColumnState::Continuous);
        let a = beam(
            &mut doc,
            &[[-1.0, 0.0], [0.3, 0.0]],
            40.0,
            70.0,
            BeamKind::Dropped,
        );
        let b = beam(
            &mut doc,
            &[[0.3, -1.0], [0.3, 0.4]],
            40.0,
            60.0,
            BeamKind::Dropped,
        );
        let c = beam(
            &mut doc,
            &[[0.9, 1.2], [0.0, 0.0]],
            40.0,
            50.0,
            BeamKind::Dropped,
        );
        // A's end is in B only, B's end is in C only, and C's end is in A only:
        // B owns A, C owns B, A owns C. The cycle releases deepest A, then C, B.
        // Body areas: A=1.3*.4=.52, B=1.4*.4=.56, C=1.5*.4=.60 (a 3-4-5 path).
        // AB is [.1,.3] x [-.2,.2], so AB=.2*.4=.08=192/2400.
        // C has rails y=4x/3 +/- 1/3 and its butt is y=-3x/4.
        // Before A's x=.3 end, AC=.1-(.1*(2/15)/2)=7/75=224/2400:
        // .1=.4*.25 is the C strip up to y=.2; the removed triangle ends at x=.4.
        // ABC's lower bound switches at (.16,-.12), giving two trapezoids:
        // .06*(.275+.32)/2 + .14*(.32+2/15)/2 =119/2400.
        // BC adds .2*.2 above ABC and .2*(1/3+1/15)/2 to its right:
        // BC=ABC+.04+.04=311/2400.
        // The column removes .3*.3=.09 from A only, outside all overlaps.
        // Thus Aclear=.52-.09=.43, Cclear=.60-7/75=38/75,
        // Bclear=.56-(192+311-119)/2400=.40.
        // Their sum equals the union less the column:
        // .52+.56+.60-(192+224+311-119)/2400-.09=401/300 m2.
        let clear_area = |schedule: &Schedule, handle: Handle| {
            let handle = model::tag(handle);
            schedule
                .beams
                .iter()
                .find_map(|row| {
                    row.objects
                        .iter()
                        .find(|object| object.handle == handle)
                        .map(|object| object.clear_length_m * row.width_cm / 100.0)
                })
                .expect("the fixture beam is scheduled")
        };
        let schedule = build(&doc, 3.20).unwrap();
        let areas = [
            clear_area(&schedule, a),
            clear_area(&schedule, b),
            clear_area(&schedule, c),
        ];
        close(areas[0], 0.43);
        close(areas[1], 0.40);
        close(areas[2], 38.0 / 75.0);
        close(areas.iter().sum(), 401.0 / 300.0);
        // Each pair also counts its overlap once without the third beam:
        // AB: A stands on the column and B rests on nothing but A's tip, so A carries B and
        // the joint is A's: A=.52-.09=.43, B=.56-.08=.48, union=.91.
        // AC: A=.43, C=.60-7/75=38/75, union=281/300.
        // BC: B=.56-311/2400=1033/2400, C=.60, union=2473/2400.
        for (removed, first, first_area, second, second_area, union) in [
            (c, a, 0.43, b, 0.48, 0.91),
            (b, a, 0.43, c, 38.0 / 75.0, 281.0 / 300.0),
            (a, b, 1033.0 / 2400.0, c, 0.60, 2473.0 / 2400.0),
        ] {
            let mut pair = doc.clone();
            pair.remove_entity(removed)
                .expect("the fixture beam exists");
            let schedule = build(&pair, 3.20).unwrap();
            let first = clear_area(&schedule, first);
            let second = clear_area(&schedule, second);
            close(first, first_area);
            close(second, second_area);
            close(first + second, union);
        }
    }

    #[test]
    fn tables_share_the_specified_text_dimensions_and_offsets() {
        let schedule = build(&span_drawing(-1.0), 3.20).unwrap();
        let [columns, beams] = schedule.tables(1.0, (0.06, 0.06));
        assert_eq!(columns.title, "COLUMN SCHEDULE (floor height 3.20 m)");
        assert_eq!(
            columns.header,
            ["Mark", "Section (cm)", "State", "Count", "Concrete (m3)"]
        );
        // Two .30*.30 columns, each (3.20-.12)*.09=.2772: total .5544 -> .55.
        assert_eq!(
            columns.rows,
            vec![vec!["C1", "30x30", "Continuous", "2", "0.55"]]
        );
        assert_eq!(columns.total, ["Total", "", "", "2", "0.55"]);
        assert_eq!(beams.title, "BEAM SCHEDULE");
        assert_eq!(
            beams.header,
            [
                "Mark",
                "Section (cm)",
                "Kind",
                "Count",
                "Clear length (m)",
                "Concrete (m3)"
            ]
        );
        assert_eq!(
            beams.rows,
            vec![vec!["B1", "25x60", "Dropped", "1", "5.00", "0.60"]]
        );
        assert_eq!(beams.total, ["Total", "", "", "1", "5.00", "0.60"]);
        // Each width is the longest text at .15 per character, plus both .06
        // margins and .08, rounded up to decimetres: 5 characters (Total) .95 ->
        // 1.0, 12 (Section (cm)) 2.0, 10 (Continuous) 1.7, 13 (Concrete (m3))
        // 2.15 -> 2.2, 7 (Dropped) 1.25 -> 1.3, 16 (Clear length (m)) 2.6.
        assert_eq!(columns.column_widths, [1.0, 2.0, 1.7, 1.0, 2.2]);
        assert_eq!(beams.column_widths, [1.0, 2.0, 1.3, 1.0, 2.6, 2.2]);
        // The text and both margins need .15+.12+.08=.35 -> .40, the least.
        assert_eq!(
            (columns.row_height, columns.text_height, columns.offset),
            (0.40, 0.15, [0.0, 0.0])
        );
        assert_eq!((beams.row_height, beams.text_height), (0.40, 0.15));
        // One type row means (2+1+1)*.40=1.60 m; the gap gives -2.00 m.
        assert_eq!(beams.offset, [0.0, -2.0]);
        // A millimetre drawing with 0.06 mm margins: 5 characters .83012 -> .9,
        // 12 1.88012 -> 1.9, 10 1.58012 -> 1.6, 13 2.03012 -> 2.1, 7 1.13012
        // -> 1.2, 16 2.48012 -> 2.5; the row .23012 -> .3, so .4.
        let [columns_mm, beams_mm] = schedule.tables(1000.0, (0.06, 0.06));
        assert_eq!(
            columns_mm.column_widths,
            [900.0, 1900.0, 1600.0, 900.0, 2100.0]
        );
        assert_eq!(
            beams_mm.column_widths,
            [900.0, 1900.0, 1200.0, 900.0, 2500.0, 2100.0]
        );
        assert_eq!(
            (columns_mm.row_height, columns_mm.text_height),
            (400.0, 150.0)
        );
        assert_eq!(beams_mm.offset, [0.0, -2000.0]);
        // A second type of the same section that states its bars: the five bars columns follow
        // Concrete (m3), the type without bars shows "-" in each and the total leaves them empty.
        let bars = crate::structural::rebar::tests::beam_sample();
        let mut barred = schedule.clone();
        let mut second = barred.beams[0].clone();
        second.mark = "B2".to_owned();
        second.rebar = Some(bars);
        barred.beams.push(second);
        let [_, beams] = barred.tables(1.0, (0.06, 0.06));
        assert_eq!(
            beams.header,
            [
                "Mark",
                "Section (cm)",
                "Kind",
                "Count",
                "Clear length (m)",
                "Concrete (m3)",
                "Bottom",
                "Top",
                "Over supports",
                "Side",
                "Stirrups"
            ]
        );
        assert_eq!(beams.rows[0][..6], ["B1", "25x60", "Dropped", "1", "5.00", "0.60"]);
        assert_eq!(beams.rows[0][6..], ["-"; 5]);
        assert_eq!(beams.rows[1][6..], bars.cells());
        assert_eq!(beams.total[6..], [""; 5]);
        assert_eq!(beams.column_widths.len(), 11);
    }

    #[test]
    fn schedule_margins_follow_the_text_height_in_millimetre_centimetre_and_metre_drawings() {
        let schedule = build(&span_drawing(-1.0), 3.20).unwrap();
        for metre in [1000.0, 100.0, 1.0] {
            let margins = cell_margins(metre);
            let [columns, beams] = schedule.tables(metre, margins);
            for table in [&columns, &beams] {
                // About .4 of the text height, both ways, whatever the unit.
                close(table.text_height, 0.15 * metre);
                close(table.margins[0], 0.4 * table.text_height);
                close(table.margins[1], table.margins[0]);
                assert_eq!(table.margins, [margins.0, margins.1]);
                // Rows of .40 m: under three times the text, never metres tall.
                close(table.row_height, 0.40 * metre);
                assert!(table.row_height < 3.0 * table.text_height);
            }
            // The widths of the metre drawing, scaled: 1.0, 2.0, 1.7, 1.0, 2.2.
            for (width, in_metres) in columns.column_widths.iter().zip([1.0, 2.0, 1.7, 1.0, 2.2]) {
                close(*width, in_metres * metre);
            }
            for (width, in_metres) in beams.column_widths.iter().zip([1.0, 2.0, 1.3, 1.0, 2.6, 2.2]) {
                close(*width, in_metres * metre);
            }
            close(-beams.offset[1], 5.0 * 0.40 * metre);
        }
    }

    #[test]
    fn wide_margins_widen_the_columns_and_raise_the_rows() {
        // A table style whose margins are 1.5 units (AutoCAD's millimetre
        // default) in a metre drawing, where the program lets the style
        // decide: each width gains 3.0 m (.75+3.08=3.83 -> 3.9, 1.8+3.08
        // -> 4.9, 1.5+3.08 -> 4.6, 1.95+3.08=5.03 -> 5.1), the row
        // .15+3.0+.08=3.23 -> 3.3.
        let schedule = build(&span_drawing(-1.0), 3.20).unwrap();
        let [columns, beams] = schedule.tables(1.0, (1.5, 1.5));
        assert_eq!(columns.margins, [1.5, 1.5]);
        assert_eq!(columns.column_widths, [3.9, 4.9, 4.6, 3.9, 5.1]);
        assert_eq!((columns.row_height, beams.row_height), (3.3, 3.3));
        // Four rows of 3.3 and the gap of one row.
        close(-beams.offset[1], 5.0 * 3.3);
    }

    #[test]
    fn long_texts_widen_their_columns_and_the_title_always_fits() {
        let mut schedule = build(&span_drawing(-1.0), 20.0).unwrap();
        schedule.columns[0].volume_m3 = 12345678901.234;
        for margins in [(0.0, 0.0), (0.06, 0.06)] {
            let [columns, _] = schedule.tables(1.0, margins);
            // "12345678901.23" (14 characters) is longer than its header (13).
            let room = |chars: f64| chars * 0.15 + 2.0 * margins.0;
            assert_eq!(columns.rows[0][4], "12345678901.23");
            assert!(columns.column_widths[4] >= room(14.0));
            // The longest title, 38 characters, inside the sum of the widths.
            assert_eq!(columns.title.chars().count(), 38);
            assert!(columns.column_widths.iter().sum::<f64>() >= room(38.0));
        }
    }

    #[test]
    fn quantities_that_round_to_zero_never_show_a_minus_sign() {
        assert_eq!(quantity(-0.0), "0.00");
        assert_eq!(quantity(-1e-17), "0.00");
        assert_eq!(quantity(-0.004), "0.00");
        assert_eq!(quantity(0.0), "0.00");
        assert_eq!(quantity(2.8425), "2.84");
        assert_eq!(quantity(-0.01), "-0.01");
        // Beams and no columns: the empty column total, and a beam within the
        // slab measured a rounding error below zero.
        let mut schedule = build(&span_drawing(-1.0), 3.20).unwrap();
        schedule.columns.clear();
        schedule.beams[0].volume_m3 = -1e-17;
        let [columns, beams] = schedule.tables(1.0, (0.06, 0.06));
        assert_eq!(columns.total, ["Total", "", "", "0", "0.00"]);
        assert_eq!(beams.rows[0][5], "0.00");
        assert_eq!(beams.total[5], "0.00");
        assert_eq!(
            schedule.lines()[0],
            "Schedule: 0 columns in 0 types (0.00 m3), 1 beams in 1 types (0.00 m3)."
        );
    }

    /// The Standard table style a new drawing has and makes current.
    fn standard_style(doc: &mut CadDocument) -> &mut codec::objects::TableStyle {
        doc.objects
            .values_mut()
            .find_map(|object| match object {
                codec::objects::ObjectType::TableStyle(style) if style.name == "Standard" => {
                    Some(style)
                }
                _ => None,
            })
            .unwrap()
    }

    /// The cell style of the Standard style's override `index`.
    fn row_style(doc: &mut CadDocument, index: usize) -> &mut codec::objects::TableCellStyleData {
        &mut standard_style(doc).modern_overrides[index].1.cell_style
    }

    /// A named cell style; with margins, its margin flags are set.
    fn cell_style(
        name: &str,
        margins: Option<(f64, f64)>,
    ) -> (i32, codec::objects::NamedTableCellStyle) {
        let mut cell = codec::objects::NamedTableCellStyle {
            name: name.to_owned(),
            ..Default::default()
        };
        if let Some((horizontal, vertical)) = margins {
            let style = &mut cell.cell_style;
            style.margin_override_flags = 1;
            (style.horizontal_margin, style.right_margin) = (horizontal, horizontal);
            (style.vertical_margin, style.bottom_margin) = (vertical, vertical);
        }
        (0, cell)
    }

    #[test]
    fn margins_come_from_the_current_table_style_by_name() {
        let mut doc = metre_doc();
        assert_eq!(table_margins(&doc), (0.06, 0.06));
        let style = standard_style(&mut doc);
        (style.horizontal_margin, style.vertical_margin) = (1.5, 0.9);
        assert_eq!(table_margins(&doc), (1.5, 0.9));
        doc.header.current_table_style_name = " STANDARD ".to_owned();
        assert_eq!(table_margins(&doc), (1.5, 0.9));
        doc.header.current_table_style_name = "Missing".to_owned();
        assert_eq!(table_margins(&doc), (0.06, 0.06));
    }

    #[test]
    fn the_row_cell_styles_widen_the_margins_and_no_other_does() {
        let mut doc = metre_doc();
        standard_style(&mut doc).modern_overrides = vec![
            cell_style("_TITLE", Some((0.1, 0.02))),
            cell_style("_data", Some((0.05, 0.3))),
            // No margin flags: its margins read as 0 and it keeps the style's.
            cell_style("_HEADER", None),
            // A cell style no row of the schedule uses.
            cell_style("Custom", Some((9.0, 9.0))),
        ];
        assert_eq!(table_margins(&doc), (0.1, 0.3));
        // A right margin wider than the left counts for both sides.
        row_style(&mut doc, 0).right_margin = 0.4;
        assert_eq!(table_margins(&doc), (0.4, 0.3));
        // An unusable row margin is left out.
        row_style(&mut doc, 1).vertical_margin = f64::NAN;
        assert_eq!(table_margins(&doc), (0.4, 0.3));
        row_style(&mut doc, 1).bottom_margin = f64::NAN;
        assert_eq!(table_margins(&doc), (0.4, 0.06));
    }

    #[test]
    fn unusable_or_unset_style_margins_count_as_the_default() {
        let mut doc = metre_doc();
        standard_style(&mut doc).horizontal_margin = f64::NAN;
        assert_eq!(table_margins(&doc), (0.06, 0.06));
        let style = standard_style(&mut doc);
        (style.horizontal_margin, style.vertical_margin) = (0.2, -1.0);
        assert_eq!(table_margins(&doc), (0.06, 0.06));
        // A DWG's base cell style without margin flags sets none; its margins,
        // copied to the style, read as 0.
        let style = standard_style(&mut doc);
        (style.horizontal_margin, style.vertical_margin) = (0.0, 0.0);
        style.modern_style = Some(cell_style("Table", None).1);
        assert_eq!(table_margins(&doc), (0.06, 0.06));
        // With the flags, its margins are the style's, 0 included.
        standard_style(&mut doc).modern_style = Some(cell_style("Table", Some((0.0, 0.0))).1);
        assert_eq!(table_margins(&doc), (0.0, 0.0));
        standard_style(&mut doc).modern_style = Some(cell_style("Table", Some((0.25, 0.5))).1);
        assert_eq!(table_margins(&doc), (0.25, 0.5));
    }

    #[test]
    fn a_slab_level_and_its_marks_change_nothing_in_the_schedule() {
        use crate::structural::{MarkSpot, PieceKind, SlabLevel};
        let plain = span_drawing(-1.0);
        let mut leveled = span_drawing(-1.0);
        let slab = leveled
            .entities()
            .map(|entity| entity.common().handle)
            .find(|handle| {
                matches!(
                    StructRecord::read(&leveled, *handle),
                    Ok(Some(StructRecord::Object(StructKind::Slab { .. })))
                )
            })
            .expect("the drawing has a slab");
        let Ok(Some(StructRecord::Object(StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm,
            topping_cm,
            rib,
            ..
        }))) = StructRecord::read(&leveled, slab)
        else {
            panic!("a slab");
        };
        place(
            &mut leveled,
            slab,
            &StructRecord::Object(StructKind::Slab {
                slab_type,
                thickness_cm,
                band_cm,
                topping_cm,
                rib,
                level: Some(SlabLevel {
                    cm: -30.0,
                    spot: MarkSpot::Centre,
                }),
            }),
        );
        // Its level mark and sunk hatch are drawing pieces, not structure.
        for part in [PieceKind::SlabLevelMark, PieceKind::SlabSunk] {
            let piece = crate::structural::model::test_support::line(&mut leveled, [1.0, 0.5], [1.5, 0.5]);
            StructRecord::Piece { part, parent: slab }
                .write(&mut leveled, piece)
                .unwrap();
        }
        assert_eq!(
            build(&leveled, 3.20).unwrap(),
            build(&plain, 3.20).unwrap(),
            "a level moves nothing in the schedule's quantities, marks or notices"
        );
    }

    /// The refusal of an area difference names the body that is bad, whichever of the two it is: a bow-tie cut of a beam is named
    /// as that beam, not as the sound body it was cut from.
    #[test]
    fn a_bad_cut_is_named_and_not_the_sound_body_it_is_cut_from() {
        let sound = Ring::new(vec![[0.0, 0.0], [4.0, 0.0], [4.0, 1.0], [0.0, 1.0]], Kind::Beam, Handle::new(0x41)).unwrap();
        let bowtie = Ring::new(vec![[1.0, -1.0], [2.0, 2.0], [2.0, -1.0], [1.0, 2.0]], Kind::Beam, Handle::new(0x42)).unwrap();
        let reason = difference(std::slice::from_ref(&sound), &[&bowtie]).unwrap_err();
        assert!(reason.starts_with("Beam 42:"), "{reason}");
    }
}
