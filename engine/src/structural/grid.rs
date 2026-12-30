//! The grid axes of a plan: read once from the engineer's own lines and bubbles, kept in the
//! drawing as ours, and used to say where a column stands (`B-3`, `B/C-3`, `(A)`).
//!
//! Drafting data, not design: no ACI 318-25 clause applies.
//!
//! **Reading.** The reader is a method, not a memory of shapes: the layer gives the role, the
//! geometry gives the axis, the nearby text gives its name. The axes are read from the layers of
//! the `axes` role (see [`super::plan_layers`]), the bubbles from the layers of the `axes` and
//! `bubbles` roles, in model space and inside blocks at any depth, every point in World
//! ([`super::plan_read::walk`]): LINE, LWPOLYLINE and 2D POLYLINE segments, RAY and XLINE.
//! - **Bubbles.** A bubble is a circle with a text inside it (the text nearest its centre), a
//!   closed outline with a text inside it that it holds closely (every corner within
//!   [`END_REACH_HEIGHTS`] heights of that text: a bubble is about its name's size, a frame is
//!   not), a block reference with an attribute value, or a bare TEXT or MTEXT. A circle and a
//!   closed outline are the strongest kind, then a block, then a bare text.
//! - **Not axes.** A closed drawn path (a closed polyline, or one whose last vertex is back on its
//!   first) is a bubble's outline or a frame, never an axis; the outlines on the axes layers that
//!   are no bubble are counted in a note. An edge whose two ends lie inside a bubble (inside its
//!   circle or outline, or within [`END_REACH_HEIGHTS`] heights of a text or an attribute) is a
//!   part of the bubble.
//! - **Chains.** A drawn open polyline is a chain, and so are pieces (LINEs, polylines) joined end
//!   to end where exactly two ends meet and the two do not lie on one line; pieces that close on
//!   themselves are no chain, each reads as drawn (four perimeter axes drawn end to end are four
//!   axes). A chain's straight runs at least [`CONNECTOR_FRACTION`] of its longest run are axes;
//!   a shorter run is a connector (the jog or the leader to a bubble, a tick): no axis and no
//!   family. The axis next to the connectors at an end of the chain gains the chain's far end as
//!   one more end its bubble is looked for at; every axis keeps its own two ends as well. A short
//!   run at an end of a chain is an axis after all when a bubble stands at its outer end and the
//!   axis next to it has, at its own other end, a bubble of another name: two axes that meet at a
//!   corner, each with its name, are two axes whatever their lengths.
//! - **Floors.** Each floor of the floors table ([`super::floors`]) reads the axes that meet its
//!   boundary rectangle (a RAY or an XLINE cut to it); a drawing with no floors table is one
//!   floor named `""`, as far as its axes and bubbles reach.
//! - **Unit.** The axes are read under the unit the drawing proves inside its floors (what its
//!   dimensions write over what they measure, and the sides of its columns), or the one the
//!   engineer chose ([`read_plan_proven`]). The header is named in the proof and never set here;
//!   it is the unit a stored grid is checked under only when the drawing proves none, since Read
//!   Plan's Apply writes the unit chosen there ([`stale_floors`]).
//! - **Families and lines.** Axes within [`PARALLEL_DEGREES`] of parallel form a family; families
//!   are in the order of their direction's angle in [0, 180), the lines of a family in the order
//!   of their offset across it. Axes on one line (every end within [`TOLERANCE_CM`] of it:
//!   polyline pieces, a line drawn twice, the same axis inside and outside a block, a drawn axis
//!   over an XLINE) are one line, as long as all of them.
//! - **Names.** One end rule for every bubble kind: a bubble names a line end when its anchor (a
//!   circle's or an outline's centre, a block's insertion point, a text's anchor) lies ahead of
//!   the end along the line, behind it by no more than the bubble's own size (radius, text
//!   height) and ahead by no more than its reach ([`CIRCLE_REACH_RADII`] radii,
//!   [`END_REACH_HEIGHTS`] heights), and within the bubble's own size of the line sideways. Of the
//!   bubbles at a line's ends, the strongest kind names it; two different names of that kind
//!   leave it unnamed, with a note, as is a line no bubble names. A line is named from the ends of
//!   its drawn pieces; one made of RAYs and XLINEs alone has no end, so no bubble names it.
//! - **Circles at the ends.** The layer gives the role of the axis; its bubble is known by where
//!   it stands. At a line end no bubble of the `axes` and `bubbles` layers names, a circle of ANY
//!   layer (in model space or inside blocks, anywhere in the drawing, whatever the floor's box)
//!   is the line's bubble when it stands there strictly: its edge touches the end (the distance
//!   from the end to its centre equals its radius) with its centre on the line's own direction,
//!   both within [`END_TOUCH_RADII`] of the radius, and exactly one text of any layer lies inside
//!   it; that text, read as every text of the plan is (its keyboard-mapped font included), is
//!   the name. Two such circles at one end with two names name nothing. A floor whose names
//!   come this way says so in a note.
//!
//! **Review.** The engineer reviews the families and their lines, names, renames or unnames a
//! line, takes a stray line out of the grid (it stays listed, `off`) or puts one back, and sets
//! which family a location writes first. The default order writes letters before numbers and, of
//! two of one class, the family nearer the vertical first. A new reading keeps his decisions from
//! the grid stored in the drawing ([`read_plan`]): a name the stored grid holds stays while the
//! drawing shows the same line with no bubble of its own (a floor converted to a copy that
//! draws the axis lines but not their bubbles), so such a floor is not out of date and
//! reading it again keeps its names; a stored family is matched to a fresh one by
//! its direction, a stored line to a fresh one by its offset across the family, never by an index
//! or by its ends, so a family added or a line stretched loses nothing; what cannot be carried is
//! said in [`Kept::lost`].
//!
//! **Stored.** The grid is the XRecord `TYREX_GRID` in the Model layout's extension dictionary,
//! beside `TYREX_FLOORS`: code 70 Int16 the version, [`GRID_VERSION`], checked before any entry
//! is read; code 1 String entries in order, for each floor a header
//! `{"kind":"floor","floor":"GF","order":[1,0]}` then its lines
//! `{"kind":"line","floor":"GF","family":0,"name":"A","hand":true,"off":false,"from":[x,y],
//! "to":[x,y]}` (the family by its place in the angle order, `name` null when unnamed, `hand`
//! when the engineer set the name or its absence, `off` when he took the line out of the grid,
//! each line with its real extent, in drawing units; an entry without `hand` or `off` reads them
//! as false). The location of a column reads only this record, so it does not depend on the
//! foreign layers staying in the drawing. A build that does not know a code or a kind refuses the
//! record rather than guess.
//!
//! **Place.** A line counts for a column only where it runs (its drawn extent, along its
//! direction, reaches the column's extent; the column's own size is the margin), and a line that
//! is off never counts. Per family, a counting line that crosses the column's outline names the
//! place (`B`), a column between two counting lines is `B/C`, one beyond the last is `(A)`, and a
//! line with no name reads `?`. The two families are chosen per column: walking the floor's
//! order, the first family with a line that reaches the column, then the first later one not
//! parallel to it that reaches too; the text writes them in the floor's order as
//! `<first>-<second>`. A direction no line of which reaches the column is read from its lines
//! taken as extended (the engineer sets such a column out from the extended axes), and so is the
//! whole place when no line reaches the column at all. A floor with one family gives its part
//! alone. A floor with no line in the grid or no named line gives no place, and says why.
//!
//! STRAXISDIM ([`super::axis_dim`]) sets a column out from the nearest axis through
//! [`nearest`]; its axes are the lines in use of this reading, the grid of the column's floor
//! ([`FloorGrid::axes`]): this reader is the one reader of the axes.

use std::collections::BTreeMap;

use codec::objects::{XRecordEntry, XRecordValue};
use codec::CadDocument;
use glam::DVec2;
use serde::{Deserialize, Serialize};

use super::floors;
use super::plan_layers::{self, stored_version, Role, StoredText};
use super::plan_read::{self, DrawnPath, Edge, Extent, Found, TextKind, UnitProof, Window};
use super::style::settings_owner;
use super::units::cm_to_drawing_for;

/// The name of the grid XRecord.
pub const GRID_RECORD: &str = "TYREX_GRID";
/// The record format this build writes and reads.
pub const GRID_VERSION: i16 = 1;

/// What the LOCATION cell shows when the floor has no grid line.
pub const NO_GRID_AXES: &str = "NO GRID AXES";
/// What the LOCATION cell shows when no line of the floor's grid is named.
pub const AXES_NOT_NAMED: &str = "AXES NOT NAMED";

/// How far from a column's centre an axis is looked for, in centimetres (3 m).
pub(crate) const SEARCH_CM: f64 = 300.0;

/// The distance below which two positions count as one, in centimetres (0.1 mm).
pub(crate) const TOLERANCE_CM: f64 = 0.01;

/// How far from parallel an axis may run, in degrees.
pub(crate) const PARALLEL_DEGREES: f64 = 1.0;

/// How far past a line's end the centre of a circle or an outline bubble may be, in radii of the
/// bubble: at one radius the circle touches the end, at two it stands one radius clear of it.
const CIRCLE_REACH_RADII: f64 = 2.0;

/// How far from a line's end a bubble block's insertion point or a bare text's anchor may be,
/// in the heights of its text: a bubble is about two text heights across and may stand clear
/// of the end by about one more. The same reach bounds a bubble: an edge with both ends within
/// it of a text is a part of the bubble, and an outline wholly within it of its text is one.
const END_REACH_HEIGHTS: f64 = 3.0;

/// How far a circle may stand from touching an axis end exactly, in radii of the circle, for it to
/// be that axis's bubble whatever its layer: the distance from the end to the circle's centre may
/// differ from the radius, and the centre may stand sideways off the line's own direction, by
/// this part of the radius (a quarter: a bubble drawn by hand or snapped to a rounded end is off
/// by a few hundredths of its radius, one that stands clear of the end by a tenth of it is not
/// drawn touching).
const END_TOUCH_RADII: f64 = 0.25;

/// The part of a chain's longest straight run that another run of it must reach to be an axis
/// too: an axis of a drawn chain crosses the plan, while the jog or the leader that takes it to
/// its bubble, or a tick at its end, is short beside it.
pub(crate) const CONNECTOR_FRACTION: f64 = 0.5;

/// The distance within which a column's outline touches a line, as a part of the size of the
/// coordinates: the rounding of the numbers, not a drafting tolerance.
const ON_LINE_RELATIVE: f64 = 1e-9;

/// An axis: a point of it and its unit direction.
pub(crate) struct Axis {
    pub(crate) point: DVec2,
    pub(crate) dir: DVec2,
}

impl Axis {
    /// The infinite line through the drawn ends of a grid line.
    pub(crate) fn of_line(line: &GridLine) -> Self {
        let (from, to) = (DVec2::from(line.from), DVec2::from(line.to));
        Self {
            point: from,
            dir: (to - from).normalize(),
        }
    }
}

/// Where two axes cross; `None` for parallel ones.
fn crossing(a: &Axis, b: &Axis) -> Option<DVec2> {
    let turn = a.dir.perp_dot(b.dir);
    if turn.abs() <= f64::EPSILON {
        return None;
    }
    let along = (b.point - a.point).perp_dot(b.dir) / turn;
    let point = a.point + a.dir * along;
    point.is_finite().then_some(point)
}

/// The axis chosen for one setting out.
pub(crate) struct Hit {
    /// The signed distance of the axis from the centre along `perpendicular`.
    pub(crate) offset: f64,
    /// The unit perpendicular of the axis, turned to angle [0, pi).
    pub(crate) perpendicular: DVec2,
}

/// The nearest axis to `centre` that runs parallel to `parallel` (a unit vector) within 1
/// degree and is at most `search` away, measured perpendicular to it. Of two equally near, the
/// first in the drawing.
pub(crate) fn nearest(axes: &[Axis], centre: DVec2, parallel: DVec2, search: f64) -> Option<Hit> {
    let limit = PARALLEL_DEGREES.to_radians().sin();
    let mut best: Option<Hit> = None;
    for axis in axes {
        if axis.dir.perp_dot(parallel).abs() > limit {
            continue;
        }
        let perpendicular = turned_up(DVec2::new(-axis.dir.y, axis.dir.x));
        let offset = (axis.point - centre).dot(perpendicular);
        if offset.abs() > search {
            continue;
        }
        if best
            .as_ref()
            .map_or(true, |found| offset.abs() < found.offset.abs())
        {
            best = Some(Hit {
                offset,
                perpendicular,
            });
        }
    }
    best
}

/// `direction` or its opposite, whichever has an angle within [0, pi).
pub(crate) fn turned_up(direction: DVec2) -> DVec2 {
    const EPS: f64 = 1e-12;
    if direction.y < -EPS || (direction.y.abs() <= EPS && direction.x < 0.0) {
        -direction
    } else {
        direction
    }
}

/// Whether two unit directions are parallel within [`PARALLEL_DEGREES`].
fn parallel(a: DVec2, b: DVec2) -> bool {
    a.perp_dot(b).abs() <= PARALLEL_DEGREES.to_radians().sin()
}

/// One grid line of a floor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct GridLine {
    /// The name its bubble gives it, or the engineer; `None` when nothing names it.
    pub name: Option<String>,
    /// The name (or its absence) was set by the engineer, in the review or in the stored grid:
    /// its bubbles no longer matter.
    pub hand: bool,
    /// The name is the one the stored grid holds for this line, kept because the drawing shows the
    /// line where the stored one lies with no bubble of its own ([`carry`]). Not stored: a
    /// reading says it afresh each time.
    pub from_stored: bool,
    /// Taken out of the grid by the engineer: it stays listed and stored, and no place uses it.
    pub off: bool,
    /// Its two ends, drawing units (World), the first the lower along the family's direction.
    pub from: [f64; 2],
    pub to: [f64; 2],
}

/// The lines of one direction, in the order of their offset across it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Family {
    /// The angle of the direction of its first line, degrees in [0, 180).
    pub angle_deg: f64,
    pub lines: Vec<GridLine>,
}

/// The grid of one floor.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FloorGrid {
    /// The floor's name in the floors table; `""` for a drawing with no floors table.
    pub floor: String,
    /// The index, in the floors of the grid, of the first floor whose families run in the same
    /// directions as this one's (its own index when it is the first): the review sets the order
    /// of such floors once. Not stored; worked out again when the record is read.
    pub like: usize,
    /// The families in the order a location writes them, first written first.
    pub order: Vec<usize>,
    /// The families in the order of their angle.
    pub families: Vec<Family>,
    /// What the reading could not settle; not stored.
    pub notes: Vec<String>,
}

/// What a reading carried over from the grid stored in the drawing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct Kept {
    /// Lines that took a name, or its absence, the engineer had set.
    pub names: usize,
    /// Floors of two families or more whose stored order was carried.
    pub orders: usize,
    /// Lines kept out of the grid.
    pub off: usize,
    /// What could not be carried, and a stored grid that could not be read, as sentences.
    pub lost: Vec<String>,
}

/// The grid of every floor of a drawing.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct PlanGrid {
    pub floors: Vec<FloorGrid>,
    /// What the reading kept from the stored grid; empty for a grid read back from the record.
    pub kept: Kept,
}

/// A name the engineer gives one line: `index` counts the lines of the family `family` of the
/// floor `floor` as a reading of the same drawing listed them. An empty name unnames the line.
#[derive(Debug, Clone, PartialEq)]
pub struct NameOverride {
    pub floor: String,
    pub family: usize,
    pub index: usize,
    pub name: String,
}

/// The engineer takes a line out of the grid (`on` false) or puts it back (`on` true); the line
/// is counted as in [`NameOverride`].
#[derive(Debug, Clone, PartialEq)]
pub struct LineUse {
    pub floor: String,
    pub family: usize,
    pub index: usize,
    pub on: bool,
}

/// What the engineer set in the review: the order of each floor's families (by floor name), the
/// names he gave, the lines he took out or put back, and whether his earlier decisions are kept
/// from the stored grid (`kept`, true unless the request says false), and the drawing unit he
/// chose (`unit`; `None` reads under the unit the drawing proves).
#[derive(Debug, Clone, PartialEq)]
pub struct ReadRequest {
    pub order: BTreeMap<String, Vec<usize>>,
    pub names: Vec<NameOverride>,
    pub line_use: Vec<LineUse>,
    pub kept: bool,
    pub unit: Option<i16>,
}

impl Default for ReadRequest {
    /// Nothing set, the stored grid's decisions kept, and the proven unit.
    fn default() -> Self {
        Self {
            order: BTreeMap::new(),
            names: Vec::new(),
            line_use: Vec::new(),
            kept: true,
            unit: None,
        }
    }
}

impl ReadRequest {
    /// The request of the plugin: `{"order":{"GF":[1,0]},"names":[{"floor":"GF","family":0,
    /// "index":3,"name":"D"}],"use":[{"floor":"GF","family":0,"index":5,"on":false}],
    /// "kept":true,"unit":6}`; every member is optional. The unit is 4, 5 or 6 (millimetres,
    /// centimetres, metres), or null for the proven one.
    pub fn from_request(request: &serde_json::Value) -> Result<Self, String> {
        if !request.is_object() {
            return Err("The request is not an object.".to_owned());
        }
        let mut read = Self::default();
        match &request["order"] {
            serde_json::Value::Null => {}
            serde_json::Value::Object(floors) => {
                for (floor, order) in floors {
                    let order = order
                        .as_array()
                        .and_then(|items| {
                            items
                                .iter()
                                .map(|item| item.as_u64().and_then(|value| usize::try_from(value).ok()))
                                .collect::<Option<Vec<_>>>()
                        })
                        .ok_or_else(|| format!("The order of floor \"{floor}\" is not a list of families."))?;
                    read.order.insert(floor.clone(), order);
                }
            }
            _ => return Err("The order of the request is not a table of floors.".to_owned()),
        }
        let count = |item: &serde_json::Value, key: &str| {
            item[key].as_u64().and_then(|value| usize::try_from(value).ok())
        };
        match &request["names"] {
            serde_json::Value::Null => {}
            serde_json::Value::Array(items) => {
                for item in items {
                    let (Some(floor), Some(family), Some(index), Some(name)) = (
                        item["floor"].as_str(),
                        count(item, "family"),
                        count(item, "index"),
                        item["name"].as_str(),
                    ) else {
                        return Err("A name of the request is not {floor, family, index, name}.".to_owned());
                    };
                    read.names.push(NameOverride {
                        floor: floor.to_owned(),
                        family,
                        index,
                        name: name.to_owned(),
                    });
                }
            }
            _ => return Err("The names of the request are not a list.".to_owned()),
        }
        match &request["use"] {
            serde_json::Value::Null => {}
            serde_json::Value::Array(items) => {
                for item in items {
                    let (Some(floor), Some(family), Some(index), Some(on)) = (
                        item["floor"].as_str(),
                        count(item, "family"),
                        count(item, "index"),
                        item["on"].as_bool(),
                    ) else {
                        return Err("A use of the request is not {floor, family, index, on}.".to_owned());
                    };
                    read.line_use.push(LineUse {
                        floor: floor.to_owned(),
                        family,
                        index,
                        on,
                    });
                }
            }
            _ => return Err("The use of the request is not a list.".to_owned()),
        }
        match &request["kept"] {
            serde_json::Value::Null => {}
            serde_json::Value::Bool(kept) => read.kept = *kept,
            _ => return Err("The kept of the request is not true or false.".to_owned()),
        }
        match &request["unit"] {
            serde_json::Value::Null => {}
            unit => match unit.as_i64() {
                Some(code @ (4 | 5 | 6)) => read.unit = Some(code as i16),
                _ => return Err("The unit of the request is not 4, 5, 6 or null.".to_owned()),
            },
        }
        Ok(read)
    }
}

/// Where a column stands on its floor's grid.
#[derive(Debug, Clone, PartialEq)]
pub enum Place {
    /// `text` as the cell shows it (`B-3`, `B/C-3`, `(A)-3`); `rank` the place along each of the
    /// two families used, in the order written, for sorting: in half steps across the family, a
    /// line odd (line `i` is `2i + 1`), the bay before counting line `j` (after the previous
    /// counting line, or before the first) `2j`, beyond the last counting line `i` `2(i + 1)`;
    /// 0 for the second family when there is one only. `complete` when two families whose lines
    /// reach the column gave it and every line it names has a name (no `?`): a place another
    /// floor's plan cannot better.
    At { text: String, rank: [usize; 2], complete: bool },
    /// `cell` the short text the cell shows instead (`AXES NOT NAMED`), `why` the full reason
    /// for the notes.
    Unknown { cell: String, why: String },
}

/// How a bubble names a line end; the stronger kind wins when the ends differ.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum BubbleKind {
    BareText,
    Block,
    /// A circle or a closed outline around the name.
    Outline,
}

/// A bubble found on the plan.
struct Bubble {
    kind: BubbleKind,
    /// The point the end rule measures from.
    anchor: DVec2,
    /// Its own size: the radius of a circle or an outline, the height of a text.
    size: f64,
    /// How far ahead of a line end it may stand.
    reach: f64,
    name: String,
}

/// The circles and the texts of every layer of the plan, gathered once: the circles that stand at
/// an axis end name it by where they stand (see the module's rule on circles at the ends).
#[derive(Default)]
struct Loose {
    /// Each circle's centre and radius.
    circles: Vec<(DVec2, f64)>,
    /// Each text's centre and what it reads as (its font decoded); never empty.
    texts: Vec<(DVec2, String)>,
}

impl Loose {
    /// The circles and texts of a walk of every layer.
    fn of(everything: &Found) -> Self {
        Self {
            circles: everything
                .circles
                .iter()
                .filter(|circle| circle.radius > 0.0)
                .map(|circle| (circle.centre, circle.radius))
                .collect(),
            texts: everything
                .texts
                .iter()
                .filter(|text| !text.reading().trim().is_empty())
                .map(|text| (text.centre, text.reading().to_owned()))
                .collect(),
        }
    }

    /// The name a circle standing at `end` gives it: a circle whose edge touches the end with its
    /// centre on the line's own direction ([`END_TOUCH_RADII`]) and exactly one text inside it.
    /// `None` when no circle stands there so, or when the circles that do give two names.
    fn name_at(&self, end: &NamingEnd) -> Option<&str> {
        let mut name: Option<&str> = None;
        for &(centre, radius) in &self.circles {
            let (offset, tolerance) = (centre - end.at, END_TOUCH_RADII * radius);
            let touching = (offset.length() - radius).abs() <= tolerance
                && offset.perp_dot(end.outward).abs() <= tolerance
                && offset.dot(end.outward) > 0.0;
            if !touching {
                continue;
            }
            let mut inside = self.texts.iter().filter(|(at, _)| at.distance(centre) <= radius);
            let (Some((_, text)), None) = (inside.next(), inside.next()) else {
                continue;
            };
            let text = text.as_str();
            match name {
                Some(own) if own != text => return None,
                _ => name = Some(text),
            }
        }
        name
    }
}

/// An end a line's name is looked for at, and the direction out of the line there.
#[derive(Debug, Clone, Copy)]
struct NamingEnd {
    at: DVec2,
    outward: DVec2,
}

/// One axis of the plan as the chains give it: a drawn straight run, or a RAY or an XLINE.
struct Piece {
    from: DVec2,
    to: DVec2,
    extent: Extent,
    /// The far ends of the connector chains it joins.
    ends: Vec<NamingEnd>,
}

/// The pieces that lie on one line.
struct Merged {
    /// A point of the first piece and the unit direction of the family (angle in [0, pi)).
    point: DVec2,
    dir: DVec2,
    /// The extent along `dir` from `point`, of every piece (a RAY or an XLINE cut to the floor).
    low: f64,
    high: f64,
    /// The extent of the drawn pieces alone: their ends are the line's ends for a bubble.
    finite: Option<(f64, f64)>,
    /// The far ends of the connector chains its pieces join.
    ends: Vec<NamingEnd>,
}

impl Merged {
    fn new(piece: &Piece, dir: DVec2) -> Self {
        let mut line = Self {
            point: piece.from,
            dir,
            low: 0.0,
            high: 0.0,
            finite: None,
            ends: Vec::new(),
        };
        line.absorb(piece);
        line
    }

    /// Whether both ends of `piece` are within `tolerance` of this line.
    fn holds(&self, piece: &Piece, tolerance: f64) -> bool {
        [piece.from, piece.to]
            .iter()
            .all(|end| (*end - self.point).perp_dot(self.dir).abs() <= tolerance)
    }

    fn absorb(&mut self, piece: &Piece) {
        let (a, b) = (
            (piece.from - self.point).dot(self.dir),
            (piece.to - self.point).dot(self.dir),
        );
        let (low, high) = (a.min(b), a.max(b));
        self.low = self.low.min(low);
        self.high = self.high.max(high);
        if piece.extent == Extent::Segment {
            self.finite = Some(match self.finite {
                Some((own_low, own_high)) => (own_low.min(low), own_high.max(high)),
                None => (low, high),
            });
        }
        self.ends.extend(piece.ends.iter().copied());
    }

    fn from(&self) -> DVec2 {
        self.point + self.dir * self.low
    }

    fn to(&self) -> DVec2 {
        self.point + self.dir * self.high
    }
}

/// What the reading knows of a line beyond its name, for the notes.
#[derive(Debug, Clone, Default)]
struct LineFacts {
    /// Made of RAYs and XLINEs alone: no end for a bubble.
    xline: bool,
    /// Two names its ends give, and whether the stronger one was used.
    conflict: Option<(String, String, bool)>,
    /// Its name is read from a circle standing at its end on a layer no role names (see
    /// [`Loose`]), no bubble of the axes and bubbles layers giving it.
    circled: bool,
}

/// A floor as it is read, with the facts its notes are written from.
struct Draft {
    grid: FloorGrid,
    facts: Vec<Vec<LineFacts>>,
    /// The closed outlines on its axes layers that are no bubble.
    outlines: usize,
    /// The order carried from the stored grid, as fresh family indexes.
    carried: Option<Vec<usize>>,
}

/// What the plan holds for the grid, read once for every floor.
struct Plan<'a> {
    bubbles: Vec<Bubble>,
    /// The axes: drawn straight runs, RAYs and XLINEs.
    pieces: Vec<Piece>,
    /// The closed outlines on the axes layers that are no bubble.
    outlines: Vec<&'a DrawnPath>,
    /// The circles and texts of every layer, for the axis ends no bubble of the roles names.
    loose: Loose,
}

/// Reads the grid of every floor from the foreign lines: the stored plan layers (roles axes and
/// bubbles) and the floors table; with `request.kept`, the engineer's decisions are carried over
/// from the grid stored in the drawing ([`Kept`]), then the request's names, uses and orders are
/// applied. Refused when no axes layer is named, a plan layers or floors record cannot be read,
/// no line is on the axes layers at all, or the request names a floor, family or line the
/// drawing does not have, or an order that is not one of the floor's families. The unit is the
/// one of [`read_plan_proven`].
pub fn read_plan(doc: &CadDocument, request: &ReadRequest) -> Result<PlanGrid, String> {
    read_plan_proven(doc, request).grid
}

/// The proof of the drawing unit Read Grid read under, and the unit it used: the engineer's,
/// else the proven one; `None` when it was refused for want of one.
#[derive(Debug, Clone, PartialEq)]
pub struct GridUnit {
    pub proof: UnitProof,
    pub used: Option<i16>,
}

/// A reading of the grid and the unit proof it was read under; `unit` is `None` when it was
/// refused before the unit was looked at.
#[derive(Debug, Clone, PartialEq)]
pub struct GridRead {
    pub grid: Result<PlanGrid, String>,
    pub unit: Option<GridUnit>,
}

/// Reads the grid as [`read_plan`] says, under the unit the drawing proves inside the floor
/// boxes (its dimensions and the sides of its columns, [`plan_read::drawing_evidence`]), or the
/// one the request names. The header is only named, never used and never set: when the unit
/// used is not the header's, the last line of the proof says that Read Plan's Apply sets it.
/// Refused, with the proof, when neither the drawing nor the request gives a unit.
pub fn read_plan_proven(doc: &CadDocument, request: &ReadRequest) -> GridRead {
    let refused = |reason: String| GridRead { grid: Err(reason), unit: None };
    let roles = match plan_layers::read(doc) {
        Ok(roles) => roles.unwrap_or_default(),
        Err(reason) => return refused(reason),
    };
    let axes = roles.layers(Role::Axes);
    if axes.is_empty() {
        return refused(
            "No layer is named for the grid axes: name them in Plan Layers (STRPLANLAYERS)."
                .to_owned(),
        );
    }
    let mut walked = axes.to_vec();
    for layer in roles.layers(Role::Bubbles) {
        if !walked.iter().any(|own| own.trim().eq_ignore_ascii_case(layer.trim())) {
            walked.push(layer.clone());
        }
    }
    let found = plan_read::walk(doc, &walked, None, true);
    let on_axes = |layer: &str| axes.iter().any(|axis| axis.trim().eq_ignore_ascii_case(layer));
    let lines: Vec<&Edge> = found.edges.iter().filter(|edge| on_axes(&edge.layer)).collect();
    if lines.is_empty() {
        let named: Vec<String> = axes.iter().map(|layer| format!("\"{}\"", layer.trim())).collect();
        return refused(format!(
            "No line, polyline or xline is on the axes layers ({}).",
            named.join(", ")
        ));
    }
    let floors: Vec<(String, Window)> = match floors::read(doc) {
        Ok(Some(table)) if !table.floors.is_empty() => table
            .ordered()
            .into_iter()
            .map(|index| {
                let floor = &table.floors[index];
                (
                    floor.name.trim().to_owned(),
                    Window::new(DVec2::from(floor.min), DVec2::from(floor.max)),
                )
            })
            .collect(),
        Ok(_) => vec![(String::new(), extent(&found))],
        Err(reason) => return refused(reason),
    };

    // The unit: the engineer's, else the one the drawing proves inside the floors read.
    let windows: Vec<Window> = floors.iter().map(|(_, window)| *window).collect();
    // The whole drawing is walked once: the dimensions that prove the unit and the circles and texts of every layer come from it.
    let everything = plan_read::walk_all(doc, None, true);
    let (evidence, sides) = plan_read::drawing_evidence_of(doc, &everything, &windows);
    let mut proof = plan_read::proven_unit(doc.header.insertion_units, &evidence, &sides);
    let Some(used) = request.unit.or(proof.proven) else {
        return GridRead {
            grid: Err("Choose the drawing unit: the drawing does not prove it.".to_owned()),
            unit: Some(GridUnit { proof, used: None }),
        };
    };
    let tolerance = match cm_to_drawing_for(used, TOLERANCE_CM) {
        Ok(tolerance) => tolerance,
        Err(error) => {
            return GridRead {
                grid: Err(format!("Read Grid: {error}")),
                unit: Some(GridUnit { proof, used: Some(used) }),
            }
        }
    };
    if used != proof.header {
        // The header is not changed here: the one place that sets it is Read Plan's Apply.
        if let Some(last) = proof.lines.last_mut() {
            *last = format!(
                "{}: Read Plan's Apply sets it to {}.",
                plan_read::header_says(proof.header),
                plan_read::unit_name(used)
            );
        }
    }
    let unit = Some(GridUnit { proof, used: Some(used) });
    // The circles and texts of every layer, once: no window, the axis end decides which count.
    let loose = Loose::of(&everything);
    let grid = read_floors(request, doc, &found, loose, &lines, &on_axes, &floors, tolerance);
    GridRead { grid, unit }
}

/// The grid of every floor of `floors`, read under `tolerance` from what the axes layers hold,
/// with the stored decisions carried and the request's names, uses and orders applied.
fn read_floors(
    request: &ReadRequest,
    doc: &CadDocument,
    found: &Found,
    loose: Loose,
    lines: &[&Edge],
    on_axes: &dyn Fn(&str) -> bool,
    floors: &[(String, Window)],
    tolerance: f64,
) -> Result<PlanGrid, String> {
    let plan = Plan::read(found, loose, lines, on_axes, tolerance);
    let mut drafts: Vec<Draft> = floors
        .iter()
        .map(|(name, window)| read_floor(name, window, &plan, tolerance))
        .collect();
    let mut kept = Kept::default();
    if request.kept {
        match read(doc) {
            Ok(Some(stored)) => carry(&mut drafts, &stored, tolerance, &mut kept),
            Ok(None) => {}
            Err(reason) => kept.lost.push(format!("{reason} Nothing is kept from it.")),
        }
    }
    let find = |drafts: &[Draft], name: &str| {
        drafts
            .iter()
            .position(|draft| draft.grid.floor.trim().eq_ignore_ascii_case(name.trim()))
    };
    for named in &request.names {
        let floor = find(&drafts, &named.floor).ok_or_else(|| {
            format!("The request names a line of floor \"{}\", which the drawing does not have.", named.floor)
        })?;
        let line = requested_line(&mut drafts[floor].grid, &named.floor, named.family, named.index)?;
        let name = named.name.trim();
        line.name = (!name.is_empty()).then(|| name.to_owned());
        line.hand = true;
        line.from_stored = false;
    }
    for used in &request.line_use {
        let floor = find(&drafts, &used.floor).ok_or_else(|| {
            format!("The request takes out a line of floor \"{}\", which the drawing does not have.", used.floor)
        })?;
        requested_line(&mut drafts[floor].grid, &used.floor, used.family, used.index)?.off = !used.on;
    }
    for draft in &mut drafts {
        let default = default_order(&draft.grid.families);
        draft.grid.order = match draft.carried.take() {
            Some(mut order) => {
                for family in default {
                    if !order.contains(&family) {
                        order.push(family);
                    }
                }
                order
            }
            None => default,
        };
    }
    for (floor, order) in &request.order {
        let index = find(&drafts, floor).ok_or_else(|| {
            format!("The request orders floor \"{floor}\", which the drawing does not have.")
        })?;
        let grid = &mut drafts[index].grid;
        let mut sorted = order.clone();
        sorted.sort_unstable();
        if sorted != (0..grid.families.len()).collect::<Vec<_>>() {
            return Err(format!(
                "The order given for {} is not an order of its {} families: read the grid again.",
                floor_phrase(&grid.floor),
                grid.families.len()
            ));
        }
        grid.order = order.clone();
    }
    let mut floors: Vec<FloorGrid> = drafts
        .into_iter()
        .map(|mut draft| {
            draft.grid.notes = notes(&draft);
            draft.grid
        })
        .collect();
    set_like(&mut floors);
    Ok(PlanGrid { floors, kept })
}

/// The line `index` of the family `family` of a floor's grid, as a request names it; refused, in
/// the numbers the review shows (from 1), when the floor has no such line.
fn requested_line<'a>(
    grid: &'a mut FloorGrid,
    floor: &str,
    family: usize,
    index: usize,
) -> Result<&'a mut GridLine, String> {
    grid.families
        .get_mut(family)
        .and_then(|lines| lines.lines.get_mut(index))
        .ok_or_else(|| {
            format!(
                "{} has no line {} in family {}: read the grid again.",
                floor_title(floor),
                index + 1,
                family + 1
            )
        })
}

/// How a note or a reason names a floor at the start of a sentence.
fn floor_title(floor: &str) -> String {
    if floor.trim().is_empty() {
        "The plan".to_owned()
    } else {
        format!("Floor {}", floor.trim())
    }
}

/// How a reason names a floor inside a sentence, its name as stored.
fn floor_phrase(floor: &str) -> String {
    if floor.trim().is_empty() {
        "the plan".to_owned()
    } else {
        format!("floor {}", floor.trim())
    }
}

/// The rectangle a drawing with no floors table is read in: as far as its axes and bubbles
/// reach (a RAY or an XLINE by its base point and one unit along it).
fn extent(found: &Found) -> Window {
    let mut points: Vec<DVec2> = Vec::new();
    for edge in &found.edges {
        points.extend([edge.from, edge.to]);
    }
    for circle in &found.circles {
        let reach = DVec2::splat(circle.radius);
        points.extend([circle.centre - reach, circle.centre + reach]);
    }
    points.extend(found.texts.iter().map(|text| text.centre));
    points.extend(found.inserts.iter().map(|insert| insert.at));
    let first = points.first().copied().unwrap_or(DVec2::ZERO);
    let (min, max) = points
        .iter()
        .fold((first, first), |(min, max), point| (min.min(*point), max.max(*point)));
    Window::new(min, max)
}

impl<'a> Plan<'a> {
    /// The bubbles of the plan, then its axes: `lines` are the edges on the axes layers.
    fn read(found: &'a Found, loose: Loose, lines: &[&Edge], on_axes: &dyn Fn(&str) -> bool, tolerance: f64) -> Self {
        let mut bubbles = Vec::new();
        let mut outlines = Vec::new();
        // The circles that are bubbles, by centre and radius.
        let mut ringed: Vec<(DVec2, f64)> = Vec::new();
        for circle in &found.circles {
            if let Some(text) = text_nearest(found, circle.centre, |at| at.distance(circle.centre) <= circle.radius) {
                ringed.push((circle.centre, circle.radius));
                bubbles.push(Bubble {
                    kind: BubbleKind::Outline,
                    anchor: circle.centre,
                    size: circle.radius,
                    reach: CIRCLE_REACH_RADII * circle.radius,
                    name: text.to_owned(),
                });
            }
        }
        let mut outline_bubbles: Vec<&DrawnPath> = Vec::new();
        for path in found.paths.iter().filter(|path| path.closed) {
            let (low, high) = path
                .points
                .iter()
                .fold((path.points[0], path.points[0]), |(low, high), point| (low.min(*point), high.max(*point)));
            let centre = (low + high) * 0.5;
            let name = found
                .texts
                .iter()
                .filter(|text| {
                    inside(&path.points, text.centre)
                        && path.points.iter().all(|corner| corner.distance(text.centre) <= END_REACH_HEIGHTS * text.height)
                })
                .min_by(|a, b| a.centre.distance(centre).total_cmp(&b.centre.distance(centre)));
            match name {
                Some(text) => {
                    let size = path.points.iter().fold(0.0_f64, |size, corner| size.max(corner.distance(centre)));
                    bubbles.push(Bubble {
                        kind: BubbleKind::Outline,
                        anchor: centre,
                        size,
                        reach: CIRCLE_REACH_RADII * size,
                        name: text.reading().to_owned(),
                    });
                    outline_bubbles.push(path);
                }
                None if on_axes(&path.layer) => outlines.push(path),
                None => {}
            }
        }
        for insert in &found.inserts {
            if let Some(attribute) = insert.first_value() {
                bubbles.push(Bubble {
                    kind: BubbleKind::Block,
                    anchor: insert.at,
                    size: attribute.height,
                    reach: END_REACH_HEIGHTS * attribute.height,
                    name: attribute.reading().to_owned(),
                });
            }
        }
        for text in found.texts.iter().filter(|text| text.kind != TextKind::Attribute) {
            bubbles.push(Bubble {
                kind: BubbleKind::BareText,
                anchor: text.centre,
                size: text.height,
                reach: END_REACH_HEIGHTS * text.height,
                name: text.reading().to_owned(),
            });
        }
        // The texts and attribute values a bubble's own lines lie around.
        let mut marks: Vec<(DVec2, f64)> = found.texts.iter().map(|text| (text.centre, text.height)).collect();
        marks.extend(
            found
                .inserts
                .iter()
                .flat_map(|insert| &insert.attributes)
                .map(|attribute| (attribute.centre, attribute.height)),
        );
        let in_bubble = |edge: &Edge| {
            let ends = [edge.from, edge.to];
            ringed
                .iter()
                .any(|(centre, radius)| ends.iter().all(|end| end.distance(*centre) <= *radius))
                || outline_bubbles
                    .iter()
                    .any(|path| ends.iter().all(|end| inside(&path.points, *end)))
                || marks
                    .iter()
                    .any(|(at, height)| ends.iter().all(|end| end.distance(*at) <= END_REACH_HEIGHTS * height))
        };
        let mut drawn: Vec<&Edge> = Vec::new();
        let mut pieces = Vec::new();
        for edge in lines {
            match edge.extent {
                Extent::Segment if found.closed(edge) || in_bubble(edge) => {}
                Extent::Segment => drawn.push(edge),
                Extent::Ray | Extent::Line => pieces.push(Piece {
                    from: edge.from,
                    to: edge.to,
                    extent: edge.extent,
                    ends: Vec::new(),
                }),
            }
        }
        pieces.extend(chains(&drawn, tolerance).iter().flat_map(|chain| axes_of(chain, &bubbles)));
        Self {
            bubbles,
            pieces,
            outlines,
            loose,
        }
    }
}

/// The value of the text nearest `centre` among those placed where `wanted` holds.
fn text_nearest<'f>(found: &'f Found, centre: DVec2, wanted: impl Fn(DVec2) -> bool) -> Option<&'f str> {
    found
        .texts
        .iter()
        .filter(|text| wanted(text.centre))
        .min_by(|a, b| a.centre.distance(centre).total_cmp(&b.centre.distance(centre)))
        .map(|text| text.reading())
}

/// Whether `point` is inside the polygon `corners` (closed back to its first corner).
pub(crate) fn inside(corners: &[DVec2], point: DVec2) -> bool {
    let mut within = false;
    let mut previous = corners[corners.len() - 1];
    for &corner in corners {
        if (corner.y > point.y) != (previous.y > point.y) {
            let x = corner.x + (point.y - corner.y) / (previous.y - corner.y) * (previous.x - corner.x);
            if point.x < x {
                within = !within;
            }
        }
        previous = corner;
    }
    within
}

/// One chain: its vertices in order, and whether it closes on itself.
pub(crate) struct Chain {
    pub(crate) points: Vec<DVec2>,
    pub(crate) closed: bool,
}

/// The chains of the drawn straight edges (see the module's reading rules): the edges of one
/// drawn path join in drawing order where they share a vertex; edges of different paths join
/// where exactly two ends meet (within `tolerance`) and the two do not lie on one line.
pub(crate) fn chains(edges: &[&Edge], tolerance: f64) -> Vec<Chain> {
    // The neighbour at each end of each edge: (edge, its end 0 or 1).
    let mut joined: Vec<[Option<(usize, usize)>; 2]> = vec![[None, None]; edges.len()];
    for index in 1..edges.len() {
        let (before, edge) = (edges[index - 1], edges[index]);
        if edge.path.is_some() && edge.path == before.path && before.to == edge.from {
            joined[index - 1][1] = Some((index, 0));
            joined[index][0] = Some((index - 1, 1));
        }
    }
    // The ends of the edges, by x, to find the ones that meet.
    let mut ends: Vec<(usize, usize, DVec2)> = edges
        .iter()
        .enumerate()
        .flat_map(|(index, edge)| [(index, 0, edge.from), (index, 1, edge.to)])
        .collect();
    ends.sort_by(|a, b| a.2.x.total_cmp(&b.2.x));
    let mut met: Vec<Vec<(usize, usize)>> = vec![Vec::new(); ends.len()];
    for first in 0..ends.len() {
        for second in first + 1..ends.len() {
            if ends[second].2.x - ends[first].2.x > tolerance {
                break;
            }
            if ends[first].2.distance(ends[second].2) <= tolerance {
                met[first].push((ends[second].0, ends[second].1));
                met[second].push((ends[first].0, ends[first].1));
            }
        }
    }
    let direction = |index: usize| (edges[index].to - edges[index].from).normalize();
    for (at, (index, end, _)) in ends.iter().enumerate() {
        let [(other, other_end)] = met[at][..] else {
            continue;
        };
        if joined[*index][*end].is_none()
            && joined[other][other_end].is_none()
            && other != *index
            && !parallel(direction(*index), direction(other))
        {
            joined[*index][*end] = Some((other, other_end));
            joined[other][other_end] = Some((*index, *end));
        }
    }
    let point = |index: usize, end: usize| if end == 0 { edges[index].from } else { edges[index].to };
    let mut seen = vec![false; edges.len()];
    let mut found = Vec::new();
    // Open chains from their free ends first, then what is left closes on itself.
    let starts: Vec<(usize, usize)> = (0..edges.len())
        .flat_map(|index| [(index, 0), (index, 1)])
        .filter(|&(index, end)| joined[index][end].is_none())
        .chain((0..edges.len()).map(|index| (index, 0)))
        .collect();
    for (start, end) in starts {
        if seen[start] {
            continue;
        }
        let mut points = vec![point(start, end)];
        let (mut index, mut entered) = (start, end);
        let closed = loop {
            seen[index] = true;
            let out = 1 - entered;
            points.push(point(index, out));
            match joined[index][out] {
                Some((next, _)) if next == start => break true,
                Some((next, next_end)) if !seen[next] => (index, entered) = (next, next_end),
                _ => break false,
            }
        };
        found.push(Chain { points, closed });
    }
    found
}

/// The axes of a chain: its straight runs (consecutive segments within [`PARALLEL_DEGREES`] of
/// one direction), those at least [`CONNECTOR_FRACTION`] of the longest; the connectors at an
/// open chain's ends give the axis next to them the chain's far end as a naming end. A shorter
/// run at an end of an open chain is an axis too when the bubble at its outer end and the bubble
/// at the own other end of the axis next to it bear two names (see the module's reading rules).
fn axes_of(chain: &Chain, bubbles: &[Bubble]) -> Vec<Piece> {
    let mut runs: Vec<(usize, usize)> = Vec::new();
    for segment in 0..chain.points.len() - 1 {
        let along = |at: usize| (chain.points[at + 1] - chain.points[at]).normalize();
        match runs.last_mut() {
            Some((first, last))
                if parallel(along(*first), along(segment)) && along(*first).dot(along(segment)) > 0.0 =>
            {
                *last = segment
            }
            _ => runs.push((segment, segment)),
        }
    }
    let span = |&(first, last): &(usize, usize)| (chain.points[first], chain.points[last + 1]);
    let length = |run: &(usize, usize)| {
        let (from, to) = span(run);
        from.distance(to)
    };
    let longest = runs.iter().map(length).fold(0.0_f64, f64::max);
    let mut axis: Vec<bool> = runs
        .iter()
        .map(|run| chain.closed || length(run) >= CONNECTOR_FRACTION * longest)
        .collect();
    if !chain.closed && runs.len() > 1 {
        let name_at = |at: DVec2, behind: DVec2| {
            let end = NamingEnd {
                at,
                outward: (at - behind).normalize(),
            };
            bubble_at(&end, bubbles).map(|(_, name)| name)
        };
        // Each end run of the chain with the run next to it.
        for (end, next) in [(0, 1), (runs.len() - 1, runs.len() - 2)] {
            if axis[end] || !axis[next] {
                continue;
            }
            let ((from, to), (next_from, next_to)) = (span(&runs[end]), span(&runs[next]));
            // The chain's end and the corner, then the next axis' corner and its own other end.
            let ((outer, corner), (near, far)) = if end == 0 {
                ((from, to), (next_from, next_to))
            } else {
                ((to, from), (next_to, next_from))
            };
            if let (Some(own), Some(other)) = (name_at(outer, corner), name_at(far, near)) {
                axis[end] = own != other;
            }
        }
    }
    let mut pieces: Vec<Piece> = Vec::new();
    for (run, _) in runs.iter().zip(&axis).filter(|(_, axis)| **axis) {
        let (from, to) = span(run);
        pieces.push(Piece {
            from,
            to,
            extent: Extent::Segment,
            ends: Vec::new(),
        });
    }
    let count = chain.points.len();
    if !axis[0] {
        let outward = (chain.points[0] - chain.points[1]).normalize();
        pieces[0].ends.push(NamingEnd {
            at: chain.points[0],
            outward,
        });
    }
    if !axis[runs.len() - 1] {
        let outward = (chain.points[count - 1] - chain.points[count - 2]).normalize();
        let last = pieces.len() - 1;
        pieces[last].ends.push(NamingEnd {
            at: chain.points[count - 1],
            outward,
        });
    }
    pieces
}

/// The grid of one floor: the axes that meet `window` (a RAY or an XLINE cut to it), in
/// families, merged, named by their bubbles.
fn read_floor(name: &str, window: &Window, plan: &Plan, tolerance: f64) -> Draft {
    let mut pieces: Vec<Piece> = Vec::new();
    for piece in &plan.pieces {
        let along = piece.to - piece.from;
        let Some((low, high)) = window.clip(piece.from, along, piece.extent.range()) else {
            continue;
        };
        if piece.extent == Extent::Segment {
            pieces.push(Piece {
                from: piece.from,
                to: piece.to,
                extent: Extent::Segment,
                ends: piece.ends.clone(),
            });
        } else {
            let (from, to) = (piece.from + along * low, piece.from + along * high);
            if from.distance(to) > tolerance {
                pieces.push(Piece {
                    from,
                    to,
                    extent: piece.extent,
                    ends: Vec::new(),
                });
            }
        }
    }
    let mut groups: Vec<(DVec2, Vec<Merged>)> = Vec::new();
    for piece in &pieces {
        let dir = turned_up((piece.to - piece.from).normalize());
        let index = match groups.iter().position(|(family, _)| parallel(*family, dir)) {
            Some(index) => index,
            None => {
                groups.push((dir, Vec::new()));
                groups.len() - 1
            }
        };
        let (family, merged) = &mut groups[index];
        match merged.iter_mut().find(|line| line.holds(piece, tolerance)) {
            Some(line) => line.absorb(piece),
            None => merged.push(Merged::new(piece, *family)),
        }
    }
    let mut families: Vec<(Family, Vec<LineFacts>)> = groups
        .into_iter()
        .map(|(dir, mut merged)| {
            let across = turned_up(dir.perp());
            merged.sort_by(|a, b| {
                let offset = |line: &Merged| ((line.from() + line.to()) * 0.5).dot(across);
                offset(a).total_cmp(&offset(b))
            });
            let (lines, facts): (Vec<GridLine>, Vec<LineFacts>) = merged
                .iter()
                .map(|line| {
                    let (name, facts) = line_name(line, &plan.bubbles, &plan.loose);
                    (
                        GridLine {
                            name,
                            hand: false,
                            from_stored: false,
                            off: false,
                            from: line.from().to_array(),
                            to: line.to().to_array(),
                        },
                        facts,
                    )
                })
                .unzip();
            let angle_deg = angle_deg(lines[0].from, lines[0].to);
            (Family { angle_deg, lines }, facts)
        })
        .collect();
    families.sort_by(|a, b| a.0.angle_deg.total_cmp(&b.0.angle_deg));
    let (families, facts) = families.into_iter().unzip();
    let outlines = plan
        .outlines
        .iter()
        .filter(|path| window.meets_path(&path.points, true))
        .count();
    Draft {
        grid: FloorGrid {
            floor: name.to_owned(),
            like: 0,
            order: Vec::new(),
            families,
            notes: Vec::new(),
        },
        facts,
        outlines,
        carried: None,
    }
}

/// The angle of the line from `from` to `to`, degrees in [0, 180).
fn angle_deg(from: [f64; 2], to: [f64; 2]) -> f64 {
    let dir = turned_up((DVec2::from(to) - DVec2::from(from)).normalize_or_zero());
    dir.y.atan2(dir.x).to_degrees()
}

/// The name the bubbles at a line's naming ends give it: the two ends of its drawn pieces and
/// the far ends of the connectors they join. At an end no bubble of the roles' layers names, the
/// circle standing there names it ([`Loose::name_at`]), as strong as a circle bubble.
fn line_name(line: &Merged, bubbles: &[Bubble], loose: &Loose) -> (Option<String>, LineFacts) {
    let mut facts = LineFacts::default();
    let Some((low, high)) = line.finite else {
        facts.xline = true;
        return (None, facts);
    };
    let own = [
        NamingEnd {
            at: line.point + line.dir * low,
            outward: -line.dir,
        },
        NamingEnd {
            at: line.point + line.dir * high,
            outward: line.dir,
        },
    ];
    // The bubble at each end and whether it is a circle of no role's layer.
    let named: Vec<(BubbleKind, &str, bool)> = own
        .iter()
        .chain(&line.ends)
        .filter_map(|end| match bubble_at(end, bubbles) {
            Some((kind, name)) => Some((kind, name, false)),
            None => loose.name_at(end).map(|name| (BubbleKind::Outline, name, true)),
        })
        .collect();
    let Some(strongest) = named.iter().map(|(kind, _, _)| *kind).max() else {
        return (None, facts);
    };
    let mut strong: Vec<&str> = named
        .iter()
        .filter(|(kind, _, _)| *kind == strongest)
        .map(|(_, name, _)| *name)
        .collect();
    strong.dedup();
    strong.sort_unstable();
    strong.dedup();
    let other = named.iter().map(|(_, name, _)| *name).find(|name| *name != strong[0]);
    if strong.len() > 1 {
        facts.conflict = Some((strong[0].to_owned(), strong[1].to_owned(), false));
        return (None, facts);
    }
    if let Some(other) = other {
        facts.conflict = Some((other.to_owned(), strong[0].to_owned(), true));
    }
    // Read from the circles alone: a bubble of the roles' layers with that name makes it theirs.
    facts.circled = named.iter().any(|(_, name, circled)| *circled && *name == strong[0])
        && !named.iter().any(|(_, name, circled)| !*circled && *name == strong[0]);
    (Some(strong[0].to_owned()), facts)
}

/// The bubble that names a line end (see the module's end rule): of the bubbles whose anchor lies
/// ahead of the end within their reach, behind it by no more than their size and within their
/// size of the line sideways, the strongest kind, then the nearest.
fn bubble_at<'b>(end: &NamingEnd, bubbles: &'b [Bubble]) -> Option<(BubbleKind, &'b str)> {
    bubbles
        .iter()
        .filter_map(|bubble| {
            let offset = bubble.anchor - end.at;
            let (along, across) = (offset.dot(end.outward), offset.perp_dot(end.outward).abs());
            (across <= bubble.size && along >= -bubble.size && along <= bubble.reach)
                .then(|| (bubble, offset.length()))
        })
        .min_by(|(a, a_distance), (b, b_distance)| b.kind.cmp(&a.kind).then(a_distance.total_cmp(b_distance)))
        .map(|(bubble, _)| (bubble.kind, bubble.name.as_str()))
}

/// The class of a family's names, for the default order: letters, then numbers, then neither.
/// A line out of the grid has no say.
fn class_of(family: &Family) -> u8 {
    let (mut letters, mut numbers) = (0, 0);
    for name in family
        .lines
        .iter()
        .filter(|line| !line.off)
        .filter_map(|line| line.name.as_deref())
    {
        match name.chars().next() {
            Some(first) if first.is_alphabetic() => letters += 1,
            Some(first) if first.is_numeric() => numbers += 1,
            _ => {}
        }
    }
    match letters.cmp(&numbers) {
        std::cmp::Ordering::Greater => 0,
        std::cmp::Ordering::Less => 1,
        std::cmp::Ordering::Equal => 2,
    }
}

/// The default order of a floor's families: letters before numbers; of two of one class, the
/// one nearer the vertical first; then the angle order.
fn default_order(families: &[Family]) -> Vec<usize> {
    let mut order: Vec<usize> = (0..families.len()).collect();
    order.sort_by(|&a, &b| {
        let key = |index: usize| {
            let family = &families[index];
            (class_of(family), (family.angle_deg - 90.0).abs())
        };
        let (first, second) = (key(a), key(b));
        first
            .0
            .cmp(&second.0)
            .then(first.1.total_cmp(&second.1))
            .then(a.cmp(&b))
    });
    order
}

/// The unit direction of each family of a floor.
fn directions(families: &[Family]) -> Vec<DVec2> {
    families.iter().map(|family| family_frame(family).0).collect()
}

/// Sets each floor's `like`: the first floor whose families run in the same directions.
fn set_like(floors: &mut [FloorGrid]) {
    let all: Vec<Vec<DVec2>> = floors.iter().map(|floor| directions(&floor.families)).collect();
    let same = |a: &[DVec2], b: &[DVec2]| {
        a.len() == b.len() && a.iter().all(|own| b.iter().any(|other| parallel(*own, *other)))
    };
    for (index, floor) in floors.iter_mut().enumerate() {
        floor.like = (0..index).find(|&earlier| same(&all[earlier], &all[index])).unwrap_or(index);
    }
}

/// Carries the engineer's decisions over from the stored grid (see the module's review rules):
/// per floor of the same name, a stored family to the fresh family of its direction, a stored
/// line to the fresh line at its offset; a matched line takes the stored hand name (or hand
/// unname) and the stored off state, and the stored order is kept through the family match. A
/// fresh line no bubble names that lies where a stored line lies (same family, both ends within
/// `tolerance`) takes the stored line's name whatever it came from ([`GridLine::from_stored`]).
fn carry(drafts: &mut [Draft], stored: &PlanGrid, tolerance: f64, kept: &mut Kept) {
    for old in &stored.floors {
        let title = floor_title(&old.floor);
        let set: Vec<&GridLine> = old
            .families
            .iter()
            .flat_map(|family| &family.lines)
            .filter(|line| line.hand || line.off)
            .collect();
        let Some(draft) = drafts
            .iter_mut()
            .find(|draft| draft.grid.floor.trim().eq_ignore_ascii_case(old.floor.trim()))
        else {
            let what = lost_parts(old.families.len() > 1, &set);
            if !what.is_empty() {
                kept.lost.push(format!(
                    "{title} of the stored grid is not a floor of the drawing now, so {what} on it {} not kept.",
                    if what.contains(" and ") || what.starts_with(|c: char| c.is_ascii_digit() && c != '1') { "are" } else { "is" }
                ));
            }
            continue;
        };
        let fresh = directions(&draft.grid.families);
        let mut matched: Vec<Option<usize>> = Vec::with_capacity(old.families.len());
        for family in &old.families {
            let dir = family_frame(family).0;
            let found = (0..fresh.len()).find(|&index| !matched.contains(&Some(index)) && parallel(fresh[index], dir));
            matched.push(found);
        }
        for (family, target) in old.families.iter().zip(&matched) {
            let Some(target) = *target else {
                let set: Vec<&GridLine> = family.lines.iter().filter(|line| line.hand || line.off).collect();
                let what = lost_parts(old.families.len() > 1, &set);
                if !what.is_empty() {
                    kept.lost.push(format!(
                        "{title}: no family runs at {:.1}° now, so {what} set on it {} not kept.",
                        family.angle_deg,
                        if what.contains(" and ") || what.starts_with(|c: char| c.is_ascii_digit() && c != '1') { "are" } else { "is" }
                    ));
                }
                continue;
            };
            let lines = &mut draft.grid.families[target].lines;
            for line in family.lines.iter().filter(|line| line.hand || line.off) {
                let middle = (DVec2::from(line.from) + DVec2::from(line.to)) * 0.5;
                let at = lines.iter_mut().find(|fresh| {
                    let from = DVec2::from(fresh.from);
                    let dir = (DVec2::from(fresh.to) - from).normalize_or_zero();
                    (middle - from).perp_dot(dir).abs() <= tolerance
                });
                match at {
                    Some(fresh) => {
                        if line.hand {
                            fresh.name = line.name.clone();
                            fresh.hand = true;
                            kept.names += 1;
                        }
                        if line.off {
                            fresh.off = true;
                            kept.off += 1;
                        }
                    }
                    None => kept.lost.push(format!("{title}: {} has no line at its place now.", lost_line(line))),
                }
            }
            // A name the stored grid holds stays while the drawing shows the same line with no
            // name of its own: a fresh line no bubble names (the drawing speaks first) that lies
            // where a stored line lies, both ends, takes its name, whatever it came from. A
            // stored name the engineer typed is carried above, as it always was.
            let facts = &draft.facts[target];
            for line in family.lines.iter().filter(|line| !line.hand && line.name.is_some()) {
                let (from, to) = (DVec2::from(line.from), DVec2::from(line.to));
                let there = |a: DVec2, b: DVec2| a.distance(from) <= tolerance && b.distance(to) <= tolerance;
                let at = lines.iter().zip(facts).position(|(fresh, fact)| {
                    let (a, b) = (DVec2::from(fresh.from), DVec2::from(fresh.to));
                    fresh.name.is_none() && !fresh.hand && fact.conflict.is_none() && (there(a, b) || there(b, a))
                });
                if let Some(at) = at {
                    lines[at].name = line.name.clone();
                    lines[at].from_stored = true;
                }
            }
        }
        let order: Vec<usize> = old.order.iter().filter_map(|&family| matched.get(family).copied().flatten()).collect();
        if order.len() > 1 {
            kept.orders += 1;
        }
        if !order.is_empty() {
            draft.carried = Some(order);
        }
    }
}

/// What a stored line set by the engineer was, for a sentence of [`Kept::lost`].
fn lost_line(line: &GridLine) -> String {
    let what = match (&line.name, line.hand) {
        (Some(name), true) => format!("the stored name \"{name}\""),
        (None, true) => "a line unnamed by hand".to_owned(),
        (Some(name), false) => format!("the line \"{name}\" taken out of the grid"),
        (None, false) => "an unnamed line taken out of the grid".to_owned(),
    };
    if line.hand && line.off {
        format!("{what}, which was taken out of the grid,")
    } else {
        what
    }
}

/// What a stored family or floor carried that is lost with it: its place in the order (`order`),
/// the names set by hand and the lines taken out among `set`; empty when it carried nothing.
fn lost_parts(order: bool, set: &[&GridLine]) -> String {
    let count = |number: usize, one: &str, many: &str| match number {
        0 => None,
        1 => Some(format!("1 {one}")),
        _ => Some(format!("{number} {many}")),
    };
    let parts: Vec<String> = [
        order.then(|| "its place in the order".to_owned()),
        count(set.iter().filter(|line| line.hand).count(), "name set by hand", "names set by hand"),
        count(set.iter().filter(|line| line.off).count(), "line taken out of the grid", "lines taken out of the grid"),
    ]
    .into_iter()
    .flatten()
    .collect();
    match parts.len() {
        0 => String::new(),
        1 => parts[0].clone(),
        _ => format!("{} and {}", parts[..parts.len() - 1].join(", "), parts[parts.len() - 1]),
    }
}

/// Line numbers counted from 1 across the family, as a note names them.
fn counted(lines: &[usize]) -> String {
    let numbers: Vec<String> = lines.iter().map(|index| (index + 1).to_string()).collect();
    if numbers.len() == 1 {
        format!("line {}", numbers[0])
    } else {
        format!("lines {}", numbers.join(", "))
    }
}

/// What the reading of a floor could not settle, after the engineer's names; families and lines
/// counted from 1, as the review shows them. A line out of the grid, or named by hand, needs no
/// note.
fn notes(draft: &Draft) -> Vec<String> {
    let grid = &draft.grid;
    let title = floor_title(&grid.floor);
    let mut notes = Vec::new();
    if draft.outlines > 0 {
        notes.push(format!(
            "{title}: {} on the axes layers {} no name inside, so {} not read as {}.",
            if draft.outlines == 1 { "1 closed outline".to_owned() } else { format!("{} closed outlines", draft.outlines) },
            if draft.outlines == 1 { "holds" } else { "hold" },
            if draft.outlines == 1 { "it is" } else { "they are" },
            if draft.outlines == 1 { "an axis" } else { "axes" },
        ));
    }
    if grid.families.is_empty() {
        notes.push(format!("{title}: no axis line meets its boundary."));
        return notes;
    }
    let circled = grid
        .families
        .iter()
        .zip(&draft.facts)
        .flat_map(|(family, facts)| family.lines.iter().zip(facts))
        .filter(|(line, fact)| fact.circled && line.name.is_some() && !line.hand && !line.off)
        .count();
    if circled > 0 {
        notes.push(format!(
            "{title}: {} read from the circles at the ends of the axes (no layer of the Axes or Bubbles roles holds {}).",
            if circled == 1 { "1 axis name is".to_owned() } else { format!("{circled} axis names are") },
            if circled == 1 { "it" } else { "them" },
        ));
    }
    let stored = grid
        .families
        .iter()
        .flat_map(|family| &family.lines)
        .filter(|line| line.from_stored && line.name.is_some() && !line.hand && !line.off)
        .count();
    if stored > 0 {
        notes.push(format!(
            "{title}: {} kept from the stored grid (the drawing shows {} with no bubble).",
            if stored == 1 { "1 name is".to_owned() } else { format!("{stored} names are") },
            if stored == 1 { "this line" } else { "these lines" },
        ));
    }
    // The note on repeated names goes here, before the notes of the families.
    let lead = notes.len();
    let mut repeated = 0;
    for (index, (family, facts)) in grid.families.iter().zip(&draft.facts).enumerate() {
        let at = format!(
            "{title}, family {} (axes at {:.1}°, lines counted from 1 across it)",
            index + 1,
            family.angle_deg
        );
        let mut unnamed = Vec::new();
        for (line_index, (line, fact)) in family.lines.iter().zip(facts).enumerate() {
            if line.hand || line.off {
                continue;
            }
            if fact.xline {
                notes.push(format!(
                    "{at}: {} is an xline or a ray, which has no end for a bubble; it reads \"?\" unless it is named here.",
                    counted(&[line_index])
                ));
            } else if let Some((first, second, used)) = &fact.conflict {
                let outcome = if *used {
                    format!("\"{}\" is used", line.name.as_deref().unwrap_or("?"))
                } else {
                    "it reads \"?\" unless it is named here".to_owned()
                };
                notes.push(format!(
                    "{at}: {} is named \"{first}\" at one end and \"{second}\" at another; {outcome}.",
                    counted(&[line_index])
                ));
            } else if line.name.is_none() {
                unnamed.push(line_index);
            }
        }
        if !unnamed.is_empty() {
            notes.push(format!(
                "{at}: no bubble names {}; {} \"?\" unless named here.",
                counted(&unnamed),
                if unnamed.len() == 1 { "it reads" } else { "they read" }
            ));
        }
        let mut seen: Vec<(&str, Vec<usize>)> = Vec::new();
        for (line_index, line) in family.lines.iter().enumerate().filter(|(_, line)| !line.off) {
            let Some(name) = line.name.as_deref() else {
                continue;
            };
            match seen.iter_mut().find(|(own, _)| *own == name) {
                Some((_, lines)) => lines.push(line_index),
                None => seen.push((name, vec![line_index])),
            }
        }
        for (name, lines) in seen.into_iter().filter(|(_, lines)| lines.len() > 1) {
            notes.push(format!("{at}: the name \"{name}\" is on {}.", counted(&lines)));
            repeated += 1;
        }
    }
    if repeated > 0 {
        // One grid holds each name once: names that repeat are, most often, the grids of several plans read as one.
        let remedy = if grid.floor.trim().is_empty() {
            "A drawing that holds several plans is read plan by plan once the Floors table gives each plan its rectangle"
        } else {
            "A floor whose rectangle in the Floors table holds several plans is read plan by plan once each plan is its own floor"
        };
        notes.insert(
            lead,
            format!(
                "{title}: {} on more than one line. {remedy}; then read the grid again.",
                if repeated == 1 { "1 name is".to_owned() } else { format!("{repeated} names are each") }
            ),
        );
    }
    notes
}

/// The floor header of the record.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct FloorEntry {
    kind: String,
    floor: String,
    order: Vec<usize>,
}

/// A line of the record; `hand` and `off` read as false when an entry leaves them out.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct LineEntry {
    kind: String,
    floor: String,
    family: usize,
    name: Option<String>,
    #[serde(default)]
    hand: bool,
    #[serde(default)]
    off: bool,
    from: [f64; 2],
    to: [f64; 2],
}

impl PlanGrid {
    /// The grid as the record keeps it, for the plugin to write: the version and the entries.
    pub fn stored(&self) -> StoredText {
        let mut entries = Vec::new();
        for floor in &self.floors {
            entries.push(json(&FloorEntry {
                kind: "floor".to_owned(),
                floor: floor.floor.clone(),
                order: floor.order.clone(),
            }));
            for (index, family) in floor.families.iter().enumerate() {
                for line in &family.lines {
                    entries.push(json(&LineEntry {
                        kind: "line".to_owned(),
                        floor: floor.floor.clone(),
                        family: index,
                        name: line.name.clone(),
                        hand: line.hand,
                        off: line.off,
                        from: line.from,
                        to: line.to,
                    }));
                }
            }
        }
        StoredText {
            version: GRID_VERSION,
            entries,
        }
    }

    /// Reads the record's entries back, refusing what this build cannot take as it is: the
    /// version first, then each entry.
    pub fn from_stored(entries: &[XRecordEntry]) -> Result<Self, String> {
        stored_version(entries, GRID_VERSION)?;
        let mut grid = Self::default();
        for entry in entries {
            match (entry.code, &entry.value) {
                (70, XRecordValue::Int16(_)) => {}
                (1, XRecordValue::String(text)) => {
                    let value: serde_json::Value = serde_json::from_str(text)
                        .map_err(|error| format!("an entry is unreadable ({error})"))?;
                    match value["kind"].as_str() {
                        Some("floor") => {
                            let header: FloorEntry = serde_json::from_value(value)
                                .map_err(|error| format!("a floor is unreadable ({error})"))?;
                            if grid.floor(&header.floor).is_some() {
                                return Err(format!("the floor \"{}\" is in it twice", header.floor));
                            }
                            grid.floors.push(FloorGrid {
                                floor: header.floor,
                                like: 0,
                                order: header.order,
                                families: Vec::new(),
                                notes: Vec::new(),
                            });
                        }
                        Some("line") => {
                            let line: LineEntry = serde_json::from_value(value)
                                .map_err(|error| format!("a line is unreadable ({error})"))?;
                            let Some(floor) = grid.floors.last_mut() else {
                                return Err("a line comes before any floor".to_owned());
                            };
                            if line.floor != floor.floor {
                                return Err(format!(
                                    "a line of floor \"{}\" is under floor \"{}\"",
                                    line.floor, floor.floor
                                ));
                            }
                            if line.family == floor.families.len() {
                                floor.families.push(Family {
                                    angle_deg: angle_deg(line.from, line.to),
                                    lines: Vec::new(),
                                });
                            } else if line.family + 1 != floor.families.len() {
                                return Err(format!(
                                    "the lines of floor \"{}\" are not in the order of their families",
                                    floor.floor
                                ));
                            }
                            let (from, to) = (DVec2::from(line.from), DVec2::from(line.to));
                            if !(from.is_finite() && to.is_finite() && from != to) {
                                return Err(format!(
                                    "a line of floor \"{}\" has no length",
                                    floor.floor
                                ));
                            }
                            if line.name.as_deref().is_some_and(|name| name.trim().is_empty()) {
                                return Err(format!(
                                    "a line of floor \"{}\" has an empty name",
                                    floor.floor
                                ));
                            }
                            floor.families[line.family].lines.push(GridLine {
                                name: line.name,
                                hand: line.hand,
                                from_stored: false,
                                off: line.off,
                                from: line.from,
                                to: line.to,
                            });
                        }
                        other => {
                            return Err(format!(
                                "an entry is of the kind {}, which is not known",
                                other.map_or_else(|| "(none)".to_owned(), |kind| format!("\"{kind}\""))
                            ))
                        }
                    }
                }
                (code, value) => {
                    return Err(format!(
                        "it holds an unexpected value (code {code}: {value:?})"
                    ))
                }
            }
        }
        for floor in &grid.floors {
            let mut sorted = floor.order.clone();
            sorted.sort_unstable();
            if sorted != (0..floor.families.len()).collect::<Vec<_>>() {
                return Err(format!(
                    "the order of floor \"{}\" is not an order of its families",
                    floor.floor
                ));
            }
        }
        set_like(&mut grid.floors);
        Ok(grid)
    }

    /// The grid with every coordinate times `factor` (drawing units to metres, say).
    pub fn scaled(&self, factor: f64) -> PlanGrid {
        let scale = |point: [f64; 2]| [point[0] * factor, point[1] * factor];
        let mut grid = self.clone();
        for line in grid
            .floors
            .iter_mut()
            .flat_map(|floor| floor.families.iter_mut())
            .flat_map(|family| family.lines.iter_mut())
        {
            line.from = scale(line.from);
            line.to = scale(line.to);
        }
        grid
    }

    /// The grid with every line of the floor called `name` (not case sensitive) moved by `shift`, drawing units; the
    /// other floors are as they were. A floor the grid does not hold changes nothing.
    pub fn moved(&self, name: &str, shift: [f64; 2]) -> PlanGrid {
        let mut grid = self.clone();
        if let Some(floor) = grid
            .floors
            .iter_mut()
            .find(|floor| floor.floor.trim().eq_ignore_ascii_case(name.trim()))
        {
            for line in floor.families.iter_mut().flat_map(|family| family.lines.iter_mut()) {
                line.from = [line.from[0] + shift[0], line.from[1] + shift[1]];
                line.to = [line.to[0] + shift[0], line.to[1] + shift[1]];
            }
        }
        grid
    }

    /// The record as the AutoCAD session's commit carries it, so the plugin can write it into the drawing in the
    /// transaction of the commit: `{"name":..,"entries":[{"code":70,"i16":1},{"code":1,"s":".."},..]}`, the entries
    /// [`write`] stores.
    pub fn xrecord_json(&self) -> serde_json::Value {
        let stored = self.stored();
        let mut entries = vec![serde_json::json!({"code":70,"i16":stored.version})];
        entries.extend(
            stored
                .entries
                .into_iter()
                .map(|text| serde_json::json!({"code":1,"s":text})),
        );
        serde_json::json!({"name":GRID_RECORD,"entries":entries})
    }

    /// The grid of the floor called `name` (not case sensitive).
    pub fn floor(&self, name: &str) -> Option<&FloorGrid> {
        self.floors
            .iter()
            .find(|floor| floor.floor.trim().eq_ignore_ascii_case(name.trim()))
    }

    /// Where a column of the floor called `floor` stands: its `centre` and its closed `outline`,
    /// in the units of the grid ([`FloorGrid::place`]). A floor the grid does not hold has no
    /// axis line.
    pub fn place(&self, floor: &str, centre: [f64; 2], outline: &[[f64; 2]]) -> Place {
        let Some(grid) = self.floor(floor) else {
            return no_axes(floor);
        };
        let outline: Vec<DVec2> = outline.iter().copied().map(DVec2::from).collect();
        grid.place(DVec2::from(centre), &outline)
    }
}

/// One entry of the record as JSON. These plain records always serialise; an empty entry, were
/// one not to, is refused by the check in [`write`] and by the reading of the record.
fn json<T: Serialize>(value: &T) -> String {
    serde_json::to_string(value).unwrap_or_default()
}

/// The grid stored in the drawing: `None` when it has none, an error naming what is wrong when
/// the record cannot be taken as it is.
pub fn read(doc: &CadDocument) -> Result<Option<PlanGrid>, String> {
    let Some(owner) = settings_owner(doc) else {
        return Ok(None);
    };
    let Some(record) = doc.xrecord(owner, GRID_RECORD) else {
        return Ok(None);
    };
    PlanGrid::from_stored(&record.entries)
        .map(Some)
        .map_err(|reason| format!("The grid stored in this drawing cannot be read: {reason}."))
}

/// The stored grid of a drawing together with the sentence that says the drawing no longer shows it ([`stale_note`]), worked
/// out ONCE for a drawing: the check reads the whole drawing's axes again (about a second on a five-floor plan), so a reply
/// that builds more than one detail (the beam lines, the columns' detail) takes it here and hands it to each of them.
#[derive(Debug, Clone)]
pub struct Checked {
    /// What [`read`] gives: the stored grid in drawing units, none stored, or the reason the record cannot be taken.
    pub stored: Result<Option<PlanGrid>, String>,
    /// The out-of-date sentence; `None` while the drawing shows the grid as stored (or no grid is stored).
    pub stale: Option<String>,
}

impl Checked {
    /// Reads the stored grid and, when there is one, checks it against the drawing.
    pub fn of(doc: &CadDocument) -> Self {
        let stored = read(doc);
        let stale = match &stored {
            Ok(Some(grid)) => stale_note(doc, grid),
            _ => None,
        };
        Checked { stored, stale }
    }
}

/// The floors of the stored grid `stored` that the drawing no longer shows as stored: a fresh
/// reading (the engineer's decisions kept) gives the floor other lines or other names, or the
/// drawing has no floor of that name now. A floor box, the axes or their layers changed after the
/// grid was stored, so every place worked out from the stored lines of such a floor is out of
/// date. When the axes cannot be read at all, every stored floor is. A floor of the floors table whose box shows no
/// axis line now is not: it stands on its converted copy, which draws no axes, and the grid moved there with it is
/// all the grid it has.
pub fn stale_floors(doc: &CadDocument, stored: &PlanGrid) -> Vec<String> {
    // The fresh reading takes the unit the drawing proves; where it proves none, the stored grid
    // was read under a unit the engineer chose, which is the header's once it is applied.
    let header = doc.header.insertion_units;
    let fresh = match read_plan_proven(doc, &ReadRequest::default()) {
        GridRead { unit: Some(GridUnit { used: None, .. }), .. } => read_plan_proven(
            doc,
            &ReadRequest {
                unit: Some(header),
                ..ReadRequest::default()
            },
        ),
        read => read,
    };
    let used = fresh.unit.as_ref().and_then(|unit| unit.used).unwrap_or(header);
    let Ok(fresh) = fresh.grid else {
        return stored.floors.iter().map(|floor| floor.floor.clone()).collect();
    };
    let tolerance = cm_to_drawing_for(used, TOLERANCE_CM).unwrap_or(0.0);
    let near = |a: [f64; 2], b: [f64; 2]| DVec2::from(a).distance(DVec2::from(b)) <= tolerance;
    let same = |old: &FloorGrid, new: &FloorGrid| {
        old.families.len() == new.families.len()
            && old.families.iter().zip(&new.families).all(|(old, new)| {
                old.lines.len() == new.lines.len()
                    && old.lines.iter().zip(&new.lines).all(|(old, new)| {
                        old.name == new.name && old.off == new.off && near(old.from, new.from) && near(old.to, new.to)
                    })
            })
    };
    // Nothing newer is drawn to follow where the box of a floor still in the table shows no axis line.
    let table = super::floors::read(doc).ok().flatten();
    let bare = |name: &str| {
        table.as_ref().is_some_and(|floors| floors.find(name).is_some())
            && !fresh.floor(name).is_some_and(|new| new.families.iter().any(|family| !family.lines.is_empty()))
    };
    stored
        .floors
        .iter()
        .filter(|old| !bare(&old.floor) && !fresh.floor(&old.floor).is_some_and(|new| same(old, new)))
        .map(|old| old.floor.clone())
        .collect()
}

/// The one sentence that says the stored grid is out of date, naming its floors
/// ([`stale_floors`]); `None` while every stored floor is what the drawing shows. Whoever places
/// anything by the stored grid lists it.
pub fn stale_note(doc: &CadDocument, stored: &PlanGrid) -> Option<String> {
    let stale = stale_floors(doc, stored);
    if stale.is_empty() {
        return None;
    }
    let floors: Vec<String> = stale.iter().map(|floor| floor_phrase(floor)).collect();
    Some(format!(
        "The grid stored for {} is not the grid the drawing shows now (a floor box, the axes or their layers changed after it was read): the places follow the stored grid until Read Grid (STRGRIDREAD) is run again.",
        floors.join(", ")
    ))
}

/// Writes `grid` as the drawing's grid, replacing the whole record (its name is ours alone),
/// once its entries read back. The caller records the undo step around it.
pub fn write(doc: &mut CadDocument, grid: &PlanGrid) -> Result<(), String> {
    let owner = settings_owner(doc).ok_or_else(|| "No drawing settings owner.".to_owned())?;
    let stored = grid.stored();
    let mut entries = vec![XRecordEntry::int16(70, stored.version)];
    entries.extend(stored.entries.into_iter().map(|text| XRecordEntry::string(1, text)));
    PlanGrid::from_stored(&entries).map_err(|reason| format!("The grid cannot be stored: {reason}."))?;
    doc.ensure_xrecord(owner, GRID_RECORD);
    let record = doc
        .xrecord_mut(owner, GRID_RECORD)
        .ok_or_else(|| super::StructError::Malformed.to_string())?;
    record.entries = entries;
    Ok(())
}

impl FloorGrid {
    /// The axes a column of this floor is set out from: the lines in use (not taken out), each
    /// as the infinite line through its drawn ends.
    pub(crate) fn axes(&self) -> Vec<Axis> {
        self.families
            .iter()
            .flat_map(|family| &family.lines)
            .filter(|line| !line.off)
            .map(Axis::of_line)
            .collect()
    }

    /// The shift that carries the named intersections of `other` onto this floor: over every pair
    /// of lines of two families named (and not off) in both floors, the median of (here - there).
    /// Some only when at least two such intersections agree with that median within `tolerance`
    /// (drawing units), so one stray name cannot move a floor.
    pub fn offset_to(&self, other: &FloorGrid, tolerance: f64) -> Option<DVec2> {
        let here = self.named_axes();
        let there = other.named_axes();
        let find = |name: &str| there.iter().find(|(other_name, _, _)| *other_name == name);
        let mut shifts: Vec<DVec2> = Vec::new();
        for (index, (name_a, axis_a, family_a)) in here.iter().enumerate() {
            for (name_b, axis_b, family_b) in &here[index + 1..] {
                if family_a == family_b || parallel(axis_a.dir, axis_b.dir) {
                    continue;
                }
                let (Some((_, other_a, other_family_a)), Some((_, other_b, other_family_b))) =
                    (find(*name_a), find(*name_b))
                else {
                    continue;
                };
                if other_family_a == other_family_b || parallel(other_a.dir, other_b.dir) {
                    continue;
                }
                if let (Some(at), Some(was)) = (crossing(axis_a, axis_b), crossing(other_a, other_b)) {
                    shifts.push(at - was);
                }
            }
        }
        let median = |values: Vec<f64>| -> Option<f64> {
            let mut values = values;
            values.sort_by(f64::total_cmp);
            let count = values.len();
            match count {
                0 => None,
                _ if count % 2 == 1 => Some(values[count / 2]),
                _ => Some((values[count / 2 - 1] + values[count / 2]) * 0.5),
            }
        };
        let shift = DVec2::new(
            median(shifts.iter().map(|shift| shift.x).collect())?,
            median(shifts.iter().map(|shift| shift.y).collect())?,
        );
        let agree = shifts.iter().filter(|each| each.distance(shift) <= tolerance).count();
        (agree >= 2).then_some(shift)
    }

    /// The named lines in use, each once (the first of a name), as (name, axis, family index).
    fn named_axes(&self) -> Vec<(&str, Axis, usize)> {
        let mut named: Vec<(&str, Axis, usize)> = Vec::new();
        for (family, lines) in self.families.iter().enumerate() {
            for line in lines.lines.iter().filter(|line| !line.off) {
                let Some(name) = line.name.as_deref() else {
                    continue;
                };
                let axis = Axis::of_line(line);
                if axis.dir.is_finite() && !named.iter().any(|(seen, _, _)| *seen == name) {
                    named.push((name, axis, family));
                }
            }
        }
        named
    }

    /// Where a column stands: `centre` and its closed `outline`, in the units of the grid (see
    /// the module's place rule).
    pub fn place(&self, centre: DVec2, outline: &[DVec2]) -> Place {
        let used = |family: &Family| family.lines.iter().any(|line| !line.off);
        let drawn: Vec<usize> = self
            .order
            .iter()
            .copied()
            .filter(|&index| self.families.get(index).is_some_and(used))
            .collect();
        if drawn.is_empty() {
            return no_axes(&self.floor);
        }
        let named = self
            .families
            .iter()
            .flat_map(|family| &family.lines)
            .any(|line| !line.off && line.name.is_some());
        if !named {
            return Place::Unknown {
                cell: AXES_NOT_NAMED.to_owned(),
                why: format!(
                    "No grid axis of {} is named: name them in Read Grid (STRGRIDREAD).",
                    floor_phrase(&self.floor)
                ),
            };
        }
        let points: Vec<DVec2> = if outline.is_empty() {
            vec![centre]
        } else {
            outline.to_vec()
        };
        // Families of one floor are never within PARALLEL_DEGREES of each other (such lines are
        // one family); the test keeps the rule whole for a stored grid.
        let direction = |index: usize| family_frame(&self.families[index]).0;
        let read = |index: usize, extended: bool| part(&self.families[index], centre, &points, extended);
        let reaching: Vec<Option<(String, usize, bool)>> = drawn.iter().map(|&index| read(index, false)).collect();
        let (first, first_part, reached) = match reaching.iter().position(Option::is_some) {
            Some(at) => (at, reaching[at].clone(), true),
            None => (0, read(drawn[0], true), false),
        };
        let Some(first_part) = first_part else {
            return no_axes(&self.floor);
        };
        let later = (first + 1..drawn.len()).find(|&at| {
            reached && reaching[at].is_some() && !parallel(direction(drawn[at]), direction(drawn[first]))
        });
        let second = match later {
            Some(at) => Some((at, reaching[at].clone(), true)),
            None => (0..drawn.len())
                .filter(|&at| at != first && (reached || at > first))
                .find(|&at| !parallel(direction(drawn[at]), direction(drawn[first])))
                .map(|at| (at, read(drawn[at], true), false)),
        };
        let (text, rank, named) = first_part;
        match second {
            Some((at, Some((other, other_rank, other_named)), other_reached)) => {
                let complete = reached && other_reached && named && other_named;
                let (text, rank) = if at < first {
                    (format!("{other}-{text}"), [other_rank, rank])
                } else {
                    (format!("{text}-{other}"), [rank, other_rank])
                };
                Place::At {
                    text,
                    rank,
                    complete,
                }
            }
            _ => Place::At {
                text,
                rank: [rank, 0],
                complete: false,
            },
        }
    }
}

/// The place of a column of a floor that has no grid axis line.
fn no_axes(floor: &str) -> Place {
    Place::Unknown {
        cell: NO_GRID_AXES.to_owned(),
        why: format!(
            "{} has no grid axis line: read the grid with Read Grid (STRGRIDREAD).",
            floor_title(floor)
        ),
    }
}

/// The unit direction of a family (angle in [0, pi)) and the unit vector across it its lines
/// are ordered along.
fn family_frame(family: &Family) -> (DVec2, DVec2) {
    let line = &family.lines[0];
    let dir = turned_up((DVec2::from(line.to) - DVec2::from(line.from)).normalize_or_zero());
    (dir, turned_up(dir.perp()))
}

/// A column's part of the place along one family, from the lines that count: those in the grid
/// that reach the column (every one in the grid with `extended`). The name of the counting line
/// through its outline, nearest the centre when several are; else `B/C` between the nearest
/// counting lines on its two sides, `(A)` beyond the first or the last; with its rank in half
/// steps (see [`Place::At`]) and whether every line it names has a name. `None` when no line
/// counts.
fn part(family: &Family, centre: DVec2, points: &[DVec2], extended: bool) -> Option<(String, usize, bool)> {
    let (_, across) = family_frame(family);
    let size = points
        .iter()
        .chain(std::iter::once(&centre))
        .fold(1.0_f64, |size, point| size.max(point.abs().max_element()));
    let touch = ON_LINE_RELATIVE * size;
    let name = |index: usize| {
        family.lines[index]
            .name
            .clone()
            .unwrap_or_else(|| "?".to_owned())
    };
    let named = |index: usize| family.lines[index].name.is_some();
    let mut through: Option<(f64, usize)> = None;
    let mut below: Option<usize> = None;
    let mut above: Option<usize> = None;
    for (index, line) in family.lines.iter().enumerate() {
        if line.off || !(extended || reaches(line, points, touch)) {
            continue;
        }
        let from = DVec2::from(line.from);
        let mut normal = (DVec2::from(line.to) - from).normalize_or_zero().perp();
        if normal.dot(across) < 0.0 {
            normal = -normal;
        }
        let side = |point: &DVec2| (*point - from).dot(normal);
        let (low, high) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), point| {
            (low.min(side(point)), high.max(side(point)))
        });
        if low <= touch && high >= -touch {
            let distance = side(&centre).abs();
            if through.map_or(true, |(found, _)| distance < found) {
                through = Some((distance, index));
            }
        } else if low > 0.0 {
            below = Some(index);
        } else if above.is_none() {
            above = Some(index);
        }
    }
    Some(match (through, below, above) {
        (Some((_, index)), _, _) => (name(index), 2 * index + 1, named(index)),
        (None, Some(below), Some(above)) => (
            format!("{}/{}", name(below), name(above)),
            2 * above,
            named(below) && named(above),
        ),
        (None, Some(below), None) => (format!("({})", name(below)), 2 * (below + 1), named(below)),
        (None, None, Some(above)) => (format!("({})", name(above)), 2 * above, named(above)),
        (None, None, None) => return None,
    })
}

/// Whether a line runs as far as the column: its drawn extent, along its direction, overlaps the
/// column's (its `points`), within `touch`.
fn reaches(line: &GridLine, points: &[DVec2], touch: f64) -> bool {
    let from = DVec2::from(line.from);
    let along = DVec2::from(line.to) - from;
    let length = along.length();
    let dir = along.normalize_or_zero();
    let (low, high) = points.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), point| {
        let at = (*point - from).dot(dir);
        (low.min(at), high.max(at))
    });
    high >= -touch && low <= length + touch
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::floors::{Floor, Floors};
    use crate::structural::plan_layers::PlanLayers;
    use codec::entities::{
        AttributeDefinition, AttributeEntity, Circle, Dimension, DimensionLinear, HorizontalAlignment, Insert, Line,
        LwPolyline, LwVertex, MText, Polyline2D, Ray, Text, TextHorizontalAlignment,
        TextVerticalAlignment, Vertex2D, VerticalAlignment, XLine,
    };
    use codec::tables::BlockRecord;
    use codec::types::{Vector2, Vector3};
    use codec::xdata::{ExtendedDataRecord, XDataValue};
    use codec::EntityType;

    fn add(doc: &mut CadDocument, layer: &str, mut entity: EntityType) {
        entity.common_mut().layer = layer.to_owned();
        doc.add_entity(entity).unwrap();
    }

    fn line(from: (f64, f64), to: (f64, f64)) -> EntityType {
        EntityType::Line(Line::from_coords(from.0, from.1, 0.0, to.0, to.1, 0.0))
    }

    fn circle(centre: (f64, f64), radius: f64) -> EntityType {
        let mut circle = Circle::new();
        circle.center = Vector3::new(centre.0, centre.1, 0.0);
        circle.radius = radius;
        EntityType::Circle(circle)
    }

    /// A TEXT centred on `at` (placed by its alignment point; its insertion point is elsewhere,
    /// as AutoCAD computes it).
    fn centred(value: &str, at: (f64, f64)) -> EntityType {
        let mut text = Text::with_value(value, Vector3::new(at.0 - 0.1, at.1 - 0.1, 0.0)).with_height(0.25);
        text.horizontal_alignment = TextHorizontalAlignment::Center;
        text.vertical_alignment = TextVerticalAlignment::Middle;
        text.alignment_point = Some(Vector3::new(at.0, at.1, 0.0));
        EntityType::Text(text)
    }

    /// A block definition `name` holding `members`.
    fn block(doc: &mut CadDocument, name: &str, members: Vec<EntityType>) {
        let handle = doc.allocate_handle();
        let mut record = BlockRecord::new(name);
        record.handle = handle;
        doc.block_records.add(record).unwrap();
        for mut member in members {
            member.common_mut().owner_handle = handle;
            doc.add_entity(member).unwrap();
        }
    }

    /// A Howaishel-shaped bubble: a reference of `Numbering2` on layer 0 whose attribute, centred
    /// on the reference, holds `value`.
    fn numbering(at: (f64, f64), value: &str) -> EntityType {
        let mut insert = Insert::new("Numbering2", Vector3::new(at.0, at.1, 0.0));
        insert.common.layer = "0".to_owned();
        let mut attribute = AttributeEntity::new("NUMBERING2".to_owned(), value.to_owned());
        attribute.common.layer = "0".to_owned();
        attribute.insertion_point = Vector3::new(at.0 + 0.175, at.1 - 0.136, 0.0);
        attribute.alignment_point = Vector3::new(at.0, at.1, 0.0);
        attribute.horizontal_alignment = HorizontalAlignment::Center;
        attribute.vertical_alignment = VerticalAlignment::Middle;
        attribute.height = 0.35;
        insert.attributes.push(attribute);
        EntityType::Insert(insert)
    }

    fn floor(name: &str, level: f64, x: f64) -> Floor {
        Floor {
            name: name.to_owned(),
            level,
            height: 3.0,
            base: [x, 0.0],
            min: [x - 5.0, -5.0],
            max: [x + 25.0, 25.0],
            sheet: None,
        }
    }

    /// A 40 x 60 cm column's outline about `centre`, in metres.
    fn outline(centre: (f64, f64)) -> (DVec2, Vec<DVec2>) {
        let c = DVec2::new(centre.0, centre.1);
        let corners = [(-0.2, -0.3), (0.2, -0.3), (0.2, 0.3), (-0.2, 0.3)];
        (c, corners.iter().map(|&(x, y)| c + DVec2::new(x, y)).collect())
    }

    fn at(grid: &FloorGrid, centre: (f64, f64)) -> Place {
        let (centre, corners) = outline(centre);
        grid.place(centre, &corners)
    }

    fn text_at(grid: &FloorGrid, centre: (f64, f64)) -> (String, [usize; 2]) {
        match at(grid, centre) {
            Place::At { text, rank, .. } => (text, rank),
            other => panic!("no place at {centre:?}: {other:?}"),
        }
    }

    fn names(family: &Family) -> Vec<Option<&str>> {
        family.lines.iter().map(|line| line.name.as_deref()).collect()
    }

    #[test]
    fn a_plan_grid_is_read_stored_and_places_columns() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        // Before the axes are named, and with axes layers that hold nothing, it is refused.
        let refused = read_plan(&doc, &ReadRequest::default()).unwrap_err();
        assert!(refused.contains("No layer is named for the grid axes"), "{refused}");
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["GRID".to_owned(), "A-Gridlines".to_owned()]);
        roles.set(Role::Bubbles, vec!["BUBBLES".to_owned(), "0".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        let refused = read_plan(&doc, &ReadRequest::default()).unwrap_err();
        assert!(refused.contains("No line, polyline or xline is on the axes layers (\"GRID\", \"A-Gridlines\")"), "{refused}");

        // Three floors side by side.
        floors::write(
            &mut doc,
            &Floors {
                founding: None,
                neck_top: None,
                foundation: None,
                floors: vec![floor("2F", 6.0, 200.0), floor("GF", 0.0, 0.0), floor("1F", 3.0, 100.0)],
            },
        )
        .unwrap();

        // GF, letters across: A a circle with a centred TEXT; B a block circle (exploded into an
        // ellipse) with an MTEXT carrying format codes; C a polyline in two pieces drawn over by
        // a line, named by a bare TEXT. An XLINE at x = 5 that nothing names, and a line of ours
        // on the axes layer that is not read.
        add(&mut doc, "GRID", line((0.0, -2.0), (0.0, 22.0)));
        add(&mut doc, "BUBBLES", circle((0.0, 22.5), 0.5));
        add(&mut doc, "BUBBLES", centred("A", (0.0, 22.5)));
        add(&mut doc, "GRID", line((10.0, -2.0), (10.0, 22.0)));
        block(&mut doc, "RING", vec![circle((0.0, 0.0), 0.5)]);
        add(&mut doc, "BUBBLES", EntityType::Insert(Insert::new("RING", Vector3::new(10.0, 22.5, 0.0))));
        add(
            &mut doc,
            "BUBBLES",
            EntityType::MText(
                MText::with_value("{\\fArial|b1|i0|c0|p34;\\H0.3;B}", Vector3::new(10.0, 22.5, 0.0))
                    .with_height(0.25),
            ),
        );
        let mut pieces = LwPolyline::new();
        pieces.vertices = [(20.0, -2.0), (20.0, 10.0), (20.0, 22.0)]
            .iter()
            .map(|&(x, y)| LwVertex::new(Vector2::new(x, y)))
            .collect();
        add(&mut doc, "GRID", EntityType::LwPolyline(pieces));
        add(&mut doc, "GRID", line((20.0, -2.0), (20.0, 22.0)));
        add(&mut doc, "BUBBLES", EntityType::Text(Text::with_value("C", Vector3::new(20.1, 22.3, 0.0)).with_height(0.25)));
        add(
            &mut doc,
            "GRID",
            EntityType::XLine(XLine::new(Vector3::new(5.0, 0.0, 0.0), Vector3::new(0.0, 1.0, 0.0))),
        );
        let mut ours = Line::from_coords(22.0, -2.0, 0.0, 22.0, 22.0, 0.0);
        let mut record = ExtendedDataRecord::new("TYREX_AXDIM");
        record.add_value(XDataValue::String("1".to_owned()));
        ours.common.extended_data.add_record(record);
        add(&mut doc, "GRID", EntityType::Line(ours));

        // GF, numbers up, as Howaishel draws them: lines and Numbering2 bubbles (a circle and an
        // attribute) inside an anonymous block on layer 0, placed away from its base point; the
        // middle line also drawn in model space; a line at y = 5 that no bubble names.
        let mut tag = AttributeDefinition::new("NUMBERING2".to_owned(), "Inser Item".to_owned(), "0".to_owned());
        tag.common.layer = "0".to_owned();
        block(
            &mut doc,
            "Numbering2",
            vec![circle((0.0, 0.0), 0.4), EntityType::AttributeDefinition(tag)],
        );
        let mut grid_block = Vec::new();
        for (y, value) in [(-5.0, "1"), (5.0, "2"), (15.0, "3")] {
            let mut member = Line::from_coords(-7.0, y, 0.0, 17.0, y, 0.0);
            member.common.layer = "A-Gridlines".to_owned();
            grid_block.push(EntityType::Line(member));
            grid_block.push(numbering((-7.4, y), value));
        }
        block(&mut doc, "*U1", grid_block);
        add(&mut doc, "0", EntityType::Insert(Insert::new("*U1", Vector3::new(5.0, 5.0, 0.0))));
        add(&mut doc, "GRID", line((-2.0, 10.0), (22.0, 10.0)));
        add(&mut doc, "GRID", line((-2.0, 5.0), (22.0, 5.0)));

        // 1F: Arabic names, a TEXT written with a DXF escape and bare MTEXTs.
        for (x, value) in [(100.0, "\\U+0623"), (110.0, "ب")] {
            add(&mut doc, "GRID", line((x, -2.0), (x, 12.0)));
            add(&mut doc, "BUBBLES", circle((x, 12.5), 0.5));
            add(&mut doc, "BUBBLES", centred(value, (x, 12.5)));
        }
        for (y, value) in [(0.0, "١"), (10.0, "٢")] {
            add(&mut doc, "GRID", line((98.0, y), (112.0, y)));
            add(&mut doc, "BUBBLES", EntityType::MText(MText::with_value(value, Vector3::new(97.7, y, 0.0)).with_height(0.25)));
        }

        // 2F: two families of numbers.
        for (x, value) in [(200.0, "1"), (210.0, "2")] {
            add(&mut doc, "GRID", line((x, -2.0), (x, 12.0)));
            add(&mut doc, "BUBBLES", circle((x, 12.5), 0.5));
            add(&mut doc, "BUBBLES", centred(value, (x, 12.5)));
        }
        for (y, value) in [(0.0, "10"), (10.0, "11")] {
            add(&mut doc, "GRID", line((198.0, y), (212.0, y)));
            add(&mut doc, "BUBBLES", circle((197.5, y), 0.5));
            add(&mut doc, "BUBBLES", centred(value, (197.5, y)));
        }

        // Nothing here proves the unit (no dimension, no column): the engineer chooses metres.
        let metres = ReadRequest { unit: Some(6), ..ReadRequest::default() };
        let grid = read_plan(&doc, &metres).expect("the grid is read");
        assert_eq!(
            grid.floors.iter().map(|floor| floor.floor.as_str()).collect::<Vec<_>>(),
            ["GF", "1F", "2F"],
            "from the lowest level up"
        );
        let gf = grid.floor("gf").expect("GF");
        assert_eq!(gf.families.len(), 2);
        assert!(gf.families[0].angle_deg.abs() < 1e-9);
        assert!((gf.families[1].angle_deg - 90.0).abs() < 1e-9);
        // Numbers up: the duplicated middle line is one line, the line at y = 5 is unnamed.
        assert_eq!(names(&gf.families[0]), [Some("1"), None, Some("2"), Some("3")]);
        let first = &gf.families[0].lines[0];
        for (actual, expected) in first.from.iter().chain(&first.to).zip([-2.0, 0.0, 22.0, 0.0]) {
            assert!((actual - expected).abs() < 1e-9, "{first:?}");
        }
        // Letters across: the xline cut to the floor, the polyline pieces and their line one.
        assert_eq!(names(&gf.families[1]), [Some("A"), None, Some("B"), Some("C")]);
        assert_eq!(gf.families[1].lines[1].from, [5.0, -5.0]);
        assert_eq!(gf.families[1].lines[1].to, [5.0, 25.0]);
        assert_eq!(gf.families[1].lines[3].from, [20.0, -2.0]);
        assert_eq!(gf.families[1].lines[3].to, [20.0, 22.0]);
        assert_eq!(gf.order, [1, 0], "letters are written first");
        assert!(gf.notes.iter().any(|note| note.contains("line 2 is an xline")), "{:?}", gf.notes);
        // Families are counted from 1 in every text, as the review shows them.
        assert!(
            gf.notes.iter().any(|note| note.starts_with("Floor GF, family 1") && note.contains("no bubble names line 2")),
            "{:?}",
            gf.notes
        );
        assert_eq!(gf.notes.len(), 2, "{:?}", gf.notes);

        // The places: on two lines, between two lines, outside the grid, on an unnamed line.
        assert_eq!(text_at(gf, (10.0, 10.0)), ("B-2".to_owned(), [5, 5]));
        assert!(matches!(at(gf, (10.0, 10.0)), Place::At { complete: true, .. }));
        assert!(matches!(at(gf, (-1.0, 2.5)), Place::At { complete: false, .. }), "a line it names has no name");
        assert_eq!(text_at(gf, (15.0, 20.0)), ("B/C-3".to_owned(), [6, 7]));
        assert_eq!(text_at(gf, (-1.0, 2.5)), ("(A)-1/?".to_owned(), [0, 2]));
        assert_eq!(text_at(gf, (5.0, 0.0)), ("?-1".to_owned(), [3, 1]));
        // Beyond the drawn letters, only the xline runs that far: the letters part is read from it
        // alone; no number line reaches the column, so that part reads them extended.
        assert_eq!(text_at(gf, (25.0, 25.0)), ("(?)-(3)".to_owned(), [4, 8]));
        assert!(matches!(at(gf, (25.0, 25.0)), Place::At { complete: false, .. }));
        assert_eq!(gf.like, 0);

        let first_floor = grid.floor("1F").expect("1F");
        assert_eq!(names(&first_floor.families[0]), [Some("١"), Some("٢")]);
        assert_eq!(names(&first_floor.families[1]), [Some("أ"), Some("ب")]);
        assert_eq!(text_at(first_floor, (100.0, 0.0)), ("أ-١".to_owned(), [1, 1]));
        assert!(first_floor.notes.is_empty(), "{:?}", first_floor.notes);

        let second_floor = grid.floor("2F").expect("2F");
        assert_eq!(second_floor.order, [1, 0], "of two number families, the one nearer the vertical first");
        assert_eq!(text_at(second_floor, (210.0, 5.0)), ("2-10/11".to_owned(), [3, 2]));
        // No line runs as far as this column: both parts are read from the lines extended.
        assert_eq!(text_at(second_floor, (215.0, 15.0)), ("(2)-(11)".to_owned(), [4, 4]));
        assert!(matches!(at(second_floor, (215.0, 15.0)), Place::At { complete: false, .. }));
        assert_eq!(
            grid.floors.iter().map(|floor| floor.like).collect::<Vec<_>>(),
            [0, 0, 0],
            "the three floors run in the same directions"
        );
        assert_eq!(grid.kept, Kept::default(), "nothing stored yet");

        // The engineer names the line at y = 5 and writes 2F's horizontal family first.
        let request = ReadRequest::from_request(&serde_json::json!({
            "unit": 6,
            "order": {"2f": [0, 1]},
            "names": [{"floor": "GF", "family": 0, "index": 1, "name": " 1A "}]
        }))
        .unwrap();
        let grid = read_plan(&doc, &request).expect("the grid is read again");
        let gf = grid.floor("GF").unwrap();
        assert_eq!(names(&gf.families[0]), [Some("1"), Some("1A"), Some("2"), Some("3")]);
        assert_eq!(text_at(gf, (-1.0, 2.5)), ("(A)-1/1A".to_owned(), [0, 2]));
        assert_eq!(gf.notes.len(), 1, "{:?}", gf.notes);
        let second_floor = grid.floor("2F").unwrap();
        assert_eq!(second_floor.order, [0, 1]);
        assert_eq!(text_at(second_floor, (210.0, 5.0)), ("10/11-2".to_owned(), [2, 3]));
        for (bad, wanted) in [
            (serde_json::json!({"order": {"GF": [0, 0]}}), "not an order of its 2 families"),
            (serde_json::json!({"order": {"3F": [0, 1]}}), "does not have"),
            (
                serde_json::json!({"names": [{"floor": "GF", "family": 0, "index": 9, "name": "Z"}]}),
                "Floor GF has no line 10 in family 1",
            ),
        ] {
            let request = ReadRequest { unit: Some(6), ..ReadRequest::from_request(&bad).unwrap() };
            let error = read_plan(&doc, &request).expect_err(wanted);
            assert!(error.contains(wanted), "{wanted}: {error}");
        }

        // The record: a header per floor, then its lines; it reads back as written (notes are
        // not stored), and the place reads from it alone.
        let stored = grid.stored();
        assert_eq!(stored.version, GRID_VERSION);
        assert_eq!(stored.entries[0], r#"{"kind":"floor","floor":"GF","order":[1,0]}"#);
        assert!(
            stored.entries[1]
                .starts_with(r#"{"kind":"line","floor":"GF","family":0,"name":"1","hand":false,"off":false,"from":["#),
            "{}",
            stored.entries[1]
        );
        assert!(stored.entries[2].contains(r#""name":"1A","hand":true"#), "{}", stored.entries[2]);
        assert_eq!(read(&doc), Ok(None));
        write(&mut doc, &grid).expect("the grid is stored");
        let kept = read(&doc).expect("readable").expect("stored");
        let mut without_notes = grid.clone();
        for floor in &mut without_notes.floors {
            floor.notes.clear();
        }
        assert_eq!(kept, without_notes);
        assert_eq!(text_at(kept.floor("1F").unwrap(), (100.0, 0.0)), ("أ-١".to_owned(), [1, 1]));
        // The same grid drawn 100 to the right is found 100 to the right by its named crossings;
        // a grid of other names gives no offset.
        let ground = kept.floor("GF").unwrap();
        let mut shifted = ground.clone();
        for line in shifted.families.iter_mut().flat_map(|family| family.lines.iter_mut()) {
            line.from[0] += 100.0;
            line.to[0] += 100.0;
        }
        assert_eq!(ground.offset_to(&shifted, 1e-6), Some(DVec2::new(-100.0, 0.0)));
        assert_eq!(ground.offset_to(kept.floor("1F").unwrap(), 1e-6), None);
        // In other units: every coordinate scaled, the places the same.
        let millimetres = kept.scaled(1000.0);
        assert_eq!(millimetres.floor("GF").unwrap().families[1].lines[1].from, [5000.0, -5000.0]);
        assert_eq!(
            text_at(millimetres.floor("GF").unwrap(), (15000.0, 20000.0)).0,
            "B/C-3"
        );

        // No place without a named grid, and why.
        let mut unnamed = kept.floor("2F").unwrap().clone();
        for line in unnamed.families.iter_mut().flat_map(|family| family.lines.iter_mut()) {
            line.name = None;
        }
        assert!(matches!(at(&unnamed, (210.0, 5.0)),
            Place::Unknown { cell, why } if cell == AXES_NOT_NAMED && why.contains("of floor 2F is named")));
        unnamed.families.clear();
        unnamed.order.clear();
        assert!(matches!(at(&unnamed, (210.0, 5.0)), Place::Unknown { cell, .. } if cell == NO_GRID_AXES));

        // A record this build cannot take is refused, not guessed at.
        let owner = settings_owner(&doc).unwrap();
        let version = XRecordEntry::int16(70, GRID_VERSION);
        let header = XRecordEntry::string(1, r#"{"kind":"floor","floor":"GF","order":[0]}"#);
        let line_of = |family: usize| {
            XRecordEntry::string(
                1,
                format!(r#"{{"kind":"line","floor":"GF","family":{family},"name":null,"from":[0.0,0.0],"to":[1.0,0.0]}}"#),
            )
        };
        // An entry without `hand` and `off` reads them as false.
        doc.xrecord_mut(owner, GRID_RECORD).unwrap().entries = vec![version.clone(), header.clone(), line_of(0)];
        let old = read(&doc).expect("an entry of the first line format").expect("stored");
        assert!(!old.floors[0].families[0].lines[0].hand && !old.floors[0].families[0].lines[0].off);
        for (entries, wanted) in [
            (vec![], "no format version"),
            (vec![XRecordEntry::int16(70, 2)], "newer version"),
            // The version is read before any entry: a newer record's new kind says it is newer.
            (vec![XRecordEntry::int16(70, 2), XRecordEntry::string(1, r#"{"kind":"family"}"#)], "newer version"),
            (vec![XRecordEntry::string(1, r#"{"kind":"family"}"#), XRecordEntry::int16(70, 2)], "newer version"),
            (vec![version.clone(), XRecordEntry::int16(71, 1)], "unexpected value (code 71"),
            (vec![version.clone(), XRecordEntry::string(1, r#"{"kind":"slab"}"#)], "kind \"slab\""),
            (vec![version.clone(), line_of(0)], "before any floor"),
            (vec![version.clone(), header.clone(), line_of(1)], "not in the order of their families"),
            (vec![version.clone(), header.clone()], "not an order of its families"),
            (vec![version.clone(), header.clone(), line_of(0), header.clone()], "twice"),
        ] {
            doc.xrecord_mut(owner, GRID_RECORD).unwrap().entries = entries;
            let error = read(&doc).expect_err(wanted);
            assert!(error.starts_with("The grid stored in this drawing cannot be read"), "{error}");
            assert!(error.contains(wanted), "{wanted}: {error}");
        }
    }

    /// A circle bubble of radius 0.5 with a centred TEXT.
    fn bubble(doc: &mut CadDocument, layer: &str, centre: (f64, f64), name: &str) {
        add(doc, layer, circle(centre, 0.5));
        add(doc, layer, centred(name, centre));
    }

    fn lw(points: &[(f64, f64)], closed: bool) -> LwPolyline {
        let mut poly = LwPolyline::new();
        poly.vertices = points.iter().map(|&(x, y)| LwVertex::new(Vector2::new(x, y))).collect();
        poly.is_closed = closed;
        poly
    }

    /// The corners of a hexagon with two corners on the horizontal through `centre`.
    fn hexagon(centre: (f64, f64), radius: f64) -> Vec<(f64, f64)> {
        (0..6)
            .map(|corner| {
                let angle = f64::from(corner) * std::f64::consts::FRAC_PI_3;
                (centre.0 + radius * angle.cos(), centre.1 + radius * angle.sin())
            })
            .collect()
    }

    /// A reference of `block` at `at` with one attribute, centred on it, of height 0.35.
    fn tagged(block: &str, at: (f64, f64), value: &str) -> EntityType {
        let mut insert = Insert::new(block, Vector3::new(at.0, at.1, 0.0));
        let mut attribute = AttributeEntity::new("NAME".to_owned(), value.to_owned());
        attribute.common.layer = "0".to_owned();
        attribute.insertion_point = Vector3::new(at.0 - 0.1, at.1 - 0.1, 0.0);
        attribute.alignment_point = Vector3::new(at.0, at.1, 0.0);
        attribute.horizontal_alignment = HorizontalAlignment::Center;
        attribute.vertical_alignment = VerticalAlignment::Middle;
        attribute.height = 0.35;
        insert.attributes.push(attribute);
        EntityType::Insert(insert)
    }

    fn named<'g>(grid: &'g PlanGrid, floor: &str) -> &'g FloorGrid {
        grid.floor(floor).unwrap_or_else(|| panic!("floor {floor}"))
    }

    fn complete(grid: &FloorGrid, centre: (f64, f64)) -> bool {
        matches!(at(grid, centre), Place::At { complete: true, .. })
    }

    /// Each floor holds one way an engineer draws: the reading takes its axes, and only them, and
    /// names them by one end rule.
    #[test]
    fn drawn_shapes_are_read_by_one_rule() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let mut roles = PlanLayers::default();
        // Layer 0 holds axes too: the lines of a bubble block on it must not become axes.
        roles.set(Role::Axes, vec!["AX".to_owned(), "0".to_owned()]);
        roles.set(Role::Bubbles, vec!["BB".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        let mut wing = floor("WG", 6.0, 200.0);
        wing.max = [260.0, 60.0];
        floors::write(
            &mut doc,
            &Floors {
                founding: None,
                neck_top: None,
                foundation: None,
                floors: vec![
                    floor("JG", 0.0, 0.0),
                    floor("HX", 3.0, 100.0),
                    wing,
                    floor("PT", 9.0, 300.0),
                    floor("HB", 12.0, 400.0),
                    floor("XL", 15.0, 500.0),
                    floor("CN", 18.0, 600.0),
                    floor("LT", 21.0, 700.0),
                ],
            },
        )
        .unwrap();

        // JG: axis A jogs at its top to its bubble (one polyline: the axis, a 45-degree jog and a
        // tick); axis B is a LINE with a separate LINE leader to its bubble.
        add(
            &mut doc,
            "AX",
            EntityType::LwPolyline(lw(&[(0.0, -2.0), (0.0, 18.0), (1.5, 19.5), (1.5, 20.0)], false)),
        );
        bubble(&mut doc, "BB", (1.5, 20.5), "A");
        add(&mut doc, "AX", line((10.0, -2.0), (10.0, 18.0)));
        add(&mut doc, "AX", line((10.0, 18.0), (11.0, 19.0)));
        let leader = 0.5 * std::f64::consts::FRAC_1_SQRT_2;
        bubble(&mut doc, "BB", (11.0 + leader, 19.0 + leader), "B");
        for (y, value) in [(0.0, "1"), (10.0, "2")] {
            add(&mut doc, "AX", line((-2.0, y), (22.0, y)));
            bubble(&mut doc, "BB", (-2.5, y), value);
        }

        // CN: axis A and the much shorter axis 1 are two LINEs that end on one corner, each with
        // its bubble at its other end; beside them axis B, whose leader takes it to a bubble of
        // its own name B, as its own other end has.
        add(&mut doc, "AX", line((600.0, -2.0), (600.0, 20.0)));
        bubble(&mut doc, "BB", (600.0, -2.5), "A");
        add(&mut doc, "AX", line((600.0, 20.0), (606.0, 20.0)));
        bubble(&mut doc, "BB", (606.5, 20.0), "1");
        add(&mut doc, "AX", line((615.0, -2.0), (615.0, 18.0)));
        bubble(&mut doc, "BB", (615.0, -2.5), "B");
        add(&mut doc, "AX", line((615.0, 18.0), (616.0, 19.0)));
        bubble(&mut doc, "BB", (616.0 + leader, 19.0 + leader), "B");

        // HX: a hexagon and a square bubble drawn as closed polylines on the axes layer, each
        // around its name; a closed frame on the axes layer around the whole floor.
        add(&mut doc, "AX", line((100.0, -2.0), (100.0, 20.0)));
        add(&mut doc, "AX", EntityType::LwPolyline(lw(&hexagon((100.0, 20.6), 0.6), true)));
        add(&mut doc, "BB", centred("A", (100.0, 20.6)));
        add(&mut doc, "AX", line((110.0, -2.0), (110.0, 20.0)));
        add(
            &mut doc,
            "AX",
            EntityType::LwPolyline(lw(&[(109.5, 20.1), (110.5, 20.1), (110.5, 21.1), (109.5, 21.1)], true)),
        );
        add(&mut doc, "BB", centred("B", (110.0, 20.6)));
        add(&mut doc, "AX", line((98.0, 0.0), (112.0, 0.0)));
        bubble(&mut doc, "BB", (97.5, 0.0), "1");
        add(
            &mut doc,
            "AX",
            EntityType::LwPolyline(lw(&[(96.0, -4.0), (114.0, -4.0), (114.0, 22.0), (96.0, 22.0)], true)),
        );

        // WG: a main grid (A, B up; 1, 2 across) and a wing turned 30 degrees (W1, W2 along it;
        // K, L across it), apart from each other.
        for (x, value) in [(200.0, "A"), (210.0, "B")] {
            add(&mut doc, "AX", line((x, -2.0), (x, 12.0)));
            bubble(&mut doc, "BB", (x, 12.5), value);
        }
        for (y, value) in [(0.0, "1"), (10.0, "2")] {
            add(&mut doc, "AX", line((198.0, y), (212.0, y)));
            bubble(&mut doc, "BB", (197.5, y), value);
        }
        let origin = DVec2::new(235.0, 35.0);
        let along = DVec2::new(30_f64.to_radians().cos(), 30_f64.to_radians().sin());
        let across = along.perp();
        let wing_line = |doc: &mut CadDocument, start: DVec2, dir: DVec2, value: &str| {
            let (from, to) = (start - dir * 2.0, start + dir * 8.0);
            add(doc, "AX", line((from.x, from.y), (to.x, to.y)));
            let centre = from - dir * 0.5;
            bubble(doc, "BB", (centre.x, centre.y), value);
        };
        for (offset, value) in [(0.0, "W1"), (5.0, "W2")] {
            wing_line(&mut doc, origin + across * offset, along, value);
        }
        for (offset, value) in [(0.0, "K"), (5.0, "L")] {
            wing_line(&mut doc, origin + along * offset, across, value);
        }

        // PT: axis 2' runs only between rows A and B (a stair), 2 m right of axis 2.
        for (y, value) in [(0.0, "A"), (5.0, "B"), (10.0, "C"), (15.0, "D")] {
            add(&mut doc, "AX", line((298.0, y), (322.0, y)));
            bubble(&mut doc, "BB", (297.5, y), value);
        }
        for (x, value, top) in [(300.0, "1", 17.0), (310.0, "2", 17.0), (312.0, "2'", 6.0), (320.0, "3", 17.0)] {
            add(&mut doc, "AX", line((x, -2.0), (x, top)));
            bubble(&mut doc, "BB", (x, -2.5), value);
        }

        // HB: hexagon bubble blocks drawn as six LINEs on layer 0 (an axes layer) with a 0.35
        // attribute, at the top and the left only; the axes run 0.4 past the outer ones, so the
        // bottom end of axis 1 is 0.89 from the bubble of A.
        let sides = hexagon((0.0, 0.0), 0.35);
        let members: Vec<EntityType> = (0..6)
            .map(|side| {
                let (a, b) = (sides[side], sides[(side + 1) % 6]);
                let mut member = Line::from_coords(a.0, a.1, 0.0, b.0, b.1, 0.0);
                member.common.layer = "0".to_owned();
                EntityType::Line(member)
            })
            .collect();
        block(&mut doc, "HEXA", members);
        for (x, value) in [(400.0, "1"), (405.0, "2")] {
            add(&mut doc, "AX", line((x, -0.4), (x, 5.4)));
            add(&mut doc, "BB", tagged("HEXA", (x, 5.8), value));
        }
        for (y, value) in [(0.0, "A"), (5.0, "B")] {
            add(&mut doc, "AX", line((399.6, y), (405.4, y)));
            add(&mut doc, "BB", tagged("HEXA", (399.2, y), value));
        }

        // XL: A a LINE over an XLINE; B a 2D POLYLINE; a RAY between them that nothing names;
        // 1 a polyline drawn with its extrusion turned over (OCS x = -498 is World x = 498).
        add(&mut doc, "AX", line((500.0, -2.0), (500.0, 12.0)));
        add(
            &mut doc,
            "AX",
            EntityType::XLine(XLine::new(Vector3::new(500.0, 3.0, 0.0), Vector3::new(0.0, 1.0, 0.0))),
        );
        bubble(&mut doc, "BB", (500.0, 12.5), "A");
        let mut old = Polyline2D::new();
        for y in [-2.0, 12.0] {
            old.add_vertex(Vertex2D::new(Vector3::new(510.0, y, 0.0)));
        }
        add(&mut doc, "AX", EntityType::Polyline2D(old));
        bubble(&mut doc, "BB", (510.0, 12.5), "B");
        add(
            &mut doc,
            "AX",
            EntityType::Ray(Ray::new(Vector3::new(505.0, -2.0, 0.0), Vector3::new(0.0, 1.0, 0.0))),
        );
        let mut flipped = lw(&[(-498.0, 0.0), (-512.0, 0.0)], false);
        flipped.normal = Vector3::new(0.0, 0.0, -1.0);
        add(&mut doc, "AX", EntityType::LwPolyline(flipped));
        bubble(&mut doc, "BB", (497.5, 0.0), "1");

        // LT: the name of A is a left-aligned TEXT whose insertion point lies outside its small
        // circle while the text itself stands in the middle of it: the text is taken where it is
        // drawn, not by the point it is placed by.
        add(&mut doc, "AX", line((700.0, -2.0), (700.0, 12.0)));
        let ring = DVec2::new(700.0, 12.205);
        add(&mut doc, "BB", circle((ring.x, ring.y), 0.205));
        let probe = Text::with_value("A", Vector3::new(0.0, 0.0, 0.0)).with_height(1.0);
        let probe_box = crate::entities::text::text_island_box(&probe, &doc, 1.0).expect("a measured box");
        let offset = probe_box.iter().fold(DVec2::ZERO, |sum, [x, y]| sum + DVec2::new(*x, *y)) * 0.25;
        let height = 0.218 / offset.length();
        let insertion = ring - offset * height;
        let left = Text::with_value("A", Vector3::new(insertion.x, insertion.y, 0.0)).with_height(height);
        assert_eq!(left.horizontal_alignment, TextHorizontalAlignment::Left);
        add(&mut doc, "BB", EntityType::Text(left));
        add(&mut doc, "AX", line((710.0, -2.0), (710.0, 12.0)));
        bubble(&mut doc, "BB", (710.0, 12.5), "B");
        add(&mut doc, "AX", line((698.0, 0.0), (712.0, 0.0)));
        bubble(&mut doc, "BB", (697.5, 0.0), "1");

        let metres = ReadRequest { unit: Some(6), ..ReadRequest::default() };
        let grid = read_plan(&doc, &metres).expect("the grid is read");
        let angles = |floor: &FloorGrid| floor.families.iter().map(|family| family.angle_deg.round()).collect::<Vec<_>>();

        let jog = named(&grid, "JG");
        assert_eq!(angles(jog), [0.0, 90.0], "a jog, a tick and a leader make no family: {jog:?}");
        assert_eq!(names(&jog.families[0]), [Some("1"), Some("2")]);
        assert_eq!(names(&jog.families[1]), [Some("A"), Some("B")], "named at the far end of the jog and the leader");
        assert_eq!(jog.families[1].lines[0].to, [0.0, 18.0]);
        assert!(jog.notes.is_empty(), "{:?}", jog.notes);
        assert_eq!(text_at(jog, (10.0, 10.0)), ("B-2".to_owned(), [3, 3]));

        let corner = named(&grid, "CN");
        assert_eq!(angles(corner), [0.0, 90.0], "two names at a corner are two axes: {corner:?}");
        assert_eq!(names(&corner.families[0]), [Some("1")]);
        assert_eq!(corner.families[0].lines[0].to, [606.0, 20.0]);
        assert_eq!(names(&corner.families[1]), [Some("A"), Some("B")], "a leader to the same name stays a leader");
        assert!(corner.notes.is_empty(), "{:?}", corner.notes);

        let hexes = named(&grid, "HX");
        assert_eq!(angles(hexes), [0.0, 90.0], "no side of a bubble or of the frame is an axis: {hexes:?}");
        assert_eq!(names(&hexes.families[0]), [Some("1")]);
        assert_eq!(names(&hexes.families[1]), [Some("A"), Some("B")]);
        assert_eq!(
            hexes.notes,
            ["Floor HX: 1 closed outline on the axes layers holds no name inside, so it is not read as an axis."]
        );
        assert_eq!(text_at(hexes, (110.0, 0.0)), ("B-1".to_owned(), [3, 1]));

        let wings = named(&grid, "WG");
        assert_eq!(angles(wings), [0.0, 30.0, 90.0, 120.0]);
        assert_eq!(names(&wings.families[1]), [Some("W1"), Some("W2")]);
        assert_eq!(names(&wings.families[3]), [Some("K"), Some("L")]);
        assert_eq!(wings.order, [2, 3, 1, 0]);
        // A column of the wing is placed on the wing's axes, one of the main grid on the main's.
        let column = origin + along * 5.0 + across * 5.0;
        assert_eq!(text_at(wings, (column.x, column.y)), ("L-W2".to_owned(), [3, 3]));
        assert!(complete(wings, (column.x, column.y)));
        assert_eq!(text_at(wings, (210.0, 10.0)), ("B-2".to_owned(), [3, 3]));
        assert!(complete(wings, (210.0, 10.0)));
        assert_eq!(wings.like, 2, "its directions are its own");

        let stair = named(&grid, "PT");
        assert_eq!(names(&stair.families[1]), [Some("1"), Some("2"), Some("2'"), Some("3")]);
        // At row D, axis 2' is not there: the column is between 2 and 3, also on 2' extended.
        assert_eq!(text_at(stair, (311.5, 15.0)), ("D-2/3".to_owned(), [7, 6]));
        assert_eq!(text_at(stair, (312.0, 15.0)), ("D-2/3".to_owned(), [7, 6]));
        assert!(complete(stair, (312.0, 15.0)));
        assert_eq!(text_at(stair, (311.0, 2.5)), ("A/B-2/2'".to_owned(), [2, 4]));

        let blocks = named(&grid, "HB");
        assert_eq!(angles(blocks), [0.0, 90.0], "the hexagon's sides are its bubble's: {blocks:?}");
        assert_eq!(names(&blocks.families[0]), [Some("A"), Some("B")]);
        assert_eq!(
            names(&blocks.families[1]),
            [Some("1"), Some("2")],
            "a bubble beside an end, not ahead of it, does not name it"
        );
        assert!(blocks.notes.is_empty(), "{:?}", blocks.notes);
        assert_eq!(text_at(blocks, (405.0, 5.0)), ("B-2".to_owned(), [3, 3]));

        let mixed = named(&grid, "XL");
        assert_eq!(names(&mixed.families[0]), [Some("1")]);
        assert_eq!(mixed.families[0].lines[0].from, [498.0, 0.0]);
        assert_eq!(mixed.families[0].lines[0].to, [512.0, 0.0]);
        assert_eq!(names(&mixed.families[1]), [Some("A"), None, Some("B")]);
        assert_eq!(mixed.families[1].lines[0].from, [500.0, -5.0], "the xline under A, cut to the floor");
        assert_eq!(mixed.families[1].lines[1].from, [505.0, -2.0], "the ray from its first point");
        assert_eq!(mixed.notes.len(), 1, "{:?}", mixed.notes);
        assert!(
            mixed.notes[0].starts_with("Floor XL, family 2") && mixed.notes[0].contains("line 2 is an xline or a ray"),
            "{:?}",
            mixed.notes
        );
        assert_eq!(text_at(mixed, (510.0, 0.0)), ("B-1".to_owned(), [5, 1]));

        assert_eq!(names(&named(&grid, "LT").families[1]), [Some("A"), Some("B")]);

        // The unit: a plan whose header says inches, with two dimensions that show what they
        // measure and two square column loops of 0.3, proves metres; the header stays as it is.
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 1;
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["AX".to_owned()]);
        roles.set(Role::Columns, vec!["COL".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        add(&mut doc, "AX", line((0.0, 0.0), (10.0, 0.0)));
        add(&mut doc, "AX", line((12.0, 0.002), (20.0, 0.002)));
        add(&mut doc, "AX", line((0.0, -5.0), (0.0, 5.0)));
        add(&mut doc, "AX", line((20.0, -5.0), (20.0, 5.0)));
        for x in [0.0, 10.0] {
            let mut dimension = DimensionLinear::new(Vector3::new(x, -4.0, 0.0), Vector3::new(x + 5.0, -4.0, 0.0));
            dimension.base.text_middle_point = Vector3::new(x + 5.0, -3.0, 0.0);
            add(&mut doc, "DIM", EntityType::Dimension(Dimension::Linear(dimension)));
        }
        let column = |x: f64| {
            EntityType::LwPolyline(lw(&[(x - 0.15, 1.85), (x + 0.15, 1.85), (x + 0.15, 2.15), (x - 0.15, 2.15)], true))
        };
        let loops: Vec<codec::Handle> = [5.0, 15.0]
            .into_iter()
            .map(|x| {
                let mut entity = column(x);
                entity.common_mut().layer = "COL".to_owned();
                doc.add_entity(entity).unwrap()
            })
            .collect();
        let across = |grid: &PlanGrid| {
            let floor = &grid.floors[0];
            floor.families.iter().find(|family| family.angle_deg.abs() < 1.0).unwrap().lines.len()
        };
        let read = read_plan_proven(&doc, &ReadRequest::default());
        let unit = read.unit.expect("read under a proven unit");
        assert_eq!(unit.used, Some(6), "{:?}", unit.proof);
        assert_eq!(
            unit.proof.lines.last().map(String::as_str),
            Some("The drawing header says inches: Read Plan's Apply sets it to metres.")
        );
        assert_eq!(across(&read.grid.unwrap()), 2, "2 mm apart in metres: two lines");
        assert_eq!(doc.header.insertion_units, 1, "Read Grid never sets the header");
        let inches = ReadRequest { unit: Some(1), ..ReadRequest::default() };
        assert_eq!(across(&read_plan(&doc, &inches).unwrap()), 1, "0.002 in apart: one line");
        for handle in loops {
            doc.remove_entity(handle);
        }
        let read = read_plan_proven(&doc, &ReadRequest::default());
        assert_eq!(read.grid, Err("Choose the drawing unit: the drawing does not prove it.".to_owned()));
        let unit = read.unit.expect("refused for the unit, with its proof");
        assert_eq!((unit.proof.candidates, unit.used), (vec![4, 5, 6], None));
        let unit_of = |request: serde_json::Value| ReadRequest::from_request(&request).map(|read| read.unit);
        assert_eq!(unit_of(serde_json::json!({"unit": 6})), Ok(Some(6)));
        assert_eq!(unit_of(serde_json::json!({"unit": null})), Ok(None));
        assert_eq!(unit_of(serde_json::json!({})), Ok(None));
        for bad in [serde_json::json!({"unit": 7}), serde_json::json!({"unit": "m"})] {
            assert_eq!(unit_of(bad), Err("The unit of the request is not 4, 5, 6 or null.".to_owned()));
        }
    }

    /// Axes on the axes layer named by circles of other layers that touch their ends, read from
    /// the ends (one outside the floor's box), never by a circle that merely stands near one; a
    /// bubble of the bubbles role keeps naming the end it stands at.
    #[test]
    fn a_circle_touching_an_axis_end_names_it_whatever_its_layer() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["AX".to_owned()]);
        roles.set(Role::Bubbles, vec!["BB".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        floors::write(
            &mut doc,
            &Floors { founding: None, neck_top: None, foundation: None, floors: vec![floor("GF", 0.0, 0.0)] },
        )
        .unwrap();
        // The box of GF is (-5, -5) to (25, 25).
        // A: its circle of radius 0.25 on WALLS touches the end exactly, its text on `text`; the
        // circle stands outside the box.
        add(&mut doc, "AX", line((0.0, 0.0), (0.0, 24.8)));
        add(&mut doc, "WALLS", circle((0.0, 25.05), 0.25));
        add(&mut doc, "text", centred("A", (0.0, 25.05)));
        // The second axis: a slab mark's circle stands near the end but clear of it, with a text
        // inside; another circle touches the end but holds two texts; a third holds none.
        add(&mut doc, "AX", line((10.0, 0.0), (10.0, 20.0)));
        add(&mut doc, "WALLS", circle((10.0, 20.6), 0.25));
        add(&mut doc, "text", centred("S1", (10.0, 20.6)));
        add(&mut doc, "WALLS", circle((10.0, -0.25), 0.25));
        add(&mut doc, "text", centred("X", (10.0, -0.2)));
        add(&mut doc, "text", centred("Y", (10.0, -0.3)));
        // The third axis: a circle of BB names its top end "C", and a small circle of WALLS that
        // touches the same end holds the text "Q": the role's bubble wins; the circle at the other
        // end, off the line's direction, names nothing.
        add(&mut doc, "AX", line((20.0, 0.0), (20.0, 20.0)));
        bubble(&mut doc, "BB", (20.0, 20.5), "C");
        add(&mut doc, "WALLS", circle((20.0, 20.1), 0.1));
        add(&mut doc, "text", centred("Q", (20.0, 20.1)));
        add(&mut doc, "WALLS", circle((20.4, -0.25), 0.25));
        add(&mut doc, "text", centred("Z", (20.4, -0.25)));

        let grid = read_plan(&doc, &ReadRequest { unit: Some(6), ..ReadRequest::default() }).unwrap();
        let gf = named(&grid, "GF");
        assert_eq!(gf.families.len(), 1);
        assert_eq!(names(&gf.families[0]), vec![Some("A"), None, Some("C")]);
        assert!(
            gf.notes.iter().any(|note| note.starts_with("Floor GF: 1 axis name is read from the circles at the ends of the axes")),
            "{:?}",
            gf.notes
        );
        assert!(gf.notes.iter().any(|note| note.contains("no bubble names line 2")), "{:?}", gf.notes);
    }

    /// A floor that stands on its converted copy keeps what the stored grid names: the copy draws
    /// the axis lines but not their bubbles, so the lines take the stored names, the floor is not
    /// out of date and reading it again keeps the names; a bubble that gives a line another name
    /// speaks first, and the floor is out of date.
    #[test]
    fn a_name_the_stored_grid_holds_stays_while_the_drawing_shows_the_line_with_no_bubble() {
        let metres = ReadRequest { unit: Some(6), ..ReadRequest::default() };
        let plan = |bubbles: bool| {
            let mut doc = CadDocument::new();
            doc.header.insertion_units = 6;
            let mut roles = PlanLayers::default();
            roles.set(Role::Axes, vec!["AX".to_owned()]);
            plan_layers::write(&mut doc, &roles).unwrap();
            floors::write(
                &mut doc,
                &Floors { founding: None, neck_top: None, foundation: None, floors: vec![floor("GF", 0.0, 0.0)] },
            )
            .unwrap();
            for (x, name) in [(0.0, "A"), (10.0, "B")] {
                add(&mut doc, "AX", line((x, 0.0), (x, 20.0)));
                if bubbles {
                    bubble(&mut doc, "BB", (x, 20.5), name);
                }
            }
            add(&mut doc, "AX", line((-2.0, 5.0), (12.0, 5.0)));
            if bubbles {
                bubble(&mut doc, "BB", (-2.5, 5.0), "1");
            }
            roles.set(Role::Bubbles, vec!["BB".to_owned()]);
            plan_layers::write(&mut doc, &roles).unwrap();
            doc
        };
        // Read with its bubbles, the grid is stored; the copy has the lines alone.
        let stored = read_plan(&plan(true), &metres).unwrap();
        assert!(stored.floors[0].families.iter().flat_map(|family| &family.lines).all(|line| line.name.is_some() && !line.from_stored));
        let mut copy = plan(false);
        write(&mut copy, &stored).unwrap();
        let fresh = read_plan(&copy, &metres).unwrap();
        let gf = named(&fresh, "GF");
        let lines: Vec<&GridLine> = gf.families.iter().flat_map(|family| &family.lines).collect();
        assert_eq!(
            lines.iter().map(|line| line.name.as_deref()).collect::<Vec<_>>(),
            vec![Some("1"), Some("A"), Some("B")]
        );
        assert!(lines.iter().all(|line| line.from_stored && !line.hand));
        assert!(
            gf.notes.contains(&"Floor GF: 3 names are kept from the stored grid (the drawing shows these lines with no bubble).".to_owned()),
            "{:?}",
            gf.notes
        );
        assert!(stale_floors(&copy, &stored).is_empty());
        assert_eq!(stale_note(&copy, &stored), None);
        // The stored grid is what Read Grid stores from that reading: it keeps the names again.
        write(&mut copy, &fresh).unwrap();
        let again = read_plan(&copy, &metres).unwrap();
        assert_eq!(
            again.floors[0].families.iter().flat_map(|family| &family.lines).map(|line| line.name.clone()).collect::<Vec<_>>(),
            vec![Some("1".to_owned()), Some("A".to_owned()), Some("B".to_owned())]
        );
        // A bubble of another name at one end of B speaks first; B changed, so the floor is out of date.
        bubble(&mut copy, "BB", (10.0, 20.5), "B2");
        let drawn = read_plan(&copy, &metres).unwrap();
        let drawn = named(&drawn, "GF");
        let lines: Vec<&GridLine> = drawn.families.iter().flat_map(|family| &family.lines).collect();
        assert_eq!(
            lines.iter().map(|line| (line.name.as_deref(), line.from_stored)).collect::<Vec<_>>(),
            vec![(Some("1"), true), (Some("A"), true), (Some("B2"), false)]
        );
        assert_eq!(stale_floors(&copy, &stored), vec!["GF".to_owned()]);
        // A line the stored grid does not hold has no stored name to take, and the floor is out of date.
        let mut moved = plan(false);
        add(&mut moved, "AX", line((15.0, 0.0), (15.0, 20.0)));
        write(&mut moved, &stored).unwrap();
        let fresh = read_plan(&moved, &metres).unwrap();
        let unnamed = named(&fresh, "GF").families.iter().flat_map(|family| &family.lines).filter(|line| line.name.is_none()).count();
        assert_eq!(unnamed, 1);
        assert_eq!(stale_floors(&moved, &stored), vec!["GF".to_owned()]);
    }

    /// The plan of the carry-over test: axes A, B, C up and 1, 2 and a stray line across, each
    /// run `reach` past the outer axes with a circle bubble at its first or last end; `two` the
    /// level of axis 2; `diagonal` adds a family at 45 degrees.
    fn carried_plan(reach: f64, two: f64, diagonal: bool) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["AX".to_owned()]);
        roles.set(Role::Bubbles, vec!["BB".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        for (x, value) in [(0.0, "A"), (10.0, "B"), (20.0, "C")] {
            add(&mut doc, "AX", line((x, -reach), (x, 20.0 + reach)));
            bubble(&mut doc, "BB", (x, 20.5 + reach), value);
        }
        for (y, value) in [(0.0, Some("1")), (two, Some("2")), (20.0, None)] {
            add(&mut doc, "AX", line((-reach, y), (20.0 + reach, y)));
            if let Some(value) = value {
                bubble(&mut doc, "BB", (-reach - 0.5, y), value);
            }
        }
        if diagonal {
            add(&mut doc, "AX", line((-3.0, -6.0), (13.0, 10.0)));
        }
        doc
    }

    /// Two plans drawn side by side with no floors table are read as one grid: the first note says
    /// that their names repeat and what reads each plan on its own, before the note of each name.
    #[test]
    fn names_that_repeat_are_said_once_with_what_reads_each_plan_on_its_own() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        let mut roles = PlanLayers::default();
        roles.set(Role::Axes, vec!["AX".to_owned()]);
        roles.set(Role::Bubbles, vec!["BB".to_owned()]);
        plan_layers::write(&mut doc, &roles).unwrap();
        for (ox, oy) in [(0.0, 0.0), (100.0, 50.0)] {
            for (x, value) in [(0.0, "A"), (10.0, "B")] {
                add(&mut doc, "AX", line((ox + x, oy + -2.0), (ox + x, oy + 12.0)));
                bubble(&mut doc, "BB", (ox + x, oy + 12.5), value);
            }
            for (y, value) in [(0.0, "1"), (10.0, "2")] {
                add(&mut doc, "AX", line((ox + -2.0, oy + y), (ox + 12.0, oy + y)));
                bubble(&mut doc, "BB", (ox + -2.5, oy + y), value);
            }
        }
        let read = read_plan(&doc, &ReadRequest { unit: Some(6), ..ReadRequest::default() }).unwrap();
        let notes = &read.floors[0].notes;
        assert!(
            notes[0].starts_with("The plan: 4 names are each on more than one line. A drawing that holds several plans"),
            "{notes:?}"
        );
        assert!(notes[0].ends_with("then read the grid again."), "{notes:?}");
        assert_eq!(notes.iter().filter(|note| note.contains("is on lines")).count(), 4, "{notes:?}");
    }

    /// The engineer's decisions are kept when the drawing is read again, matched by direction and
    /// offset, and what cannot be kept is said; `kept: false` reads the drawing afresh.
    #[test]
    fn the_engineers_decisions_are_kept_across_readings() {
        let mut first = carried_plan(2.0, 10.0, false);
        // He renames A, unnames B (a stray text named it), names 2 by hand, takes the stray line
        // out and writes the numbers first.
        let request = ReadRequest::from_request(&serde_json::json!({
            "unit": 6,
            "order": {"": [0, 1]},
            "names": [
                {"floor": "", "family": 1, "index": 0, "name": "A1"},
                {"floor": "", "family": 1, "index": 1, "name": ""},
                {"floor": "", "family": 0, "index": 1, "name": "2B"}
            ],
            "use": [{"floor": "", "family": 0, "index": 2, "on": false}],
            "kept": true
        }))
        .unwrap();
        let grid = read_plan(&first, &request).expect("read");
        let plan = &grid.floors[0];
        assert_eq!(names(&plan.families[1]), [Some("A1"), None, Some("C")]);
        assert_eq!(
            plan.families[1].lines.iter().map(|line| line.hand).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert_eq!(names(&plan.families[0]), [Some("1"), Some("2B"), None]);
        assert_eq!(
            plan.families[0].lines.iter().map(|line| line.off).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(plan.order, [0, 1]);
        assert!(plan.notes.is_empty(), "a line he set needs no note: {:?}", plan.notes);
        // The stray line is out: the column beyond 2B is beyond the last line.
        assert_eq!(text_at(plan, (5.0, 15.0)), ("(2B)-A1/?".to_owned(), [4, 2]));
        assert!(!complete(plan, (5.0, 15.0)));
        let taken = serde_json::json!({"unit": 6, "use": [{"floor": "", "family": 1, "index": 3, "on": false}]});
        let refused = read_plan(&first, &ReadRequest::from_request(&taken).unwrap()).unwrap_err();
        assert!(refused.contains("The plan has no line 4 in family 2"), "{refused}");
        for bad in [
            serde_json::json!({"use": [{"floor": "", "family": 0, "index": 0}]}),
            serde_json::json!({"kept": "yes"}),
            serde_json::json!({"names": {}}),
        ] {
            assert!(ReadRequest::from_request(&bad).is_err(), "{bad}");
        }
        write(&mut first, &grid).unwrap();
        assert!(read(&first).unwrap().unwrap().floors[0].families[0].lines[2].off);
        // What he set by hand is still what the drawing shows: the stored grid is not out of date.
        assert_eq!(stale_floors(&first, &grid), Vec::<String>::new());
        assert_eq!(stale_note(&first, &grid), None);

        // The drawing changes: every line is stretched, axis 2 moves, a 45-degree axis is added.
        let mut second = carried_plan(4.0, 12.0, true);
        write(&mut second, &grid).unwrap();
        // The stored grid is no longer the drawing's: whoever places by it says so.
        assert_eq!(stale_floors(&second, &grid), [String::new()]);
        let note = stale_note(&second, &grid).expect("out of date");
        assert!(note.starts_with("The grid stored for the plan is not the grid the drawing shows now"), "{note}");
        let metres = ReadRequest { unit: Some(6), ..ReadRequest::default() };
        let again = read_plan(&second, &metres).expect("read again");
        let plan = &again.floors[0];
        assert_eq!(
            plan.families.iter().map(|family| family.angle_deg.round()).collect::<Vec<_>>(),
            [0.0, 45.0, 90.0]
        );
        assert_eq!(names(&plan.families[2]), [Some("A1"), None, Some("C")]);
        assert_eq!(
            plan.families[2].lines.iter().map(|line| line.hand).collect::<Vec<_>>(),
            [true, true, false]
        );
        assert_eq!(plan.families[2].lines[0].from, [0.0, -4.0], "the line as drawn now");
        assert_eq!(names(&plan.families[0]), [Some("1"), Some("2"), None]);
        assert_eq!(
            plan.families[0].lines.iter().map(|line| line.off).collect::<Vec<_>>(),
            [false, false, true]
        );
        assert_eq!(plan.order, [0, 2, 1], "the stored order through the families' directions, the new one after");
        assert_eq!(
            again.kept,
            Kept {
                names: 2,
                orders: 1,
                off: 1,
                lost: vec!["The plan: the stored name \"2B\" has no line at its place now.".to_owned()],
            }
        );
        assert!(
            plan.notes.iter().any(|note| note.starts_with("The plan, family 2 (axes at 45.0°") && note.contains("no bubble names line 1")),
            "{:?}",
            plan.notes
        );

        // Read afresh: the bubbles' names, every line in, the default order, nothing kept.
        let fresh = read_plan(&second, &ReadRequest::from_request(&serde_json::json!({"kept": false, "unit": 6})).unwrap())
            .expect("read afresh");
        let plan = &fresh.floors[0];
        assert_eq!(names(&plan.families[2]), [Some("A"), Some("B"), Some("C")]);
        assert!(plan.families.iter().flat_map(|family| &family.lines).all(|line| !line.hand && !line.off));
        assert_eq!(plan.order, [2, 0, 1]);
        assert_eq!(fresh.kept, Kept::default());

        // A stored grid that cannot be read is said, and nothing is kept from it.
        let owner = settings_owner(&second).unwrap();
        second.xrecord_mut(owner, GRID_RECORD).unwrap().entries = vec![XRecordEntry::int16(70, 2)];
        let unread = read_plan(&second, &metres).expect("read over an unreadable record");
        assert_eq!(unread.kept.lost.len(), 1, "{:?}", unread.kept);
        assert!(
            unread.kept.lost[0].starts_with("The grid stored in this drawing cannot be read: it is format 2")
                && unread.kept.lost[0].ends_with("Nothing is kept from it."),
            "{:?}",
            unread.kept.lost
        );
        assert_eq!(names(&unread.floors[0].families[2]), [Some("A"), Some("B"), Some("C")]);
    }
}
