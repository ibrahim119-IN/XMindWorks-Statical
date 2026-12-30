//! The connection model (SD1 step 2): what every element of a drawing is connected to.
//!
//! A column knows the beams that frame into it, the slabs and walls that touch it, its top
//! joint depth and its stack from the footing to the roof; a beam knows the columns, walls
//! and beams it rests on, with the spans between them, and the slab on each side of it with
//! the drop between the two; a slab knows the slabs that share an edge with it, the drop to
//! each and the beams and walls on that edge. Shop drawings read this one model, so it does
//! not care where the elements came from: drawn by hand or placed by an import, an element is
//! a record on a polyline, and everything here is a pure function of the drawing
//! ([`analyze`]).
//!
//! It is drafting, not design: no ACI 318-25 clause applies. Nothing is checked against a
//! code limit; the numbers are the ones the engineer drew and typed.
//!
//! The geometry is the model's: [`Model`] reads the elements in metres, [`schedule`] gives the
//! quads of a beam's or wall's body and the rule that says which beam rests on which
//! ([`schedule::beam_supporters`]), and [`attach`](crate::modules::structure::attach) gives the
//! polygon contact test. What this module adds is the reading of that geometry as connections.
//!
//! Rules, all in metres (a drawing in any unit is scaled by [`Model`]):
//! - Floors ([`super::floors`]): an element belongs to the floor whose boundary contains its
//!   centre (a column's or slab's centre, the middle of a beam's or wall's path). With no floor
//!   defined the whole drawing is one unnamed floor. An element in no floor is listed apart and
//!   connected to nothing.
//! - Stacks: the columns of two floors next to each other in level order are one stack when,
//!   position taken relative to each floor's base point, their footprints overlap; the centres
//!   must then be within [`TOLERANCE_M`], else the pair is reported as misaligned. A Planted
//!   column starts a stack on its floor (it sits on a beam of the floor below). A Rotated
//!   column (turned on its floor) goes on up like a Continuous one (engineer, 2026-11-16). The lowest
//!   member of a stack that starts on the lowest floor stands on the founding level, or, when a footing
//!   (STRFOOTING) carries it, on the top of that footing (T.O.F), which is the footing's founding level (the
//!   engineer, 2026-11-17); its underside (B.O.F) is the founding level minus the depth. A column is carried by
//!   the footing whose outline holds the column's centre (a combined footing carries several); a stack in two
//!   footings is reported and keeps the first.
//! - Beam at a column ([`bearing`]): the beam's axis meets the footprint grown by [`TOLERANCE_M`]; it
//!   ends there when an end of the axis is inside that footprint, else it passes through. Only where the
//!   axis meets nothing, the body counts: the beam is at the column when its body (the axis with its
//!   half width) overlaps the footprint by at least [`BEARING_MIN_M`] along the beam and across it, and
//!   it ends there when that overlap comes within [`TOLERANCE_M`] of an end of the beam, else it passes
//!   beside it; a smaller overlap is a graze (engineer, 2026-11-18: the axis stays where its two edges
//!   put it, never moved to the column's centre). A wall carries a beam by the same rule, and so does
//!   another beam, by its body only where the two axes are not parallel. A hidden (wide) beam counts as
//!   a support, and a Planted column may sit on it (engineer, 2026-11-16).
//! - Stations of a beam: the supports whose stretches along the axis overlap or come within
//!   [`TOLERANCE_M`] of each other hold the beam at one place (an end carried by a column and by the
//!   beam that carries it with the column). A span runs from the last face of one station to the first
//!   face of the next; centre to centre it is measured from a column's centre, else a wall's axis, else
//!   a beam's (a vertical support outranks a beam).
//! - Top joint depth of a column: the greatest of the depths of the beams framing in and the
//!   thicknesses of the slabs touching it (slabs on every side count; engineer, 2026-11-16). An
//!   inverted beam counts by its part below the slab top, its depth less its upper height
//!   (decision C10).
//! - The four faces of a column's top joint: a beam frames the face it leaves the column through,
//!   chosen by the direction of its axis (when several leave through one face, the one reaching
//!   deepest below the slab top, as the top joint depth counts it); the slabs of a face are found
//!   [`FACE_PROBE_M`] beyond the face, on each side of that beam's body, and past the body of every
//!   other beam of the joint that crosses the way the face looks out; a slab of the floor counts
//!   there when it touches the column or the body of a beam framing it.
//! - Slabs of a beam: slabs are found at points [`SIDE_GAP_M`] off the beam's faces, along the
//!   beam, on its left and right; the level difference between the two sides is the drop.
//! - Slabs sharing an edge: parallel edges within [`TOLERANCE_M`], or separated by the body of
//!   a beam or wall, that overlap for at least [`SHARED_MIN_M`].

use std::collections::BTreeMap;

use codec::{CadDocument, Handle};
use glam::DVec2;
use kernel::geom2d::Tolerance;
use serde::Serialize;

use super::floors;
use super::footing_shape;
use super::marks::{self, MarkKey, Marks};
use super::rebar::{ColumnBars, ColumnMaterials};
use super::model::{self, tag, Kind, Model};
use super::schedule::{self, Ring};
use super::{depth_known, depth_text, size_text, BeamKind, ColumnState, SlabType, StructKind};
use crate::modules::structure::attach::{inside_outline, polygons_touch};
use crate::modules::structure::footing::{self, FootingLevels};

pub(crate) mod view;

/// How close two things must be to count as meeting, and how far two column centres of a stack
/// may be apart: 5 cm, in metres.
pub const TOLERANCE_M: f64 = 0.05;
/// The least overlap of a beam's body with a column, wall or beam that carries the beam where its axis does not reach
/// the support, in metres, both along the beam and across it: the meeting tolerance. Less is a graze, and the beam is
/// not carried there.
pub const BEARING_MIN_M: f64 = TOLERANCE_M;
/// A level difference of at least this many centimetres between two slabs is a drop.
pub const DROP_MIN_CM: f64 = 0.1;
/// How far off the face of a beam its slabs are looked for, in metres.
pub const SIDE_GAP_M: f64 = 0.10;
/// The shortest shared edge that makes two slabs neighbours, in metres.
pub const SHARED_MIN_M: f64 = 0.10;
/// Where along each straight piece of a beam its sides are looked at (fractions of the piece).
pub(crate) const STATIONS: [f64; 5] = [0.15, 0.3, 0.5, 0.7, 0.85];
/// The sine of the angle under which two edges still count as parallel (about 1 degree).
pub(super) const PARALLEL_SINE: f64 = 0.02;
/// A footing whose outline is this near a ground column's centre (metres) is named in the column's "stands on no footing"
/// note (wording only: a footing farther is not mentioned).
const NEAR_FOOTING_M: f64 = 0.5;
/// The widest strip between two slabs that the body of a beam or wall may fill, in metres.
const SEPARATION_MAX_M: f64 = 1.0;
/// The footprint area two columns must share to stand one above the other, in m2.
const STACK_OVERLAP_M2: f64 = 1.0e-4;
/// How far the slabs of a column's face are looked for, in metres: this far beyond the face, this far beyond the
/// side of the body of the beam that frames the face (beyond the face's centre line when no beam does), and this far
/// beyond the body of every beam framing the joint that crosses the way the face looks out. Twice the
/// meeting tolerance, so a probe never lands on the edge two slabs share on a beam's axis, nor within the tolerance
/// of the beam's own face line.
const FACE_PROBE_M: f64 = 2.0 * TOLERANCE_M;
/// A piece of a beam's axis that reaches past a column's footprint (grown by [`TOLERANCE_M`]) by less than this many
/// metres does not leave the column on that side: a micrometre, the noise of a computed end point.
const LEAVES_M: f64 = 1.0e-6;
/// Columns standing on no footing are each told when there are at most this many, else once with the count and the first
/// (drafting readability, not a code value).
const BARE_COLUMN_LIMIT: usize = 5;

/// One floor as the model uses it, in metres.
#[derive(Debug, Clone)]
struct FloorInfo {
    name: String,
    level: Option<f64>,
    height: Option<f64>,
    base: [f64; 2],
    bounds: Option<([f64; 2], [f64; 2])>,
}

impl FloorInfo {
    fn bottom(&self) -> Option<f64> {
        Some(self.level? - self.height?)
    }
}

#[derive(Debug, Clone)]
struct ColumnNode {
    handle: Handle,
    label: String,
    /// The mark the project's catalogue gives this column's type, when it has one.
    mark: Option<String>,
    state: ColumnState,
    /// The section as the record states it, centimetres: B (`width`) and H (`depth`), in the record's order.
    width_cm: f64,
    depth_cm: f64,
    ring: Ring,
    centre: [f64; 2],
    floor: Option<usize>,
    /// The beams that frame in, and whether each ends there.
    beams: Vec<(usize, bool)>,
    slabs: Vec<usize>,
    walls: Vec<usize>,
    joint_cm: Option<f64>,
    below: Option<usize>,
    above: Option<usize>,
    /// The stack this column is in and its place in it.
    stack: Option<(usize, usize)>,
    /// The reinforcement stated on this column (STRCOLREBAR); `None` when not set.
    rebar: Option<ColumnBars>,
    issues: Vec<String>,
    notes: Vec<String>,
}

/// An isolated footing of the drawing and the columns whose centres are inside its outline.
#[derive(Debug, Clone)]
struct FootingNode {
    handle: Handle,
    kind: StructKind,
    name: String,
    /// The centre in metres, in the drawing, and the direction of B in degrees.
    centre: [f64; 2],
    axis_deg: f64,
    /// `None` when neither the footing nor the floors table states a founding level.
    levels: Option<FootingLevels>,
    columns: Vec<usize>,
    /// The base point of the foundations plan (metres, in the drawing) when the footing stands inside that plan's box:
    /// the footing's place relative to its columns is then taken from the two base points, not from the drawing's
    /// coordinates ([`Connections::link_footings`]). `None` for a footing of a floor's plan.
    foundation_base: Option<[f64; 2]>,
    /// The tie beams that enter the footing ([`Connections::tie_entries`]).
    ties: Vec<FootingTie>,
    /// The corners of an outline that is not a rectangle (an L, a T, any rectilinear polygon), metres, in the drawing,
    /// counter-clockwise from the frame's first corner; `None` for a rectangle.
    outline: Option<Vec<DVec2>>,
}

impl FootingNode {
    /// How far `point` (metres, the drawing's coordinates) is outside the footing's outline: 0 inside it. `None` for a
    /// node that is no footing.
    fn clear_of(&self, point: [f64; 2]) -> Option<f64> {
        let StructKind::Footing { width_cm, length_cm, .. } = &self.kind else { return None };
        if let Some(outline) = &self.outline {
            return Some(footing_shape::distance_outside(outline, DVec2::new(point[0], point[1])));
        }
        let (sin, cos) = self.axis_deg.to_radians().sin_cos();
        let (dx, dy) = (point[0] - self.centre[0], point[1] - self.centre[1]);
        let (along, across) = (dx * cos + dy * sin, -dx * sin + dy * cos);
        let out_b = (along.abs() - width_cm / 200.0).max(0.0);
        let out_l = (across.abs() - length_cm / 200.0).max(0.0);
        Some(out_b.hypot(out_l))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SupportKind {
    Column,
    Wall,
    Beam,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Support {
    pub(crate) kind: SupportKind,
    pub(crate) index: usize,
    /// Where the support's body meets the beam's axis, metres from the beam's start; for a beam carried by its body
    /// alone, the stretch of the axis beside the overlap ([`bearing`]).
    pub(crate) from: f64,
    pub(crate) to: f64,
    /// The support's place along the beam: a column's centre projected on the axis; for a beam or wall
    /// the chainage where its axis crosses this one (the middle of `from`..`to` when they do not cross).
    pub(crate) pos: f64,
}

impl SupportKind {
    /// The order in which the supports of one station give its place: a column, then a wall, then a beam (a vertical
    /// support outranks a beam).
    fn rank(self) -> u8 {
        match self {
            SupportKind::Column => 0,
            SupportKind::Wall => 1,
            SupportKind::Beam => 2,
        }
    }
}

/// The supports that hold a beam at one place ([`stations`]): those whose stretches along the axis overlap or come
/// within [`TOLERANCE_M`] of each other.
#[derive(Debug, Clone)]
pub(crate) struct Station {
    /// Its supports, a column first, then walls, then beams, each kind in its order along the beam.
    pub(crate) supports: Vec<Support>,
    /// From the first face met along the axis to the last, metres from the beam's start.
    pub(crate) from: f64,
    pub(crate) to: f64,
    /// The place of its first support: the reference of the spans centre to centre.
    pub(crate) pos: f64,
}

/// The supports of a beam, in their order along it (`pos`), grouped into stations.
pub(crate) fn stations(supports: &[Support]) -> Vec<Station> {
    let mut out: Vec<Station> = Vec::new();
    for support in supports {
        let meets = |station: &&mut Station| {
            support.from <= station.to + TOLERANCE_M && support.to >= station.from - TOLERANCE_M
        };
        if let Some(station) = out.last_mut().filter(meets) {
            station.supports.push(*support);
            station.from = station.from.min(support.from);
            station.to = station.to.max(support.to);
            continue;
        }
        out.push(Station {
            supports: vec![*support],
            from: support.from,
            to: support.to,
            pos: support.pos,
        });
    }
    for station in &mut out {
        station.supports.sort_by(|a, b| a.kind.rank().cmp(&b.kind.rank()).then(a.pos.total_cmp(&b.pos)));
        station.pos = station.supports[0].pos;
    }
    out
}

#[derive(Debug, Clone, Copy)]
struct SideSlab {
    slab: usize,
    from: f64,
    to: f64,
}

#[derive(Debug, Clone, Copy)]
struct Drop {
    left: usize,
    right: usize,
    from: f64,
    to: f64,
}

#[derive(Debug, Clone)]
struct BeamNode {
    handle: Handle,
    label: String,
    /// The bars the beam's record states.
    rebar: Option<super::rebar::BeamBars>,
    /// The mark the project's catalogue gives this beam's type, when it has one.
    mark: Option<String>,
    /// The section and kind as the record states them, centimetres; `upper_cm` is how far an inverted beam rises
    /// above the slab top (0 for every other kind).
    width_cm: f64,
    depth_cm: f64,
    kind: BeamKind,
    upper_cm: f64,
    path: Vec<[f64; 2]>,
    closed: bool,
    bodies: Vec<Ring>,
    length: f64,
    floor: Option<usize>,
    /// A tie beam (kind Strap) on no floor whose middle is inside the foundations plan's box: it belongs to that plan,
    /// not to a floor, so it is not outside every floor.
    foundation: bool,
    supports: Vec<Support>,
    left: Vec<SideSlab>,
    right: Vec<SideSlab>,
    drops: Vec<Drop>,
    issues: Vec<String>,
    notes: Vec<String>,
    /// The beams that lie side by side with this one, touching it, with no bearing on it (the two sides of a joint between
    /// two buildings): their places in the list.
    joint_with: Vec<usize>,
}

impl BeamNode {
    /// How far the beam reaches below the slab top, centimetres: its depth, less the part of an inverted beam that
    /// stands above (decision C10; the same part the schedule's slab deduction leaves out, `schedule::build_model`).
    fn below_top_cm(&self) -> f64 {
        self.depth_cm - self.upper_cm
    }
}

#[derive(Debug, Clone)]
struct WallNode {
    handle: Handle,
    label: String,
    state: ColumnState,
    path: Vec<[f64; 2]>,
    closed: bool,
    half_width: f64,
    bodies: Vec<Ring>,
    floor: Option<usize>,
}

#[derive(Debug, Clone)]
struct Neighbour {
    slab: usize,
    shared: f64,
    beams: Vec<usize>,
    walls: Vec<usize>,
}

#[derive(Debug, Clone)]
struct SlabNode {
    handle: Handle,
    thickness_cm: f64,
    slab_type: SlabType,
    /// The level of the slab's top relative to the floor's top, centimetres.
    level_cm: f64,
    /// The topping and the rib width of a hollow slab, centimetres (the record's, the default rib width when it has no
    /// rib type): the analysis model's ribbed section ([`view`]).
    topping_cm: f64,
    rib_width_cm: f64,
    ring: Ring,
    floor: Option<usize>,
    neighbours: Vec<Neighbour>,
}

/// The connections of every element of a drawing.
#[derive(Debug, Clone)]
pub struct Connections {
    floors: Vec<FloorInfo>,
    defined: bool,
    founding: Option<f64>,
    /// The neck's top of the floors table, metres; `None` when not stated ([`super::floors::Floors::neck_top`]).
    neck_top: Option<f64>,
    columns: Vec<ColumnNode>,
    beams: Vec<BeamNode>,
    slabs: Vec<SlabNode>,
    walls: Vec<WallNode>,
    /// The columns of each stack, bottom first.
    stacks: Vec<Vec<usize>>,
    footings: Vec<FootingNode>,
    /// The footing (index of `footings`) under the lowest column (index of `columns`) of a stack.
    stack_footing: BTreeMap<usize, usize>,
    /// For the lowest column of a stack that starts on the ground and stands in no footing: the footing nearest its centre
    /// within [`NEAR_FOOTING_M`], its name and how far its outline is from the centre, metres.
    near_footing: BTreeMap<usize, (String, f64)>,
    outside: Vec<(Kind, Handle)>,
    /// The openings of the drawing: a point inside one is on no slab.
    openings: Vec<Ring>,
    /// The foundations plan in metres (its base point and its box), when the floors table has one.
    foundation: Option<floors::Sheet>,
    /// The project's cover, fcu and fy (STRCOLREBAR Materials), when the drawing has them.
    materials: Option<ColumnMaterials>,
    /// The project's tie hook angle in degrees (default 135, [`super::col_schedule::read_hook_angle`]).
    hook_angle: f64,
    /// Notes about the drawing as a whole: what could not be read, what is open.
    pub notes: Vec<String>,
}

/// The convex polygon `points` cut to the half plane where `inside` is not negative (one step of Sutherland-Hodgman);
/// empty when none of it is inside.
fn cut_below(points: Vec<DVec2>, inside: impl Fn(DVec2) -> f64) -> Vec<DVec2> {
    let mut kept = Vec::new();
    for index in 0..points.len() {
        let (current, next) = (points[index], points[(index + 1) % points.len()]);
        let (a, b) = (inside(current), inside(next));
        if a >= 0.0 {
            kept.push(current);
        }
        if (a >= 0.0) != (b >= 0.0) {
            kept.push(current + (next - current) * (a / (a - b)));
        }
    }
    kept
}

fn dvecs(points: &[[f64; 2]]) -> Vec<DVec2> {
    points.iter().map(|p| DVec2::new(p[0], p[1])).collect()
}

fn centroid(points: &[[f64; 2]]) -> [f64; 2] {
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

/// One straight piece of an axis, with the length of the axis before it.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Piece {
    pub(crate) a: [f64; 2],
    pub(crate) b: [f64; 2],
    pub(crate) start: f64,
    pub(crate) len: f64,
}

/// The straight pieces of an axis drawn through `path`, closing back to its first point when
/// `closed`; a piece of no length is left out.
pub(crate) fn pieces(path: &[[f64; 2]], closed: bool) -> Vec<Piece> {
    let mut out = Vec::new();
    let mut start = 0.0;
    let count = path.len();
    let last = if closed { count } else { count.saturating_sub(1) };
    for index in 0..last {
        let (a, b) = (path[index], path[(index + 1) % count]);
        let len = model::distance(a, b);
        if len > 0.0 {
            out.push(Piece { a, b, start, len });
            start += len;
        }
    }
    out
}

/// The length of the axis the pieces make.
pub(crate) fn length_of(pieces: &[Piece]) -> f64 {
    pieces.last().map_or(0.0, |piece| piece.start + piece.len)
}

/// The point of the axis `chainage` along it, held to its two ends; `None` for an axis of no
/// pieces.
pub(crate) fn at(pieces: &[Piece], chainage: f64) -> Option<[f64; 2]> {
    let piece = pieces
        .iter()
        .find(|piece| chainage <= piece.start + piece.len)
        .or(pieces.last())?;
    let t = ((chainage - piece.start) / piece.len).clamp(0.0, 1.0);
    Some(model::point_on(piece.a, piece.b, t))
}

/// The part of the segment `a`..`b`, as fractions of it, inside the convex polygon grown by
/// `margin`: Cyrus-Beck clipping against each edge. `None` when no part is inside.
pub(crate) fn clip(a: [f64; 2], b: [f64; 2], polygon: &[[f64; 2]], margin: f64) -> Option<(f64, f64)> {
    let count = polygon.len();
    if count < 3 {
        return None;
    }
    let twice_area: f64 = (0..count)
        .map(|i| {
            let (p, q) = (polygon[i], polygon[(i + 1) % count]);
            p[0] * q[1] - q[0] * p[1]
        })
        .sum();
    let sign = if twice_area >= 0.0 { 1.0 } else { -1.0 };
    let d = [b[0] - a[0], b[1] - a[1]];
    let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
    for i in 0..count {
        let (p, q) = (polygon[i], polygon[(i + 1) % count]);
        let e = [q[0] - p[0], q[1] - p[1]];
        let len = (e[0] * e[0] + e[1] * e[1]).sqrt();
        if len < 1.0e-12 {
            continue;
        }
        // The outward normal of the edge, for either winding.
        let n = [sign * e[1] / len, -sign * e[0] / len];
        let room = margin - (n[0] * (a[0] - p[0]) + n[1] * (a[1] - p[1]));
        let slope = n[0] * d[0] + n[1] * d[1];
        if slope.abs() < 1.0e-12 {
            if room < 0.0 {
                return None;
            }
        } else if slope > 0.0 {
            t1 = t1.min(room / slope);
        } else {
            t0 = t0.max(room / slope);
        }
        if t0 > t1 {
            return None;
        }
    }
    Some((t0, t1))
}

/// Where, along `pieces`, the axis meets the convex `rings`: the chainages of the first and
/// last point inside. Meeting exactly is tried first; only when that finds nothing is the
/// ring grown by `margin`, so a support the axis crosses is measured by its body, and one the
/// axis only comes up to is measured as at its edge.
fn interval(pieces: &[Piece], rings: &[Ring], margin: f64) -> Option<(f64, f64)> {
    for grown in [0.0, margin] {
        let mut found: Option<(f64, f64)> = None;
        for ring in rings {
            for piece in pieces {
                let (low, high) = (piece.a[0].min(piece.b[0]), piece.a[0].max(piece.b[0]));
                let (lowy, highy) = (piece.a[1].min(piece.b[1]), piece.a[1].max(piece.b[1]));
                if high < ring.low[0] - grown
                    || low > ring.high[0] + grown
                    || highy < ring.low[1] - grown
                    || lowy > ring.high[1] + grown
                {
                    continue;
                }
                if let Some((t0, t1)) = clip(piece.a, piece.b, &ring.points, grown) {
                    let (from, to) = (piece.start + t0 * piece.len, piece.start + t1 * piece.len);
                    found = Some(match found {
                        Some((f, t)) => (f.min(from), t.max(to)),
                        None => (from, to),
                    });
                }
            }
        }
        if found.is_some() {
            return found;
        }
        if margin == 0.0 {
            break;
        }
    }
    None
}

/// The separate stretches in which the axis meets the convex `rings`, in order along it: every stretch of the axis inside a
/// ring (the ring grown by `margin` only when the axis meets none exactly, as [`interval`] does), those that overlap or come
/// within [`TOLERANCE_M`] of each other being one. [`interval`] is the first point inside to the last, which for the bodies
/// of one wall that bends round (a C or an L: a beam closing the open side rests on both arms) or of a bent carrying beam
/// covers everything between the arms too.
fn interval_runs(pieces: &[Piece], rings: &[Ring], margin: f64) -> Vec<(f64, f64)> {
    for grown in [0.0, margin] {
        let mut found: Vec<(f64, f64)> = Vec::new();
        for ring in rings {
            for piece in pieces {
                if let Some((t0, t1)) = clip(piece.a, piece.b, &ring.points, grown) {
                    found.push((piece.start + t0 * piece.len, piece.start + t1 * piece.len));
                }
            }
        }
        if !found.is_empty() {
            found.sort_by(|a, b| a.0.total_cmp(&b.0));
            let mut runs: Vec<(f64, f64)> = Vec::new();
            for (from, to) in found {
                match runs.last_mut() {
                    Some(last) if from <= last.1 + TOLERANCE_M => last.1 = last.1.max(to),
                    _ => runs.push((from, to)),
                }
            }
            return runs;
        }
        if margin == 0.0 {
            break;
        }
    }
    Vec::new()
}

/// Where a beam bears on a support ([`bearing`]), metres along its axis from its start.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Bearing {
    pub(super) from: f64,
    pub(super) to: f64,
    /// Whether the beam ends on the support, rather than passing through it or beside it.
    pub(super) ends: bool,
}

/// Whether and where a beam bears on the convex `support` rings (a column's footprint, the body quads of a wall or of
/// another beam). The beam is the straight pieces of its axis (`axis`, closed back to its start when `closed`) and the
/// body quad of each piece (`bodies`, in the same order, [`schedule::body`]).
///
/// First the axis, as it always was: it meets the rings ([`interval`]), and the beam ends there when an end of an open
/// axis is inside a ring grown by [`TOLERANCE_M`]. Only when the axis meets nothing, the body: a quad overlaps a ring
/// by at least [`BEARING_MIN_M`] along its piece and across it ([`overlap_on`]); the stretch is the part of the axis
/// beside the overlaps, and the beam ends there when it comes within [`TOLERANCE_M`] of an end of an open axis.
/// `carrier` is the axis of a supporting beam, one piece for each of its quads: a beam bears on another by its body
/// only where the two axes are not parallel, so a beam lying along another is not carried by it.
pub(super) fn bearing(
    axis: &[Piece],
    closed: bool,
    bodies: &[Ring],
    support: &[Ring],
    carrier: Option<&[Piece]>,
) -> Option<Bearing> {
    if let Some((from, to)) = interval(axis, support, TOLERANCE_M) {
        let ends = !closed
            && [axis.first().map(|piece| piece.a), axis.last().map(|piece| piece.b)]
                .into_iter()
                .flatten()
                .any(|end| {
                    support.iter().any(|ring| {
                        inside_outline(DVec2::new(end[0], end[1]), &dvecs(&ring.points), Tolerance::new(TOLERANCE_M))
                    })
                });
        return Some(Bearing { from, to, ends });
    }
    body_bearing(axis, closed, bodies, support, carrier)
}

/// [`bearing`] one stretch at a time: a support whose bodies the axis meets in separate stretches (a wall that bends round
/// with the beam closing its open side, a carrying beam that bends) holds the beam at each of them, and the beam spans between
/// them; one stretch from the first face to the last would be one station and no span. One bearing for each stretch, in
/// order along the axis; exactly [`bearing`] when the axis meets the support in one stretch or only its body does. Drafting
/// data: the span length between the supports is ACI 318-25 6.3.2.1's centre to centre, and no clause covers how the supports
/// are found.
pub(super) fn bearing_runs(
    axis: &[Piece],
    closed: bool,
    bodies: &[Ring],
    support: &[Ring],
    carrier: Option<&[Piece]>,
) -> Vec<Bearing> {
    let Some(whole) = bearing(axis, closed, bodies, support, carrier) else {
        return Vec::new();
    };
    let runs = interval_runs(axis, support, TOLERANCE_M);
    if runs.len() < 2 || interval(axis, support, TOLERANCE_M).is_none() {
        return vec![whole];
    }
    let length = length_of(axis);
    runs.into_iter()
        .map(|(from, to)| Bearing { from, to, ends: !closed && (from <= TOLERANCE_M || to >= length - TOLERANCE_M) })
        .collect()
}

/// The body's half of [`bearing`] on its own: where the body quads of a beam overlap the `support` rings by at least
/// [`BEARING_MIN_M`] along a piece and across it ([`overlap_on`]), for an axis that never touches them. `None` when
/// the axis itself meets a ring: that end is an axis matter. STRUCTCHECK reads a beam end by it (`checks::carried`),
/// so an axis running beside a support within [`TOLERANCE_M`] with its body on it is carried by its body, as one
/// running farther off is.
pub(super) fn body_bearing(
    axis: &[Piece],
    closed: bool,
    bodies: &[Ring],
    support: &[Ring],
    carrier: Option<&[Piece]>,
) -> Option<Bearing> {
    if interval(axis, support, 0.0).is_some() {
        return None;
    }
    let mut found: Option<(f64, f64)> = None;
    for (piece, body) in axis.iter().zip(bodies) {
        for (index, ring) in support.iter().enumerate() {
            let crossing = match carrier {
                Some(carrier) => match carrier.get(index) {
                    Some(under) => Some(under),
                    None => continue,
                },
                None => None,
            };
            if let Some((t0, t1)) = overlap_on(piece, body, ring, crossing) {
                let (from, to) = (piece.start + t0 * piece.len, piece.start + t1 * piece.len);
                found = Some(found.map_or((from, to), |(f, t)| (f.min(from), t.max(to))));
            }
        }
    }
    let (from, to) = found?;
    let ends = !closed && (from <= TOLERANCE_M || to >= length_of(axis) - TOLERANCE_M);
    Some(Bearing { from, to, ends })
}

/// A support met by the end of the axis only, with its body lying beyond that end ([`beyond_the_end`]).
pub(super) struct Beyond {
    /// The axis with a piece added past the end that meets the support: the line the support's place is measured on.
    pub(super) axis: Vec<Piece>,
    /// The support's stretch along that line, metres from the beam's start: less than 0 or more than the beam's length where
    /// the body lies beyond the end.
    pub(super) from: f64,
    pub(super) to: f64,
}

/// The real stretch of a support a beam is drawn up to. A beam drawn up to the face of a column, wall or carrying beam rests
/// on it ([`bearing`]) but its axis meets the body for no length (exactly at the face) or for the meeting tolerance only, so
/// the support would read as a station of no width at the beam's end, with its centre at the face. Its body lies beyond the
/// end: the axis carried straight on through it gives the true stretch (a column's or wall's width, a carrying beam's whole
/// body over the sine of the angle between the axes) and the true place (the column's centre foot, the carrying beam's axis).
///
/// `found` is the result of [`bearing`]. This applies only when the axis itself met the support ([`interval`], not the
/// body route) at an end of an open axis, for a stretch of the meeting tolerance at most; the stretch given is the union of
/// `found` and the body beyond, so nothing `found` held is lost. `carrier` is as in [`bearing`]: a carrying beam the axis
/// runs along has no body across it. `None` when the end is not met like that or the carried-on axis meets no body.
pub(super) fn beyond_the_end(
    axis: &[Piece],
    closed: bool,
    support: &[Ring],
    carrier: Option<&[Piece]>,
    found: Bearing,
) -> Option<Beyond> {
    let length = length_of(axis);
    let narrow = found.to - found.from <= TOLERANCE_M + model::COINCIDENCE_M;
    let (at_start, at_end) = (found.from <= TOLERANCE_M, found.to >= length - TOLERANCE_M);
    if closed || !found.ends || !narrow || at_start == at_end || interval(axis, support, TOLERANCE_M).is_none() {
        return None;
    }
    let (first, last) = (axis.first()?, axis.last()?);
    // Beyond the support: past its farthest corner.
    let reach = support.iter().fold(1.0, |most: f64, ring| {
        most.max(model::distance(ring.low, ring.high) + 1.0)
    });
    let (end, heading) = if at_start { (first.a, [first.a[0] - first.b[0], first.a[1] - first.b[1]]) } else { (last.b, [last.b[0] - last.a[0], last.b[1] - last.a[1]]) };
    let norm = heading[0].hypot(heading[1]);
    let toward = [heading[0] / norm, heading[1] / norm];
    let far = [end[0] + toward[0] * reach, end[1] + toward[1] * reach];
    let carry = if at_start {
        Piece { a: far, b: end, start: -reach, len: reach }
    } else {
        Piece { a: end, b: far, start: length, len: reach }
    };
    // The bodies the axis can cross: a carrying beam's body only where the two axes are not parallel.
    let usable: Vec<Ring> = support
        .iter()
        .enumerate()
        .filter(|(index, _)| {
            carrier.is_none_or(|pieces| {
                pieces.get(*index).is_some_and(|under| {
                    let sine = (toward[0] * (under.b[1] - under.a[1]) - toward[1] * (under.b[0] - under.a[0])) / under.len;
                    sine.abs() > PARALLEL_SINE
                })
            })
        })
        .map(|(_, ring)| ring.clone())
        .collect();
    let (from, to) = interval(std::slice::from_ref(&carry), &usable, 0.0)?;
    let mut along = axis.to_vec();
    if at_start {
        along.insert(0, carry);
    } else {
        along.push(carry);
    }
    Some(Beyond { axis: along, from: found.from.min(from), to: found.to.max(to) })
}

/// The part of `piece` (fractions of it) beside the overlap of its body quad `body` with the convex `ring`, when that
/// overlap reaches at least [`BEARING_MIN_M`] along the piece and across it; `None` for less (a graze). With
/// `carrier`, the piece of a supporting beam under `ring`, also `None` when the two run parallel.
fn overlap_on(piece: &Piece, body: &Ring, ring: &Ring, carrier: Option<&Piece>) -> Option<(f64, f64)> {
    let along = [(piece.b[0] - piece.a[0]) / piece.len, (piece.b[1] - piece.a[1]) / piece.len];
    if let Some(other) = carrier {
        let sine = (along[0] * (other.b[1] - other.a[1]) - along[1] * (other.b[0] - other.a[0])) / other.len;
        if sine.abs() <= PARALLEL_SINE {
            return None;
        }
    }
    if !rings_meet(body, ring, 0.0) {
        return None;
    }
    // The corners of the overlap of two convex outlines are the ends of the parts of each one's edges inside the other;
    // measured along the piece and across it from its start.
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for (outline, window) in [(&ring.points, &body.points), (&body.points, &ring.points)] {
        for index in 0..outline.len() {
            let (a, b) = (outline[index], outline[(index + 1) % outline.len()]);
            let Some((t0, t1)) = clip(a, b, window, 0.0) else {
                continue;
            };
            for t in [t0, t1] {
                let point = model::point_on(a, b, t);
                let offset = [point[0] - piece.a[0], point[1] - piece.a[1]];
                let measured = [
                    offset[0] * along[0] + offset[1] * along[1],
                    offset[1] * along[0] - offset[0] * along[1],
                ];
                for k in 0..2 {
                    low[k] = low[k].min(measured[k]);
                    high[k] = high[k].max(measured[k]);
                }
            }
        }
    }
    // A computed corner may fall short of an exact 5 cm by rounding.
    let least = BEARING_MIN_M - model::COINCIDENCE_M;
    if !(high[0] - low[0] >= least && high[1] - low[1] >= least) {
        return None;
    }
    Some(((low[0] / piece.len).clamp(0.0, 1.0), (high[0] / piece.len).clamp(0.0, 1.0)))
}

/// Where the axis `other` of a supporting beam or wall crosses `axis`: the chainage of the crossing
/// nearest the middle (`from`, `to`) of the support's body along `axis`. A beam drawn from axis to
/// axis ends on the axis of its girder, so its support is at its end (0.00 m); the middle of the
/// part of the girder's body the beam reaches into would read half a body width inside it. None
/// when the two never cross (an axis running along the support), and the caller keeps the middle.
fn crossing(axis: &[Piece], other: &[Piece], from: f64, to: f64) -> Option<f64> {
    let middle = (from + to) / 2.0;
    let mut best: Option<(f64, f64)> = None;
    for piece in axis {
        let r = [piece.b[0] - piece.a[0], piece.b[1] - piece.a[1]];
        for second in other {
            let s = [second.b[0] - second.a[0], second.b[1] - second.a[1]];
            let denominator = r[0] * s[1] - r[1] * s[0];
            if denominator.abs() < 1.0e-9 * piece.len * second.len {
                continue;
            }
            let q = [second.a[0] - piece.a[0], second.a[1] - piece.a[1]];
            let t = (q[0] * s[1] - q[1] * s[0]) / denominator;
            let u = (q[0] * r[1] - q[1] * r[0]) / denominator;
            let (slack_t, slack_u) = (TOLERANCE_M / piece.len, TOLERANCE_M / second.len);
            if t < -slack_t || t > 1.0 + slack_t || u < -slack_u || u > 1.0 + slack_u {
                continue;
            }
            let at = piece.start + t.clamp(0.0, 1.0) * piece.len;
            let gap = (at - middle).abs();
            if best.map_or(true, |(known, _)| gap < known) {
                best = Some((gap, at));
            }
        }
    }
    best.map(|(_, at)| at)
}

/// The chainage of the point of the axis nearest to `point`.
pub(super) fn project(pieces: &[Piece], point: [f64; 2]) -> f64 {
    let mut best = (f64::INFINITY, 0.0);
    for piece in pieces {
        let t = model::param_on(point, piece.a, piece.b).clamp(0.0, 1.0);
        let on = model::point_on(piece.a, piece.b, t);
        let distance = model::distance(point, on);
        if distance < best.0 {
            best = (distance, piece.start + t * piece.len);
        }
    }
    best.1
}

fn rings_meet(first: &Ring, second: &Ring, margin: f64) -> bool {
    (0..2).all(|axis| {
        first.low[axis] <= second.high[axis] + margin && second.low[axis] <= first.high[axis] + margin
    })
}

fn polygons_meet(first: &Ring, second: &Ring) -> bool {
    rings_meet(first, second, TOLERANCE_M)
        && polygons_touch(
            &dvecs(&first.points),
            &dvecs(&second.points),
            Tolerance::new(TOLERANCE_M),
        )
}

/// The area two rings share, in m2.
fn overlap_area(first: &Ring, second: &Ring) -> f64 {
    let whole = schedule::difference(std::slice::from_ref(first), &[]);
    let rest = schedule::difference(std::slice::from_ref(first), &[second]);
    match (whole, rest) {
        (Ok(whole), Ok(rest)) => (whole - rest).max(0.0),
        _ => 0.0,
    }
}

fn shifted(ring: &Ring, by: [f64; 2]) -> Option<Ring> {
    Ring::new(
        ring.points.iter().map(|p| [p[0] + by[0], p[1] + by[1]]).collect(),
        ring.kind,
        ring.handle,
    )
    .ok()
}

/// One beam where the connection model holds it ([`Connections::beam_places`]): its axis in metres, in the drawing's own axes.
#[derive(Debug, Clone)]
pub struct BeamPlace {
    /// The handle, hex.
    pub handle: String,
    /// The name of its floor; `None` outside every floor.
    pub floor: Option<String>,
    pub kind: BeamKind,
    /// The section as the record states it, centimetres.
    pub width_cm: f64,
    pub depth_cm: f64,
    /// The axis, metres, from one end to the other.
    pub path_m: Vec<[f64; 2]>,
    /// The axis is a closed path (a ring beam round a shaft).
    pub closed: bool,
    /// The body outlines of the beam, metres in the drawing's own axes (a shop drawing draws the support with them).
    pub body_m: Vec<Vec<[f64; 2]>>,
}

/// One wall where the connection model holds it ([`Connections::wall_places`]): its axis and its body outlines in metres, in the
/// drawing's own axes. A solid slab's supports are its beams and walls.
#[derive(Debug, Clone)]
pub struct WallPlace {
    /// The handle, hex.
    pub handle: String,
    /// The name of its floor; `None` outside every floor.
    pub floor: Option<String>,
    /// The axis, metres, from one end to the other.
    pub path_m: Vec<[f64; 2]>,
    /// The body outlines, metres in the drawing's own axes.
    pub body_m: Vec<Vec<[f64; 2]>>,
}

/// One column as the `.xbx` export reads it ([`Connections::column_facts`]): the facts of the model, metres and
/// centimetres as the model keeps them, `None` where the model does not know.
#[derive(Debug, Clone)]
pub struct ColumnFacts {
    /// The handle, hex: the column's key in the file.
    pub handle: String,
    /// The mark the catalogue gives the column's type, when it has one.
    pub mark: Option<String>,
    /// The section as `30x60` (smaller side first).
    pub size: String,
    /// The mark (else the section) and the handle of the lowest column of the stack this column is in: one text for
    /// each stack (several stacks share a mark), as the kit joins the columns that have the same label.
    pub stack_label: String,
    /// The floor's place in [`Connections::floor_rows`]; `None` outside every floor.
    pub floor: Option<usize>,
    pub state: ColumnState,
    /// The section as the record states it, centimetres.
    pub width_cm: f64,
    pub depth_cm: f64,
    /// The centre in metres from the floor's base point (the floors stand side by side in the drawing).
    pub centre_m: [f64; 2],
    /// The direction of the section's smaller side in plan, degrees; `None` when the outline is not a rectangle.
    pub axis_deg: Option<f64>,
    /// The level of the column's foot, metres: the founding level for the lowest column of a stack that stands on
    /// the footing; `None` when not known.
    pub bottom_m: Option<f64>,
    /// The level of the floor the column stands on, metres (its top); `None` with no floors defined.
    pub top_m: Option<f64>,
    /// The level the column's own storey starts at, metres: its floor's level less its height; `None` with no floors
    /// defined. Under it, down to the footing's top, the lowest column of a stack on a footing is its neck
    /// ([`super::col_detail::neck_of`]).
    pub storey_bottom_m: Option<f64>,
    /// The top joint depth, centimetres: the greatest of the beam depths and slab thicknesses at the column.
    pub joint_cm: Option<f64>,
    pub rebar: Option<ColumnBars>,
    /// The column of the floor below / above that this one stands on / carries (indexes of the list).
    pub below: Option<usize>,
    pub above: Option<usize>,
    /// The column is the lowest of a stack that starts on the footing.
    pub on_footing: bool,
    /// The handle (hex) of the footing under the lowest column of this column's stack, when the drawing has one.
    pub footing: Option<String>,
    /// When the stack's lowest column stands in no footing: the footing whose outline is nearest its centre (within half a
    /// metre) and how far from the centre that outline is, centimetres. `None` otherwise.
    pub near_footing: Option<(String, f64)>,
}

/// Where one column stands in the drawing ([`Connections::column_places`]), for its place on the stored grid
/// ([`super::grid`]).
#[derive(Debug, Clone, PartialEq)]
pub struct ColumnPlace {
    /// The handle, hex.
    pub handle: String,
    /// The name of its floor (empty in a drawing with no floors table); `None` outside every floor.
    pub floor: Option<String>,
    /// Its centre and its outline, metres in the drawing's own axes: the floor's base point is not taken off, as the
    /// axes of each floor are drawn with its plan.
    pub centre_m: [f64; 2],
    pub outline_m: Vec<[f64; 2]>,
}

/// The words a beam's note carries when it lies side by side with another beam, touching it (the engineer's ruling,
/// 2026-11-20): the beam sheet turns these notes into one note for each pair of lines.
pub(crate) const JOINT_BETWEEN_BUILDINGS: &str = "a joint between two buildings";

/// A joint between two buildings as a line in the plan ([`joint_between`]).
#[derive(Debug, Clone, Copy)]
pub(crate) struct JointGeometry {
    /// A point of the line and its unit direction (the first beam's).
    pub(crate) origin: DVec2,
    pub(crate) dir: DVec2,
    /// The stretch where the two beams stand side by side, metres along `dir` from `origin`.
    pub(crate) from: f64,
    pub(crate) to: f64,
    /// The two outer faces of the bodies of the pair, metres across the line from it (`low` below, `high` above).
    pub(crate) low: f64,
    pub(crate) high: f64,
}

/// THE rule for a joint between two buildings (the engineer's ruling, 2026-11-20: two parallel beam lines stuck side by side
/// are the two sides of a joint; neither supports nor carries the other): whether the straight beams `first` and `second`
/// (axis ends in metres, widths in centimetres) are the two sides of one, and where the joint lies. They are when they are
/// parallel within [`super::grid::PARALLEL_DEGREES`], side by side along a stretch longer than [`TOLERANCE_M`], their bodies
/// touch or overlap (the distance between the axes at the middle of the stretch at most the two half widths and
/// [`TOLERANCE_M`]) and neither axis lies inside the other's body (a narrower beam whose axis is inside the wider body
/// continues it or lies on it, and is no other side of a joint). The line runs along the first beam's direction through the
/// middle of the strip where the two bodies overlap (the face they share when they only touch). The note, the supports and
/// the cutting of a beam drawn across ([`super::beam_line`]) all read this one rule.
pub(crate) fn joint_between(first: ([f64; 2], [f64; 2], f64), second: ([f64; 2], [f64; 2], f64)) -> Option<JointGeometry> {
    let ends = |(a, b, _): ([f64; 2], [f64; 2], f64)| (DVec2::new(a[0], a[1]), DVec2::new(b[0], b[1]));
    let ((a1, b1), (a2, b2)) = (ends(first), ends(second));
    let (len1, len2) = ((b1 - a1).length(), (b2 - a2).length());
    if len1 <= 0.0 || len2 <= 0.0 {
        return None;
    }
    let (dir1, dir2) = ((b1 - a1) / len1, (b2 - a2) / len2);
    if dir1.perp_dot(dir2).abs() > super::grid::PARALLEL_DEGREES.to_radians().sin() {
        return None;
    }
    let along = |a: DVec2, b: DVec2| -> (f64, f64) {
        let (p, q) = ((a - a1).dot(dir1), (b - a1).dot(dir1));
        (p.min(q), p.max(q))
    };
    let (x, y) = (along(a1, b1), along(a2, b2));
    let (from, to) = (x.0.max(y.0), x.1.min(y.1));
    if to - from <= TOLERANCE_M {
        return None;
    }
    // Across the first axis, at the middle of the stretch: where the second axis lies.
    let normal = DVec2::new(-dir1.y, dir1.x);
    let middle = a1 + dir1 * ((from + to) / 2.0);
    let on_second = a2 + dir2 * (middle - a2).dot(dir2);
    let offset = (on_second - middle).dot(normal);
    let (h1, h2) = (first.2 / 200.0, second.2 / 200.0);
    if offset.abs() > h1 + h2 + TOLERANCE_M || offset.abs() <= h1.max(h2) + 1.0e-9 {
        return None;
    }
    let (lo, hi) = ((-h1).max(offset - h2), h1.min(offset + h2));
    let across = (lo + hi) / 2.0;
    Some(JointGeometry {
        origin: a1 + normal * across,
        dir: dir1,
        from,
        to,
        low: (-h1).min(offset - h2) - across,
        high: h1.max(offset + h2) - across,
    })
}

/// What holds a beam at one of its supports, resolved to the element ([`Connections::beam_facts`]).
#[derive(Debug, Clone)]
pub(crate) struct SupportFact {
    pub(crate) kind: SupportKind,
    /// The support's own handle (the column, the wall or the carrying beam).
    pub(crate) handle: Handle,
    /// The mark the catalogue gives the support's type, when it has one (a wall's and a column's type, a beam's), and
    /// its label (`C1 30x30`, `25 cm wall`, `B1 25x60 Dropped`).
    pub(crate) mark: Option<String>,
    pub(crate) label: String,
    /// For a beam support, its place in [`Connections::beam_facts`].
    pub(crate) beam: Option<usize>,
    /// As [`Support`]: metres along this beam's axis from its start.
    pub(crate) from: f64,
    pub(crate) to: f64,
    pub(crate) pos: f64,
}

/// A beam that rests on another ([`Connections::beam_facts`]): its place in the list and where its axis meets the
/// carrier's, metres along the carrier's axis from its start.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CarriedFact {
    pub(crate) beam: usize,
    pub(crate) at: f64,
}

/// A slab beside a beam and the part of the beam's axis it was found along, metres from the beam's start (looked at
/// from [`STATIONS`], so a range never reaches past the first and last of them).
#[derive(Debug, Clone, Copy)]
pub(crate) struct SideSlabFact {
    pub(crate) handle: Handle,
    pub(crate) thickness_cm: f64,
    pub(crate) slab_type: SlabType,
    /// The slab's top relative to the floor's top, centimetres.
    pub(crate) level_cm: f64,
    pub(crate) from: f64,
    pub(crate) to: f64,
}

/// One beam as the beam sheet reads it ([`Connections::beam_facts`]): the facts the model already holds, with the
/// private indices resolved to handles. Nothing is judged here.
#[derive(Debug, Clone)]
pub(crate) struct BeamFact {
    pub(crate) handle: Handle,
    pub(crate) label: String,
    pub(crate) mark: Option<String>,
    pub(crate) rebar: Option<super::rebar::BeamBars>,
    pub(crate) kind: BeamKind,
    pub(crate) width_cm: f64,
    pub(crate) depth_cm: f64,
    /// How far an inverted beam rises above the slab top, centimetres (0 for every other kind).
    pub(crate) upper_cm: f64,
    /// The axis in metres in the drawing's own axes.
    pub(crate) path: Vec<[f64; 2]>,
    pub(crate) closed: bool,
    pub(crate) length: f64,
    /// The floor's place in [`Connections::floor_rows`]; `None` outside every floor.
    pub(crate) floor: Option<usize>,
    /// The floor's name (empty in a drawing with no floors table) and the level of its top, metres, when stated.
    pub(crate) floor_name: String,
    pub(crate) floor_level: Option<f64>,
    /// A tie beam of the foundations plan.
    pub(crate) foundation: bool,
    /// What carries the beam, in their order along it.
    pub(crate) supports: Vec<SupportFact>,
    /// The beams that rest on this one.
    pub(crate) carries: Vec<CarriedFact>,
    /// The beams that lie side by side with this one, touching it, with no bearing on it: the two sides of a joint between
    /// two buildings ([`JOINT_BETWEEN_BUILDINGS`]).
    pub(crate) joint_with: Vec<Handle>,
    /// Whether the beam's start and its far end were made by cutting a beam drawn as one piece at the joint between two
    /// buildings ([`super::beam_line`]): such an end is the face of the joint, not a place where another beam goes on.
    pub(crate) cut_at: [bool; 2],
    pub(crate) left: Vec<SideSlabFact>,
    pub(crate) right: Vec<SideSlabFact>,
    pub(crate) notes: Vec<String>,
}

/// The beam that frames one face of a column at its top joint ([`Connections::column_joints`]).
#[derive(Debug, Clone, PartialEq)]
pub struct JointBeam {
    /// The mark the catalogue gives the beam's type; `None` when it has none.
    pub mark: Option<String>,
    /// The section and kind as the record states them, centimetres; `upper_cm` is how far an inverted beam rises
    /// above the slab top (0 for every other kind).
    pub width_cm: f64,
    pub depth_cm: f64,
    pub upper_cm: f64,
    pub kind: BeamKind,
    /// From the column's centre to the nearest point of the line of the beam's axis where it leaves the column, in
    /// plan (the drawing's axes), centimetres: across the beam, so it places an eccentric beam in any view.
    pub offset_cm: [f64; 2],
}

/// A slab beside one face of a column at its top joint.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct JointSlab {
    pub thickness_cm: f64,
    /// The level of the slab's top relative to the floor's top, centimetres (negative when sunk).
    pub level_cm: f64,
    pub slab_type: SlabType,
}

/// What frames one face of a column at its top joint: the beam that leaves the column through it reaching deepest
/// below the slab top, and the slab on each side of that beam's body (of the face's centre line when no beam frames
/// it), beyond the bodies of the other beams that frame the joint.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct JointFace {
    pub beam: Option<JointBeam>,
    /// Looking out of the column through the face: the slab on the left hand, then the one on the right hand.
    pub slabs: [Option<JointSlab>; 2],
}

/// Why a beam that frames into a column takes no face of its top joint ([`ColumnJoint::unplaced`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Unplaced {
    /// The column's outline is not a rectangle, so it has no four faces to give.
    Outline,
    /// Another beam reaching as deep or deeper below the slab top holds each face it leaves through.
    Held,
    /// Its axis never reaches out of the column's footprint (grown by [`TOLERANCE_M`]), or, for a beam whose body alone
    /// bears on the column, never runs on past the overlap: it leaves through no face.
    Inside,
    /// Its depth is unknown ([`depth_known`]): it holds no face until the depth is given (it has none to draw).
    NoDepth,
}

/// The four faces of a column at its top joint, in the column's own frame: `e` runs along the larger side H (the
/// section's smaller side B is the direction [`ColumnFacts::axis_deg`], `b = (cos, sin)`, and `e = (-sin, cos)`);
/// `left` faces `-e`, `right` faces `+e`, `near` faces `+b` and `far` faces `-b`, as the elevation sees the column
/// when the viewer looks along `-b`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ColumnJoint {
    pub left: JointFace,
    pub right: JointFace,
    pub near: JointFace,
    pub far: JointFace,
    /// The labels of the beams that frame in but take no face, each with the reason: not drawn.
    pub unplaced: Vec<(String, Unplaced)>,
}

/// One footing as the `.xbx` export reads it ([`Connections::footing_facts`]): the record's sizes in centimetres,
/// the centre in metres from the base point of the floor of its first column, and the levels in metres.
#[derive(Debug, Clone)]
pub struct FootingFacts {
    /// The handle, hex: the footing's key in the file.
    pub handle: String,
    pub name: String,
    pub width_cm: f64,
    pub length_cm: f64,
    pub depth_cm: f64,
    pub pc_projection_cm: f64,
    pub pc_thickness_cm: f64,
    pub centre_m: [f64; 2],
    /// The direction of B (the width), degrees.
    pub rotation_deg: f64,
    /// The underside of the PC base, the bottom of the reinforced footing (B.O.F) and its top (T.O.F, the founding
    /// level, the engineer 2026-11-17); `None` when no founding level is stated.
    pub pc_bottom_m: Option<f64>,
    pub bottom_m: Option<f64>,
    pub top_m: Option<f64>,
    /// The handles (hex) of the columns whose centres are inside the outline.
    pub columns: Vec<String>,
    /// Its reinforcement (SD1 step 5b), `None` when the engineer has not given it.
    pub bars: Option<crate::structural::record::FootingBars>,
    /// The corners of an outline that is not a rectangle (an L, a T, any rectilinear polygon), centimetres from the
    /// centre of its box along B and L (the frame of [`Self::rotation_deg`]), counter-clockwise; `None` for a rectangle,
    /// whose box is the whole footing. `width_cm` and `length_cm` are then the box's own size.
    pub polygon_cm: Option<Vec<[f64; 2]>>,
}

/// A tie beam (a beam of kind Strap) that enters a footing ([`Connections::footing_details`]), as the footing's sheet
/// draws it: a concrete stub from the footing's face with its name and size. Drafting: no ACI 318-25 clause applies;
/// nothing of the tie beam's bars or anchorage is stated here (the code has no rule for it, none is invented).
#[derive(Debug, Clone, PartialEq)]
pub struct FootingTie {
    /// The beam's handle, hex.
    pub handle: String,
    /// The mark the catalogue gives the beam's type (read from the plan); `None` when it has none.
    pub mark: Option<String>,
    /// The section as the record states it, centimetres.
    pub width_cm: f64,
    pub depth_cm: f64,
    /// The side of the footing it comes through, in the footing's own axes, an index of
    /// [`footing::PROJECTION_SIDES`]: 0 Left (-B), 1 Right (+B), 2 Bottom (-L), 3 Top (+L).
    pub side: usize,
    /// Where its axis meets that side, centimetres from the footing's centre line: along L for Left and Right (+ toward
    /// +L), along B for Bottom and Top (+ toward +B).
    pub offset_cm: f64,
    /// The beam ends in the footing (it comes through this one side only); false when it passes through the footing
    /// and so enters through two sides (one entry for each).
    pub ends: bool,
    /// For a footing whose outline is not a rectangle, where the face the beam comes through stands: centimetres from the
    /// footing's centre along the face's outward normal (the box's own half size for a rectangle, which is then `None`).
    pub face_cm: Option<f64>,
    /// The beam's underside and top, metres; `None` when the footing has no levels. NOT RULED by the engineer
    /// (2026-11-20): the beam record carries no level, so its underside is level with the underside of the reinforced
    /// footing (both are cast on the plain concrete, which his drawing shows running under the tie beams too) and its
    /// top is that level plus its depth.
    pub bottom_m: Option<f64>,
    pub top_m: Option<f64>,
}

/// The direction in degrees (-180, 180] of the edge of a four-cornered outline whose length is nearest `short_m`;
/// `None` when the outline does not have four corners.
fn short_side_deg(ring: &Ring, short_m: f64) -> Option<f64> {
    let mut points = ring.points.as_slice();
    if points.len() == 5 && points[0] == points[4] {
        points = &points[..4];
    }
    if points.len() != 4 {
        return None;
    }
    let mut best: Option<(f64, f64)> = None;
    for index in 0..4 {
        let (from, to) = (points[index], points[(index + 1) % 4]);
        let (dx, dy) = (to[0] - from[0], to[1] - from[1]);
        let miss = (dx.hypot(dy) - short_m).abs();
        if best.is_none_or(|(least, _)| miss < least - 1.0e-12) {
            best = Some((miss, dy.atan2(dx).to_degrees()));
        }
    }
    best.map(|(_, degrees)| degrees)
}

/// A level in metres as the plans write it: `+3.20`.
fn level_text(metres: f64) -> String {
    format!("{:+.2}", metres + 0.0)
}

fn centimetres(cm: f64) -> String {
    format!("{} cm", size_text(cm))
}

/// Reads the connections of every element in the drawing. Refuses only what the model cannot
/// be built on: a drawing with no length units, a damaged floors table, a beam or wall whose
/// body cannot be built. An object the model cannot take is left out and named in
/// [`Connections::notes`].
pub fn analyze(doc: &CadDocument) -> Result<Connections, Vec<String>> {
    let model = Model::read(doc).map_err(|error| vec![error.to_string()])?;
    let table = floors::read(doc).map_err(|reason| vec![reason])?;
    let mut notes = Vec::new();
    let catalogue: Option<Marks> = match marks::read(doc) {
        Ok(found) => found,
        Err(reason) => {
            notes.push(format!("{reason} Marks are not shown."));
            None
        }
    };
    let mark_of = |kind: &StructKind| -> Option<String> {
        catalogue.as_ref()?.mark(&MarkKey::of(kind)?)
    };
    for reason in &model.unsupported {
        notes.push(format!("Not read: {reason}"));
    }

    let founding = table.as_ref().and_then(|table| table.founding);
    let neck_top = table.as_ref().and_then(|table| table.neck_top);
    let defined = table.as_ref().is_some_and(|table| !table.floors.is_empty());
    let mut infos: Vec<FloorInfo> = match &table {
        Some(table) if defined => table
            .placed(model.metres_per_unit)
            .into_iter()
            .map(|floor| FloorInfo {
                name: floor.name,
                level: Some(floor.level),
                height: Some(floor.height),
                base: floor.base,
                bounds: Some((floor.min, floor.max)),
            })
            .collect(),
        _ => Vec::new(),
    };
    if !defined {
        infos.push(FloorInfo {
            name: String::new(),
            level: None,
            height: None,
            base: [0.0, 0.0],
            bounds: None,
        });
    }
    for pair in infos.windows(2) {
        if let (Some(lower), Some(upper), Some(height)) = (pair[0].level, pair[1].level, pair[1].height) {
            if (upper - lower - height).abs() > TOLERANCE_M {
                notes.push(format!(
                    "{}: its height is {:.2} m but its level is {:.2} m above {}; the height is used for the bottom of its columns.",
                    pair[1].name,
                    height,
                    upper - lower,
                    pair[0].name
                ));
            }
        }
    }
    let floor_at = |point: [f64; 2]| -> Option<usize> {
        if !defined {
            return Some(0);
        }
        infos.iter().position(|floor| {
            floor
                .bounds
                .is_some_and(|(low, high)| (0..2).all(|axis| point[axis] >= low[axis] && point[axis] <= high[axis]))
        })
    };

    let mut columns: Vec<ColumnNode> = Vec::new();
    let mut slabs: Vec<SlabNode> = Vec::new();
    let mut openings: Vec<Ring> = Vec::new();
    for area in &model.areas {
        let name = format!("{} {}", area.kind.label(), tag(area.handle));
        let ring = match Ring::new(area.points.clone(), area.kind, area.handle) {
            Ok(ring) => ring,
            Err(reason) => {
                notes.push(format!("Not read: {name}: {reason}"));
                continue;
            }
        };
        match area.kind {
            Kind::Opening => openings.push(ring),
            Kind::Slab => {
                if area.open {
                    notes.push(format!("Not read: {name} has an open boundary."));
                    continue;
                }
                match schedule::record(doc, area.handle) {
                    Ok(StructKind::Slab {
                        slab_type,
                        thickness_cm,
                        level,
                        topping_cm,
                        rib,
                        ..
                    }) => {
                        let centre = centroid(&ring.points);
                        slabs.push(SlabNode {
                            handle: area.handle,
                            thickness_cm,
                            slab_type,
                            level_cm: level.map_or(0.0, |level| level.cm),
                            topping_cm,
                            rib_width_cm: rib.map_or(super::record::DEFAULT_RIB_WIDTH_CM, |rib| rib.width_cm),
                            floor: floor_at(centre),
                            ring,
                            neighbours: Vec::new(),
                        });
                    }
                    Ok(_) => notes.push(format!("Not read: {name} has no slab record.")),
                    Err(reason) => notes.push(format!("Not read: {name}: {reason}")),
                }
            }
            Kind::Column => match schedule::record(doc, area.handle) {
                Ok(StructKind::Column {
                    width_cm,
                    depth_cm,
                    state,
                    rebar,
                }) => {
                    let (small, large) = (width_cm.min(depth_cm), width_cm.max(depth_cm));
                    let size = format!("{}x{}", size_text(small), size_text(large));
                    let mark = mark_of(&StructKind::Column {
                        width_cm,
                        depth_cm,
                        state,
                        rebar,
                    });
                    let centre = centroid(&ring.points);
                    columns.push(ColumnNode {
                        handle: area.handle,
                        label: mark.as_ref().map_or(size.clone(), |mark| format!("{mark} {size}")),
                        mark,
                        state,
                        width_cm,
                        depth_cm,
                        centre,
                        floor: floor_at(centre),
                        ring,
                        beams: Vec::new(),
                        slabs: Vec::new(),
                        walls: Vec::new(),
                        joint_cm: None,
                        below: None,
                        above: None,
                        stack: None,
                        rebar,
                        issues: Vec::new(),
                        notes: Vec::new(),
                    });
                }
                Ok(_) => notes.push(format!("Not read: {name} has no column record.")),
                Err(reason) => notes.push(format!("Not read: {name}: {reason}")),
            },
            _ => {}
        }
    }

    // A beam or wall whose body cannot be built is left out and named, and every other one is read: one bad body never refuses
    // the drawing (the engineer's standing rule: something unknown is marked and never blocks the work).
    let (read_beams, read_walls, left_out) = schedule::read_members_each(doc, &model);
    for reason in left_out {
        notes.push(format!("Not read: {reason}"));
    }
    // Columns and walls ground the beams: a beam standing on one carries a beam that stands on
    // nothing else, even when its own end is the one that rests in the other (a cantilever and the
    // edge beam across its tip).
    let fixed: Vec<&Ring> = columns
        .iter()
        .map(|node| &node.ring)
        .chain(read_walls.iter().flat_map(|wall| wall.body.iter()))
        .collect();
    let supporters = schedule::beam_supporters(&read_beams, &fixed, Some(&mut notes)).map_err(|reason| vec![reason])?;
    let mut beams: Vec<BeamNode> = Vec::new();
    for beam in read_beams {
        let path = beam.member.path.clone();
        let axis = pieces(&path, beam.member.closed);
        let kind = StructKind::Beam {
            width_cm: beam.width_cm,
            depth_cm: beam.depth_cm,
            kind: beam.kind,
            upper_cm: beam.upper_cm,
            rebar: beam.rebar,
        };
        let size = format!("{}x{}", size_text(beam.width_cm), depth_text(beam.depth_cm));
        let mark = mark_of(&kind);
        let label = match &mark {
            Some(mark) => format!("{mark} {size} {}", beam.kind.label()),
            None => format!("{size} {}", beam.kind.label()),
        };
        beams.push(BeamNode {
            handle: beam.member.handle,
            label,
            rebar: beam.rebar,
            mark,
            width_cm: beam.width_cm,
            depth_cm: beam.depth_cm,
            kind: beam.kind,
            upper_cm: beam.upper_cm,
            closed: beam.member.closed,
            length: length_of(&axis),
            floor: at(&axis, length_of(&axis) / 2.0).and_then(floor_at),
            foundation: false,
            bodies: beam.body,
            path,
            supports: Vec::new(),
            left: Vec::new(),
            right: Vec::new(),
            drops: Vec::new(),
            issues: Vec::new(),
            notes: Vec::new(),
            joint_with: Vec::new(),
        });
    }
    let mut walls: Vec<WallNode> = Vec::new();
    for wall in read_walls {
        let path = wall.member.path.clone();
        let axis = pieces(&path, wall.member.closed);
        let mark = mark_of(&StructKind::Wall {
            thickness_cm: wall.thickness_cm,
            state: wall.state,
        });
        let size = size_text(wall.thickness_cm);
        walls.push(WallNode {
            handle: wall.member.handle,
            label: match mark {
                Some(mark) => format!("{mark} {size} cm"),
                None => format!("{size} cm wall"),
            },
            state: wall.state,
            closed: wall.member.closed,
            half_width: wall.member.half_width,
            floor: at(&axis, length_of(&axis) / 2.0).and_then(floor_at),
            bodies: wall.body,
            path,
        });
    }

    // The foundations plan: a tie beam (Strap) drawn there is on no floor and still not outside every floor.
    let foundation = table.as_ref().and_then(|table| table.placed_foundation(model.metres_per_unit));
    if let Some(sheet) = &foundation {
        for beam in beams.iter_mut().filter(|beam| beam.floor.is_none() && beam.kind == BeamKind::Strap) {
            let axis = pieces(&beam.path, beam.closed);
            beam.foundation = at(&axis, length_of(&axis) / 2.0)
                .is_some_and(|mid| (0..2).all(|axis| mid[axis] >= sheet.min[axis] && mid[axis] <= sheet.max[axis]));
        }
    }
    let mut outside: Vec<(Kind, Handle)> = Vec::new();
    outside.extend(columns.iter().filter(|c| c.floor.is_none()).map(|c| (Kind::Column, c.handle)));
    outside.extend(beams.iter().filter(|b| b.floor.is_none() && !b.foundation).map(|b| (Kind::Beam, b.handle)));
    outside.extend(slabs.iter().filter(|s| s.floor.is_none()).map(|s| (Kind::Slab, s.handle)));
    outside.extend(walls.iter().filter(|w| w.floor.is_none()).map(|w| (Kind::Wall, w.handle)));

    // A beam whose depth the drawing does not give is read, shown and counted as unknown (the engineer, 2026-11-21): it takes no
    // part in a column's joint depth, and no sheet or bar is worked out for its line until the depth is given.
    let unknown_depth = beams.iter().filter(|beam| !depth_known(beam.depth_cm)).count();
    if unknown_depth > 0 {
        notes.push(format!(
            "{unknown_depth} beam(s) have an unknown depth: left out of the column joint depths, the footing tie beams and the beam bars until the depth is given (Properties, Depth)."
        ));
    }
    let materials = match super::rebar::read(doc) {
        Ok(found) => found,
        Err(reason) => {
            notes.push(reason);
            None
        }
    };
    let (hook_angle, angle_problem): (f64, Option<String>) = (135.0, None);
    notes.extend(angle_problem);
    let mut connections = Connections {
        floors: infos,
        defined,
        founding,
        neck_top,
        columns,
        beams,
        slabs,
        walls,
        stacks: Vec::new(),
        footings: Vec::new(),
        stack_footing: BTreeMap::new(),
        near_footing: BTreeMap::new(),
        outside,
        openings,
        foundation,
        materials,
        hook_angle,
        notes,
    };
    connections.link_columns();
    connections.link_beams(&supporters);
    connections.link_slabs();
    connections.stack_columns();
    connections.link_footings(footing::footings(doc), model.metres_per_unit);
    connections.finish_notes();
    Ok(connections)
}

impl Connections {
    fn same_floor(&self, first: Option<usize>, second: Option<usize>) -> bool {
        first.is_some() && first == second
    }

    fn floor_name(&self, floor: usize) -> String {
        if self.defined {
            self.floors[floor].name.clone()
        } else {
            "Plan".to_owned()
        }
    }

    /// The beams, slabs and walls at each column, and its top joint depth.
    fn link_columns(&mut self) {
        for ci in 0..self.columns.len() {
            let floor = self.columns[ci].floor;
            let mut slabs = Vec::new();
            for (si, slab) in self.slabs.iter().enumerate() {
                if self.same_floor(floor, slab.floor) && polygons_meet(&slab.ring, &self.columns[ci].ring) {
                    slabs.push(si);
                }
            }
            let mut walls = Vec::new();
            for (wi, wall) in self.walls.iter().enumerate() {
                if self.same_floor(floor, wall.floor)
                    && wall.bodies.iter().any(|body| polygons_meet(body, &self.columns[ci].ring))
                {
                    walls.push(wi);
                }
            }
            let mut beams = Vec::new();
            for (bi, beam) in self.beams.iter().enumerate() {
                if !self.same_floor(floor, beam.floor) {
                    continue;
                }
                let axis = pieces(&beam.path, beam.closed);
                let footprint = std::slice::from_ref(&self.columns[ci].ring);
                if let Some(found) = bearing(&axis, beam.closed, &beam.bodies, footprint, None) {
                    beams.push((bi, found.ends));
                }
            }
            // An inverted beam enters the joint by the part below the slab top only (decision C10).
            let depth = beams
                .iter()
                .filter(|(bi, _)| depth_known(self.beams[*bi].depth_cm))
                .map(|(bi, _)| self.beams[*bi].below_top_cm())
                .chain(slabs.iter().map(|si| self.slabs[*si].thickness_cm))
                .fold(None, |most: Option<f64>, value| Some(most.map_or(value, |m| m.max(value))));
            let column = &mut self.columns[ci];
            column.beams = beams;
            column.slabs = slabs;
            column.walls = walls;
            column.joint_cm = depth;
        }
    }

    /// The supports of each beam, the spans between them and the slabs on its two sides.
    fn link_beams(&mut self, supporters: &[Vec<usize>]) {
        // The joints between two buildings, from the one rule ([`joint_between`]): each beam's partners on the other side.
        let straight_ends: Vec<Option<([f64; 2], [f64; 2], f64)>> = self
            .beams
            .iter()
            .map(|beam| match pieces(&beam.path, beam.closed).as_slice() {
                [piece] if beam.floor.is_some() => Some((piece.a, piece.b, beam.width_cm)),
                _ => None,
            })
            .collect();
        let mut joints: Vec<Vec<usize>> = vec![Vec::new(); self.beams.len()];
        for first in 0..self.beams.len() {
            let Some(one) = straight_ends[first] else {
                continue;
            };
            for second in (first + 1)..self.beams.len() {
                if let Some(two) = straight_ends[second].filter(|_| self.same_floor(self.beams[first].floor, self.beams[second].floor)) {
                    if joint_between(one, two).is_some() {
                        joints[first].push(second);
                        joints[second].push(first);
                    }
                }
            }
        }
        for bi in 0..self.beams.len() {
            let floor = self.beams[bi].floor;
            if floor.is_none() {
                continue;
            }
            let axis = pieces(&self.beams[bi].path, self.beams[bi].closed);
            let (closed, bodies) = (self.beams[bi].closed, &self.beams[bi].bodies);
            let mut supports = Vec::new();
            let mut beam_notes: Vec<String> = Vec::new();
            let joint_with: Vec<usize> = joints[bi].clone();
            for &other in &joint_with {
                beam_notes.push(format!(
                    "{} lies side by side with this beam, touching it: they are the two sides of {JOINT_BETWEEN_BUILDINGS}, two separate lines; neither supports nor carries the other.",
                    self.beams[other].label
                ));
            }
            for (ci, column) in self.columns.iter().enumerate() {
                if !self.same_floor(floor, column.floor) {
                    continue;
                }
                let rings = std::slice::from_ref(&column.ring);
                if let Some(found) = bearing(&axis, closed, bodies, rings, None) {
                    // A beam drawn up to the column's face: the column's body lies beyond the end.
                    let beyond = beyond_the_end(&axis, closed, rings, None, found);
                    let (along, from, to) = beyond.as_ref().map_or((&axis, found.from, found.to), |b| (&b.axis, b.from, b.to));
                    supports.push(Support {
                        kind: SupportKind::Column,
                        index: ci,
                        from,
                        to,
                        pos: project(along, column.centre),
                    });
                }
            }
            for (wi, wall) in self.walls.iter().enumerate() {
                if !self.same_floor(floor, wall.floor) {
                    continue;
                }
                for found in bearing_runs(&axis, closed, bodies, &wall.bodies, None) {
                    let beyond = beyond_the_end(&axis, closed, &wall.bodies, None, found);
                    let (along, from, to) = beyond.as_ref().map_or((&axis, found.from, found.to), |b| (&b.axis, b.from, b.to));
                    supports.push(Support {
                        kind: SupportKind::Wall,
                        index: wi,
                        from,
                        to,
                        pos: crossing(along, &pieces(&wall.path, wall.closed), from, to).unwrap_or((from + to) / 2.0),
                    });
                }
            }
            for &other in &supporters[bi] {
                // The two sides of a joint between two buildings: neither supports nor carries the other.
                if !self.same_floor(floor, self.beams[other].floor) || joint_with.contains(&other) {
                    continue;
                }
                let carrier = pieces(&self.beams[other].path, self.beams[other].closed);
                // No bearing (a graze, or beams lying along one another): not a support, and not a joint either, which is
                // [`joint_between`]'s to say; one support for each separate stretch the carrier holds the beam in.
                for found in bearing_runs(&axis, closed, bodies, &self.beams[other].bodies, Some(&carrier)) {
                    // A beam drawn up to the side face of its carrier: the carrier's whole body lies beyond the end,
                    // centred on the carrier's axis.
                    let beyond = beyond_the_end(&axis, closed, &self.beams[other].bodies, Some(&carrier), found);
                    let (along, from, to) = beyond.as_ref().map_or((&axis, found.from, found.to), |b| (&b.axis, b.from, b.to));
                    supports.push(Support {
                        kind: SupportKind::Beam,
                        index: other,
                        from,
                        to,
                        pos: crossing(along, &carrier, from, to).unwrap_or((from + to) / 2.0),
                    });
                }
            }
            self.beams[bi].notes.append(&mut beam_notes);
            self.beams[bi].joint_with = joint_with;
            supports.sort_by(|a, b| a.pos.total_cmp(&b.pos));
            let (left, right, drops) = self.sides_of(bi, &axis);
            let beam = &mut self.beams[bi];
            if supports.is_empty() {
                beam.issues.push("No column, wall or beam supports this beam.".to_owned());
            }
            beam.supports = supports;
            beam.left = left;
            beam.right = right;
            beam.drops = drops;
        }
    }

    /// The slabs on the left and right of a beam, and the drops between them.
    fn sides_of(&self, bi: usize, axis: &[Piece]) -> (Vec<SideSlab>, Vec<SideSlab>, Vec<Drop>) {
        let floor = self.beams[bi].floor;
        let half = self.beams[bi]
            .bodies
            .first()
            .map_or(0.0, |body| {
                // The half width of a straight quad: half the distance between its long sides.
                let p = &body.points;
                if p.len() == 4 {
                    model::distance(p[0], p[3]) / 2.0
                } else {
                    0.0
                }
            });
        let slab_at = |point: [f64; 2]| -> Option<usize> {
            if self.openings.iter().any(|opening| opening.contains(point)) {
                return None;
            }
            self.slabs
                .iter()
                .position(|slab| self.same_floor(floor, slab.floor) && slab.ring.contains(point))
        };
        let mut left: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
        let mut right: BTreeMap<usize, (f64, f64)> = BTreeMap::new();
        let mut pairs: BTreeMap<(usize, usize), (f64, f64)> = BTreeMap::new();
        let widen = |range: &mut (f64, f64), at: f64| {
            range.0 = range.0.min(at);
            range.1 = range.1.max(at);
        };
        for piece in axis {
            let d = [(piece.b[0] - piece.a[0]) / piece.len, (piece.b[1] - piece.a[1]) / piece.len];
            let normal = [-d[1], d[0]];
            for fraction in STATIONS {
                let on = model::point_on(piece.a, piece.b, fraction);
                let chainage = piece.start + fraction * piece.len;
                let off = half + SIDE_GAP_M;
                let side = |sign: f64| {
                    slab_at([on[0] + sign * normal[0] * off, on[1] + sign * normal[1] * off])
                };
                let (l, r) = (side(1.0), side(-1.0));
                if let Some(l) = l {
                    widen(left.entry(l).or_insert((chainage, chainage)), chainage);
                }
                if let Some(r) = r {
                    widen(right.entry(r).or_insert((chainage, chainage)), chainage);
                }
                if let (Some(l), Some(r)) = (l, r) {
                    if (self.slabs[l].level_cm - self.slabs[r].level_cm).abs() >= DROP_MIN_CM {
                        widen(pairs.entry((l, r)).or_insert((chainage, chainage)), chainage);
                    }
                }
            }
        }
        let list = |side: BTreeMap<usize, (f64, f64)>| {
            let mut list: Vec<SideSlab> = side
                .into_iter()
                .map(|(slab, (from, to))| SideSlab { slab, from, to })
                .collect();
            list.sort_by(|a, b| a.from.total_cmp(&b.from));
            list
        };
        let drops = pairs
            .into_iter()
            .map(|((left, right), (from, to))| Drop { left, right, from, to })
            .collect();
        (list(left), list(right), drops)
    }

    /// The slabs that share an edge, with the beams and walls on it.
    fn link_slabs(&mut self) {
        let mut found: Vec<(usize, Neighbour)> = Vec::new();
        for first in 0..self.slabs.len() {
            for second in 0..self.slabs.len() {
                if first == second || !self.same_floor(self.slabs[first].floor, self.slabs[second].floor) {
                    continue;
                }
                if !rings_meet(&self.slabs[first].ring, &self.slabs[second].ring, SEPARATION_MAX_M) {
                    continue;
                }
                if let Some(neighbour) = self.shared_edge(first, second) {
                    found.push((first, neighbour));
                }
            }
        }
        for (slab, neighbour) in found {
            self.slabs[slab].neighbours.push(neighbour);
        }
    }

    /// The edge slab `first` shares with slab `second`, if it does.
    fn shared_edge(&self, first: usize, second: usize) -> Option<Neighbour> {
        let floor = self.slabs[first].floor;
        let (a_points, b_points) = (&self.slabs[first].ring.points, &self.slabs[second].ring.points);
        let mut shared = 0.0;
        let mut beams: Vec<usize> = Vec::new();
        let mut walls: Vec<usize> = Vec::new();
        for i in 0..a_points.len() {
            let (a0, a1) = (a_points[i], a_points[(i + 1) % a_points.len()]);
            let la = model::distance(a0, a1);
            if la < 1.0e-9 {
                continue;
            }
            let ua = [(a1[0] - a0[0]) / la, (a1[1] - a0[1]) / la];
            let normal = [-ua[1], ua[0]];
            for j in 0..b_points.len() {
                let (b0, b1) = (b_points[j], b_points[(j + 1) % b_points.len()]);
                let lb = model::distance(b0, b1);
                if lb < 1.0e-9 {
                    continue;
                }
                let ub = [(b1[0] - b0[0]) / lb, (b1[1] - b0[1]) / lb];
                if (ua[0] * ub[1] - ua[1] * ub[0]).abs() > PARALLEL_SINE {
                    continue;
                }
                let offset = |p: [f64; 2]| normal[0] * (p[0] - a0[0]) + normal[1] * (p[1] - a0[1]);
                let along = |p: [f64; 2]| ua[0] * (p[0] - a0[0]) + ua[1] * (p[1] - a0[1]);
                let (o0, o1) = (offset(b0), offset(b1));
                if (o0 - o1).abs() > TOLERANCE_M {
                    continue;
                }
                let (t0, t1) = (along(b0), along(b1));
                let (lo, hi) = (t0.min(t1).max(0.0), t0.max(t1).min(la));
                if hi - lo < SHARED_MIN_M {
                    continue;
                }
                let gap_to = (o0 + o1) / 2.0;
                let (strip_lo, strip_hi) = (gap_to.min(0.0), gap_to.max(0.0));
                if (strip_hi - strip_lo) > SEPARATION_MAX_M {
                    continue;
                }
                let separated = (strip_hi - strip_lo) > TOLERANCE_M;
                let mut on_edge_beams = Vec::new();
                let mut on_edge_walls = Vec::new();
                let mut covered = !separated;
                let test = |path: &[[f64; 2]], closed: bool, half: f64| -> bool {
                    let count = path.len();
                    let last = if closed { count } else { count.saturating_sub(1) };
                    for k in 0..last {
                        let (p, q) = (path[k], path[(k + 1) % count]);
                        let lp = model::distance(p, q);
                        if lp < 1.0e-9 {
                            continue;
                        }
                        let up = [(q[0] - p[0]) / lp, (q[1] - p[1]) / lp];
                        if (ua[0] * up[1] - ua[1] * up[0]).abs() > 2.5 * PARALLEL_SINE {
                            continue;
                        }
                        let centre = (offset(p) + offset(q)) / 2.0;
                        let (tp, tq) = (along(p), along(q));
                        let reach = tp.max(tq).min(hi) - tp.min(tq).max(lo);
                        if reach < SHARED_MIN_M {
                            continue;
                        }
                        let (body_lo, body_hi) = (centre - half, centre + half);
                        if body_lo > strip_hi + TOLERANCE_M || body_hi < strip_lo - TOLERANCE_M {
                            continue;
                        }
                        if separated && !(body_lo <= strip_lo + TOLERANCE_M && body_hi >= strip_hi - TOLERANCE_M) {
                            continue;
                        }
                        return true;
                    }
                    false
                };
                for (index, beam) in self.beams.iter().enumerate() {
                    if self.same_floor(floor, beam.floor) {
                        let half = beam.bodies.first().map_or(0.0, |body| {
                            let p = &body.points;
                            if p.len() == 4 {
                                model::distance(p[0], p[3]) / 2.0
                            } else {
                                0.0
                            }
                        });
                        if test(&beam.path, beam.closed, half) {
                            on_edge_beams.push(index);
                            covered = true;
                        }
                    }
                }
                for (index, wall) in self.walls.iter().enumerate() {
                    if self.same_floor(floor, wall.floor) && test(&wall.path, wall.closed, wall.half_width) {
                        on_edge_walls.push(index);
                        covered = true;
                    }
                }
                if !covered {
                    continue;
                }
                shared += hi - lo;
                for index in on_edge_beams {
                    if !beams.contains(&index) {
                        beams.push(index);
                    }
                }
                for index in on_edge_walls {
                    if !walls.contains(&index) {
                        walls.push(index);
                    }
                }
            }
        }
        (shared >= SHARED_MIN_M).then_some(Neighbour {
            slab: second,
            shared,
            beams,
            walls,
        })
    }

    /// The stacks: columns of neighbouring floors that stand one above the other.
    fn stack_columns(&mut self) {
        let floors = self.floors.len();
        let mut by_floor: Vec<Vec<usize>> = vec![Vec::new(); floors];
        for (index, column) in self.columns.iter().enumerate() {
            if let Some(floor) = column.floor {
                by_floor[floor].push(index);
            }
        }
        for floor in 1..floors {
            let below = floor - 1;
            let shift = [
                self.floors[below].base[0] - self.floors[floor].base[0],
                self.floors[below].base[1] - self.floors[floor].base[1],
            ];
            let mut pairs: Vec<(f64, usize, usize)> = Vec::new();
            for &upper in &by_floor[floor] {
                if self.columns[upper].state == ColumnState::Planted {
                    continue;
                }
                let Some(moved) = shifted(&self.columns[upper].ring, shift) else {
                    continue;
                };
                for &lower in &by_floor[below] {
                    let area = overlap_area(&moved, &self.columns[lower].ring);
                    if area > STACK_OVERLAP_M2 {
                        pairs.push((area, upper, lower));
                    }
                }
            }
            pairs.sort_by(|a, b| b.0.total_cmp(&a.0).then(a.1.cmp(&b.1)).then(a.2.cmp(&b.2)));
            for (_, upper, lower) in pairs {
                if self.columns[upper].below.is_none() && self.columns[lower].above.is_none() {
                    self.columns[upper].below = Some(lower);
                    self.columns[lower].above = Some(upper);
                }
            }
        }
        // The stacks, each from its lowest member up.
        let mut stacks: Vec<Vec<usize>> = Vec::new();
        for start in 0..self.columns.len() {
            if self.columns[start].floor.is_none() || self.columns[start].below.is_some() {
                continue;
            }
            let mut stack = vec![start];
            while let Some(next) = self.columns[*stack.last().unwrap_or(&start)].above {
                stack.push(next);
            }
            for (place, member) in stack.iter().enumerate() {
                self.columns[*member].stack = Some((stacks.len(), place));
            }
            stacks.push(stack);
        }
        self.stacks = stacks;

        // What the stacks say about each column.
        let mut said: Vec<(usize, String, bool)> = Vec::new();
        let last = floors.saturating_sub(1);
        for (index, column) in self.columns.iter().enumerate() {
            let Some(floor) = column.floor else { continue };
            let name = |floor: usize| self.floor_name(floor);
            match column.below {
                Some(lower) => {
                    let below = &self.columns[lower];
                    let (own, other) = (
                        [column.centre[0] - self.floors[floor].base[0], column.centre[1] - self.floors[floor].base[1]],
                        [
                            below.centre[0] - self.floors[floor - 1].base[0],
                            below.centre[1] - self.floors[floor - 1].base[1],
                        ],
                    );
                    let off = model::distance(own, other);
                    if off > TOLERANCE_M {
                        said.push((
                            index,
                            format!(
                                "Misaligned with the column below on {}: centres {:.0} cm apart (dx {:+.0}, dy {:+.0} cm); the limit is {:.0} cm.",
                                name(floor - 1),
                                off * 100.0,
                                (own[0] - other[0]) * 100.0,
                                (own[1] - other[1]) * 100.0,
                                TOLERANCE_M * 100.0
                            ),
                            false,
                        ));
                        said.push((
                            lower,
                            format!(
                                "Misaligned with the column above on {}: centres {:.0} cm apart; the limit is {:.0} cm.",
                                name(floor),
                                off * 100.0,
                                TOLERANCE_M * 100.0
                            ),
                            false,
                        ));
                    }
                    if below.state == ColumnState::Stopped {
                        said.push((
                            lower,
                            format!("Stopped on {}, but a column stands above it on {}.", name(floor - 1), name(floor)),
                            false,
                        ));
                    }
                }
                None if column.state == ColumnState::Planted => {
                    if floor == 0 {
                        said.push((
                            index,
                            "Planted, but this is the lowest floor: there is nothing below to rest on.".to_owned(),
                            false,
                        ));
                    } else {
                        let shift = [
                            self.floors[floor - 1].base[0] - self.floors[floor].base[0],
                            self.floors[floor - 1].base[1] - self.floors[floor].base[1],
                        ];
                        let moved = shifted(&column.ring, shift);
                        let mut resting: Vec<String> = Vec::new();
                        let mut stands_on_column = false;
                        if let Some(moved) = &moved {
                            for beam in self.beams.iter().filter(|b| b.floor == Some(floor - 1)) {
                                let axis = pieces(&beam.path, beam.closed);
                                let footprint = std::slice::from_ref(moved);
                                if bearing(&axis, beam.closed, &beam.bodies, footprint, None).is_some() {
                                    resting.push(beam.label.clone());
                                }
                            }
                            stands_on_column = self
                                .columns
                                .iter()
                                .filter(|c| c.floor == Some(floor - 1))
                                .any(|c| overlap_area(moved, &c.ring) > STACK_OVERLAP_M2);
                        }
                        if stands_on_column {
                            said.push((
                                index,
                                format!(
                                    "Planted, but a column stands under it on {} (a planted column sits on a beam).",
                                    name(floor - 1)
                                ),
                                false,
                            ));
                        } else if resting.is_empty() {
                            said.push((
                                index,
                                format!("Planted, but no beam passes under it on {}.", name(floor - 1)),
                                false,
                            ));
                        } else {
                            said.push((index, format!("Rests on {} ({}).", resting.join(", "), name(floor - 1)), true));
                        }
                    }
                }
                None if floor > 0 => {
                    said.push((
                        index,
                        format!(
                            "No column below on {}; this column starts here and is not marked Planted.",
                            name(floor - 1)
                        ),
                        false,
                    ));
                }
                None => {}
            }
            if column.above.is_none() && matches!(column.state, ColumnState::Continuous | ColumnState::Rotated) {
                if floor < last {
                    said.push((
                        index,
                        format!(
                            "{} but no column stands above it on {}; mark it Stopped if it ends here.",
                            column.state.label(),
                            name(floor + 1)
                        ),
                        false,
                    ));
                } else if self.defined {
                    said.push((
                        index,
                        format!("{} on the top floor ({}): nothing above.", column.state.label(), name(floor)),
                        true,
                    ));
                }
            }
        }
        for (index, text, note) in said {
            if note {
                self.columns[index].notes.push(text);
            } else {
                self.columns[index].issues.push(text);
            }
        }
    }

    /// The lowest column of the stack `column` is in.
    fn first_of_stack(&self, column: usize) -> usize {
        self.columns[column].stack.map_or(column, |(stack, _)| self.stacks[stack][0])
    }

    /// Ties each footing to the columns whose centres are inside its outline, and each stack that starts on the
    /// footing to the footing under its lowest column. Drafting: the founding and levels are the ones the footing's
    /// record and the floors table state; no ACI 318-25 or ECP 203-2025 clause applies.
    ///
    /// A footing whose centre is inside the foundations plan's box ([`floors::Floors::foundation`], the engineer,
    /// 2026-11-20) carries the lowest floor's columns by position relative to the two base points: a column that starts
    /// a stack (the lowest floor's, not planted) is moved by (the foundations plan's base point less its floor's base
    /// point) and carried when its moved centre is inside the outline. Every later use of the footing's place against
    /// its columns takes that moved position ([`Self::facts_of`], [`Self::footing_plan`]), so a footing drawn in a floor's
    /// plan and one drawn on the foundations plan give the same sheet. A footing outside that box keeps the rule above.
    ///
    /// The tie beams that enter each footing are found too ([`Self::tie_entries`]); a tie beam of the foundations plan
    /// that enters no footing is noted. So is a ground column (the lowest floor's, not planted) that no footing holds, once
    /// each when there are at most [`BARE_COLUMN_LIMIT`], else once with the count, when the drawing has footings or a
    /// foundations plan; the column sheet then draws that stack with its bottom unknown.
    fn link_footings(&mut self, found: Vec<(Handle, StructKind, Vec<DVec2>)>, metres_per_unit: f64) {
        let mut tie_met = vec![false; self.beams.len()];
        for (handle, kind, corners) in found {
            let StructKind::Footing { name, .. } = &kind else {
                continue;
            };
            let name = name.clone();
            let corners: Vec<DVec2> = corners.iter().map(|corner| *corner * metres_per_unit).collect();
            // An outline that is not a rectangle: the centre of its box and the direction of its frame's B.
            let polygon = corners.len() != 4;
            let (centre, along) = if polygon {
                let (pose, _) = footing_shape::local_from(&corners, 0);
                (pose.centre, pose.along)
            } else {
                ((corners[0] + corners[1] + corners[2] + corners[3]) / 4.0, corners[1] - corners[0])
            };
            let foundation_base = self
                .foundation
                .as_ref()
                .filter(|sheet| {
                    (0..2).all(|axis| {
                        let at = [centre.x, centre.y][axis];
                        at >= sheet.min[axis] && at <= sheet.max[axis]
                    })
                })
                .map(|sheet| sheet.base);
            let carried: Vec<usize> = (0..self.columns.len())
                .filter(|&column| match foundation_base {
                    Some(base) => {
                        let moved = self.moved_centre(column, base);
                        self.starts_on_footing(column)
                            && footing::outline_contains(&corners, DVec2::new(moved[0], moved[1]), 1.0e-6)
                    }
                    None => {
                        let at = self.columns[column].centre;
                        self.columns[column].floor.is_some()
                            && footing::outline_contains(&corners, DVec2::new(at[0], at[1]), 1.0e-6)
                    }
                })
                .collect();
            let index = self.footings.len();
            if carried.is_empty() {
                // A long narrow footing with no column is a wall footing as often as a mistake: say so (drafting; the
                // aspect is the foundations reader's strip rule, `plan_footings::STRIP_ASPECT`).
                let (a, b) = match &kind {
                    StructKind::Footing { width_cm, length_cm, .. } if polygon => (width_cm / 100.0, length_cm / 100.0),
                    _ => (along.length(), (corners[3] - corners[0]).length()),
                };
                let long = a.max(b) >= 3.0 * a.min(b);
                self.notes.push(format!(
                    "Footing {name} (handle {}) carries no column: no column centre is inside its outline.{}",
                    tag(handle),
                    if long { " It is long and narrow: it may be a wall footing." } else { "" }
                ));
            }
            for &column in &carried {
                let first = self.first_of_stack(column);
                if !self.starts_on_footing(first) {
                    self.notes.push(format!(
                        "Footing {name} carries column {}, which does not start on a footing (a planted column, or one above the lowest floor): the footing is not used for its bottom.",
                        tag(self.columns[column].handle)
                    ));
                    continue;
                }
                match self.stack_footing.get(&first) {
                    Some(&other) if other != index => {
                        let other = self.footings[other].name.clone();
                        self.notes.push(format!(
                            "Column {} stands in two footings ({other} and {name}): the first is kept.",
                            tag(self.columns[column].handle)
                        ));
                    }
                    _ => {
                        self.stack_footing.insert(first, index);
                    }
                }
            }
            let levels = footing::levels(&kind, self.founding);
            let ties = self.tie_entries(&kind, &corners, levels, &mut tie_met);
            self.footings.push(FootingNode {
                handle,
                name,
                centre: [centre.x, centre.y],
                axis_deg: along.y.atan2(along.x).to_degrees(),
                levels,
                kind,
                columns: carried,
                foundation_base,
                ties,
                outline: polygon.then(|| corners.clone()),
            });
        }
        // A column that starts a stack on the ground (the lowest floor's, not planted) and stands in no footing: one line
        // for each when there are few, else one line with the count and the first. Said only when the drawing has
        // footings or a foundations plan, which is where the footing of every such column is drawn; with neither, the
        // founding note below says what is missing and no footing is expected yet.
        if self.defined && (!self.footings.is_empty() || self.foundation.is_some()) {
            let bare: Vec<usize> = (0..self.columns.len())
                .filter(|&column| self.starts_on_footing(column) && !self.stack_footing.contains_key(&self.first_of_stack(column)))
                .collect();
            let floor_name = |column: usize| {
                self.columns[column].floor.map_or_else(String::new, |floor| self.floors[floor].name.clone())
            };
            // The footing nearest each such column's centre, when one is close: a footing drawn a few centimetres short of
            // the column is the usual cause and the engineer should see it (also in the column sheet's note). The centre is
            // taken where each footing takes it (moved by the two base points for a footing of the foundations plan).
            for &column in &bare {
                let near = self
                    .footings
                    .iter()
                    .filter_map(|node| {
                        let at = match node.foundation_base {
                            Some(base) => self.moved_centre(column, base),
                            None => self.columns[column].centre,
                        };
                        node.clear_of(at).map(|distance| (distance, node.name.clone()))
                    })
                    .min_by(|a, b| a.0.total_cmp(&b.0))
                    .filter(|(distance, _)| *distance <= NEAR_FOOTING_M);
                if let Some((distance, name)) = near {
                    self.near_footing.insert(column, (name, distance));
                }
            }
            if bare.len() <= BARE_COLUMN_LIMIT {
                for &column in &bare {
                    let near = self.near_footing.get(&column).cloned().map(|(name, distance)| (distance, name));
                    self.notes.push(format!(
                        "Column {} (handle {}) stands on no footing: no footing outline holds its centre.{}",
                        self.columns[column].label,
                        tag(self.columns[column].handle),
                        near.map_or_else(String::new, |(distance, name)| format!(
                            " The nearest footing, {name}, ends {:.1} cm from the centre.",
                            distance * 100.0
                        ))
                    ));
                }
            } else if let Some(&first) = bare.first() {
                self.notes.push(format!(
                    "{} columns of {} stand on no footing: no footing outline holds their centres; the first is column {} (handle {}).",
                    bare.len(),
                    floor_name(first),
                    self.columns[first].label,
                    tag(self.columns[first].handle)
                ));
            }
        }
        for (index, beam) in self.beams.iter().enumerate() {
            if beam.foundation && !tie_met[index] {
                self.notes.push(format!(
                    "Tie beam {} (handle {}) on the foundations plan enters no footing: its body meets no footing outline.",
                    beam.label,
                    tag(beam.handle)
                ));
            }
        }
        // A footing that is used and has no founding level of its own or the project's.
        let mut unfounded: Vec<String> = Vec::new();
        for &used in self.stack_footing.values() {
            let node = &self.footings[used];
            if node.levels.is_none() && !unfounded.contains(&node.name) {
                unfounded.push(node.name.clone());
            }
        }
        for name in unfounded {
            self.notes.push(format!(
                "Footing {name}: the founding level is not set (its Founding, or STRFLOOR Founding)."
            ));
        }
        // One name is one footing: two footings with the same name and other sizes are told.
        for (position, node) in self.footings.iter().enumerate() {
            let same = |other: &FootingNode| match (&node.kind, &other.kind) {
                (
                    StructKind::Footing { width_cm: w, length_cm: l, depth_cm: d, .. },
                    StructKind::Footing { width_cm: w2, length_cm: l2, depth_cm: d2, .. },
                ) => w == w2 && l == l2 && d == d2,
                _ => true,
            };
            if self.footings[..position].iter().any(|before| before.name == node.name && !same(before)) {
                self.notes.push(format!(
                    "Footings named {} differ in size: one name is one footing type.",
                    node.name
                ));
            }
        }
    }

    /// A column's centre moved onto the foundations plan: relative to its own floor's base point, placed on `base`
    /// (the foundations plan's base point), metres. The same point of the axes is the base of every plan.
    fn moved_centre(&self, column: usize, base: [f64; 2]) -> [f64; 2] {
        let column = &self.columns[column];
        let from = column.floor.map_or([0.0, 0.0], |floor| self.floors[floor].base);
        [column.centre[0] - from[0] + base[0], column.centre[1] - from[1] + base[1]]
    }

    /// The tie beams (beams of kind Strap) that enter the footing whose outline is `corners` (metres, in the drawing's
    /// coordinates: the same for a footing and a tie beam drawn by hand over it in a floor's plan as for the foundations
    /// plan). Drafting: no ACI 318-25 clause applies.
    ///
    /// A piece of the beam's axis enters when its body (the axis with its half width) overlaps the outline, the
    /// outline grown by [`TOLERANCE_M`] along the axis, by at least [`BEARING_MIN_M`] across the axis: a body that only
    /// touches a corner is a graze and does not enter ([`bearing`]'s own measure). The beam leaves the footing outward
    /// in the direction each of its ends reaches past the overlap, and each such direction is an entry through the
    /// face whose outward normal is nearest to it (as the column's joint gives its faces, [`Self::joint_of`]): a beam
    /// that comes through one face and ends in the footing is one entry (`ends`), one that passes through is two. The
    /// offset is where the axis meets that face's plane, from the footing's centre line. A beam drawn skew to the
    /// face keeps that face and its offset (the sheet draws it square to the face). The levels are the footing's
    /// (see [`FootingTie::bottom_m`]: not ruled by the engineer).
    fn tie_entries(
        &self,
        kind: &StructKind,
        corners: &[DVec2],
        levels: Option<FootingLevels>,
        met: &mut [bool],
    ) -> Vec<FootingTie> {
        let StructKind::Footing { width_cm, length_cm, .. } = kind else {
            return Vec::new();
        };
        // The pieces the outline is clipped as: its one rectangle, or the rectangles an L, a T or any rectilinear outline is
        // made of; and its frame (the polygon's own, from its first corner).
        let polygon = corners.len() != 4;
        let pieces_of_outline: Vec<Vec<DVec2>> = if polygon {
            footing_shape::world_rects(corners).iter().map(|rect| rect.to_vec()).collect()
        } else {
            vec![corners.to_vec()]
        };
        let (centre, along, across, half_b, half_l) = if polygon {
            let (pose, _) = footing_shape::local_from(corners, 0);
            (pose.centre, pose.along, pose.across(), width_cm / 200.0, length_cm / 200.0)
        } else {
            (
                (corners[0] + corners[1] + corners[2] + corners[3]) / 4.0,
                (corners[1] - corners[0]).normalize_or_zero(),
                (corners[2] - corners[1]).normalize_or_zero(),
                (corners[1] - corners[0]).length() / 2.0,
                (corners[2] - corners[1]).length() / 2.0,
            )
        };
        // The four sides as PROJECTION_SIDES names them: Left, Right, Bottom, Top.
        let sides = [(-along, half_b, across), (along, half_b, across), (-across, half_l, along), (across, half_l, along)];
        let mut found = Vec::new();
        for (index, beam) in self.beams.iter().enumerate() {
            // A tie beam whose depth is unknown has no section to draw in the footing's detail: it is left out.
            if beam.kind != BeamKind::Strap || !depth_known(beam.depth_cm) {
                continue;
            }
            let half_width = beam.width_cm / 200.0;
            let mut entries: Vec<(usize, f64, Option<f64>)> = Vec::new();
            for piece in pieces(&beam.path, beam.closed) {
                let start = DVec2::new(piece.a[0], piece.a[1]);
                let direction = (DVec2::new(piece.b[0], piece.b[1]) - start) / piece.len;
                let normal = direction.perp();
                // The outline in the piece's frame: u along the piece, v across it; cut to the beam's body (grown by
                // the tolerance past its two ends).
                let mut kept: Vec<DVec2> = Vec::new();
                for rect in &pieces_of_outline {
                    let mut outline: Vec<DVec2> = rect
                        .iter()
                        .map(|corner| DVec2::new((*corner - start).dot(direction), (*corner - start).dot(normal)))
                        .collect();
                    outline = cut_below(outline, |point| point.x + TOLERANCE_M);
                    outline = cut_below(outline, |point| piece.len + TOLERANCE_M - point.x);
                    outline = cut_below(outline, |point| half_width + point.y);
                    outline = cut_below(outline, |point| half_width - point.y);
                    if outline.len() >= 3 {
                        kept.extend(outline);
                    }
                }
                let outline = kept;
                if outline.len() < 3 {
                    continue;
                }
                let (v_low, v_high) = outline.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), point| {
                    (low.min(point.y), high.max(point.y))
                });
                if v_high - v_low < BEARING_MIN_M - model::COINCIDENCE_M {
                    continue;
                }
                met[index] = true;
                let (u_low, u_high) = outline.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(low, high), point| {
                    (low.min(point.x), high.max(point.x))
                });
                for (reach, out) in [(piece.len - u_high.min(piece.len), direction), (u_low.max(0.0), -direction)] {
                    if reach < LEAVES_M {
                        continue;
                    }
                    let mut side = 0;
                    for candidate in 1..sides.len() {
                        if out.dot(sides[candidate].0) > out.dot(sides[side].0) {
                            side = candidate;
                        }
                    }
                    let (outward, half, tangent) = sides[side];
                    // Where the axis line meets the face's plane, then its place along the face. An outline that is not a
                    // rectangle has no plane of its box that is a face: the beam meets the face where its body leaves the
                    // concrete, the end of the overlap along its axis.
                    let (meeting, face) = if polygon {
                        let at = if out.dot(direction) > 0.0 { u_high.min(piece.len) } else { u_low.max(0.0) };
                        let meeting = start + direction * at;
                        (meeting, Some(((meeting - centre).dot(outward) * 100.0 * 10.0).round() / 10.0))
                    } else {
                        let along_axis = (half - (start - centre).dot(outward)) / direction.dot(outward);
                        (start + direction * along_axis, None)
                    };
                    let offset_cm = (meeting - centre).dot(tangent) * 100.0;
                    if !entries.iter().any(|&(known, at, _)| known == side && (at - offset_cm).abs() < 0.1) {
                        entries.push((side, offset_cm, face));
                    }
                }
            }
            let ends = !beam.closed && entries.len() == 1;
            for (side, offset_cm, face_cm) in entries {
                found.push(FootingTie {
                    handle: tag(beam.handle),
                    mark: beam.mark.clone(),
                    width_cm: beam.width_cm,
                    depth_cm: beam.depth_cm,
                    side,
                    offset_cm: (offset_cm * 10.0).round() / 10.0,
                    ends,
                    face_cm,
                    bottom_m: levels.map(|levels| levels.bottom),
                    top_m: levels.map(|levels| levels.bottom + beam.depth_cm / 100.0),
                });
            }
        }
        found
    }

    fn finish_notes(&mut self) {
        if self.defined
            && self.founding.is_none()
            && self
                .stacks
                .iter()
                .any(|stack| self.starts_on_footing(stack[0]) && !self.stack_footing.contains_key(&stack[0]))
        {
            self.notes
                .push("The founding level is not set (STRFLOOR, Founding).".to_owned());
        }
        if !self.outside.is_empty() {
            self.notes.push(format!(
                "{} element(s) are outside every floor boundary and are connected to nothing.",
                self.outside.len()
            ));
        }
    }

    fn starts_on_footing(&self, column: usize) -> bool {
        let column = &self.columns[column];
        self.defined && column.floor == Some(0) && column.state != ColumnState::Planted
    }

    /// The elements outside every floor boundary.
    pub fn outside(&self) -> Vec<(&'static str, String)> {
        self.outside
            .iter()
            .map(|(kind, handle)| (kind.label(), tag(*handle)))
            .collect()
    }

    /// The floors, lowest first: name, level and height (`None` when no floor is defined).
    pub fn floor_rows(&self) -> Vec<(String, Option<f64>, Option<f64>)> {
        if !self.defined {
            return Vec::new();
        }
        self.floors
            .iter()
            .map(|floor| (floor.name.clone(), floor.level, floor.height))
            .collect()
    }

    /// The project's founding level, when stated.
    pub fn founding(&self) -> Option<f64> {
        self.founding
    }

    /// The neck's top of the floors table, metres, when stated: the level the columns of a stack on a footing start
    /// above their necks ([`super::col_detail`]).
    pub fn neck_top(&self) -> Option<f64> {
        self.neck_top
    }

    /// Whether the drawing has floors defined (else the whole drawing is one unnamed floor).
    pub fn floors_defined(&self) -> bool {
        self.defined
    }

    /// The project's cover, fcu and fy (STRCOLREBAR Materials), when the drawing has them.
    pub fn materials(&self) -> Option<ColumnMaterials> {
        self.materials
    }

    /// The project's tie hook angle in degrees (135 when the drawing stores none): what the footing, column and beam
    /// details cut their ties with ([`super::col_schedule::hooks_at`]).
    pub fn hook_angle(&self) -> f64 {
        self.hook_angle
    }

    /// Every column as the `.xbx` export reads it ([`super::xbx`]), in the order of the drawing; `below` and
    /// `above` index this list. Nothing is judged here: a value that is not known stays `None`.
    pub fn column_facts(&self) -> Vec<ColumnFacts> {
        let size_of = |column: &ColumnNode| {
            format!(
                "{}x{}",
                size_text(column.width_cm.min(column.depth_cm)),
                size_text(column.width_cm.max(column.depth_cm))
            )
        };
        self.columns
            .iter()
            .enumerate()
            .map(|(index, column)| {
                let first = column.stack.map_or(index, |(stack, _)| self.stacks[stack][0]);
                let first = &self.columns[first];
                let base = column.floor.map_or([0.0, 0.0], |floor| self.floors[floor].base);
                ColumnFacts {
                    handle: tag(column.handle),
                    mark: column.mark.clone(),
                    size: size_of(column),
                    stack_label: format!("{} {}", first.mark.clone().unwrap_or_else(|| size_of(first)), tag(first.handle)),
                    floor: column.floor,
                    state: column.state,
                    width_cm: column.width_cm,
                    depth_cm: column.depth_cm,
                    centre_m: [column.centre[0] - base[0], column.centre[1] - base[1]],
                    axis_deg: short_side_deg(&column.ring, column.width_cm.min(column.depth_cm) / 100.0),
                    bottom_m: self.column_bottom(index),
                    top_m: column.floor.and_then(|floor| self.floors[floor].level),
                    storey_bottom_m: column.floor.and_then(|floor| self.floors[floor].bottom()),
                    joint_cm: column.joint_cm,
                    rebar: column.rebar,
                    below: column.below,
                    above: column.above,
                    on_footing: self.starts_on_footing(index) && column.below.is_none(),
                    footing: self
                        .stack_footing
                        .get(&self.first_of_stack(index))
                        .map(|&footing| tag(self.footings[footing].handle)),
                    near_footing: self
                        .near_footing
                        .get(&self.first_of_stack(index))
                        .map(|(name, metres)| (name.clone(), metres * 100.0)),
                }
            })
            .collect()
    }

    /// Where each column stands in the drawing, in the order of [`Self::column_facts`] (STRCOLDETAIL's LOCATION,
    /// [`super::col_detail`]).
    pub fn column_places(&self) -> Vec<ColumnPlace> {
        self.columns
            .iter()
            .map(|column| ColumnPlace {
                handle: tag(column.handle),
                floor: column.floor.map(|floor| self.floors[floor].name.clone()),
                centre_m: column.centre,
                outline_m: column.ring.points.clone(),
            })
            .collect()
    }

    /// Every beam of the drawing in metres, in the order of the drawing, with its floor, its kind and its section: the
    /// flat slab reader holds its bars to the beams the connection model reads.
    pub fn beam_places(&self) -> Vec<BeamPlace> {
        self.beams
            .iter()
            .map(|beam| BeamPlace {
                handle: tag(beam.handle),
                floor: beam.floor.map(|floor| self.floors[floor].name.clone()),
                kind: beam.kind,
                width_cm: beam.width_cm,
                depth_cm: beam.depth_cm,
                path_m: beam.path.clone(),
                closed: beam.closed,
                body_m: beam.bodies.iter().map(|ring| ring.points.clone()).collect(),
            })
            .collect()
    }

    /// Every wall of the drawing in metres, in the order of the drawing, with its floor, its axis and its body outlines: a solid slab
    /// is supported by them with its beams ([`Self::beam_places`]).
    pub fn wall_places(&self) -> Vec<WallPlace> {
        self.walls
            .iter()
            .map(|wall| WallPlace {
                handle: tag(wall.handle),
                floor: wall.floor.map(|floor| self.floors[floor].name.clone()),
                path_m: wall.path.clone(),
                body_m: wall.bodies.iter().map(|ring| ring.points.clone()).collect(),
            })
            .collect()
    }

    /// Every beam as the beam sheet reads it ([`super::beam_line`]), in the order of the drawing; `SupportFact::beam` and
    /// `CarriedFact::beam` index this list. Read-only over what [`analyze`] computed: the supports and the slabs are
    /// the ones [`Self::link_beams`] found; a beam that rests on this one is found from the supports of the others, and
    /// where it meets this axis is the point of its own axis at its support's place, projected on this axis.
    pub(crate) fn beam_facts(&self) -> Vec<BeamFact> {
        let mut facts: Vec<BeamFact> = self
            .beams
            .iter()
            .map(|beam| {
                let slabs = |side: &[SideSlab]| -> Vec<SideSlabFact> {
                    side.iter()
                        .map(|entry| {
                            let slab = &self.slabs[entry.slab];
                            SideSlabFact {
                                handle: slab.handle,
                                thickness_cm: slab.thickness_cm,
                                slab_type: slab.slab_type,
                                level_cm: slab.level_cm,
                                from: entry.from,
                                to: entry.to,
                            }
                        })
                        .collect()
                };
                BeamFact {
                    handle: beam.handle,
                    label: beam.label.clone(),
                    mark: beam.mark.clone(),
                    rebar: beam.rebar,
                    kind: beam.kind,
                    width_cm: beam.width_cm,
                    depth_cm: beam.depth_cm,
                    upper_cm: beam.upper_cm,
                    path: beam.path.clone(),
                    closed: beam.closed,
                    length: beam.length,
                    floor: beam.floor,
                    floor_name: beam.floor.map_or_else(String::new, |floor| self.floors[floor].name.clone()),
                    floor_level: beam.floor.and_then(|floor| self.floors[floor].level),
                    foundation: beam.foundation,
                    supports: beam
                        .supports
                        .iter()
                        .map(|support| {
                            let (handle, mark, label, other) = match support.kind {
                                SupportKind::Column => {
                                    let node = &self.columns[support.index];
                                    (node.handle, node.mark.clone(), node.label.clone(), None)
                                }
                                SupportKind::Wall => {
                                    let node = &self.walls[support.index];
                                    (node.handle, None, node.label.clone(), None)
                                }
                                SupportKind::Beam => {
                                    let node = &self.beams[support.index];
                                    (node.handle, node.mark.clone(), node.label.clone(), Some(support.index))
                                }
                            };
                            SupportFact {
                                kind: support.kind,
                                handle,
                                mark,
                                label,
                                beam: other,
                                from: support.from,
                                to: support.to,
                                pos: support.pos,
                            }
                        })
                        .collect(),
                    carries: Vec::new(),
                    joint_with: beam.joint_with.iter().map(|&other| self.beams[other].handle).collect(),
                    cut_at: [false, false],
                    left: slabs(&beam.left),
                    right: slabs(&beam.right),
                    notes: beam.notes.clone(),
                }
            })
            .collect();
        let axes: Vec<Vec<Piece>> = self.beams.iter().map(|beam| pieces(&beam.path, beam.closed)).collect();
        for (carried, beam) in self.beams.iter().enumerate() {
            for support in beam.supports.iter().filter(|support| support.kind == SupportKind::Beam) {
                let Some(meeting) = at(&axes[carried], support.pos) else {
                    continue;
                };
                facts[support.index].carries.push(CarriedFact {
                    beam: carried,
                    at: project(&axes[support.index], meeting),
                });
            }
        }
        facts
    }

    /// What frames each column at its top joint, face by face, in the order of [`Self::column_facts`] (STRCOLDETAIL's
    /// elevation, [`super::col_detail`]). The faces are in the column's own frame ([`ColumnJoint`]).
    ///
    /// A beam frames the faces it leaves the column through. Every piece of a framing beam's axis that meets the
    /// column's footprint grown by [`TOLERANCE_M`] and reaches past it leaves the column in the direction of that
    /// reach: a beam that ends in the column leaves it once, one that passes through leaves it twice, a beam bent at
    /// the column once along each of its two pieces. A leaving is given to the face whose outward normal is nearest its
    /// direction, so a beam off the column's centre line (an edge beam flush with the outer face, a hidden beam wider
    /// than the column) is placed by where it goes, not by a probe it might miss. Of the beams that leave through one
    /// face, the one reaching deepest below the slab top holds it (its depth less the part of an inverted beam above,
    /// decision C10: the measure the top joint depth and the drawn soffit use), the deeper in full depth on a tie; a
    /// beam that holds none is named in [`ColumnJoint::unplaced`] with the reason.
    ///
    /// The slabs of a face are found at two points [`FACE_PROBE_M`] beyond the face, on the line of the face's beam
    /// axis (of the face's centre line when no beam frames it), [`FACE_PROBE_M`] beyond each side of the beam's body.
    /// A point that falls in the body of a piece of any beam framing the joint that crosses the way the face looks
    /// (runs at 45 degrees or more to it: a hidden beam wider than the column, an edge beam, the other beam of a corner)
    /// moves on that way to [`FACE_PROBE_M`] past that body, as often as it falls in one: the section through the face
    /// shows that beam first and the slab beyond it. A slab of the column's floor that touches the column or the body of
    /// a beam framing it (a slab drawn to the face of a hidden or wide beam stops beyond the column) frames that side
    /// when its outline holds the point outside every opening (the thickest when several do). A flat slab with no beam
    /// thus frames every face it covers, a slab on one side of a beam that side only, two slabs that meet on the beam's
    /// axis each their own side, and a slab drawn on across a beam the faces on both sides of that beam.
    pub fn column_joints(&self) -> Vec<ColumnJoint> {
        self.columns.iter().map(|column| self.joint_of(column)).collect()
    }

    fn joint_of(&self, column: &ColumnNode) -> ColumnJoint {
        let mut joint = ColumnJoint::default();
        let name_unplaced = |unplaced: &mut Vec<(String, Unplaced)>, index: usize, why: Unplaced| {
            let entry = (self.beams[index].label.clone(), why);
            if !unplaced.contains(&entry) {
                unplaced.push(entry);
            }
        };
        let Some(angle) = short_side_deg(&column.ring, column.width_cm.min(column.depth_cm) / 100.0) else {
            for &(index, _) in &column.beams {
                name_unplaced(&mut joint.unplaced, index, Unplaced::Outline);
            }
            return joint;
        };
        let radians = angle.to_radians();
        let across = DVec2::new(radians.cos(), radians.sin());
        let along = DVec2::new(-radians.sin(), radians.cos());
        let (half_b, half_h) = (
            column.width_cm.min(column.depth_cm) / 200.0,
            column.width_cm.max(column.depth_cm) / 200.0,
        );
        // Each face's outward normal and the column's half extent along it: left, right, near, far.
        let faces = [(-along, half_h), (along, half_h), (across, half_b), (-across, half_b)];
        let centre = DVec2::new(column.centre[0], column.centre[1]);
        // How deep a beam reaches below the slab top, then its full depth: what decides which beam holds a face. The
        // part below the slab top is the one the top joint depth (`link_columns`) and the drawn soffit use (C10).
        let measure = |index: usize| (self.beams[index].below_top_cm(), self.beams[index].depth_cm);
        // The beam that holds each face: its index, the direction it leaves the column in, and the foot of the
        // perpendicular from the centre on the line of the piece that leaves.
        let mut held: [Option<(usize, DVec2, DVec2)>; 4] = [None; 4];
        // The beams that leave the column through some face.
        let mut leaving: Vec<usize> = Vec::new();
        for &(index, _) in &column.beams {
            let beam = &self.beams[index];
            let axis = pieces(&beam.path, beam.closed);
            let mut parts: Vec<Option<(f64, f64)>> =
                axis.iter().map(|piece| clip(piece.a, piece.b, &column.ring.points, TOLERANCE_M)).collect();
            if parts.iter().all(Option::is_none) {
                // The axis passes beside the column and the body bears on it ([`bearing`]): a piece leaves the column
                // beyond the part of it beside the overlap.
                parts = axis
                    .iter()
                    .zip(&beam.bodies)
                    .map(|(piece, body)| overlap_on(piece, body, &column.ring, None))
                    .collect();
            }
            for (piece, part) in axis.iter().zip(parts) {
                let Some((t0, t1)) = part else {
                    continue;
                };
                let start = DVec2::new(piece.a[0], piece.a[1]);
                let direction = (DVec2::new(piece.b[0], piece.b[1]) - start) / piece.len;
                let foot = start + direction * (centre - start).dot(direction);
                for (reach, out) in [((1.0 - t1) * piece.len, direction), (t0 * piece.len, -direction)] {
                    if reach < LEAVES_M {
                        continue;
                    }
                    if !leaving.contains(&index) {
                        leaving.push(index);
                    }
                    let mut face = 0;
                    for candidate in 1..faces.len() {
                        if out.dot(faces[candidate].0) > out.dot(faces[face].0) {
                            face = candidate;
                        }
                    }
                    if depth_known(beam.depth_cm) && held[face].is_none_or(|(known, _, _)| measure(index) > measure(known)) {
                        held[face] = Some((index, out, foot));
                    }
                }
            }
        }
        for &(index, _) in &column.beams {
            if !held.iter().flatten().any(|(holder, _, _)| *holder == index) {
                let why = if !depth_known(self.beams[index].depth_cm) {
                    Unplaced::NoDepth
                } else if leaving.contains(&index) {
                    Unplaced::Held
                } else {
                    Unplaced::Inside
                };
                name_unplaced(&mut joint.unplaced, index, why);
            }
        }
        // The body of each straight piece of every beam framing the joint, with the piece's direction (a body is built
        // for each piece of the path, in its order: `schedule::body`).
        let bodies: Vec<(&Ring, DVec2)> = column
            .beams
            .iter()
            .flat_map(|&(index, _)| {
                let beam = &self.beams[index];
                let count = beam.path.len();
                beam.bodies.iter().enumerate().filter_map(move |(at, body)| {
                    let (from, to) = (beam.path.get(at)?, beam.path.get((at + 1) % count)?);
                    let direction = DVec2::new(to[0] - from[0], to[1] - from[1]).try_normalize()?;
                    Some((body, direction))
                })
            })
            .collect();
        // A probe point moved on along `out` past every body it falls in of a piece that crosses that way (runs at 45
        // degrees or more to it), to FACE_PROBE_M beyond the body, until it falls in none: a ray leaves a convex body
        // once, so it never comes back into one it left. A piece that runs along `out` is not crossed (the face's own
        // beam, another beam leaving beside it): the slab is beside it, not beyond.
        let past = |mut point: DVec2, out: DVec2| -> DVec2 {
            loop {
                let mut moved = false;
                for &(body, direction) in &bodies {
                    if direction.dot(out).abs() > direction.perp_dot(out).abs() || !body.contains([point.x, point.y]) {
                        continue;
                    }
                    // A ray as long as the body's farthest corner from the point runs through all of it.
                    let span = body
                        .points
                        .iter()
                        .map(|corner| DVec2::new(corner[0], corner[1]).distance(point))
                        .fold(0.0, f64::max);
                    let end = point + out * span;
                    if let Some((_, exit)) = clip([point.x, point.y], [end.x, end.y], &body.points, 0.0) {
                        point += out * (exit * span + FACE_PROBE_M);
                        moved = true;
                    }
                }
                if !moved {
                    return point;
                }
            }
        };
        // The slabs that may frame a face: those of the column's floor that touch the column or the body of a beam
        // framing it. A slab drawn to the face of a hidden or wide beam stops beyond the column and touches only it.
        let candidates: Vec<&SlabNode> = self
            .slabs
            .iter()
            .enumerate()
            .filter(|&(index, slab)| {
                column.slabs.contains(&index)
                    || (self.same_floor(column.floor, slab.floor)
                        && column.beams.iter().any(|&(beam, _)| {
                            self.beams[beam].bodies.iter().any(|body| polygons_meet(&slab.ring, body))
                        }))
            })
            .map(|(_, slab)| slab)
            .collect();
        let slab_at = |point: DVec2| -> Option<JointSlab> {
            let point = [point.x, point.y];
            if self.openings.iter().any(|opening| opening.contains(point)) {
                return None;
            }
            candidates
                .iter()
                .filter(|slab| slab.ring.contains(point))
                .max_by(|first, second| first.thickness_cm.total_cmp(&second.thickness_cm))
                .map(|slab| JointSlab {
                    thickness_cm: slab.thickness_cm,
                    level_cm: slab.level_cm,
                    slab_type: slab.slab_type,
                })
        };
        let face_of = |(normal, half): (DVec2, f64), holder: Option<(usize, DVec2, DVec2)>| -> JointFace {
            // The point on the beam's axis line (the face's centre line with no beam) FACE_PROBE_M beyond the face, the
            // way the face looks out (along which the probes move past crossing bodies, and across which they stand),
            // and how far across they stand: beyond the side of the body.
            let (station, out, reach) = match holder {
                Some((index, out, foot)) => {
                    let beyond = (half + FACE_PROBE_M - (foot - centre).dot(normal)) / out.dot(normal);
                    (foot + out * beyond, out, self.beams[index].width_cm / 200.0 + FACE_PROBE_M)
                }
                None => (centre + normal * (half + FACE_PROBE_M), normal, FACE_PROBE_M),
            };
            let left_hand = out.perp();
            JointFace {
                beam: holder.map(|(index, _, foot)| {
                    let beam = &self.beams[index];
                    JointBeam {
                        mark: beam.mark.clone(),
                        width_cm: beam.width_cm,
                        depth_cm: beam.depth_cm,
                        upper_cm: beam.upper_cm,
                        kind: beam.kind,
                        offset_cm: [(foot.x - centre.x) * 100.0, (foot.y - centre.y) * 100.0],
                    }
                }),
                slabs: [
                    slab_at(past(station + left_hand * reach, out)),
                    slab_at(past(station - left_hand * reach, out)),
                ],
            }
        };
        joint.left = face_of(faces[0], held[0]);
        joint.right = face_of(faces[1], held[1]);
        joint.near = face_of(faces[2], held[2]);
        joint.far = face_of(faces[3], held[3]);
        joint
    }

    /// Every footing that carries a column of a stack that starts on the footing, in the order of the drawing.
    pub fn footing_facts(&self) -> Vec<FootingFacts> {
        self.footings
            .iter()
            .enumerate()
            .filter(|(index, _)| self.stack_footing.values().any(|used| used == index))
            .filter_map(|(_, node)| self.facts_of(node))
            .collect()
    }

    /// Every footing of the drawing for its reinforcement detail ([`super::foot_detail`], STRFOOTDETAIL), with the
    /// columns whose centres are inside it as indexes of [`Self::column_facts`] and its centre in metres in the drawing
    /// (where the framing plan's tag points). Unlike [`Self::footing_facts`] a footing that carries no column stack is
    /// listed too: its detail is drawn all the same.
    ///
    /// The fourth member is the tie beams that enter the footing ([`FootingTie`]).
    pub fn footing_details(&self) -> Vec<(FootingFacts, Vec<usize>, [f64; 2], Vec<FootingTie>)> {
        self.footings
            .iter()
            .filter_map(|node| Some((self.facts_of(node)?, node.columns.clone(), node.centre, node.ties.clone())))
            .collect()
    }

    fn facts_of(&self, node: &FootingNode) -> Option<FootingFacts> {
        let StructKind::Footing {
            width_cm,
            length_cm,
            depth_cm,
            pc_projection_cm,
            pc_thickness_cm,
            bars,
            polygon,
            ..
        } = &node.kind
        else {
            return None;
        };
        // The footing's centre is taken from the base point its columns are measured from: the foundations plan's for a
        // footing drawn there (the columns are then moved onto it, `moved_centre`), else the floor of its first column.
        let base = node.foundation_base.unwrap_or_else(|| {
            node.columns
                .iter()
                .find_map(|&column| self.columns[column].floor)
                .map_or([0.0, 0.0], |floor| self.floors[floor].base)
        });
        Some(FootingFacts {
            handle: tag(node.handle),
            name: node.name.clone(),
            width_cm: *width_cm,
            length_cm: *length_cm,
            depth_cm: *depth_cm,
            pc_projection_cm: *pc_projection_cm,
            pc_thickness_cm: *pc_thickness_cm,
            centre_m: [node.centre[0] - base[0], node.centre[1] - base[1]],
            rotation_deg: node.axis_deg,
            pc_bottom_m: node.levels.map(|levels| levels.pc_bottom),
            bottom_m: node.levels.map(|levels| levels.bottom),
            top_m: node.levels.map(|levels| levels.top),
            columns: node.columns.iter().map(|&column| tag(self.columns[column].handle)).collect(),
            bars: *bars,
            polygon_cm: polygon.as_ref().map(|points| {
                points.iter().map(|point| [point[0] - width_cm / 2.0, point[1] - length_cm / 2.0]).collect()
            }),
        })
    }

    fn floor_text(&self, floor: Option<usize>) -> String {
        match floor {
            None => "Outside every floor boundary".to_owned(),
            Some(_) if !self.defined => "No floors defined: the whole drawing is one floor".to_owned(),
            Some(floor) => match self.floors[floor].level {
                Some(level) => format!("{}, level {}", self.floors[floor].name, level_text(level)),
                None => self.floors[floor].name.clone(),
            },
        }
    }

    fn slab_text(&self, slab: usize, floor: Option<usize>) -> String {
        let slab = &self.slabs[slab];
        let mut text = format!("{} {}", centimetres(slab.thickness_cm), slab.slab_type.label());
        match floor.and_then(|floor| self.floors[floor].level) {
            Some(top) => text.push_str(&format!(", level {}", level_text(top + slab.level_cm / 100.0))),
            None => text.push_str(&format!(", level {} from the floor top", level_text(slab.level_cm / 100.0))),
        }
        text
    }

    /// Every element a report can be made for: the columns, then the beams, then the slabs.
    pub fn reportable(&self) -> Vec<Handle> {
        self.columns
            .iter()
            .map(|column| column.handle)
            .chain(self.beams.iter().map(|beam| beam.handle))
            .chain(self.slabs.iter().map(|slab| slab.handle))
            .chain(self.footings.iter().map(|footing| footing.handle))
            .collect()
    }

    /// The connection report of the element `handle`: `None` for an element that is not a
    /// column, a beam or a slab (or not in the drawing).
    pub fn report(&self, handle: Handle) -> Option<Report> {
        if let Some(index) = self.columns.iter().position(|c| c.handle == handle) {
            return Some(self.column_report(index));
        }
        if let Some(index) = self.beams.iter().position(|b| b.handle == handle) {
            return Some(self.beam_report(index));
        }
        if let Some(index) = self.slabs.iter().position(|s| s.handle == handle) {
            return Some(self.slab_report(index));
        }
        if let Some(index) = self.footings.iter().position(|f| f.handle == handle) {
            return Some(self.footing_report(index));
        }
        None
    }

    fn level_lines(&self, index: usize, own: bool) -> Vec<String> {
        let column = &self.columns[index];
        let floor = column.floor;
        let mut lines = Vec::new();
        let (bottom, top) = match floor {
            Some(f) => (self.column_bottom(index), self.floors[f].level),
            None => (None, None),
        };
        let span = match (bottom, top) {
            (Some(bottom), Some(top)) => format!("{} to {}", level_text(bottom), level_text(top)),
            _ => "levels not known".to_owned(),
        };
        lines.push(format!(
            "{:<8} {}  {} {} [{}]{}",
            floor.map_or("-".to_owned(), |f| self.floor_name(f)),
            span,
            column.label,
            column.state.label(),
            tag(column.handle),
            if own { "   <-- this column" } else { "" }
        ));
        if column.beams.is_empty() {
            lines.push("    Beams: none".to_owned());
        } else {
            let beams: Vec<String> = column
                .beams
                .iter()
                .map(|(bi, ends)| {
                    format!("{} ({})", self.beams[*bi].label, if *ends { "ends here" } else { "passes through" })
                })
                .collect();
            lines.push(format!("    Beams: {}", beams.join("; ")));
        }
        if column.slabs.is_empty() {
            lines.push("    Slab: none touches it".to_owned());
        }
        for si in &column.slabs {
            lines.push(format!("    Slab: {}", self.slab_text(*si, floor)));
        }
        for wi in &column.walls {
            lines.push(format!("    Wall: {} {}", self.walls[*wi].label, self.walls[*wi].state.label()));
        }
        match column.joint_cm {
            Some(depth) => lines.push(format!("    Top joint depth: {}", centimetres(depth))),
            None => lines.push("    Top joint depth: no beam or slab".to_owned()),
        }
        lines
    }

    /// The line a column's report gives its footing: name, sizes, its top (T.O.F, the founding level) and its
    /// underside (B.O.F).
    fn footing_line(&self, node: &FootingNode) -> String {
        let StructKind::Footing { width_cm, length_cm, depth_cm, .. } = &node.kind else {
            return format!("Footing {}", node.name);
        };
        let sizes = format!(
            "{} x {} x {} cm",
            size_text(*width_cm),
            size_text(*length_cm),
            size_text(*depth_cm)
        );
        match node.levels {
            Some(levels) => format!(
                "Footing {}  {sizes}, T.O.F {}, B.O.F {}",
                node.name,
                level_text(levels.top),
                level_text(levels.bottom)
            ),
            None => format!("Footing {}  {sizes}, founding level not set", node.name),
        }
    }

    /// A footing's report: its line, the columns it carries and its plan for the palette picture.
    fn footing_report(&self, index: usize) -> Report {
        let node = &self.footings[index];
        let line = self.footing_line(node);
        let carried: Vec<String> = node
            .columns
            .iter()
            .map(|&column| format!("{} [{}]", self.columns[column].label, tag(self.columns[column].handle)))
            .collect();
        let carried = if carried.is_empty() { "none".to_owned() } else { carried.join(", ") };
        let plan = self.footing_plan(node);
        let mut rows = vec![Row::info("Footing", line.clone()), Row::info("Columns", carried.clone())];
        let mut lines = vec![line, format!("    Columns: {carried}")];
        if let Some(text) = plan.as_ref().and_then(|plan| plan.neighbour.clone()) {
            rows.push(Row::info("Kind", text.clone()));
            lines.push(format!("    {text}"));
        }
        // A footing belongs to no floor's count: it stands under the lowest floor.
        let mut report = self.finish(
            "footing",
            tag(node.handle),
            format!("Footing {}", node.name),
            None,
            rows,
            Vec::new(),
            lines,
            Vec::new(),
            Vec::new(),
        );
        report.footing_plan = plan;
        report
    }

    /// The footing picture's plan of `node` (see [`FootingPlan`]); the columns' outlines are in metres.
    fn footing_plan(&self, node: &FootingNode) -> Option<FootingPlan> {
        let StructKind::Footing { width_cm, length_cm, .. } = &node.kind else {
            return None;
        };
        // The palette's picture is of a rectangle, its four projections editable: an outline that is not one has none.
        if node.outline.is_some() {
            return None;
        }
        let along = DVec2::new(node.axis_deg.to_radians().cos(), node.axis_deg.to_radians().sin());
        let across = DVec2::new(-along.y, along.x);
        let centre = DVec2::new(node.centre[0], node.centre[1]);
        // Footing axes, in cm.
        let columns: Vec<Vec<DVec2>> = node
            .columns
            .iter()
            .map(|&column| {
                // A footing of the foundations plan: its columns' outlines moved onto that plan.
                let shift = node.foundation_base.map_or(DVec2::ZERO, |base| {
                    let moved = self.moved_centre(column, base);
                    DVec2::new(moved[0] - self.columns[column].centre[0], moved[1] - self.columns[column].centre[1])
                });
                self.columns[column]
                    .ring
                    .points
                    .iter()
                    .map(|point| {
                        let offset = DVec2::new(point[0], point[1]) + shift - centre;
                        DVec2::new(offset.dot(along), offset.dot(across)) * 100.0
                    })
                    .collect()
            })
            .collect();
        // The picture stands as the footing does in the drawing (to the nearest quarter turn), so
        // its sides are the ones the engineer sees; the edit maps them back the same way.
        let quarter = footing::view_quarter(along);
        let projections =
            footing::projections(DVec2::ZERO, DVec2::X, *width_cm, *length_cm, &columns).map(|sides| {
                std::array::from_fn(|view| {
                    (sides[footing::VIEW_TO_FOOTING[quarter][view]] * 10.0).round() / 10.0
                })
            });
        let (b_cm, l_cm) = if quarter % 2 == 0 { (*width_cm, *length_cm) } else { (*length_cm, *width_cm) };
        Some(FootingPlan {
            b_cm,
            l_cm,
            columns: columns
                .iter()
                .map(|corners| corners.iter().map(|c| footing::view_point(quarter, c.x, c.y)).collect())
                .collect(),
            neighbour: projections.as_ref().and_then(footing::neighbour_text),
            projections,
        })
    }

    fn column_bottom(&self, index: usize) -> Option<f64> {
        let column = &self.columns[index];
        let floor = column.floor?;
        let first = column.stack.map_or(index, |(stack, _)| self.stacks[stack][0]);
        if first == index && self.starts_on_footing(index) {
            // On a footing the column's foot is the footing's top (T.O.F), which is its founding level.
            return match self.stack_footing.get(&first) {
                Some(&footing) => self.footings[footing].levels.map(|levels| levels.top),
                None => self.founding,
            };
        }
        self.floors[floor].bottom()
    }

    /// The step of the stack for the column `member`: its floor, the levels it spans, its section and bars, the
    /// beams and the slab at its top, and whether its section or bars differ from `previous` (the column below).
    fn floor_step(&self, member: usize, own: bool, previous: Option<usize>) -> StackStep {
        let column = &self.columns[member];
        let floor = column.floor.unwrap_or(0);
        let section = format!("{}x{}", size_text(column.width_cm), size_text(column.depth_cm));
        let below = previous.map(|lower| &self.columns[lower]);
        StackStep {
            label: self.floor_name(floor),
            own,
            footing: false,
            handle: Some(tag(column.handle)),
            level: if self.defined { self.floors[floor].level } else { None },
            bottom: self.column_bottom(member),
            section: Some(section.clone()),
            width_cm: Some(column.width_cm),
            depth_cm: Some(column.depth_cm),
            bars: column.rebar.map(|bars| {
                format!("{}\u{03A6}{} \u{03A6}{}@{}", bars.total_bars(), bars.bar, bars.tie, bars.s.text())
            }),
            state: Some(column.state.label().to_owned()),
            section_changed: below.is_some_and(|lower| {
                format!("{}x{}", size_text(lower.width_cm), size_text(lower.depth_cm)) != section
            }),
            bars_changed: below.is_some_and(|lower| lower.rebar != column.rebar),
            slab_cm: column
                .slabs
                .iter()
                .map(|slab| self.slabs[*slab].thickness_cm)
                .reduce(f64::max),
            beams: column
                .beams
                .iter()
                .map(|(beam, ends)| StackBeam {
                    label: self.beams[*beam].label.clone(),
                    depth_cm: self.beams[*beam].depth_cm,
                    ends: *ends,
                })
                .collect(),
            footing_name: None,
            footing_depth_cm: None,
            footing_bottom: None,
        }
    }

    fn column_report(&self, index: usize) -> Report {
        let column = &self.columns[index];
        let mut rows = Vec::new();
        let mut lines = vec![format!(
            "Column {} {}, handle {}: {}.",
            column.label,
            column.state.label(),
            tag(column.handle),
            self.floor_text(column.floor)
        )];
        let mut stack_steps = Vec::new();
        if column.floor.is_some() {
            let members: Vec<usize> = column
                .stack
                .map_or_else(|| vec![index], |(stack, _)| self.stacks[stack].clone());
            let under = self.stack_footing.get(&members[0]).map(|&footing| &self.footings[footing]);
            if self.starts_on_footing(members[0]) {
                stack_steps.push(match under {
                    Some(node) => StackStep {
                        label: format!("Footing {}", node.name),
                        own: false,
                        footing: true,
                        level: node.levels.map(|levels| levels.top),
                        footing_name: Some(node.name.clone()),
                        footing_depth_cm: match &node.kind {
                            StructKind::Footing { depth_cm, .. } => Some(*depth_cm),
                            _ => None,
                        },
                        footing_bottom: node.levels.map(|levels| levels.bottom),
                        ..StackStep::default()
                    },
                    None => StackStep {
                        label: "Footing".to_owned(),
                        own: false,
                        footing: true,
                        level: self.founding,
                        ..StackStep::default()
                    },
                });
            }
            lines.push("Stack from the footing to the top:".to_owned());
            if self.starts_on_footing(members[0]) {
                lines.push(match under {
                    Some(node) => self.footing_line(node),
                    None => match self.founding {
                        Some(level) => format!("Footing  T.O.F {}", level_text(level)),
                        None => "Footing  founding level not set".to_owned(),
                    },
                });
                if let Some(node) = under {
                    rows.push(Row::info("Footing", self.footing_line(node)));
                }
            }
            let mut previous: Option<usize> = None;
            for &member in &members {
                stack_steps.push(self.floor_step(member, member == index, previous));
                previous = Some(member);
                lines.extend(self.level_lines(member, member == index));
            }
            rows.push(Row::info("Floor", self.floor_text(column.floor)));
            for (bi, ends) in &column.beams {
                rows.push(Row::info(
                    "Beam",
                    format!("{}, {}", self.beams[*bi].label, if *ends { "ends here" } else { "passes through" }),
                ));
            }
            if column.beams.is_empty() {
                rows.push(Row::info("Beams", "none".to_owned()));
            }
            for si in &column.slabs {
                rows.push(Row::info("Slab", self.slab_text(*si, column.floor)));
            }
            if column.slabs.is_empty() {
                rows.push(Row::info("Slab", "none touches it".to_owned()));
            }
            for wi in &column.walls {
                rows.push(Row::info(
                    "Wall",
                    format!("{} {}", self.walls[*wi].label, self.walls[*wi].state.label()),
                ));
            }
            rows.push(Row::info(
                "Top joint",
                column.joint_cm.map_or("no beam or slab".to_owned(), centimetres),
            ));
        } else {
            rows.push(Row::info("Floor", self.floor_text(None)));
        }
        let mut issues = column.issues.clone();
        let mut notes = column.notes.clone();
        match &column.rebar {
            Some(bars) => {
                let text = bars.describe();
                lines.push(format!("Reinforcement: {text}."));
                rows.push(Row::info("Reinforcement", text));
                if self.materials.is_none_or(|materials| materials.any_missing()) {
                    notes.push("Cover / fcu / fy not set (STRCOLREBAR Materials).".to_owned());
                }
            }
            None => issues.push("No reinforcement on this column: set it with STRCOLREBAR.".to_owned()),
        }
        self.finish(
            "column",
            tag(column.handle),
            format!("Column {}", column.label),
            column.floor.map(|floor| self.floor_name(floor)),
            rows,
            stack_steps,
            lines,
            issues,
            notes,
        )
    }

    fn beam_report(&self, index: usize) -> Report {
        let beam = &self.beams[index];
        let floor = if beam.foundation { "On the foundations plan".to_owned() } else { self.floor_text(beam.floor) };
        let mut rows = vec![Row::info("Floor", floor.clone())];
        let mut lines = vec![format!("Beam {}, handle {}: {floor}.", beam.label, tag(beam.handle))];
        if beam.floor.is_some() {
            rows.push(Row::info("Length", format!("{:.2} m", beam.length)));
            lines.push(format!("  Length {:.2} m (along its axis).", beam.length));
            lines.push("  Supports along the beam:".to_owned());
            let stations = stations(&beam.supports);
            for station in &stations {
                let what = station
                    .supports
                    .iter()
                    .map(|support| match support.kind {
                        SupportKind::Column => format!("Column {}", self.columns[support.index].label),
                        SupportKind::Wall => format!("Wall {}", self.walls[support.index].label),
                        SupportKind::Beam => format!("Beam {}", self.beams[support.index].label),
                    })
                    .collect::<Vec<_>>()
                    .join(" and ");
                rows.push(Row::info("Support", format!("{what} at {:.2} m", station.pos)));
                lines.push(format!("    {what} at {:.2} m (body {:.2} to {:.2} m)", station.pos, station.from, station.to));
            }
            if beam.supports.is_empty() {
                lines.push("    none".to_owned());
            }
            for (number, pair) in stations.windows(2).enumerate() {
                let (cc, clear) = (pair[1].pos - pair[0].pos, (pair[1].from - pair[0].to).max(0.0));
                rows.push(Row::info(
                    "Span",
                    format!("{}: {cc:.2} m centre to centre, {clear:.2} m clear", number + 1),
                ));
                lines.push(format!("  Span {}: {cc:.2} m centre to centre, {clear:.2} m clear", number + 1));
            }
            if let Some(first) = stations.first() {
                if first.from > TOLERANCE_M {
                    let text = format!("Beam extends {:.2} m before its first support.", first.from);
                    rows.push(Row::info("Overhang", text.clone()));
                    lines.push(format!("  {text}"));
                }
            }
            if let Some(last) = stations.last() {
                if beam.length - last.to > TOLERANCE_M {
                    let text = format!("Beam extends {:.2} m past its last support.", beam.length - last.to);
                    rows.push(Row::info("Overhang", text.clone()));
                    lines.push(format!("  {text}"));
                }
            }
            for (name, side) in [("Slab, left", &beam.left), ("Slab, right", &beam.right)] {
                for entry in side {
                    let range = if (entry.to - entry.from) + 0.001 < beam.length * 0.7 {
                        format!(" ({:.1} to {:.1} m)", entry.from, entry.to)
                    } else {
                        String::new()
                    };
                    let text = format!("{}{}", self.slab_text(entry.slab, beam.floor), range);
                    rows.push(Row::info(name, text.clone()));
                    lines.push(format!("  {name}: {text}"));
                }
                if side.is_empty() {
                    lines.push(format!("  {name}: none"));
                }
            }
            for drop in &beam.drops {
                let (left, right) = (&self.slabs[drop.left], &self.slabs[drop.right]);
                let size = (left.level_cm - right.level_cm).abs();
                let text = format!(
                    "{} between the sides: the {} slab is lower ({:.1} to {:.1} m)",
                    centimetres(size),
                    if left.level_cm < right.level_cm { "left" } else { "right" },
                    drop.from,
                    drop.to
                );
                rows.push(Row::info("Drop", text.clone()));
                lines.push(format!("  Drop: {text}"));
            }
        }
        let mut issues = beam.issues.clone();
        let notes = beam.notes.clone();
        match &beam.rebar {
            Some(bars) => {
                let [bottom, top, supports, side, stirrups] = bars.cells();
                lines.push(format!(
                    "Reinforcement: {bottom}; top {top}; over supports {supports}; side {side}; stirrups {stirrups}."
                ));
                for (label, text) in [
                    ("Bottom", bottom),
                    ("Top", top),
                    ("Over supports", supports),
                    ("Side", side),
                    ("Stirrups", stirrups),
                ] {
                    rows.push(Row::info(label, text));
                }
            }
            None => issues.push("No reinforcement on this beam: read it with Read Schedule.".to_owned()),
        }
        self.finish(
            "beam",
            tag(beam.handle),
            format!("Beam {}", beam.label),
            beam.floor.map(|floor| self.floor_name(floor)),
            rows,
            Vec::new(),
            lines,
            issues,
            notes,
        )
    }

    fn slab_report(&self, index: usize) -> Report {
        let slab = &self.slabs[index];
        let mut rows = vec![
            Row::info("Floor", self.floor_text(slab.floor)),
            Row::info("Slab", self.slab_text(index, slab.floor)),
        ];
        let mut lines = vec![format!(
            "Slab {}, handle {}: {}.",
            self.slab_text(index, slab.floor),
            tag(slab.handle),
            self.floor_text(slab.floor)
        )];
        for neighbour in &slab.neighbours {
            let other = &self.slabs[neighbour.slab];
            let diff = other.level_cm - slab.level_cm;
            let mut text = format!("{}, {:.2} m shared", self.slab_text(neighbour.slab, slab.floor), neighbour.shared);
            if diff.abs() >= DROP_MIN_CM {
                text.push_str(&format!(
                    "; drop {} ({} slab is lower)",
                    centimetres(diff.abs()),
                    if diff < 0.0 { "that" } else { "this" }
                ));
            }
            let on: Vec<String> = neighbour
                .beams
                .iter()
                .map(|bi| format!("beam {}", self.beams[*bi].label))
                .chain(neighbour.walls.iter().map(|wi| format!("wall {}", self.walls[*wi].label)))
                .collect();
            if on.is_empty() {
                text.push_str("; nothing on the edge");
            } else {
                text.push_str(&format!("; on the edge: {}", on.join(", ")));
            }
            rows.push(Row::info("Neighbour", text.clone()));
            lines.push(format!("  Neighbour: {text}"));
        }
        if slab.neighbours.is_empty() {
            rows.push(Row::info("Neighbours", "none share an edge".to_owned()));
            lines.push("  No slab shares an edge with it.".to_owned());
        }
        self.finish(
            "slab",
            tag(slab.handle),
            format!("Slab {}", self.slab_text(index, slab.floor)),
            slab.floor.map(|floor| self.floor_name(floor)),
            rows,
            Vec::new(),
            lines,
            Vec::new(),
            Vec::new(),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn finish(
        &self,
        kind: &'static str,
        handle: String,
        title: String,
        floor: Option<String>,
        mut rows: Vec<Row>,
        stack: Vec<StackStep>,
        mut lines: Vec<String>,
        issues: Vec<String>,
        notes: Vec<String>,
    ) -> Report {
        for issue in &issues {
            rows.push(Row {
                label: "Check".to_owned(),
                text: issue.clone(),
                tone: "issue",
            });
        }
        for note in &notes {
            rows.push(Row {
                label: "Note".to_owned(),
                text: note.clone(),
                tone: "note",
            });
        }
        if !issues.is_empty() {
            lines.push("Checks:".to_owned());
            lines.extend(issues.iter().map(|issue| format!("  {issue}")));
        }
        if !notes.is_empty() {
            lines.push("Notes:".to_owned());
            lines.extend(notes.iter().map(|note| format!("  {note}")));
        }
        Report {
            handle,
            kind,
            title,
            floor,
            rows,
            stack,
            floors_defined: self.defined,
            lines,
            issues,
            notes,
            footing_plan: None,
        }
    }
}

/// One line of a report: a label and its text, `tone` being `info`, `issue` or `note`.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Row {
    pub label: String,
    pub text: String,
    pub tone: &'static str,
}

impl Row {
    fn info(label: &str, text: String) -> Self {
        Self {
            label: label.to_owned(),
            text,
            tone: "info",
        }
    }
}

/// The plan of a footing as the palette's footing picture draws it, in cm in the footing's own axes
/// (x along B, left to right; y along L, bottom to top; from its centre): its B and L, the columns
/// it carries as their corners, the four projections from the column faces to its edges (left,
/// right, bottom, top; `None` when it carries no column) and the words for its flush sides.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct FootingPlan {
    pub b_cm: f64,
    pub l_cm: f64,
    pub columns: Vec<Vec<[f64; 2]>>,
    pub projections: Option<[f64; 4]>,
    pub neighbour: Option<String>,
}

/// One beam framing into a column of the stack, as the palette's picture draws it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct StackBeam {
    pub label: String,
    pub depth_cm: f64,
    /// True when the beam ends at the column, false when it passes through.
    pub ends: bool,
}

/// One step of a column's stack: the footing or a floor, `own` for the floor of the selected
/// column. For the footing only `level` (the founding level, metres, when stated) is set; for a
/// floor the rest is that floor's column: its `handle`, the `level` of the floor's top and the
/// `bottom` of the column (metres; `None` when not known), its `section` text (B x H as the
/// record states it, centimetres in `width_cm` and `depth_cm`), its `bars` in short form, its
/// `state`, whether its section or bars differ from the column below, the thickest slab touching
/// it (`slab_cm`) and the beams that frame in.
#[derive(Debug, Clone, Default, PartialEq, Serialize)]
pub struct StackStep {
    pub label: String,
    pub own: bool,
    pub footing: bool,
    pub handle: Option<String>,
    pub level: Option<f64>,
    pub bottom: Option<f64>,
    pub section: Option<String>,
    pub width_cm: Option<f64>,
    pub depth_cm: Option<f64>,
    pub bars: Option<String>,
    pub state: Option<String>,
    pub section_changed: bool,
    pub bars_changed: bool,
    pub slab_cm: Option<f64>,
    pub beams: Vec<StackBeam>,
    /// A footing step that is a drawn footing: its name, its depth (cm) and its underside (B.O.F, metres; `None` when
    /// no founding level is stated). `level` is then its top (T.O.F, the founding level).
    pub footing_name: Option<String>,
    pub footing_depth_cm: Option<f64>,
    pub footing_bottom: Option<f64>,
}

/// What one element is connected to, as the AutoCAD plugin shows it: `rows` for the palette,
/// `lines` for the command line, `stack` for a column.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Report {
    pub handle: String,
    pub kind: &'static str,
    pub title: String,
    /// The floor's name; `None` outside every floor.
    pub floor: Option<String>,
    pub rows: Vec<Row>,
    pub stack: Vec<StackStep>,
    /// Whether the drawing has a floors table (else the whole drawing is one unnamed floor).
    pub floors_defined: bool,
    pub lines: Vec<String>,
    pub issues: Vec<String>,
    pub notes: Vec<String>,
    /// A footing's plan for the palette picture; `None` for any other element.
    pub footing_plan: Option<FootingPlan>,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::floors::tests::floor;
    use crate::structural::floors::{self, Floors};
    use crate::structural::model::test_support::{metre_doc, place};
    use crate::structural::schedule::test_support::{beam, column, slab, wall};
    use crate::structural::{BeamKind, MarkSpot, SlabLevel, StructRecord};

    /// The x of each floor's base point: the plans stand side by side.
    const GF: f64 = 0.0;
    const F1: f64 = 30.0;
    const ROOF: f64 = 60.0;

    fn with_floors(founding: Option<f64>) -> CadDocument {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        floors::write(
            &mut doc,
            &Floors {
                founding,
                neck_top: None,
                foundation: None,
                floors: vec![
                    floor("GF", 3.5, 3.5, GF, GF + 20.0),
                    floor("1F", 6.7, 3.2, F1, F1 + 20.0),
                    floor("Roof", 9.9, 3.2, ROOF, ROOF + 20.0),
                ],
            },
        )
        .expect("the table is stored");
        doc
    }

    fn three_floors() -> CadDocument {
        with_floors(Some(-1.5))
    }

    fn analyzed(doc: &CadDocument) -> Connections {
        analyze(doc).expect("the drawing is read")
    }

    fn column_at<'a>(conn: &'a Connections, x: f64, y: f64) -> &'a ColumnNode {
        conn.columns
            .iter()
            .find(|c| (c.centre[0] - x).abs() < 1.0e-6 && (c.centre[1] - y).abs() < 1.0e-6)
            .unwrap_or_else(|| panic!("no column at {x}, {y}"))
    }

    /// The report of the column at the point, as the connection tests read it: without the
    /// check that the column has no reinforcement (which the columns drawn here never have;
    /// the reinforcement tests read `conn.report` directly).
    fn column_report(conn: &Connections, x: f64, y: f64) -> Report {
        let mut report = conn.report(column_at(conn, x, y).handle).expect("a column report");
        report.issues.retain(|issue| !issue.contains("STRCOLREBAR"));
        report
    }

    /// The report of the beam, as the connection tests read it: without the check that the beam
    /// has no reinforcement (the beams drawn here carry none unless a test gives them bars).
    fn beam_report(conn: &Connections, handle: Handle) -> Report {
        let mut report = conn.report(handle).expect("a beam report");
        report.issues.retain(|issue| !issue.contains("Read Schedule"));
        report
    }

    fn rows<'a>(report: &'a Report, label: &str) -> Vec<&'a str> {
        report
            .rows
            .iter()
            .filter(|row| row.label == label)
            .map(|row| row.text.as_str())
            .collect()
    }

    fn steps(report: &Report) -> Vec<&str> {
        report.stack.iter().map(|step| step.label.as_str()).collect()
    }

    fn sunk(doc: &mut CadDocument, points: &[[f64; 2]], thickness: f64, cm: f64) -> Handle {
        let handle = slab(doc, points, thickness);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Slab {
                slab_type: SlabType::Solid,
                thickness_cm: thickness,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: Some(SlabLevel {
                    cm,
                    spot: MarkSpot::Centre,
                }),
            }),
        );
        handle
    }

    fn rectangle(x0: f64, y0: f64, x1: f64, y1: f64) -> [[f64; 2]; 4] {
        [[x0, y0], [x1, y0], [x1, y1], [x0, y1]]
    }

    #[test]
    fn a_column_stacks_from_the_footing_through_every_floor_to_the_roof() {
        let mut doc = three_floors();
        for x in [GF, F1, ROOF] {
            column(&mut doc, [x + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        }
        let conn = analyzed(&doc);
        assert_eq!(conn.stacks.len(), 1, "three columns on top of each other are one stack");
        let report = column_report(&conn, F1 + 1.0, 1.0);
        assert_eq!(steps(&report), ["Footing", "GF", "1F", "Roof"]);
        assert_eq!(
            report.stack.iter().map(|step| step.own).collect::<Vec<_>>(),
            [false, false, true, false],
            "the own floor is the one marked"
        );
        assert_eq!(report.floor.as_deref(), Some("1F"));
        let text = report.lines.join("\n");
        assert!(text.contains("-1.50 to +3.50"), "the lowest bottom is the founding level: {text}");
        assert!(text.contains("+3.50 to +6.70"), "{text}");
        assert!(text.contains("+6.70 to +9.90"), "{text}");
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        let top = column_report(&conn, ROOF + 1.0, 1.0);
        assert_eq!(
            top.stack.iter().map(|step| step.own).collect::<Vec<_>>(),
            [false, false, false, true]
        );
        assert!(
            top.notes.iter().any(|note| note.contains("top floor")),
            "{:?}",
            top.notes
        );
        assert!(conn.report(Handle::new(0x7FFF_FFF0)).is_none(), "an unknown handle has no report");
    }

    #[test]
    fn the_stack_steps_carry_what_the_palette_picture_draws() {
        let mut doc = three_floors();
        // 30 x 30 on GF, then 30 x 40 on 1F and the roof: the section changes once, between GF and 1F.
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [F1 + 1.0, 1.0], 30.0, 40.0, ColumnState::Continuous);
        column(&mut doc, [ROOF + 1.0, 1.0], 30.0, 40.0, ColumnState::Continuous);
        let conn = analyzed(&doc);
        let report = column_report(&conn, F1 + 1.0, 1.0);
        assert!(report.floors_defined);
        let footing = &report.stack[0];
        assert!(footing.footing && footing.handle.is_none());
        assert_eq!(footing.level, Some(-1.5), "the footing step holds the founding level");
        let floors: Vec<&StackStep> = report.stack.iter().filter(|step| !step.footing).collect();
        assert_eq!(
            floors.iter().map(|step| step.section.as_deref()).collect::<Vec<_>>(),
            [Some("30x30"), Some("30x40"), Some("30x40")]
        );
        assert_eq!(floors[1].width_cm, Some(30.0));
        assert_eq!(floors[1].depth_cm, Some(40.0));
        assert_eq!(
            floors.iter().map(|step| step.section_changed).collect::<Vec<_>>(),
            [false, true, false],
            "a section that differs from the column below is marked on the step of the upper one"
        );
        assert!(floors.iter().all(|step| !step.bars_changed && step.bars.is_none()));
        assert_eq!(floors[0].bottom, Some(-1.5), "the lowest column stands on the founding level");
        assert_eq!(floors[1].bottom, Some(3.5));
        assert_eq!(floors[1].level, Some(6.7));
        assert_eq!(floors[2].level, Some(9.9));
        assert_eq!(floors.iter().filter(|step| step.own).count(), 1);
        let own = floors.iter().find(|step| step.own).expect("the own step");
        assert_eq!(own.handle.as_deref(), Some(tag(column_at(&conn, F1 + 1.0, 1.0).handle).as_str()));
    }

    #[test]
    fn a_drawing_with_no_floors_has_one_unleveled_step() {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        column(&mut doc, [1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        let conn = analyzed(&doc);
        let report = conn.report(conn.columns[0].handle).expect("a column report");
        assert!(!report.floors_defined);
        assert_eq!(report.stack.len(), 1);
        assert_eq!(report.stack[0].label, "Plan");
        assert_eq!(report.stack[0].level, None);
        assert_eq!(report.stack[0].section.as_deref(), Some("30x30"));
    }

    #[test]
    fn a_stopped_column_ends_at_its_roof_and_a_continuous_one_must_go_on() {
        let mut doc = three_floors();
        // y = 1: Stopped on 1F, nothing above. y = 5: Continuous on 1F with nothing above.
        // y = 9: Stopped on 1F with a column above it.
        for (y, upper) in [
            (1.0, ColumnState::Stopped),
            (5.0, ColumnState::Continuous),
            (9.0, ColumnState::Stopped),
        ] {
            column(&mut doc, [GF + 1.0, y], 30.0, 30.0, ColumnState::Continuous);
            column(&mut doc, [F1 + 1.0, y], 30.0, 30.0, upper);
        }
        column(&mut doc, [ROOF + 1.0, 9.0], 30.0, 30.0, ColumnState::Continuous);
        let conn = analyzed(&doc);
        let stopped = column_report(&conn, F1 + 1.0, 1.0);
        assert_eq!(steps(&stopped), ["Footing", "GF", "1F"], "it ends at the roof of 1F");
        assert!(stopped.issues.is_empty(), "{:?}", stopped.issues);
        let open = column_report(&conn, F1 + 1.0, 5.0);
        assert_eq!(open.issues.len(), 1, "{:?}", open.issues);
        assert!(open.issues[0].contains("mark it Stopped"), "{:?}", open.issues);
        let contradicted = column_report(&conn, F1 + 1.0, 9.0);
        assert!(
            contradicted.issues.iter().any(|issue| issue.contains("Stopped on 1F")),
            "{:?}",
            contradicted.issues
        );
        assert_eq!(steps(&contradicted), ["Footing", "GF", "1F", "Roof"]);
    }

    #[test]
    fn a_planted_column_starts_on_its_floor_and_sits_on_a_beam() {
        let mut doc = three_floors();
        column(&mut doc, [GF, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 6.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF, 1.0], [GF + 6.0, 1.0]], 25.0, 60.0, BeamKind::Dropped);
        // On the beam, over nothing, and over the column of the floor below.
        column(&mut doc, [F1 + 3.0, 1.0], 30.0, 30.0, ColumnState::Planted);
        column(&mut doc, [F1 + 3.0, 6.0], 30.0, 30.0, ColumnState::Planted);
        column(&mut doc, [F1, 1.0], 30.0, 30.0, ColumnState::Planted);
        let conn = analyzed(&doc);

        let on_beam = column_report(&conn, F1 + 3.0, 1.0);
        assert_eq!(steps(&on_beam), ["1F"], "a planted column has no footing and nothing below");
        assert!(on_beam.issues.is_empty(), "{:?}", on_beam.issues);
        assert!(
            on_beam.notes.iter().any(|note| note.contains("Rests on") && note.contains("GF")),
            "{:?}",
            on_beam.notes
        );

        let over_nothing = column_report(&conn, F1 + 3.0, 6.0);
        assert!(
            over_nothing.issues.iter().any(|issue| issue.contains("no beam passes under it")),
            "{:?}",
            over_nothing.issues
        );

        let over_column = column_report(&conn, F1, 1.0);
        assert!(
            over_column.issues.iter().any(|issue| issue.contains("a column stands under it")),
            "{:?}",
            over_column.issues
        );
        // The column below is not pulled into the planted one's stack.
        let below = column_report(&conn, GF, 1.0);
        assert_eq!(steps(&below), ["Footing", "GF"]);
    }

    /// A beam whose depth is unknown (`UNKNOWN_DEPTH_CM`) never blocks the reading: the drawing is read, one note names how many
    /// beams are left out, and a column planted on it rests on it with the section shown as `25x?`, never `25x0`.
    #[test]
    fn a_beam_of_unknown_depth_is_read_counted_and_shown_as_unknown() {
        let mut doc = three_floors();
        column(&mut doc, [GF, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 6.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let unknown = beam(&mut doc, &[[GF, 1.0], [GF + 6.0, 1.0]], 25.0, crate::structural::UNKNOWN_DEPTH_CM, BeamKind::Dropped);
        column(&mut doc, [F1 + 3.0, 1.0], 30.0, 30.0, ColumnState::Planted);
        let conn = analyzed(&doc);
        assert!(conn.notes.iter().any(|note| note.contains("1 beam(s) have an unknown depth")), "{:?}", conn.notes);
        let report = beam_report(&conn, unknown);
        let text: Vec<&str> = report.rows.iter().map(|row| row.text.as_str()).collect();
        assert!(text.iter().all(|text| !text.contains("25x0") && !text.contains("x0 ")), "{text:?}");
        let planted = column_report(&conn, F1 + 3.0, 1.0);
        assert!(planted.notes.iter().any(|note| note.contains("Rests on 25x? Dropped")), "{:?}", planted.notes);
    }

    #[test]
    fn a_planted_column_may_sit_on_a_hidden_beam() {
        // Engineer, 2026-11-16: a hidden (wide) beam is a support and a column may be planted on it.
        let mut doc = three_floors();
        column(&mut doc, [GF, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 6.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF, 1.0], [GF + 6.0, 1.0]], 80.0, 25.0, BeamKind::Hidden);
        column(&mut doc, [F1 + 3.0, 1.0], 30.0, 30.0, ColumnState::Planted);
        let conn = analyzed(&doc);
        let planted = column_report(&conn, F1 + 3.0, 1.0);
        assert!(planted.issues.is_empty(), "{:?}", planted.issues);
        assert!(planted.notes.iter().any(|note| note.contains("Rests on") && note.contains("Hidden")), "{:?}", planted.notes);
        assert!(planted.notes.iter().all(|note| !note.contains("open question")), "{:?}", planted.notes);
    }

    #[test]
    fn columns_off_line_by_more_than_five_centimetres_are_misaligned() {
        let mut doc = three_floors();
        // 8 cm off: one stack, reported. 4 cm off: one stack, clean. 1 m off: two stacks.
        for (gf_x, f1_x) in [(1.0, 1.08), (6.0, 6.04), (11.0, 12.0)] {
            column(&mut doc, [GF + gf_x, 1.0], 30.0, 30.0, ColumnState::Continuous);
            column(&mut doc, [F1 + f1_x, 1.0], 30.0, 30.0, ColumnState::Stopped);
        }
        let conn = analyzed(&doc);

        let low = column_report(&conn, GF + 1.0, 1.0);
        let high = column_report(&conn, F1 + 1.08, 1.0);
        for report in [&low, &high] {
            assert!(
                report.issues.iter().any(|issue| issue.contains("Misaligned") && issue.contains("8 cm")),
                "{:?}",
                report.issues
            );
            assert_eq!(steps(report), ["Footing", "GF", "1F"], "still one stack");
        }

        let near = column_report(&conn, F1 + 6.04, 1.0);
        assert!(near.issues.is_empty(), "4 cm is inside the tolerance: {:?}", near.issues);
        assert_eq!(steps(&near), ["Footing", "GF", "1F"]);

        let far_low = column_report(&conn, GF + 11.0, 1.0);
        let far_high = column_report(&conn, F1 + 12.0, 1.0);
        assert!(
            far_low.issues.iter().any(|issue| issue.contains("no column stands above")),
            "{:?}",
            far_low.issues
        );
        assert!(
            far_high.issues.iter().any(|issue| issue.contains("No column below")),
            "{:?}",
            far_high.issues
        );
        assert_eq!(steps(&far_high), ["1F"]);
    }

    #[test]
    fn a_column_knows_its_three_beams_its_slab_and_its_top_joint_depth() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        // One passes through, two end at the column.
        beam(&mut doc, &[[GF - 0.5, 5.0], [GF + 5.0, 5.0]], 25.0, 60.0, BeamKind::Dropped);
        beam(&mut doc, &[[GF + 1.0, 5.0], [GF + 1.0, 9.0]], 25.0, 50.0, BeamKind::Dropped);
        beam(&mut doc, &[[GF + 1.0, 1.0], [GF + 1.0, 5.0]], 25.0, 40.0, BeamKind::Dropped);
        slab(&mut doc, &rectangle(GF - 0.5, 1.0, GF + 5.0, 9.0), 12.0);
        let conn = analyzed(&doc);
        let report = column_report(&conn, GF + 1.0, 5.0);

        let beams = rows(&report, "Beam");
        assert_eq!(beams.len(), 3, "{beams:?}");
        assert_eq!(beams.iter().filter(|text| text.contains("ends here")).count(), 2, "{beams:?}");
        assert_eq!(beams.iter().filter(|text| text.contains("passes through")).count(), 1, "{beams:?}");
        assert!(beams.iter().any(|text| text.contains("25x60") && text.contains("passes through")), "{beams:?}");
        assert!(beams.iter().any(|text| text.contains("25x50") && text.contains("ends here")), "{beams:?}");
        assert!(beams.iter().any(|text| text.contains("25x40") && text.contains("ends here")), "{beams:?}");

        let slabs = rows(&report, "Slab");
        assert_eq!(slabs.len(), 1, "{slabs:?}");
        assert!(slabs[0].contains("12 cm"), "{slabs:?}");
        assert!(slabs[0].contains("+3.50"), "the slab's level is the floor's: {slabs:?}");
        assert_eq!(rows(&report, "Top joint"), ["60 cm"], "the deepest beam sets it");
        assert_eq!(rows(&report, "Floor"), ["GF, level +3.50"]);
    }

    #[test]
    fn a_slab_thicker_than_every_beam_sets_the_top_joint_depth() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF + 1.0, 5.0], [GF + 5.0, 5.0]], 25.0, 15.0, BeamKind::Hidden);
        slab(&mut doc, &rectangle(GF - 0.5, 1.0, GF + 5.0, 9.0), 20.0);
        let conn = analyzed(&doc);
        let report = column_report(&conn, GF + 1.0, 5.0);
        assert_eq!(rows(&report, "Top joint"), ["20 cm"]);
        // A hidden beam is a support (engineer, 2026-11-16): no note asks about it any more.
        assert!(report.notes.iter().all(|note| !note.contains("open question")), "{:?}", report.notes);
    }

    #[test]
    fn a_column_knows_what_frames_each_of_its_four_faces() {
        use crate::structural::col_detail::{joint_in_view, FaceBeam, FaceDetail, FaceSlab, JointDetail};
        use crate::structural::schedule::test_support::inverted_beam;
        // A slab of the given type, thickness and level (cm from the floor top).
        fn typed(doc: &mut CadDocument, points: &[[f64; 2]], thickness: f64, slab_type: SlabType, cm: f64) {
            let handle = slab(doc, points, thickness);
            let level = (cm != 0.0).then_some(SlabLevel { cm, spot: MarkSpot::Centre });
            let kind = StructKind::Slab { slab_type, thickness_cm: thickness, band_cm: 30.0, topping_cm: 7.0, rib: None, level };
            place(doc, handle, &StructRecord::Object(kind));
        }
        let mut doc = three_floors();
        // 1. A 25x60 beam passes through along e (y): hordi 25 beyond it (-x), solid 15 sunk 5 cm on the viewer's side.
        column(&mut doc, [GF + 2.0, 2.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF + 2.0, -0.5], [GF + 2.0, 4.5]], 25.0, 60.0, BeamKind::Dropped);
        typed(&mut doc, &rectangle(GF + 0.5, 0.0, GF + 2.0, 4.0), 25.0, SlabType::HollowXY, 0.0);
        typed(&mut doc, &rectangle(GF + 2.0, 0.0, GF + 3.5, 4.0), 15.0, SlabType::Solid, -5.0);
        // 2. An edge column 30x60: an edge beam flush with its +x face (axis 2.5 cm off the centre), the slab on the
        //    right only, and a 25x50 beam ending from -x flush with its +y face (axis 17.5 cm off the centre).
        column(&mut doc, [GF + 8.0, 2.0], 30.0, 60.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF + 8.025, 0.0], [GF + 8.025, 6.0]], 25.0, 60.0, BeamKind::Dropped);
        beam(&mut doc, &[[GF + 5.0, 2.175], [GF + 8.0, 2.175]], 25.0, 50.0, BeamKind::Dropped);
        typed(&mut doc, &rectangle(GF + 6.0, 2.0, GF + 8.025, 6.0), 12.0, SlabType::Solid, 0.0);
        // 3. A flat slab 20 with no beam.
        column(&mut doc, [GF + 14.0, 2.0], 30.0, 30.0, ColumnState::Stopped);
        typed(&mut doc, &rectangle(GF + 12.0, 0.0, GF + 16.0, 4.0), 20.0, SlabType::Flat, 0.0);
        // 4. An inverted beam 25x80 rising 30 cm passes through along y; a 20x30 beam comes in askew from the +y side
        //    and finds that face held by the deeper one.
        column(&mut doc, [GF + 2.0, 8.0], 30.0, 30.0, ColumnState::Stopped);
        inverted_beam(&mut doc, &[[GF + 2.0, 6.5], [GF + 2.0, 11.0]], 25.0, 80.0, 30.0);
        beam(&mut doc, &[[GF + 2.0, 8.0], [GF + 3.5, 10.598]], 20.0, 30.0, BeamKind::Dropped);
        slab(&mut doc, &rectangle(GF + 0.5, 6.5, GF + 3.5, 11.0), 12.0);
        // 5. A hidden beam 80x25, wider than the 30x30 column, passes through along x (the near and far faces).
        column(&mut doc, [GF + 8.0, 8.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF + 6.0, 8.0], [GF + 10.0, 8.0]], 80.0, 25.0, BeamKind::Hidden);
        slab(&mut doc, &rectangle(GF + 6.0, 6.5, GF + 10.0, 10.0), 20.0);
        // 6. A turned storey: 30x60 on GF (B along x), 60x30 on 1F (B along y). On 1F a beam ends at the column from
        //    +y with solid 15 on its -x side and solid 20 on its +x side.
        column(&mut doc, [GF + 14.0, 8.0], 30.0, 60.0, ColumnState::Continuous);
        column(&mut doc, [F1 + 14.0, 8.0], 60.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[F1 + 14.0, 8.0], [F1 + 14.0, 11.0]], 25.0, 50.0, BeamKind::Dropped);
        slab(&mut doc, &rectangle(F1 + 12.0, 8.0, F1 + 14.0, 11.0), 15.0);
        slab(&mut doc, &rectangle(F1 + 14.0, 8.0, F1 + 16.0, 11.0), 20.0);
        // On the roof, slabs drawn to the faces of hidden beams wider than the column: they stop beyond the column.
        // 7. A hidden beam 100x25 passes through along e (y): solid 20 beyond it (-x), solid 15 sunk 5 cm before it.
        column(&mut doc, [ROOF + 5.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[ROOF + 5.0, 1.0], [ROOF + 5.0, 9.0]], 100.0, 25.0, BeamKind::Hidden);
        typed(&mut doc, &rectangle(ROOF + 3.0, 1.0, ROOF + 4.5, 9.0), 20.0, SlabType::Solid, 0.0);
        typed(&mut doc, &rectangle(ROOF + 5.5, 1.0, ROOF + 7.0, 9.0), 15.0, SlabType::Solid, -5.0);
        // 8. The same beam turned to pass along x (the near and far faces): solid 20 on -y, hordi 25 on +y.
        column(&mut doc, [ROOF + 11.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[ROOF + 9.0, 5.0], [ROOF + 13.0, 5.0]], 100.0, 25.0, BeamKind::Hidden);
        typed(&mut doc, &rectangle(ROOF + 9.0, 1.0, ROOF + 13.0, 4.5), 20.0, SlabType::Solid, 0.0);
        typed(&mut doc, &rectangle(ROOF + 9.0, 5.5, ROOF + 13.0, 9.0), 25.0, SlabType::HollowXY, 0.0);
        // 9. An edge column: a hidden beam 50x25 along y flush with its -x face (axis 10 cm off the centre), the slab
        //    on +x only, from the beam's face.
        column(&mut doc, [ROOF + 17.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[ROOF + 17.1, 1.0], [ROOF + 17.1, 9.0]], 50.0, 25.0, BeamKind::Hidden);
        typed(&mut doc, &rectangle(ROOF + 17.35, 1.0, ROOF + 19.5, 9.0), 20.0, SlabType::Solid, 0.0);
        // 10. A wall-column 25x120 (B along x): an inverted 25x80 rising 60 (20 cm below the slab top) and a dropped
        //     25x60 both end in it from +x, 35 cm either side of its centre.
        column(&mut doc, [ROOF + 2.0, 10.0], 25.0, 120.0, ColumnState::Stopped);
        inverted_beam(&mut doc, &[[ROOF + 2.0, 9.65], [ROOF + 4.5, 9.65]], 25.0, 80.0, 60.0);
        beam(&mut doc, &[[ROOF + 2.0, 10.35], [ROOF + 4.5, 10.35]], 25.0, 60.0, BeamKind::Dropped);
        let conn = analyzed(&doc);
        let (facts, joints) = (conn.column_facts(), conn.column_joints());
        assert_eq!(facts.len(), joints.len());
        let index = |x: f64, y: f64| conn.columns.iter().position(|c| c.handle == column_at(&conn, x, y).handle).unwrap();
        // Every column here is the lowest of its stack, so its own frame is the view's.
        let view = |x: f64, y: f64| {
            let at = index(x, y);
            let angle = facts[at].axis_deg.expect("a rectangle");
            joint_in_view(&joints[at], angle, angle)
        };
        let side = |beam: Option<FaceBeam>| FaceDetail { beam, slab: None, slab_near: None };
        let a_beam = |width_mm: f64, depth_mm: f64, upper_mm: f64, kind: &str, offset_mm: f64| FaceBeam {
            label: String::new(),
            width_mm,
            depth_mm,
            upper_mm,
            kind: kind.to_owned(),
            offset_mm,
        };
        let a_slab = |thickness_mm: f64, top_mm: f64, kind: &str| FaceSlab { thickness_mm, top_mm, kind: kind.to_owned() };

        // 1. Each end face: the beam with its section, the hordi beyond the cut and the sunk solid dashed before it.
        let one = view(GF + 2.0, 2.0);
        let end = FaceDetail {
            beam: Some(a_beam(250.0, 600.0, 0.0, "Dropped", 0.0)),
            slab: Some(a_slab(250.0, 0.0, "Hollow XY")),
            slab_near: Some(a_slab(150.0, -50.0, "Solid")),
        };
        assert_eq!((&one.left, &one.right), (&end, &end));
        assert_eq!((&one.near, &one.far), (&FaceDetail::default(), &FaceDetail::default()));
        assert_eq!(
            serde_json::to_value(&one.right).unwrap(),
            serde_json::json!({
                "beam": {"label": "", "width_mm": 250.0, "depth_mm": 600.0, "upper_mm": 0.0, "kind": "Dropped", "offset_mm": 0.0},
                "slab": {"thickness_mm": 250.0, "top_mm": 0.0, "kind": "Hollow XY"},
                "slab_near": {"thickness_mm": 150.0, "top_mm": -50.0, "kind": "Solid"}
            }),
            "the shape the plugin reads (contract K5)"
        );
        assert_eq!(rows(&column_report(&conn, GF + 2.0, 2.0), "Top joint"), ["60 cm"]);

        // 2. The eccentric edge beam frames both end faces (offset across the view, toward the viewer); the slab is
        //    on the right only; the beam from -x frames the far face at its own offset along the elevation.
        let two = view(GF + 8.0, 2.0);
        let edge = a_beam(250.0, 600.0, 0.0, "Dropped", 25.0);
        assert_eq!(two.right, FaceDetail { beam: Some(edge.clone()), slab: Some(a_slab(120.0, 0.0, "Solid")), slab_near: None });
        assert_eq!(two.left, side(Some(edge)), "no slab on the left");
        assert_eq!(two.far, side(Some(a_beam(250.0, 500.0, 0.0, "Dropped", 175.0))));
        assert_eq!(two.near, FaceDetail::default());
        assert!(joints[index(GF + 8.0, 2.0)].unplaced.is_empty());
        assert_eq!(rows(&column_report(&conn, GF + 8.0, 2.0), "Top joint"), ["60 cm"]);

        // 3. The flat slab frames both end faces, one slab on each side of the face's centre line.
        let three = view(GF + 14.0, 2.0);
        let flat = FaceDetail { beam: None, slab: Some(a_slab(200.0, 0.0, "Flat")), slab_near: None };
        assert_eq!((&three.left, &three.right), (&flat, &flat));
        assert_eq!((&three.near, &three.far), (&FaceDetail::default(), &FaceDetail::default()));
        assert_eq!(rows(&column_report(&conn, GF + 14.0, 2.0), "Top joint"), ["20 cm"]);

        // 4. The inverted beam enters the joint by depth less upper (C10): the face drawn and the ties' joint agree.
        let four = view(GF + 2.0, 8.0);
        let inverted = a_beam(250.0, 800.0, 300.0, "Inverted", 0.0);
        assert_eq!(four.left.beam.as_ref(), Some(&inverted));
        assert_eq!(four.right.beam.as_ref(), Some(&inverted));
        assert_eq!(rows(&column_report(&conn, GF + 2.0, 8.0), "Top joint"), ["50 cm"]);
        let fact = &facts[index(GF + 2.0, 8.0)];
        assert_eq!(fact.joint_cm, Some(50.0));
        let (_, joint_mm) = crate::structural::col_schedule::clear_height(fact).expect("a clear height");
        assert_eq!(joint_mm, inverted.depth_mm - inverted.upper_mm, "the tie zone's joint is the face's part below T.O.C");
        assert_eq!(
            joints[index(GF + 2.0, 8.0)].unplaced,
            [("20x30 Dropped".to_owned(), Unplaced::Held)],
            "the askew beam takes no face: the inverted one reaches deeper below the slab top"
        );

        // 5. The hidden beam wider than the column frames the near and far faces at its full width.
        let five = view(GF + 8.0, 8.0);
        let hidden = side(Some(a_beam(800.0, 250.0, 0.0, "Hidden", 0.0)));
        assert_eq!((&five.near, &five.far), (&hidden, &hidden));
        let band = FaceDetail { beam: None, slab: Some(a_slab(200.0, 0.0, "Solid")), slab_near: None };
        assert_eq!((&five.left, &five.right), (&band, &band));
        assert_eq!(rows(&column_report(&conn, GF + 8.0, 8.0), "Top joint"), ["25 cm"]);

        // 6. The turned storey: its own near face (+y) is the view's right, its slabs by the view's hands.
        let (low, high) = (index(GF + 14.0, 8.0), index(F1 + 14.0, 8.0));
        assert_eq!(facts[low].above, Some(high), "one stack");
        let (low_deg, high_deg) = (facts[low].axis_deg.unwrap(), facts[high].axis_deg.unwrap());
        assert!(low_deg.abs() < 1.0e-9 && (high_deg - 90.0).abs() < 1.0e-9, "{low_deg} {high_deg}");
        assert!(joints[high].near.beam.is_some() && joints[high].right.beam.is_none(), "own frame: the beam is near");
        let turned = joint_in_view(&joints[high], high_deg, low_deg);
        assert_eq!(
            turned,
            JointDetail {
                right: FaceDetail {
                    beam: Some(a_beam(250.0, 500.0, 0.0, "Dropped", 0.0)),
                    slab: Some(a_slab(150.0, 0.0, "Solid")),
                    slab_near: Some(a_slab(200.0, 0.0, "Solid")),
                },
                ..JointDetail::default()
            }
        );

        // 7. The slabs stop at the hidden beam's faces, 35 cm from the column's: each end face still shows the slab
        //    beyond the cut and the sunk one before it, beside the beam's body.
        let seven = view(ROOF + 5.0, 5.0);
        let wide = FaceDetail {
            beam: Some(a_beam(1000.0, 250.0, 0.0, "Hidden", 0.0)),
            slab: Some(a_slab(200.0, 0.0, "Solid")),
            slab_near: Some(a_slab(150.0, -50.0, "Solid")),
        };
        assert_eq!((&seven.left, &seven.right), (&wide, &wide));
        // The near face has no beam of its own, and the hidden beam crosses it: its slab is the one past the body.
        let sunk_solid = JointSlab { thickness_cm: 15.0, level_cm: -5.0, slab_type: SlabType::Solid };
        let solid = JointSlab { thickness_cm: 20.0, level_cm: 0.0, slab_type: SlabType::Solid };
        let seventh = &joints[index(ROOF + 5.0, 5.0)];
        assert_eq!((seventh.near.slabs, seventh.far.slabs), ([Some(sunk_solid); 2], [Some(solid); 2]));

        // 8. Turned: the end faces have no beam of their own; each shows the slab past the crossing hidden beam.
        let eight = view(ROOF + 11.0, 5.0);
        assert_eq!((&eight.near, &eight.far), (&side(Some(a_beam(1000.0, 250.0, 0.0, "Hidden", 0.0))), &eight.near));
        assert_eq!(eight.left, FaceDetail { beam: None, slab: Some(a_slab(200.0, 0.0, "Solid")), slab_near: None });
        assert_eq!(eight.right, FaceDetail { beam: None, slab: Some(a_slab(250.0, 0.0, "Hollow XY")), slab_near: None });

        // 9. The edge column: the eccentric hidden beam frames both end faces, its slab on the viewer's side only.
        let nine = view(ROOF + 17.0, 5.0);
        let edge_hidden = FaceDetail {
            beam: Some(a_beam(500.0, 250.0, 0.0, "Hidden", 100.0)),
            slab: None,
            slab_near: Some(a_slab(200.0, 0.0, "Solid")),
        };
        assert_eq!((&nine.left, &nine.right), (&edge_hidden, &edge_hidden));
        let ninth = &joints[index(ROOF + 17.0, 5.0)];
        assert_eq!((ninth.near.slabs, ninth.far.slabs), ([Some(solid); 2], [None, None]), "the outer face has no slab");

        // 10. The face goes to the beam reaching deeper below the slab top (the dropped one, 60 cm against 20), so the
        //     drawn soffit and the ties' joint agree; the inverted beam is named with the true reason.
        let ten = view(ROOF + 2.0, 10.0);
        assert_eq!(ten.near, side(Some(a_beam(250.0, 600.0, 0.0, "Dropped", 350.0))));
        assert_eq!(
            joints[index(ROOF + 2.0, 10.0)].unplaced,
            [("25x80 Inverted".to_owned(), Unplaced::Held)]
        );
        assert_eq!(facts[index(ROOF + 2.0, 10.0)].joint_cm, Some(60.0));
    }

    #[test]
    fn a_beam_knows_its_three_supports_its_spans_and_a_drop_on_one_side() {
        let mut doc = three_floors();
        for x in [0.0, 4.0, 8.0] {
            column(&mut doc, [GF + x, 5.0], 30.0, 30.0, ColumnState::Stopped);
        }
        let handle = beam(&mut doc, &[[GF, 5.0], [GF + 8.0, 5.0]], 25.0, 60.0, BeamKind::Dropped);
        // Left of the beam (north): a plain slab. Right (south): sunk 5 cm.
        slab(&mut doc, &rectangle(GF, 5.0, GF + 8.0, 9.0), 12.0);
        sunk(&mut doc, &rectangle(GF, 1.0, GF + 8.0, 5.0), 12.0, -5.0);
        let conn = analyzed(&doc);
        let report = beam_report(&conn, handle);

        assert_eq!(report.kind, "beam");
        let supports = rows(&report, "Support");
        assert_eq!(supports.len(), 3, "{supports:?}");
        for (text, at) in supports.iter().zip(["0.00 m", "4.00 m", "8.00 m"]) {
            assert!(text.starts_with("Column") && text.ends_with(at), "{text} at {at}");
        }
        let spans = rows(&report, "Span");
        assert_eq!(
            spans,
            ["1: 4.00 m centre to centre, 3.70 m clear", "2: 4.00 m centre to centre, 3.70 m clear"]
        );
        assert!(rows(&report, "Overhang").is_empty(), "the beam ends on its end columns");

        let left = rows(&report, "Slab, left");
        let right = rows(&report, "Slab, right");
        assert_eq!((left.len(), right.len()), (1, 1));
        assert!(left[0].contains("12 cm") && left[0].contains("+3.50"), "{left:?}");
        assert!(right[0].contains("12 cm") && right[0].contains("+3.45"), "{right:?}");

        let drops = rows(&report, "Drop");
        assert_eq!(drops.len(), 1, "{drops:?}");
        assert!(drops[0].contains("5 cm") && drops[0].contains("right slab is lower"), "{drops:?}");
        assert!(report.issues.is_empty(), "{:?}", report.issues);
    }

    #[test]
    fn a_beam_resting_on_a_beam_and_a_wall_counts_them_as_supports() {
        let mut doc = three_floors();
        column(&mut doc, [GF, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let girder = beam(&mut doc, &[[GF, 1.0], [GF + 6.0, 1.0]], 30.0, 70.0, BeamKind::Dropped);
        let carried = beam(&mut doc, &[[GF + 3.0, 6.0], [GF + 3.0, 1.0]], 25.0, 50.0, BeamKind::Dropped);
        let wall_handle = wall(&mut doc, &[[GF + 3.0, 6.0], [GF + 8.0, 6.0]], 20.0, ColumnState::Stopped);
        // A cantilever rooted on a column, and an edge beam across its tip that stands on nothing else.
        column(&mut doc, [GF + 7.5, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let cantilever = beam(&mut doc, &[[GF + 7.5, 1.0], [GF + 7.5, 3.0]], 25.0, 50.0, BeamKind::Dropped);
        let edge = beam(&mut doc, &[[GF + 6.6, 3.0], [GF + 8.4, 3.0]], 25.0, 60.0, BeamKind::Dropped);
        // The girder states its bars; the other beams state none.
        let bars = crate::structural::rebar::tests::beam_sample();
        place(
            &mut doc,
            girder,
            &StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: Some(bars),
            }),
        );
        let conn = analyzed(&doc);
        let report = beam_report(&conn, carried);
        let supports = rows(&report, "Support");
        assert!(supports.iter().any(|text| text.starts_with("Beam") && text.contains("30x70")), "{supports:?}");
        assert!(supports.iter().any(|text| text.starts_with("Wall") && text.contains("20")), "{supports:?}");
        // The carried beam is drawn from axis to axis: it starts on the wall's axis and ends on the girder's.
        // The support is where the axes cross, not the middle of the body the beam reaches into.
        assert!(supports.iter().any(|text| text.starts_with("Wall") && text.ends_with("at 0.00 m")), "{supports:?}");
        assert!(supports.iter().any(|text| text.starts_with("Beam") && text.ends_with("at 5.00 m")), "{supports:?}");
        let spans = rows(&report, "Span");
        assert_eq!(spans.len(), 1, "{spans:?}");
        assert!(spans[0].starts_with("1: 5.00 m centre to centre"), "{spans:?}");
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        // The girder is carried by its column alone; the carried beam does not support it. Its bars
        // show as five rows, and no check asks for them.
        let girder_report = conn.report(girder).expect("a beam report");
        assert_eq!(rows(&girder_report, "Support").len(), 1);
        assert!(girder_report.issues.is_empty(), "{:?}", girder_report.issues);
        let [bottom, top, supports, side, stirrups] = bars.cells();
        assert_eq!(rows(&girder_report, "Bottom"), [bottom.as_str()]);
        assert_eq!(rows(&girder_report, "Top"), [top.as_str()]);
        assert_eq!(rows(&girder_report, "Over supports"), [supports.as_str()]);
        assert_eq!(rows(&girder_report, "Side"), [side.as_str()]);
        assert_eq!(rows(&girder_report, "Stirrups"), [stirrups.as_str()]);
        assert!(
            girder_report.lines.contains(&format!(
                "Reinforcement: {bottom}; top {top}; over supports {supports}; side {side}; stirrups {stirrups}."
            )),
            "{:?}",
            girder_report.lines
        );
        let carried_report = conn.report(carried).expect("a beam report");
        assert_eq!(
            carried_report.issues,
            ["No reinforcement on this beam: read it with Read Schedule."]
        );
        assert!(rows(&carried_report, "Bottom").is_empty());
        assert!(conn.report(wall_handle).is_none(), "a wall has no report of its own");
        // The cantilever stands on its column and carries the edge beam, although its own tip is the end that
        // rests in the edge beam: the edge beam is the one carried.
        let cantilever_report = conn.report(cantilever).expect("a beam report");
        let supports = rows(&cantilever_report, "Support");
        assert_eq!(supports.len(), 1, "{supports:?}");
        assert!(supports[0].starts_with("Column"), "{supports:?}");
        let overhang = rows(&cantilever_report, "Overhang");
        assert_eq!(overhang.len(), 1, "{overhang:?}");
        assert!(overhang[0].contains("past its last support"), "{overhang:?}");
        let edge_report = beam_report(&conn, edge);
        let supports = rows(&edge_report, "Support");
        assert_eq!(supports.len(), 1, "{supports:?}");
        assert!(supports[0].starts_with("Beam"), "{supports:?}");
        assert!(edge_report.issues.is_empty(), "{:?}", edge_report.issues);
    }

    /// The engineer's plan (floor GS, shifted): a hidden beam 40 x 32 drawn from the FACE of a hidden beam 100 x 42 up to
    /// the axis of a dropped beam 20 x 60 rests on both, one span (a beam is carried by the body of its support, not its
    /// centre). Two beams drawn end to end on one line, touching, are a continuation: neither rests on the other.
    #[test]
    fn a_beam_drawn_up_to_the_face_of_a_beam_rests_on_it_and_a_continuation_does_not() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 6.083, 4.73], 20.0, 70.0, ColumnState::Stopped);
        column(&mut doc, [GF + 6.083, 8.73], 20.0, 70.0, ColumnState::Stopped);
        column(&mut doc, [GF + 8.683, 10.93], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 8.683, 6.08], 30.0, 30.0, ColumnState::Stopped);
        let hidden = beam(&mut doc, &[[GF + 6.583, 7.98], [GF + 8.683, 7.98]], 40.0, 32.0, BeamKind::Hidden);
        let across = beam(&mut doc, &[[GF + 6.083, 4.73], [GF + 6.083, 8.73]], 100.0, 42.0, BeamKind::Hidden);
        let dropped = beam(&mut doc, &[[GF + 8.683, 10.93], [GF + 8.683, 6.08]], 20.0, 60.0, BeamKind::Dropped);
        for x in [0.0, 4.0, 8.0] {
            column(&mut doc, [GF + x, 20.0], 30.0, 30.0, ColumnState::Stopped);
        }
        let first = beam(&mut doc, &[[GF, 20.0], [GF + 4.0, 20.0]], 25.0, 60.0, BeamKind::Dropped);
        let second = beam(&mut doc, &[[GF + 4.0, 20.0], [GF + 8.0, 20.0]], 25.0, 60.0, BeamKind::Dropped);
        let conn = analyzed(&doc);
        let report = beam_report(&conn, hidden);
        let supports = rows(&report, "Support");
        assert_eq!(supports.len(), 2, "{supports:?}");
        assert!(supports[0].starts_with("Beam") && supports[0].contains("100x42"), "{supports:?}");
        assert!(supports[1].starts_with("Beam") && supports[1].contains("20x60"), "{supports:?}");
        assert_eq!(rows(&report, "Span").len(), 1, "{:?}", report.lines);
        assert!(rows(&report, "Overhang").is_empty(), "{:?}", rows(&report, "Overhang"));
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        // Neither the beam across nor the dropped beam is carried by the hidden one.
        for carrier in [across, dropped] {
            let report = beam_report(&conn, carrier);
            let text = rows(&report, "Support");
            assert!(text.iter().all(|row| row.starts_with("Column")), "{text:?}");
        }
        for continued in [first, second] {
            let report = beam_report(&conn, continued);
            let text = rows(&report, "Support");
            assert!(text.iter().all(|row| row.starts_with("Column")), "{text:?}");
        }
    }

    /// Twin beams side by side, touching, both ending on the axis of an edge beam that stands on no column (the engineer's
    /// plan, floor GS, shifted by -90, -50 m): the two twins have the same geometry against the same beam, so they read
    /// alike, whatever order the beams are drawn in. The end beams carry the edge beam and run on past its far face by half a
    /// millimetre, as a drawing's rounding leaves them: they pass under it, they do not end in it. Returns the edge beam and
    /// the two twins. The columns under the twins are entered by the twins' ends (`entered`: centred on each end) or touched
    /// by them only at the column's face (the end is on the top face of the column).
    fn twins_report(reverse: bool, entered: bool) -> (Connections, [Handle; 3]) {
        let mut doc = three_floors();
        for (x, end) in [(8.683, 7.38), (8.883, 7.63)] {
            let centre = if entered { end } else { end - 0.25 };
            column(&mut doc, [GF + x, centre], 20.0, 50.0, ColumnState::Stopped);
        }
        // The end beams stand on columns at their ends and where their two pieces meet.
        for [x, y] in [[4.087, 5.98], [4.085, 7.53], [13.480, 5.98], [13.481, 7.53]] {
            column(&mut doc, [GF + x, y], 30.0, 30.0, ColumnState::Stopped);
        }
        let specs: [([[f64; 2]; 2], f64); 9] = [
            ([[4.083, 9.03], [13.483, 9.03]], 60.0),
            ([[8.683, 9.03], [8.683, 7.38]], 70.0),
            ([[8.883, 9.03], [8.883, 7.63]], 70.0),
            ([[4.087, 5.98], [4.085, 7.53]], 70.0),
            ([[4.085, 7.53], [4.083, 9.1305]], 70.0),
            ([[13.480, 5.98], [13.481, 7.53]], 70.0),
            ([[13.481, 7.53], [13.483, 9.1305]], 70.0),
            ([[8.683, 7.38], [8.683, 3.03]], 70.0),
            ([[8.883, 7.38], [8.883, 3.03]], 70.0),
        ];
        let mut handles = vec![None; specs.len()];
        let order: Vec<usize> = if reverse { (0..specs.len()).rev().collect() } else { (0..specs.len()).collect() };
        for index in order {
            let ([from, to], depth) = specs[index];
            let at = |p: [f64; 2]| [GF + p[0], p[1]];
            handles[index] = Some(beam(&mut doc, &[at(from), at(to)], 20.0, depth, BeamKind::Dropped));
        }
        let pick = |index: usize| handles[index].expect("a beam");
        (analyzed(&doc), [pick(0), pick(1), pick(2)])
    }

    /// What a beam rests on, by kind, in order along the beam.
    fn kinds(conn: &Connections, handle: Handle) -> Vec<String> {
        let report = beam_report(conn, handle);
        rows(&report, "Support").into_iter().map(|row| row.split_whitespace().next().unwrap_or("").to_owned()).collect()
    }

    #[test]
    fn twin_beams_touching_side_by_side_read_alike_whether_their_columns_are_entered_or_touched_at_the_face() {
        let mut readings = Vec::new();
        for (reverse, entered) in [(false, true), (true, true), (false, false), (true, false)] {
            let (conn, [edge, first, second]) = twins_report(reverse, entered);
            let (a, b, carried) = (kinds(&conn, first), kinds(&conn, second), kinds(&conn, edge));
            // Each twin rests on the edge beam at its start and on its column at its end; neither carries the edge beam,
            // which the two end beams carry.
            assert_eq!(a, ["Beam", "Column"], "reverse {reverse}, entered {entered}");
            assert_eq!(b, ["Beam", "Column"], "reverse {reverse}, entered {entered}");
            assert_eq!(carried, ["Beam", "Beam"], "reverse {reverse}, entered {entered}");
            for twin in [first, second] {
                assert_eq!(rows(&beam_report(&conn, twin), "Span").len(), 1, "reverse {reverse}, entered {entered}");
            }
            readings.push((a, b, carried));
        }
        assert!(readings.windows(2).all(|pair| pair[0] == pair[1]), "{readings:?}");
    }

    /// An edge beam across the tips of two cantilevers, standing on nothing else: the cantilevers stand on their columns and
    /// carry it, whether they start inside their columns or are drawn from the columns' faces.
    #[test]
    fn an_edge_beam_on_two_cantilevers_reads_alike_whether_their_columns_are_entered_or_touched_at_the_face() {
        let mut readings = Vec::new();
        for entered in [true, false] {
            let mut doc = three_floors();
            let start = if entered { 1.0 } else { 1.15 };
            let mut tips = Vec::new();
            for x in [2.0, 8.0] {
                column(&mut doc, [GF + x, 1.0], 30.0, 30.0, ColumnState::Stopped);
                tips.push(beam(&mut doc, &[[GF + x, start], [GF + x, 3.0]], 25.0, 50.0, BeamKind::Dropped));
            }
            let edge = beam(&mut doc, &[[GF + 1.0, 3.0], [GF + 9.0, 3.0]], 25.0, 60.0, BeamKind::Dropped);
            let conn = analyzed(&doc);
            let reading = (kinds(&conn, tips[0]), kinds(&conn, tips[1]), kinds(&conn, edge));
            assert_eq!(reading, (vec!["Column".to_owned()], vec!["Column".to_owned()], vec!["Beam".to_owned(), "Beam".to_owned()]), "entered {entered}");
            readings.push(reading);
        }
        assert_eq!(readings[0], readings[1]);
    }

    #[test]
    fn a_beam_with_nothing_under_it_is_reported() {
        let mut doc = three_floors();
        let handle = beam(&mut doc, &[[GF + 1.0, 1.0], [GF + 6.0, 1.0]], 25.0, 60.0, BeamKind::Dropped);
        let conn = analyzed(&doc);
        let report = beam_report(&conn, handle);
        assert!(rows(&report, "Support").is_empty());
        assert_eq!(report.issues.len(), 1, "{:?}", report.issues);
        assert!(report.issues[0].contains("supports this beam"), "{:?}", report.issues);
    }

    #[test]
    fn a_wide_beam_whose_axis_passes_ten_centimetres_outside_a_column_is_carried_by_its_body() {
        let mut doc = three_floors();
        // Columns 30x30 on y = 1.0 at x = 1 and 3, and one on the beam's axis at x = 6. The beam is 50 cm wide along
        // y = 1.25: its axis runs 10 cm outside the north faces (y = 1.15) of the first two and its body 15 cm into
        // them. It ends beside the first, passes beside the second and ends in the third.
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 3.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 6.0, 1.25], 30.0, 30.0, ColumnState::Stopped);
        let handle = beam(&mut doc, &[[GF + 0.85, 1.25], [GF + 6.0, 1.25]], 50.0, 60.0, BeamKind::Dropped);
        // A beam whose body reaches only 4 cm into a column grazes it: it is not carried there.
        column(&mut doc, [GF + 10.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let graze = beam(&mut doc, &[[GF + 9.85, 1.26], [GF + 12.0, 1.26]], 30.0, 60.0, BeamKind::Dropped);
        let conn = analyzed(&doc);

        let report = beam_report(&conn, handle);
        let supports = rows(&report, "Support");
        assert_eq!(supports.len(), 3, "{supports:?}");
        for (text, at) in supports.iter().zip(["0.15 m", "2.15 m", "5.15 m"]) {
            assert!(text.starts_with("Column") && text.ends_with(at), "{text} at {at}");
        }
        // Clear spans run between the faces the body meets: 0.30 to 2.00 and 2.30 to 5.00.
        assert_eq!(
            rows(&report, "Span"),
            ["1: 2.00 m centre to centre, 1.70 m clear", "2: 3.00 m centre to centre, 2.70 m clear"]
        );
        assert!(rows(&report, "Overhang").is_empty(), "{:?}", rows(&report, "Overhang"));
        assert!(report.issues.is_empty(), "{:?}", report.issues);

        // The first column knows the beam ends there, the second that it passes; both joints take its depth.
        let first = column_report(&conn, GF + 1.0, 1.0);
        let beams = rows(&first, "Beam");
        assert!(beams.len() == 1 && beams[0].ends_with("ends here"), "{beams:?}");
        let second = column_report(&conn, GF + 3.0, 1.0);
        let beams = rows(&second, "Beam");
        assert!(beams.len() == 1 && beams[0].ends_with("passes through"), "{beams:?}");
        for x in [1.0, 3.0] {
            assert_eq!(column_at(&conn, GF + x, 1.0).joint_cm, Some(60.0));
        }
        // It leaves the first column through one face and the second through two, 25 cm off their centres.
        for (x, faces) in [(1.0, 1), (3.0, 2)] {
            let joint = conn.joint_of(column_at(&conn, GF + x, 1.0));
            let held: Vec<&JointBeam> = [&joint.left, &joint.right, &joint.near, &joint.far]
                .into_iter()
                .filter_map(|face| face.beam.as_ref())
                .collect();
            assert_eq!(held.len(), faces, "{joint:?}");
            for beam in held {
                assert!(beam.offset_cm[0].abs() < 1.0e-6 && (beam.offset_cm[1] - 25.0).abs() < 1.0e-6, "{joint:?}");
            }
            assert!(joint.unplaced.is_empty(), "{joint:?}");
        }

        assert!(rows(&beam_report(&conn, graze), "Support").is_empty());
        assert!(column_at(&conn, GF + 10.0, 1.0).beams.is_empty());
    }

    #[test]
    fn a_beam_end_half_in_a_column_and_half_in_its_girder_is_one_station() {
        let mut doc = three_floors();
        // A girder 30 wide between columns at x = 1 and x = 7 on y = 5. A beam 25 wide comes down to it from a column
        // at y = 9 along the first column's east face (x = 1.15): half its end is in the column, half in the girder.
        column(&mut doc, [GF + 1.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 7.0, 5.0], 30.0, 30.0, ColumnState::Stopped);
        beam(&mut doc, &[[GF + 1.0, 5.0], [GF + 7.0, 5.0]], 30.0, 70.0, BeamKind::Dropped);
        column(&mut doc, [GF + 1.15, 9.0], 30.0, 30.0, ColumnState::Stopped);
        let handle = beam(&mut doc, &[[GF + 1.15, 9.0], [GF + 1.15, 5.0]], 25.0, 50.0, BeamKind::Dropped);
        let conn = analyzed(&doc);

        let report = beam_report(&conn, handle);
        let supports = rows(&report, "Support");
        assert_eq!(supports.len(), 2, "{supports:?}");
        assert!(supports[0].starts_with("Column") && supports[0].ends_with("at 0.00 m"), "{supports:?}");
        assert!(
            supports[1].starts_with("Column") && supports[1].contains(" and Beam ") && supports[1].ends_with("at 4.00 m"),
            "{supports:?}"
        );
        // One span, to the first face the axis meets at its end (y = 5.15): no span of no length between the two.
        assert_eq!(rows(&report, "Span"), ["1: 4.00 m centre to centre, 3.70 m clear"]);
        assert!(rows(&report, "Overhang").is_empty(), "{:?}", rows(&report, "Overhang"));
        assert!(report.issues.is_empty(), "{:?}", report.issues);
    }

    #[test]
    fn a_slab_knows_the_slab_beside_it_the_drop_to_it_and_what_stands_on_the_edge() {
        let mut doc = three_floors();
        // A and B share x = 4 with a beam on it; B is sunk 10 cm.
        let a = slab(&mut doc, &rectangle(0.0, 1.0, 4.0, 5.0), 12.0);
        let b = sunk(&mut doc, &rectangle(4.0, 1.0, 8.0, 5.0), 12.0, -10.0);
        beam(&mut doc, &[[4.0, 1.0], [4.0, 5.0]], 25.0, 50.0, BeamKind::Dropped);
        // C stands 1.5 m from B and 1.5 m from E: it has no neighbour.
        let c = slab(&mut doc, &rectangle(9.5, 1.0, 11.0, 5.0), 12.0);
        // E and F are 25 cm apart with a beam body between them.
        let e = slab(&mut doc, &rectangle(12.5, 1.0, 15.875, 5.0), 12.0);
        let f = sunk(&mut doc, &rectangle(16.125, 1.0, 19.5, 5.0), 12.0, -3.0);
        beam(&mut doc, &[[16.0, 1.0], [16.0, 5.0]], 25.0, 50.0, BeamKind::Dropped);
        let conn = analyzed(&doc);

        let report_a = conn.report(a).expect("a slab report");
        let neighbours = rows(&report_a, "Neighbour");
        assert_eq!(neighbours.len(), 1, "{neighbours:?}");
        assert!(neighbours[0].contains("4.00 m shared"), "{neighbours:?}");
        assert!(neighbours[0].contains("drop 10 cm (that slab is lower)"), "{neighbours:?}");
        assert!(neighbours[0].contains("on the edge: beam"), "{neighbours:?}");

        let report_b = conn.report(b).expect("a slab report");
        let neighbours = rows(&report_b, "Neighbour");
        assert_eq!(neighbours.len(), 1, "{neighbours:?}");
        assert!(neighbours[0].contains("drop 10 cm (this slab is lower)"), "{neighbours:?}");

        let report_c = conn.report(c).expect("a slab report");
        assert_eq!(rows(&report_c, "Neighbours"), ["none share an edge"]);

        let report_e = conn.report(e).expect("a slab report");
        let neighbours = rows(&report_e, "Neighbour");
        assert_eq!(neighbours.len(), 1, "a beam body between two slabs joins them: {neighbours:?}");
        assert!(neighbours[0].contains("3.88 m shared") || neighbours[0].contains("4.00 m shared"), "{neighbours:?}");
        assert!(neighbours[0].contains("drop 3 cm"), "{neighbours:?}");
        assert!(neighbours[0].contains("on the edge: beam"), "{neighbours:?}");
        let report_f = conn.report(f).expect("a slab report");
        assert_eq!(rows(&report_f, "Neighbour").len(), 1);
    }

    #[test]
    fn two_slabs_with_no_beam_between_them_and_a_gap_are_not_neighbours() {
        let mut doc = three_floors();
        let a = slab(&mut doc, &rectangle(0.0, 1.0, 4.0, 5.0), 12.0);
        slab(&mut doc, &rectangle(4.4, 1.0, 8.0, 5.0), 12.0);
        let conn = analyzed(&doc);
        let report = conn.report(a).expect("a slab report");
        assert_eq!(rows(&report, "Neighbours"), ["none share an edge"]);
    }

    #[test]
    fn with_no_floors_defined_the_whole_drawing_is_one_unnamed_floor() {
        let mut doc = metre_doc();
        column(&mut doc, [1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [500.0, -300.0], 30.0, 30.0, ColumnState::Continuous);
        let handle = beam(&mut doc, &[[1.0, 1.0], [6.0, 1.0]], 25.0, 60.0, BeamKind::Dropped);
        let a = slab(&mut doc, &rectangle(0.0, 2.0, 4.0, 6.0), 12.0);
        sunk(&mut doc, &rectangle(4.0, 2.0, 8.0, 6.0), 12.0, -8.0);
        let conn = analyzed(&doc);
        assert!(!conn.floors_defined());
        assert!(conn.floor_rows().is_empty());
        assert!(conn.outside().is_empty(), "no element is outside the one floor");

        let report = column_report(&conn, 1.0, 1.0);
        assert_eq!(report.floor.as_deref(), Some("Plan"));
        assert_eq!(rows(&report, "Floor"), ["No floors defined: the whole drawing is one floor"]);
        assert_eq!(steps(&report), ["Plan"], "no footing is claimed without floors");
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert_eq!(rows(&report, "Beam").len(), 1);
        // Both columns are far apart yet in the same floor, and neither is stacked.
        assert_eq!(steps(&column_report(&conn, 500.0, -300.0)), ["Plan"]);

        let beam_report = conn.report(handle).expect("a beam report");
        assert_eq!(rows(&beam_report, "Support").len(), 1);

        let slab_report = conn.report(a).expect("a slab report");
        let neighbours = rows(&slab_report, "Neighbour");
        assert_eq!(neighbours.len(), 1, "{neighbours:?}");
        assert!(neighbours[0].contains("drop 8 cm"), "{neighbours:?}");
        assert!(neighbours[0].contains("nothing on the edge"), "{neighbours:?}");
        assert!(neighbours[0].contains("from the floor top"), "no level is invented: {neighbours:?}");
    }

    #[test]
    fn an_element_outside_every_floor_is_listed_and_connected_to_nothing() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [200.0, 100.0], 30.0, 30.0, ColumnState::Continuous);
        let conn = analyzed(&doc);
        let outside = conn.outside();
        assert_eq!(outside.len(), 1, "{outside:?}");
        assert_eq!(outside[0].0, "Column");
        let report = column_report(&conn, 200.0, 100.0);
        assert_eq!(report.floor, None);
        assert_eq!(rows(&report, "Floor"), ["Outside every floor boundary"]);
        assert!(report.stack.is_empty());
        assert!(
            conn.notes.iter().any(|note| note.contains("outside every floor boundary")),
            "{:?}",
            conn.notes
        );
        assert_eq!(steps(&column_report(&conn, GF + 1.0, 1.0)), ["Footing", "GF"]);
    }

    #[test]
    fn a_rotated_column_goes_on_like_a_continuous_one() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Rotated);
        column(&mut doc, [F1 + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let conn = analyzed(&doc);
        let report = column_report(&conn, GF + 1.0, 1.0);
        assert_eq!(steps(&report), ["Footing", "GF", "1F"]);
        assert!(report.issues.is_empty(), "{:?}", report.issues);
    }

    #[test]
    fn the_founding_level_is_reported_when_the_table_has_none() {
        let mut doc = with_floors(None);
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        let conn = analyzed(&doc);
        assert_eq!(conn.founding(), None);
        assert!(
            conn.notes.iter().any(|note| note.contains("founding level is not set")),
            "{:?}",
            conn.notes
        );
        let report = column_report(&conn, GF + 1.0, 1.0);
        assert!(report.lines.join("\n").contains("founding level not set"));
    }

    /// A footing of 200 x 200 x 50 cm (PC 10 cm thick, projecting 10 cm) centred on `centre`, with its own founding
    /// level when given.
    fn footing_at(doc: &mut CadDocument, centre: [f64; 2], name: &str, founding_m: Option<f64>) -> Handle {
        footing_with(doc, centre, name, founding_m, None)
    }

    /// A 2 m square footing, 50 cm deep, with its reinforcement `bars`.
    fn footing_with(
        doc: &mut CadDocument,
        centre: [f64; 2],
        name: &str,
        founding_m: Option<f64>,
        bars: Option<crate::structural::record::FootingBars>,
    ) -> Handle {
        let handle = crate::structural::model::test_support::polyline(
            doc,
            &rectangle(centre[0] - 1.0, centre[1] - 1.0, centre[0] + 1.0, centre[1] + 1.0),
            true,
        );
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Footing {
                width_cm: 200.0,
                length_cm: 200.0,
                depth_cm: 50.0,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: name.to_owned(),
                founding_m,
                bars,
                polygon: None,
            }),
        );
        handle
    }

    #[test]
    fn a_column_stands_on_the_top_of_its_footing_which_is_the_founding_level() {
        // Founding -1.50 (the top of the footing), depth 0.50, PC 0.10: T.O.F -1.50, B.O.F -2.00.
        let mut doc = three_floors();
        for x in [GF, F1, ROOF] {
            column(&mut doc, [x + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        }
        let handle = footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        let report = column_report(&conn, F1 + 1.0, 1.0);
        assert_eq!(steps(&report), ["Footing F1", "GF", "1F", "Roof"], "the stack shows the footing by name");
        let step = &report.stack[0];
        assert!(step.footing);
        assert_eq!(step.footing_name.as_deref(), Some("F1"));
        assert_eq!(step.footing_depth_cm, Some(50.0));
        assert_eq!(step.level, Some(-1.5), "the footing step holds the founding level, the top of the footing");
        assert!((step.footing_bottom.expect("a bottom") - -2.0).abs() < 1.0e-9, "{:?}", step.footing_bottom);
        let ground = report.stack.iter().find(|step| step.label == "GF").expect("GF");
        assert!((ground.bottom.expect("a bottom") - -1.5).abs() < 1.0e-9, "{:?}", ground.bottom);
        let text = report.lines.join("\n");
        assert!(text.contains("-1.50 to +3.50"), "the column's bottom is the footing's top: {text}");
        assert!(text.contains("Footing F1  200 x 200 x 50 cm, T.O.F -1.50, B.O.F -2.00"), "{text}");
        assert_eq!(rows(&report, "Footing").len(), 1);
        let facts = conn.column_facts();
        let lowest = facts.iter().find(|fact| fact.floor == Some(0)).expect("the ground column");
        assert_eq!(lowest.footing.as_deref(), Some(tag(handle).as_str()));
        assert!((lowest.bottom_m.expect("a bottom") - -1.5).abs() < 1.0e-9);
        assert!(lowest.on_footing);
        // The upper columns of the stack know the footing too (it is the stack's), and stand on the floor below.
        assert!(facts.iter().all(|fact| fact.footing.as_deref() == Some(tag(handle).as_str())));
        assert!(report.issues.is_empty(), "{:?}", report.issues);
        assert!(conn.notes.is_empty(), "{:?}", conn.notes);
    }

    /// Three floors side by side as `three_floors`, and the foundations plan drawn apart on its own base point (100, 0),
    /// founding -1.50.
    fn with_foundation() -> CadDocument {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        floors::write(
            &mut doc,
            &Floors {
                founding: Some(-1.5),
                neck_top: None,
                foundation: Some(floors::Sheet { base: [100.0, 0.0], min: [99.0, -1.0], max: [120.0, 12.0] }),
                floors: vec![
                    floor("GF", 3.5, 3.5, GF, GF + 20.0),
                    floor("1F", 6.7, 3.2, F1, F1 + 20.0),
                    floor("Roof", 9.9, 3.2, ROOF, ROOF + 20.0),
                ],
            },
        )
        .expect("the table is stored");
        doc
    }

    #[test]
    fn a_footing_on_the_foundations_plan_carries_the_lowest_floors_column_through_the_base_points() {
        let mut doc = with_foundation();
        // Columns of the stack at (1, 1) on each floor's own plan; the footing is drawn on the foundations plan at
        // (101, 1): base point 100 plus the same (1, 1). Its drawing coordinates are 100 m from the column's.
        let ground = [GF + 1.0, 1.0];
        column(&mut doc, ground, 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [F1 + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [ROOF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        let handle = footing_at(&mut doc, [101.0, 1.0], "F1", None);
        // A footing on the plan that stands over no column, and a planted column's place over a third.
        footing_at(&mut doc, [110.0, 6.0], "F2", None);
        let conn = analyzed(&doc);

        let details = conn.footing_details();
        let (facts, carried, centre, _) = details.iter().find(|(facts, ..)| facts.handle == tag(handle)).expect("F1");
        assert_eq!(carried.len(), 1, "the lowest floor's column is carried: {carried:?}");
        assert_eq!(conn.columns[carried[0]].floor, Some(0));
        assert_eq!(*centre, [101.0, 1.0], "the footing's place on the sheet stays the drawing's");
        // Both are measured from their own base point, so the column stands at the footing's centre.
        assert!((facts.centre_m[0] - 1.0).abs() < 1.0e-9 && (facts.centre_m[1] - 1.0).abs() < 1.0e-9, "{:?}", facts.centre_m);
        let columns = conn.column_facts();
        let lowest = columns.iter().find(|fact| fact.floor == Some(0)).expect("the ground column");
        assert!(
            (lowest.centre_m[0] - facts.centre_m[0]).abs() < 1.0e-9 && (lowest.centre_m[1] - facts.centre_m[1]).abs() < 1.0e-9,
            "{:?} vs {:?}",
            lowest.centre_m,
            facts.centre_m
        );
        let (_, offset) = crate::structural::foot_detail::in_frame(lowest, facts);
        assert!(offset[0].abs() < 1.0e-6 && offset[1].abs() < 1.0e-6, "the column is at the footing's centre: {offset:?}");
        assert_eq!(lowest.footing.as_deref(), Some(tag(handle).as_str()));
        assert!(columns.iter().all(|fact| fact.footing.as_deref() == Some(tag(handle).as_str())), "the whole stack is on it");
        assert!((lowest.bottom_m.expect("a bottom") - -1.5).abs() < 1.0e-9, "{:?}", lowest.bottom_m);
        // The palette picture puts the column's outline at the middle of the footing.
        let node = conn.footings.iter().find(|node| node.handle == handle).expect("the footing");
        let plan = conn.footing_plan(node).expect("a plan");
        let middle: Vec<f64> = plan.columns[0].iter().map(|corner| corner[0]).collect();
        assert!(middle.iter().all(|x| x.abs() <= 15.0 + 1.0e-6) && middle.iter().any(|x| *x > 14.0), "{middle:?}");
        // The footing over no column gets the existing note, and is not read as carrying the one at (1, 1).
        assert!(
            conn.notes.iter().any(|note| note.starts_with("Footing F2") && note.contains("carries no column")),
            "{:?}",
            conn.notes
        );
        let other = details.iter().find(|(facts, ..)| facts.name == "F2").expect("F2");
        assert!(other.1.is_empty());
        assert!(conn.outside().is_empty(), "{:?}", conn.outside());
    }

    #[test]
    fn a_ground_column_a_few_centimetres_off_a_footing_names_that_footing() {
        // The footing F1 is 2 m square at (101, 1): its edge is at x 102. The column at x 102.1 stands 10 cm past it, so the
        // note names the footing and the distance; the column at (110, 6), far from every footing, is told without one.
        let mut doc = with_foundation();
        column(&mut doc, [GF + 2.1, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [GF + 10.0, 6.0], 30.0, 30.0, ColumnState::Continuous);
        footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        let told: Vec<&String> = conn.notes.iter().filter(|note| note.contains("stands on no footing")).collect();
        assert_eq!(told.len(), 2, "{:?}", conn.notes);
        let near: Vec<&&String> = told.iter().filter(|note| note.contains("The nearest footing")).collect();
        assert_eq!(near.len(), 1, "{told:?}");
        assert!(near[0].contains("F1") && near[0].contains("ends 10.0 cm from the centre"), "{near:?}");
        // The column sheet reads the same fact: the nearest footing and its distance, only for the column that has one near.
        let facts = conn.column_facts();
        let hints: Vec<_> = facts.iter().filter_map(|fact| fact.near_footing.as_ref()).collect();
        assert_eq!(hints.len(), 1, "{hints:?}");
        assert_eq!(hints[0].0, "F1");
        assert!((hints[0].1 - 10.0).abs() < 0.01, "{hints:?}");
    }

    #[test]
    fn a_ground_column_over_no_footing_gets_one_issue_line_and_one_with_many() {
        // The foundations plan holds a footing under the column at (1, 1) only; the ground column at (10, 6) stands on none
        // and says so once. Columns of the upper floors stand on the floor below, never on a footing, and are not told.
        let mut doc = with_foundation();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [GF + 10.0, 6.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [F1 + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        footing_at(&mut doc, [101.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        let told: Vec<&String> = conn.notes.iter().filter(|note| note.contains("stands on no footing")).collect();
        assert_eq!(told.len(), 1, "{:?}", conn.notes);
        assert!(told[0].contains("no footing outline holds its centre"), "{told:?}");
        // A planted column is no ground column: nothing is expected under it.
        let mut planted = with_foundation();
        column(&mut planted, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Planted);
        footing_at(&mut planted, [110.0, 6.0], "F1", None);
        assert!(analyzed(&planted).notes.iter().all(|note| !note.contains("stands on no footing")));
        // More than the limit: one line with the count and the first.
        let mut many = with_foundation();
        for index in 0..8 {
            column(&mut many, [GF + 1.0 + 2.0 * index as f64, 1.0], 30.0, 30.0, ColumnState::Continuous);
        }
        let conn = analyzed(&many);
        let lines: Vec<&String> = conn.notes.iter().filter(|note| note.contains("stand on no footing")).collect();
        assert_eq!(lines.len(), 1, "{:?}", conn.notes);
        assert!(lines[0].starts_with("8 columns of GF stand on no footing"), "{lines:?}");
        // Neither footings nor a foundations plan: nothing is expected yet and nothing is said.
        let mut none = three_floors();
        column(&mut none, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        assert!(analyzed(&none).notes.iter().all(|note| !note.contains("no footing")));
    }

    #[test]
    fn a_footing_outside_the_foundations_plan_keeps_the_drawing_coordinates() {
        let mut doc = with_foundation();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        // Drawn over the column in its own floor's plan, not on the foundations plan.
        let handle = footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        let details = conn.footing_details();
        let (facts, carried, ..) = details.iter().find(|(facts, ..)| facts.handle == tag(handle)).expect("F1");
        assert_eq!(carried.len(), 1);
        assert_eq!(facts.centre_m, [1.0, 1.0]);
        // And a footing on the foundations plan at the drawing's own (1, 1) place does not carry the column.
        let mut doc = with_foundation();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        footing_at(&mut doc, [101.0, 5.0], "F3", None);
        let conn = analyzed(&doc);
        assert!(conn.footing_details()[0].1.is_empty());
    }

    #[test]
    fn a_tie_beam_knows_the_side_offset_pass_flag_and_level_where_it_enters_a_footing() {
        let mut doc = with_foundation();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        // F1 is 2 x 2 m at (101, 1): x 100 to 102, y 0 to 2, founding -1.50, 50 deep: B.O.F -2.00.
        let handle = footing_at(&mut doc, [101.0, 1.0], "F1", None);
        // A 30 x 60 tie beam coming from the west along y = 1.25 and ending inside the footing: Left, 25 cm toward +L.
        let ends = beam(&mut doc, &[[97.0, 1.25], [101.0, 1.25]], 30.0, 60.0, BeamKind::Strap);
        // A 30 x 80 one along y = 0.5 straight through: Left and Right at 50 cm toward -L.
        let passes = beam(&mut doc, &[[97.0, 0.5], [105.0, 0.5]], 30.0, 80.0, BeamKind::Strap);
        // One coming from the north along x = 100.5 ending inside: Top, 50 cm toward -B.
        let north = beam(&mut doc, &[[100.5, 6.0], [100.5, 1.5]], 30.0, 60.0, BeamKind::Strap);
        // A beam whose body only grazes the north edge by 3 cm does not enter; nor does a beam that is not a Strap.
        let graze = beam(&mut doc, &[[97.0, 2.12], [105.0, 2.12]], 30.0, 60.0, BeamKind::Strap);
        beam(&mut doc, &[[98.0, 1.6], [101.0, 1.6]], 30.0, 60.0, BeamKind::Dropped);
        // A tie beam on the foundations plan far from every footing.
        let stray = beam(&mut doc, &[[112.0, 9.0], [116.0, 9.0]], 30.0, 60.0, BeamKind::Strap);
        let conn = analyzed(&doc);

        let details = conn.footing_details();
        let (_, _, _, ties) = details.iter().find(|(facts, ..)| facts.handle == tag(handle)).expect("F1");
        let of = |beam: Handle| -> Vec<&FootingTie> { ties.iter().filter(|tie| tie.handle == tag(beam)).collect() };
        let [tie] = of(ends)[..] else { panic!("the first tie beam enters once: {ties:?}") };
        assert_eq!((tie.side, tie.ends), (0, true), "{tie:?}");
        assert!((tie.offset_cm - 25.0).abs() < 0.11, "{tie:?}");
        assert_eq!((tie.width_cm, tie.depth_cm), (30.0, 60.0));
        // The level is the footing's underside (not ruled by the engineer) and its depth above it.
        assert!((tie.bottom_m.expect("a level") - -2.0).abs() < 1.0e-9 && (tie.top_m.expect("a level") - -1.4).abs() < 1.0e-9, "{tie:?}");
        let through = of(passes);
        assert_eq!(through.len(), 2, "{ties:?}");
        let mut sides: Vec<usize> = through.iter().map(|tie| tie.side).collect();
        sides.sort();
        assert_eq!(sides, [0, 1]);
        assert!(through.iter().all(|tie| !tie.ends && (tie.offset_cm + 50.0).abs() < 0.11 && tie.depth_cm == 80.0), "{through:?}");
        let [top] = of(north)[..] else { panic!("the third tie beam enters once: {ties:?}") };
        assert_eq!((top.side, top.ends), (3, true), "{top:?}");
        assert!((top.offset_cm + 50.0).abs() < 0.11, "{top:?}");
        assert!(of(graze).is_empty(), "a graze does not enter: {ties:?}");
        assert_eq!(ties.len(), 4, "only the three Strap beams that enter: {ties:?}");
        // The stray tie beam is noted, and no tie beam of the foundations plan is outside every floor.
        assert!(
            conn.notes.iter().any(|note| note.contains(&tag(stray)) && note.contains("enters no footing")),
            "{:?}",
            conn.notes
        );
        assert!(
            conn.notes.iter().any(|note| note.contains(&tag(graze)) && note.contains("enters no footing")),
            "a grazing tie beam meets no footing: {:?}",
            conn.notes
        );
        assert!(!conn.notes.iter().any(|note| note.contains(&tag(ends)) && note.contains("enters no footing")));
        // Only the beam that is not a Strap is outside every floor.
        assert_eq!(conn.outside().len(), 1, "{:?}", conn.outside());
        let report = beam_report(&conn, stray);
        assert_eq!(rows(&report, "Floor"), ["On the foundations plan"]);
        // The foundations plan's tie beams take part in no floor's column joint.
        assert!(conn.columns.iter().all(|column| column.beams.is_empty()));
    }

    /// Tie beams of an L footing (a 3.0 x 2.0 m box about (102, 2): x 100.5 to 103.5, y 1 to 3; lower arm y 1 to 2, upper
    /// arm x 100.5 to 102, y 2 to 3; the notch is x above 102 and y above 2): one from the west along y = 1.5 meets the
    /// lower arm's west face (Left, 150 cm from the centre, 50 cm toward -L); one from the east along y = 2.5 crosses the
    /// notch and meets the upper arm's east face at x = 102, the step of the outline (Right, 0 cm from the centre, 50 cm
    /// toward +L); one from the north along x = 101 meets the top (Top, 100 cm out, 100 cm toward -B). Drafting: no
    /// clause of ACI 318-25 or ECP 203-2025 applies.
    #[test]
    fn a_tie_beam_meets_an_l_footing_where_its_body_leaves_the_concrete() {
        let mut doc = with_foundation();
        let world = [[100.5, 1.0], [103.5, 1.0], [103.5, 2.0], [102.0, 2.0], [102.0, 3.0], [100.5, 3.0]];
        let handle = polygon_footing(&mut doc, &world, "F1", None);
        let west = beam(&mut doc, &[[97.0, 1.5], [101.0, 1.5]], 30.0, 60.0, BeamKind::Strap);
        let east = beam(&mut doc, &[[107.0, 2.5], [101.0, 2.5]], 30.0, 60.0, BeamKind::Strap);
        let north = beam(&mut doc, &[[101.0, 7.0], [101.0, 2.6]], 30.0, 60.0, BeamKind::Strap);
        // One that runs along the notch without touching the concrete does not enter.
        let beside = beam(&mut doc, &[[107.0, 2.5], [103.0, 2.5]], 30.0, 60.0, BeamKind::Strap);
        let conn = analyzed(&doc);
        let details = conn.footing_details();
        let (facts, _, _, ties) = details.iter().find(|(facts, ..)| facts.handle == tag(handle)).expect("the L");
        assert_eq!(facts.polygon_cm.as_ref().map(Vec::len), Some(6));
        let of = |beam: Handle| -> Vec<&FootingTie> { ties.iter().filter(|tie| tie.handle == tag(beam)).collect() };
        let [left] = of(west)[..] else { panic!("the west beam enters once: {ties:?}") };
        assert_eq!((left.side, left.ends), (0, true), "{left:?}");
        assert!((left.offset_cm + 50.0).abs() < 0.11 && left.face_cm == Some(150.0), "{left:?}");
        let [right] = of(east)[..] else { panic!("the east beam enters once: {ties:?}") };
        assert_eq!((right.side, right.ends), (1, true), "{right:?}");
        assert!((right.offset_cm - 50.0).abs() < 0.11 && right.face_cm == Some(0.0), "{right:?}");
        let [top] = of(north)[..] else { panic!("the north beam enters once: {ties:?}") };
        assert_eq!((top.side, top.ends), (3, true), "{top:?}");
        assert!((top.offset_cm + 100.0).abs() < 0.11 && top.face_cm == Some(100.0), "{top:?}");
        assert!(of(beside).is_empty(), "{ties:?}");
        assert_eq!(ties.len(), 3, "{ties:?}");
    }

    #[test]
    fn the_footing_detail_carries_the_first_footings_tie_beams_and_says_when_the_type_differs() {
        use crate::structural::col_schedule::Code;
        use crate::structural::foot_detail;
        let mut doc = with_foundation();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        column(&mut doc, [GF + 8.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        footing_at(&mut doc, [101.0, 1.0], "F1", None);
        footing_at(&mut doc, [108.0, 1.0], "F1", None);
        // One tie beam enters the first footing only.
        beam(&mut doc, &[[97.0, 1.25], [101.0, 1.25]], 30.0, 60.0, BeamKind::Strap);
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        assert_eq!(detail.types.len(), 1);
        let footing = &detail.types[0];
        let [tie] = &footing.tie_beams[..] else { panic!("{:?}", footing.tie_beams) };
        assert_eq!((tie.side, tie.ends, tie.width_mm, tie.depth_mm), ("Left", true, 300.0, 600.0), "{tie:?}");
        assert!((tie.offset_mm - 250.0).abs() < 1.1, "{tie:?}");
        let note = footing.tie_note.as_deref().expect("the one note");
        assert!(note.contains("other tie beams"), "{note}");
        assert!(footing.notes.iter().any(|line| line == note));
        // The same tie beam entering the second footing alike: the types agree and there is no note.
        beam(&mut doc, &[[104.0, 1.25], [108.0, 1.25]], 30.0, 60.0, BeamKind::Strap);
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        assert_eq!(detail.types[0].tie_beams.len(), 1);
        assert!(detail.types[0].tie_note.is_none(), "{:?}", detail.types[0].tie_note);
    }

    #[test]
    fn a_tie_beam_drawn_by_hand_over_a_footing_in_a_floors_plan_enters_it_too() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Continuous);
        let handle = footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let tie = beam(&mut doc, &[[GF + 1.0, 1.0], [GF + 6.0, 1.0]], 30.0, 70.0, BeamKind::Strap);
        let conn = analyzed(&doc);
        let details = conn.footing_details();
        let (_, _, _, ties) = details.iter().find(|(facts, ..)| facts.handle == tag(handle)).expect("F1");
        let [found] = &ties[..] else { panic!("{ties:?}") };
        assert_eq!((found.handle.as_str(), found.side, found.ends), (tag(tie).as_str(), 1, true), "{found:?}");
        assert!(found.offset_cm.abs() < 0.11);
        // A tie beam in a floor's plan is treated as before: it has a floor and is not a foundations-plan beam.
        assert!(conn.notes.iter().all(|note| !note.contains("enters no footing")), "{:?}", conn.notes);
    }

    #[test]
    fn a_footing_with_its_own_founding_level_does_not_take_the_projects() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        footing_at(&mut doc, [GF + 1.0, 1.0], "F2", Some(-2.0));
        let conn = analyzed(&doc);
        let facts = conn.footing_facts();
        assert_eq!(facts.len(), 1);
        let fact = &facts[0];
        assert!((fact.top_m.expect("T.O.F") - -2.0).abs() < 1.0e-9);
        assert!((fact.bottom_m.expect("B.O.F") - -2.5).abs() < 1.0e-9);
        assert!((fact.pc_bottom_m.expect("PC bottom") - -2.6).abs() < 1.0e-9);
        assert_eq!((fact.width_cm, fact.length_cm, fact.depth_cm), (200.0, 200.0, 50.0));
        assert_eq!(fact.centre_m, [1.0, 1.0], "from the base point of the floor of its column");
        assert_eq!(conn.column_facts()[0].bottom_m, Some(fact.top_m.expect("T.O.F")));
    }

    #[test]
    fn a_column_without_a_footing_stays_on_the_founding_level_as_before() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        // A footing elsewhere does not carry it.
        footing_at(&mut doc, [GF + 10.0, 10.0], "F1", None);
        let conn = analyzed(&doc);
        let facts = conn.column_facts();
        assert_eq!(facts[0].footing, None);
        assert_eq!(facts[0].bottom_m, Some(-1.5));
        assert!(conn.footing_facts().is_empty(), "a footing that carries nothing is not a fact");
        assert!(
            conn.notes.iter().any(|note| note.contains("Footing F1") && note.contains("carries no column")),
            "{:?}",
            conn.notes
        );
        let report = column_report(&conn, GF + 1.0, 1.0);
        assert_eq!(steps(&report), ["Footing", "GF"]);
        assert_eq!(report.stack[0].footing_name, None);
    }

    #[test]
    fn a_footing_with_no_founding_level_anywhere_leaves_the_bottom_unknown_and_says_so() {
        let mut doc = with_floors(None);
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        assert_eq!(conn.column_facts()[0].bottom_m, None);
        assert!(
            conn.notes.iter().any(|note| note.contains("Footing F1: the founding level is not set")),
            "{:?}",
            conn.notes
        );
        let report = column_report(&conn, GF + 1.0, 1.0);
        assert!(report.lines.join("\n").contains("founding level not set"));
    }

    #[test]
    fn a_stack_in_two_footings_keeps_the_first_and_is_reported() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        footing_at(&mut doc, [GF + 1.5, 1.0], "F2", Some(-3.0));
        let conn = analyzed(&doc);
        assert!(
            conn.notes.iter().any(|note| note.contains("stands in two footings")),
            "{:?}",
            conn.notes
        );
        let fact = &conn.column_facts()[0];
        assert!((fact.bottom_m.expect("a bottom") - -1.5).abs() < 1.0e-9, "the first footing is kept");
        assert_eq!(conn.footing_facts().len(), 1);
    }

    #[test]
    fn a_footing_under_a_planted_column_is_not_used_for_its_bottom() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [F1 + 5.0, 5.0], 30.0, 30.0, ColumnState::Planted);
        footing_at(&mut doc, [F1 + 5.0, 5.0], "F9", None);
        let conn = analyzed(&doc);
        assert!(
            conn.notes.iter().any(|note| note.contains("Footing F9") && note.contains("does not start on a footing")),
            "{:?}",
            conn.notes
        );
        assert!(conn.footing_facts().is_empty());
    }

    #[test]
    fn footings_of_one_name_and_different_sizes_are_reported() {
        let mut doc = three_floors();
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        column(&mut doc, [GF + 10.0, 1.0], 30.0, 30.0, ColumnState::Stopped);
        footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let other = crate::structural::model::test_support::polyline(
            &mut doc,
            &rectangle(GF + 8.0, 0.0, GF + 12.0, 2.0),
            true,
        );
        place(
            &mut doc,
            other,
            &StructRecord::Object(StructKind::Footing {
                width_cm: 400.0,
                length_cm: 200.0,
                depth_cm: 60.0,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: "F1".to_owned(),
                founding_m: None,
                bars: None,
                polygon: None,
            }),
        );
        let conn = analyzed(&doc);
        assert!(
            conn.notes.iter().any(|note| note.contains("Footings named F1 differ in size")),
            "{:?}",
            conn.notes
        );
        assert_eq!(conn.footing_facts().len(), 2);
    }

    #[test]
    fn a_floor_whose_height_does_not_match_its_levels_is_noted_not_guessed() {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        floors::write(
            &mut doc,
            &Floors {
                founding: Some(0.0),
                neck_top: None,
                foundation: None,
                floors: vec![floor("GF", 3.0, 3.0, 0.0, 20.0), floor("1F", 7.0, 3.0, 30.0, 50.0)],
            },
        )
        .expect("the table is stored");
        let conn = analyzed(&doc);
        assert!(conn.notes.iter().any(|note| note.starts_with("1F: its height is 3.00 m")), "{:?}", conn.notes);
    }

    #[test]
    fn a_damaged_floors_table_is_a_refusal_not_a_guess() {
        let mut doc = metre_doc();
        doc.ensure_model_layout();
        let owner = crate::structural::style::settings_owner(&doc).expect("an owner");
        doc.ensure_xrecord(owner, floors::FLOORS_RECORD);
        let reasons = analyze(&doc).expect_err("an empty record is damaged");
        assert!(reasons[0].contains("floors table"), "{reasons:?}");
    }

    #[test]
    fn a_segment_is_clipped_to_a_convex_ring_grown_by_a_margin() {
        let square = [[0.0, 0.0], [2.0, 0.0], [2.0, 2.0], [0.0, 2.0]];
        let reversed = [[0.0, 2.0], [2.0, 2.0], [2.0, 0.0], [0.0, 0.0]];
        for ring in [square, reversed] {
            let through = clip([-1.0, 1.0], [3.0, 1.0], &ring, 0.0).expect("it crosses");
            assert!((through.0 - 0.25).abs() < 1.0e-9 && (through.1 - 0.75).abs() < 1.0e-9, "{through:?}");
            let inside = clip([1.0, 1.0], [5.0, 1.0], &ring, 0.0).expect("it starts inside");
            assert!(inside.0.abs() < 1.0e-9 && (inside.1 - 0.25).abs() < 1.0e-9, "{inside:?}");
            assert!(clip([-1.0, 3.0], [3.0, 3.0], &ring, 0.0).is_none(), "it passes outside");
            assert!(clip([-1.0, 2.04], [3.0, 2.04], &ring, 0.0).is_none(), "4 cm off is outside");
            assert!(clip([-1.0, 2.04], [3.0, 2.04], &ring, 0.05).is_some(), "the margin takes it in");
        }
    }

    fn sample_bars() -> ColumnBars {
        ColumnBars {
            bar: 16,
            tie: 8,
            nb: 3,
            nh: 5,
            held_b: crate::structural::rebar::Held::even(3, 2).expect("two legs"),
            held_h: crate::structural::rebar::Held::even(5, 2).expect("two legs"),
            s: crate::structural::rebar::Mm(150.0),
            se: crate::structural::rebar::Mm(100.0),
            ze: crate::structural::rebar::Mm(600.0),
            ties: None,
        }
    }

    /// Gives the column at the point the bars (its own record, written as the command does).
    fn reinforce(doc: &mut CadDocument, x: f64, y: f64, bars: Option<ColumnBars>) {
        let handle = column_at(&analyzed(doc), x, y).handle;
        let StructKind::Column { width_cm, depth_cm, state, .. } =
            schedule::record(doc, handle).expect("the column record")
        else {
            panic!("a column");
        };
        StructRecord::Object(StructKind::Column { width_cm, depth_cm, state, rebar: bars })
            .write(doc, handle)
            .expect("the record is stored");
    }

    #[test]
    fn a_column_shows_the_reinforcement_stated_on_it() {
        let mut doc = with_floors(Some(0.0));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        reinforce(&mut doc, GF + 1.0, 1.0, Some(sample_bars()));
        let conn = analyzed(&doc);
        let report = conn.report(column_at(&conn, GF + 1.0, 1.0).handle).expect("a column report");
        assert_eq!(
            rows(&report, "Reinforcement"),
            ["12 \u{3a6}16 (3 on B, 5 on H), ties \u{3a6}8 @150, @100 over 600 at the ends, legs 2 x 2"]
        );
        assert!(
            report.issues.iter().all(|issue| !issue.contains("No reinforcement")),
            "{:?}",
            report.issues
        );
        assert!(
            report.notes.iter().any(|note| note == "Cover / fcu / fy not set (STRCOLREBAR Materials)."),
            "{:?}",
            report.notes
        );
        assert!(report.lines.iter().any(|line| line.starts_with("Reinforcement: 12 ")), "{:?}", report.lines);
    }

    #[test]
    fn a_column_without_reinforcement_is_told_to_set_it() {
        let mut doc = with_floors(Some(0.0));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Stopped);
        let conn = analyzed(&doc);
        let report = conn.report(column_at(&conn, GF + 1.0, 1.0).handle).expect("a column report");
        assert_eq!(
            report.issues,
            ["No reinforcement on this column: set it with STRCOLREBAR."],
            "the one check, nothing about materials"
        );
        assert!(rows(&report, "Reinforcement").is_empty());
        assert!(report.notes.iter().all(|note| !note.contains("STRCOLREBAR")), "{:?}", report.notes);
    }

    #[test]
    fn the_materials_note_goes_when_all_three_are_stated() {
        use crate::structural::rebar::{self, ColumnMaterials};
        let mut doc = with_floors(Some(0.0));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        reinforce(&mut doc, GF + 1.0, 1.0, Some(sample_bars()));
        rebar::write(
            &mut doc,
            &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: None },
        )
        .expect("the materials are stored");
        let conn = analyzed(&doc);
        let report = conn.report(column_at(&conn, GF + 1.0, 1.0).handle).expect("a column report");
        assert!(report.notes.iter().any(|note| note.contains("STRCOLREBAR Materials")), "fy is missing");
        rebar::write(
            &mut doc,
            &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) },
        )
        .expect("the materials are stored");
        let conn = analyzed(&doc);
        let report = conn.report(column_at(&conn, GF + 1.0, 1.0).handle).expect("a column report");
        assert!(report.notes.iter().all(|note| !note.contains("STRCOLREBAR")), "{:?}", report.notes);
    }

    /// The text of an `.xbx` part, and whether its fingerprint is the SHA-256 of the text without it (the kit
    /// reader's rule: the property and the comma after it come out).
    fn xbx_part(archive: &mut zip::ZipArchive<std::io::Cursor<Vec<u8>>>, name: &str) -> (serde_json::Value, bool) {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let mut text = String::new();
        archive.by_name(name).expect("the part is in the file").read_to_string(&mut text).expect("UTF-8 text");
        let json: serde_json::Value = serde_json::from_str(&text).expect("JSON");
        let stamp = format!("\"Fingerprint\":\"{}\",", json["Fingerprint"].as_str().unwrap_or(""));
        let bare = text.replacen(&stamp, "", 1);
        let digest: String = Sha256::digest(bare.as_bytes()).iter().map(|byte| format!("{byte:02x}")).collect();
        let sound = text.starts_with(&format!("{{{stamp}")) && json["Fingerprint"] == digest.as_str();
        (json, sound)
    }

    #[test]
    fn the_columns_are_written_as_an_xbx_with_the_links_levels_and_own_ties_of_the_drawing() {
        use crate::structural::rebar::{self, ColumnMaterials, OwnTies};
        use crate::structural::xbx::{self, Request};
        let mut doc = with_floors(Some(-1.5));
        for x in [GF, F1] {
            column(&mut doc, [x + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
            slab(&mut doc, &rectangle(x, 0.0, x + 10.0, 10.0), 20.0);
        }
        column(&mut doc, [GF + 5.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        let ten = ColumnBars { nb: 3, nh: 4, held_b: crate::structural::rebar::Held::even(3, 2).expect("legs"), held_h: crate::structural::rebar::Held::even(4, 2).expect("legs"), ..sample_bars() };
        reinforce(&mut doc, GF + 1.0, 1.0, Some(ten));
        let own = OwnTies::parse("1-4-6-9").expect("a diamond");
        let (held_b, held_h) = ten.held_of(&own);
        reinforce(&mut doc, F1 + 1.0, 1.0, Some(ColumnBars { held_b, held_h, ties: Some(own), ..ten }));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let conn = analyzed(&doc);
        let request = Request {
            project: "demo",
            model_file: "demo.dxf",
            app_version: "test",
            exported_at: "2026-11-17T00:00:00.0000000Z",
        };
        let export = xbx::export(&conn, &request);
        assert_eq!(export.written, 2, "{:?}", export.notices);
        assert_eq!(export.notices[0], "2 of 3 column(s) written; 1 left out.");
        let left_out: Vec<&String> = export.notices.iter().filter(|line| line.contains("not written")).collect();
        assert_eq!(left_out.len(), 1, "{:?}", export.notices);
        assert!(left_out[0].contains(&tag(column_at(&conn, GF + 5.0, 1.0).handle)), "{left_out:?}");
        assert!(left_out[0].contains("STRCOLREBAR"), "{left_out:?}");

        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(export.file.expect("a file"))).expect("a ZIP");
        let (project, _) = {
            use std::io::Read;
            let mut text = String::new();
            archive.by_name("project.json").expect("project.json").read_to_string(&mut text).expect("text");
            (serde_json::from_str::<serde_json::Value>(&text).expect("JSON"), ())
        };
        assert_eq!(project["Header"]["Format"], "ExtremeBIM.Shop");
        for name in ["columns", "walls", "beams", "slabs", "foundations", "joints"] {
            let (part, sound) = xbx_part(&mut archive, &format!("{name}/{name}.json"));
            assert!(sound, "{name}: the fingerprint is the hash of the part without it");
            assert_eq!(part["Fingerprint"], project["Header"]["Fingerprints"][name], "{name}");
        }
        let (columns, _) = xbx_part(&mut archive, "columns/columns.json");
        let storeys = columns["Storeys"].as_array().expect("storeys");
        let element = |floor: usize| &storeys[floor]["Elements"][0];
        assert_eq!(storeys.len(), 3);
        assert_eq!(storeys[0]["Elements"].as_array().map(Vec::len), Some(1), "the column without bars is not there");
        let (low, high) = (element(0), element(1));
        let (low_key, high_key) = (tag(column_at(&conn, GF + 1.0, 1.0).handle), tag(column_at(&conn, F1 + 1.0, 1.0).handle));
        assert_eq!((low["Key"].as_str(), high["Key"].as_str()), (Some(low_key.as_str()), Some(high_key.as_str())));
        assert_eq!(low["Storey"], "GF");
        // The lowest column stands on the footing at -1.50 m; its floor is at +3.50 m; the 20 cm slab is the joint.
        assert_eq!(low["Design"]["BottomElevation"], -1500.0);
        assert_eq!(low["Design"]["TopElevation"], 3500.0);
        assert_eq!(low["Design"]["ClearHeight"], 4800.0);
        assert_eq!(high["Design"]["BottomElevation"], 3500.0);
        assert_eq!(high["Design"]["ClearHeight"], 3000.0);
        // Positions are from each floor's base point, so the two columns of a stack have the same place.
        assert_eq!(low["Design"]["Bottom"], high["Design"]["Bottom"]);
        assert_eq!(low["Design"]["Bottom"]["X"], 1000.0);
        assert_eq!(low["Design"]["Above"]["Key"], high_key.as_str());
        assert_eq!(high["Design"]["Below"]["Key"], low_key.as_str());
        assert!(low["Design"]["Ties"].get("OwnTies").is_none());
        assert_eq!(high["Design"]["Ties"]["OwnTies"][0]["Shape"], "Diamond");
        assert_eq!(low["Design"]["Section"]["B"], 300.0);
        assert_eq!(low["Design"]["ClearCover"], 25.0);
        assert_eq!(low["Design"]["Materials"]["Fc"], 30.0);
        let (joints, _) = xbx_part(&mut archive, "joints/joints.json");
        assert_eq!(joints["Columns"].as_array().map(Vec::len), Some(2));
        // With no footing in the drawing, nothing is written for one and the bottom stays "not read" with its reason.
        let (foundations, _) = xbx_part(&mut archive, "foundations/foundations.json");
        assert_eq!(foundations["Footings"]["Storeys"].as_array().map(Vec::len), Some(0));
        assert_eq!(low["Design"]["OnFooting"], serde_json::Value::Null);
        assert_eq!(low["Design"]["BottomUnknownReason"], "the footing is not in the drawing");
    }

    #[test]
    fn the_xbx_writes_the_footing_and_links_the_column_to_it_with_the_footing_top_as_its_foot() {
        use crate::structural::rebar::{self, ColumnMaterials};
        use crate::structural::xbx::{self, Request};
        let mut doc = with_floors(Some(-1.5));
        for x in [GF, F1] {
            column(&mut doc, [x + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
            slab(&mut doc, &rectangle(x, 0.0, x + 10.0, 10.0), 20.0);
        }
        let ten = ColumnBars { nb: 3, nh: 4, held_b: crate::structural::rebar::Held::even(3, 2).expect("legs"), held_h: crate::structural::rebar::Held::even(4, 2).expect("legs"), ..sample_bars() };
        reinforce(&mut doc, GF + 1.0, 1.0, Some(ten));
        reinforce(&mut doc, F1 + 1.0, 1.0, Some(ten));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let footing = footing_at(&mut doc, [GF + 1.0, 1.0], "F1", None);
        let conn = analyzed(&doc);
        let request = Request {
            project: "demo",
            model_file: "demo.dxf",
            app_version: "test",
            exported_at: "2026-11-17T00:00:00.0000000Z",
        };
        let export = xbx::export(&conn, &request);
        assert_eq!(export.written, 2, "{:?}", export.notices);
        assert!(
            export.notices.iter().any(|line| line.starts_with("Footing F1") && line.contains("bottom mats")),
            "the missing footing reinforcement is told: {:?}",
            export.notices
        );
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(export.file.expect("a file"))).expect("a ZIP");
        let (columns, _) = xbx_part(&mut archive, "columns/columns.json");
        let low = &columns["Storeys"][0]["Elements"][0];
        let low_key = tag(column_at(&conn, GF + 1.0, 1.0).handle);
        let footing_key = tag(footing);
        // The column's foot is the footing's top, the founding level: -1.50 m.
        assert_eq!(low["Design"]["BottomElevation"], -1500.0);
        assert_eq!(low["Design"]["OnFooting"], serde_json::json!({"Kind": "Footing", "Key": footing_key}));
        assert!(low["Design"].get("BottomUnknownReason").is_none(), "the footing is in the drawing");
        let (joints, _) = xbx_part(&mut archive, "joints/joints.json");
        assert_eq!(
            joints["Columns"][0]["OnFooting"],
            serde_json::json!({"Kind": "Footing", "Key": footing_key})
        );
        // The upper column stands on the floor below, not on a footing.
        assert_eq!(columns["Storeys"][1]["Elements"][0]["Design"]["OnFooting"], serde_json::Value::Null);

        let (foundations, sound) = xbx_part(&mut archive, "foundations/foundations.json");
        assert!(sound, "the fingerprint is the hash of the part without it");
        let elements = foundations["Footings"]["Storeys"][0]["Elements"].as_array().expect("elements");
        assert_eq!(elements.len(), 1);
        let element = &elements[0];
        assert_eq!(element["Key"], footing_key.as_str());
        assert_eq!(element["Kind"], "Footing");
        assert_eq!(element["Mark"], "F1");
        assert_eq!(element["Design"]["Kind"], "Isolated");
        assert_eq!(element["Design"]["H"], 500.0);
        let rectangle = &element["Design"]["Plan"][0];
        assert_eq!(element["Design"]["Plan"].as_array().map(Vec::len), Some(1));
        assert_eq!(
            (rectangle["CentreX"].clone(), rectangle["CentreY"].clone()),
            (serde_json::json!(1000.0), serde_json::json!(1000.0))
        );
        assert_eq!((rectangle["Length"].clone(), rectangle["Width"].clone()), (serde_json::json!(2000.0), serde_json::json!(2000.0)));
        assert_eq!(rectangle["RotationDeg"], 0.0);
        let pedestals = element["Design"]["Pedestals"].as_array().expect("pedestals");
        assert_eq!(pedestals.len(), 1);
        assert_eq!(pedestals[0]["Member"], serde_json::json!({"Kind": "Column", "Key": low_key}));
        // The kit takes the footing as starting at its bottom (B.O.F -2.00) and ending at its top (T.O.F -1.50).
        assert_eq!(element["Levels"], serde_json::json!({"Top": -1500.0, "FoundingLevel": -2000.0}));
        // What is the footing's reinforcement (step 5b) is not invented.
        assert!(element["Design"].get("CoverBottom").is_none());
        assert!(element["Design"].get("Mats").is_none());
    }

    #[test]
    fn the_footing_detail_counts_shapes_and_marks_every_bar_of_a_type() {
        use crate::structural::col_schedule::Code;
        use crate::structural::bbs::BbsShape as Shape;
        use crate::structural::foot_detail::{self, Layer};
        use crate::structural::record::FootingMesh;
        use crate::structural::rebar::{self, ColumnMaterials};
        let mut doc = with_floors(Some(-1.5));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        let bars = crate::structural::record::FootingBars {
            bottom: [
                FootingMesh { diameter_mm: 16.0, spacing_mm: 150.0 },
                FootingMesh { diameter_mm: 14.0, spacing_mm: 200.0 },
            ],
            top: None,
            cover_mm: 75.0,
            shape: crate::structural::record::FootingBarShape::Auto,
            tie_mm: None,
            tie_split: false,
        };
        footing_with(&mut doc, [GF + 1.0, 1.0], "F1", None, Some(bars));
        reinforce(&mut doc, GF + 1.0, 1.0, Some(sample_bars()));

        // Without cover, fcu and fy the footing is worked out with the defaults (25 mm, 25 MPa, 500 MPa), and it is told.
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        let named: Vec<_> = detail.notices.iter().filter(|line| line.contains("defaults are used")).collect();
        assert!(named.len() == 1 && named[0].contains("clear cover 25 mm, concrete strength 25 MPa (fcu under ECP 203-2025, f'c under ACI 318-25), fy 500 MPa"), "{:?}", detail.notices);
        assert_eq!(detail.column_cover_mm, Some(25.0));

        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        assert_eq!(detail.types.len(), 1);
        let footing = &detail.types[0];
        assert_eq!((footing.detail.as_str(), footing.name.as_str(), footing.count), ("DETAIL(01)", "F1", 1));
        assert_eq!((footing.b_mm, footing.l_mm, footing.depth_mm), (2000.0, 2000.0, 500.0));
        assert_eq!(footing.columns.len(), 1);
        let column = &footing.columns[0];
        assert_eq!(column.offset_mm, [0.0, 0.0]);
        assert_eq!((column.bar_mm, column.tie_mm), (Some(16.0), Some(8.0)));
        // 3 bars on a 300 mm face, 5 on a 600 mm face.
        let expected = if column.along_b_mm < column.along_l_mm { [3, 5] } else { [5, 3] };
        assert_eq!(column.face_bars, expected);
        assert_eq!(footing.places.len(), 1);
        assert!((footing.places[0].centre_m[0] - (GF + 1.0)).abs() < 1e-9 && (footing.places[0].centre_m[1] - 1.0).abs() < 1e-9);
        assert_eq!(detail.code_label, Code::Ecp.label());
        assert_eq!(detail.column_cover_mm, Some(25.0));
        let mut sizes = [column.along_b_mm, column.along_l_mm];
        sizes.sort_by(f64::total_cmp);
        assert_eq!(sizes, [300.0, 600.0]);

        let marks: Vec<(&str, Layer)> = footing.bars.iter().map(|bar| (bar.mark.as_str(), bar.layer)).collect();
        assert_eq!(
            marks,
            [("F1-1", Layer::B1), ("F1-2", Layer::B2), ("F1-3", Layer::Dowel), ("F1-4", Layer::Tie)]
        );
        // A square footing: B1 is the mesh along B, ceil(2000 / 150) + 1 bars between the 75 mm covers, its legs
        // floor((500 - 2 * 75) / 50) * 50.
        let b1 = &footing.bars[0];
        assert_eq!((b1.dia_mm, b1.spacing_mm, b1.runs_along.as_str(), b1.count), (16.0, 150.0, "B", 15));
        assert_eq!((b1.straight_mm, b1.leg_mm), (1850.0, 350.0));
        let b2 = &footing.bars[1];
        assert_eq!((b2.dia_mm, b2.runs_along.as_str(), b2.count), (14.0, "L", 11));
        for bar in [b1, b2] {
            let found = bar.development.as_ref().expect("the development length is counted");
            assert!(found.clause.contains("4-2-5-1"));
            // L when the straight length from the column face develops the bar, U otherwise.
            let (shape, legs) = if found.available_mm >= found.ld_mm { (Shape::L, 1.0) } else { (Shape::U, 2.0) };
            assert_eq!(bar.shape, shape, "{bar:?}");
            assert_eq!(bar.length_mm, bar.straight_mm + legs * bar.leg_mm);
            assert_eq!(bar.length_text, format!("L={:.0} mm", bar.length_mm));
        }
        // The T16 under ECP: 0.75 (420 / 1.15) / (4 * 0.30 sqrt(30 / 1.5)) * 16 = 817 mm, up to 850 (bbs); the column
        // face is 625 or 775 mm from the bar's end inside the cover, so the T16 is a U.
        assert_eq!(b1.development.as_ref().unwrap().ld_mm, 850.0);
        assert_eq!(b1.shape, Shape::U);
        assert_eq!(b1.label, "15T16@150-B1");
        assert_eq!(b2.label, "11T14@200-B2");

        // The 12 T16 dowels stand on the mesh with a 300 mm foot and rise the column's lap (the engineer, 2026-11-17):
        // ECP 4-2-5-4-1 (c) 1.3 x 817 = 1062 in tension, (d) the greater of 0.45 / 0.75 x 817 = 490 and 40 db = 640 in
        // compression; the upright inside, 500 - 75 - 16 - 14 = 395, and 1062 above make 1457, cut up to 1500, so 1105
        // stand above the footing. With no neck top stated the neck ends where the GF storey starts (0.0: its level 3.5
        // less its height 3.5), 1500 mm above the footing's top: the dowel stands through it, 395 + 1500 + 1062 = 2957,
        // cut up to 3000, so 2605 stand above.
        let dowel = &footing.bars[2];
        assert_eq!((dowel.count, dowel.dia_mm, dowel.shape), (12, 16.0, Shape::Dowel));
        assert_eq!((dowel.straight_mm, dowel.leg_mm, dowel.extra_mm), (3000.0, 300.0, 2605.0));
        assert_eq!(dowel.length_mm, dowel.straight_mm + 300.0);
        assert_eq!(dowel.label, "12T16-[V.L]");
        assert_eq!(column.dowel.as_deref(), Some("F1-3"));
        // The ties inside: from 50 mm under the top down to the mesh at the end spacing, 600 x 300 less the cover.
        let tie = &footing.bars[3];
        assert_eq!((tie.count, tie.dia_mm, tie.spacing_mm, tie.shape), (4, 8.0, 100.0, Shape::Tie));
        assert_eq!((tie.straight_mm, tie.leg_mm), (550.0, 250.0));
        assert_eq!(tie.length_mm, 2.0 * (550.0 + 250.0) + 2.0 * tie.extra_mm);
        // Every cut length a multiple of 50 mm (the engineer, 2026-11-17).
        for bar in &footing.bars {
            assert_eq!(bar.length_mm % 50.0, 0.0, "{bar:?}");
        }
        assert_eq!(column.ties.as_deref(), Some("F1-4"));
        // Its own rows: 50 + 3 x 100 = 350 under the top, above the mesh's top face at 500 - 75 - 16 - 14 = 395; the
        // mark's count is the sum of the rows of every column holding it (one here).
        assert_eq!(column.tie_rows, 4);
        for column in &footing.columns {
            if let Some(found) = footing.bars.iter().find(|bar| Some(&bar.mark) == column.ties.as_ref()) {
                let lowest = 50.0 + f64::from(column.tie_rows.max(1) - 1) * found.spacing_mm;
                assert!(lowest <= 500.0 - 75.0 - 16.0 - 14.0, "{column:?}");
                let rows: u32 = footing
                    .columns
                    .iter()
                    .filter(|other| other.ties == column.ties)
                    .map(|other| other.tie_rows)
                    .sum();
                assert_eq!(found.count, rows);
            }
        }
        // Two legs on each face: the perimeter tie alone; the column's own section for its plan.
        assert!(column.inner_ties.is_empty() && column.rings.is_empty(), "{column:?}");
        assert_eq!((column.section_mm, column.bars_on_faces), ([300.0, 600.0], [3, 5]));

        // The bar bending schedule holds every bar once with its dimensions and weight, d^2 / 162 kg per metre.
        assert_eq!(detail.bbs.rows.len(), 4);
        let row = &detail.bbs.rows[0];
        assert_eq!((row.mark.as_str(), row.position.as_str(), row.total), ("F1-1", "B1", 15));
        assert_eq!((row.shape, row.dims.as_slice()), (Shape::U, [350.0, 1850.0, 350.0].as_slice()));
        assert!((row.kg - 15.0 * 2.55 * 256.0 / 162.0).abs() < 0.01, "{row:?}");
        assert_eq!(detail.bbs.rows[2].dims, [3000.0, 300.0]);
        // The square footing has no band (ECP 6-7-2-2-5 is for a rectangular one).
        assert!(footing.bars.iter().all(|bar| bar.band.is_none()));
        let sum: f64 = detail.bbs.rows.iter().map(|row| row.kg).sum();
        assert!((detail.bbs.total_kg - sum).abs() < 0.02);
        if let Some(bof) = footing.bof_m {
            assert_eq!(detail.bof_notes, [format!("F1 -> B.O.F = {}", foot_detail::level_text(bof))]);
        }

        // Three legs on each H face: the column's cross tie across B continues inside the footing as its own row,
        // 300 - 2 x 25 = 250 long, with its 135 and 90 degree tails, at the end spacing (the engineer, 2026-11-17).
        let crossed = ColumnBars {
            held_h: crate::structural::rebar::Held::even(5, 3).expect("three legs"),
            ..sample_bars()
        };
        reinforce(&mut doc, GF + 1.0, 1.0, Some(crossed));
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        let footing = &detail.types[0];
        let column = &footing.columns[0];
        let cross = footing.bars.iter().find(|bar| bar.layer == Layer::Cross).expect("a cross tie");
        assert_eq!((cross.shape, cross.count, cross.spacing_mm, cross.straight_mm), (Shape::Crosstie, 4, 100.0, 250.0));
        assert_eq!(cross.length_mm, cross.straight_mm + cross.leg_mm + cross.extra_mm);
        assert_eq!(cross.length_mm % 50.0, 0.0);
        assert_eq!(cross.label, "4T8@100-[CROSS]");
        assert_eq!(column.inner_ties, [cross.mark.clone()]);
        assert_eq!(column.rings.len(), 1);
        let row = detail.bbs.rows.iter().find(|row| row.mark == cross.mark).expect("its schedule row");
        assert_eq!((row.position.as_str(), row.dims.len()), ("CROSS", 3));
    }

    /// A footing whose outline is a polygon: the record holds the corners from its box's lower-left corner (centimetres), its
    /// box is B x L. `world` is the outline in metres (counter-clockwise); the frame is the one the footing tool gives it.
    fn polygon_footing(
        doc: &mut CadDocument,
        world: &[[f64; 2]],
        name: &str,
        bars: Option<crate::structural::record::FootingBars>,
    ) -> Handle {
        use crate::structural::footing_shape;
        let handle = crate::structural::model::test_support::polyline(doc, world, true);
        let points: Vec<DVec2> = world.iter().map(|point| DVec2::new(point[0], point[1])).collect();
        let exact = footing_shape::regularize_turned(&points, 1.0e-9).expect("a rectilinear outline");
        let start = footing_shape::canonical_start(&exact);
        let (_, local) = footing_shape::local_from(&exact, start);
        let (low, high) = footing_shape::bounds(&local);
        let cm = |metres: f64| (metres * 1000.0).round() / 10.0;
        let record: Vec<[f64; 2]> = local.iter().map(|point| [cm(point.x - low.x), cm(point.y - low.y)]).collect();
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Footing {
                width_cm: cm(high.x - low.x),
                length_cm: cm(high.y - low.y),
                depth_cm: 50.0,
                pc_projection_cm: 10.0,
                pc_thickness_cm: 10.0,
                name: name.to_owned(),
                founding_m: None,
                bars,
                polygon: Some(record),
            }),
        );
        handle
    }

    /// The bottom mesh of the polygon footing tests: T10 at 200 along B, T12 at 250 along L, a 75 mm cover.
    fn polygon_bars() -> crate::structural::record::FootingBars {
        use crate::structural::record::FootingMesh;
        crate::structural::record::FootingBars {
            bottom: [
                FootingMesh { diameter_mm: 10.0, spacing_mm: 200.0 },
                FootingMesh { diameter_mm: 12.0, spacing_mm: 250.0 },
            ],
            top: None,
            cover_mm: 75.0,
            shape: crate::structural::record::FootingBarShape::Auto,
            tie_mm: None,
            tie_split: false,
        }
    }

    /// The L footing of the polygon tests turned by `turn` degrees about its box centre (2, 2): its outline and the places
    /// of a column in each arm and one in the notch (outside the footing).
    fn l_footing_world(turn: f64) -> ([[f64; 2]; 6], [[f64; 2]; 3]) {
        let (sin, cos) = turn.to_radians().sin_cos();
        let at = |x: f64, y: f64| [2.0 + cos * (x - 2.0) - sin * (y - 2.0), 2.0 + sin * (x - 2.0) + cos * (y - 2.0)];
        (
            [at(0.5, 1.0), at(3.5, 1.0), at(3.5, 2.0), at(2.0, 2.0), at(2.0, 3.0), at(0.5, 3.0)],
            [at(2.2, 1.5), at(1.25, 2.5), at(3.0, 2.5)],
        )
    }

    /// The polygon L (a 3.0 x 2.0 m box, a 1.5 x 1.0 m notch at its upper right, arms 1.0 m thick), a column in each arm and
    /// one in the notch, its bars worked by hand (ACI 318-25 25.4.2 and ECP 203-2025 4-2-5-1 only decide L or U; the bar
    /// pattern is drafting, the engineer 2026-11-22): in the footing's frame (mm from its box's centre) the bars along B lie
    /// on 11 lines (`ceil(2000 / 200) + 1`) from -925 to 925 and the one on the notch's edge line y = 0 moves in to y = -75;
    /// the six under the notch edge run the arm's full 3000 less the covers, 2850, the five in the upper arm 1500 less the
    /// covers, 1350; along L, 13 lines (`ceil(3000 / 250) + 1`), the seven left of x = 0 (the one on the notch's edge moved to
    /// -75) the full 2000 less the covers, 1850, the six under the notch 1000 less the covers, 850. The legs are
    /// `down(500 - 150) = 350`. A column in the notch is on no footing.
    fn polygon_detail(turn: f64) -> (crate::structural::foot_detail::Detail, f64) {
        use crate::structural::col_schedule::Code;
        use crate::structural::foot_detail;
        use crate::structural::rebar::{self, ColumnMaterials};
        let mut doc = with_floors(Some(-1.5));
        let (outline, columns) = l_footing_world(turn);
        for at in columns {
            column(&mut doc, at, 30.0, 30.0, ColumnState::Continuous);
        }
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        polygon_footing(&mut doc, &outline, "F1", Some(polygon_bars()));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let conn = analyzed(&doc);
        let facts = conn.footing_facts();
        assert_eq!(facts.len(), 1);
        assert_eq!(facts[0].columns.len(), 2, "the column in the notch is on no footing: {:?}", facts[0].columns);
        assert_eq!((facts[0].width_cm, facts[0].length_cm), (300.0, 200.0), "the box of the L");
        assert_eq!(facts[0].polygon_cm.as_ref().map(Vec::len), Some(6));
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        (detail, facts[0].rotation_deg)
    }

    #[test]
    fn an_l_footing_has_its_bars_along_their_own_lines_cut_at_the_outline_and_weighed() {
        use crate::structural::bbs::BbsShape as Shape;
        use crate::structural::col_schedule::kg_per_m;
        use crate::structural::foot_detail::{development_mm, Layer};
        let (detail, rotation) = polygon_detail(0.0);
        assert!(rotation.abs() < 1.0e-6, "its frame is the drawing's: {rotation}");
        let footing = &detail.types[0];
        assert_eq!((footing.b_mm, footing.l_mm), (3000.0, 2000.0));
        assert_eq!(footing.outline_mm.as_ref().map(Vec::len), Some(6));
        assert_eq!(footing.columns.len(), 2);
        let mesh: Vec<_> = footing.bars.iter().filter(|bar| bar.layer != Layer::Dowel).collect();
        let shape = |bar: &&crate::structural::foot_detail::DetailBar| (bar.layer, bar.count, bar.straight_mm);
        assert_eq!(
            mesh.iter().map(shape).collect::<Vec<_>>(),
            [(Layer::B1, 6, 2850.0), (Layer::B1, 5, 1350.0), (Layer::B2, 7, 1850.0), (Layer::B2, 6, 850.0)],
            "{:?}",
            footing.notes
        );
        // The marks: one for each distinct cut shape.
        assert_eq!(mesh.iter().map(|bar| bar.mark.as_str()).collect::<Vec<_>>(), ["F1-1", "F1-2", "F1-3", "F1-4"]);
        // Where every bar lies, from the box's centre: along B at y, from x to x.
        let b1 = &mesh[0].lines;
        assert_eq!(b1.iter().map(|line| line.at_mm).collect::<Vec<_>>(), [-925.0, -740.0, -555.0, -370.0, -185.0, -75.0]);
        assert!(b1.iter().all(|line| line.from_mm == -1425.0 && line.to_mm == 1425.0), "{b1:?}");
        let upper = &mesh[1].lines;
        assert_eq!(upper.iter().map(|line| line.at_mm).collect::<Vec<_>>(), [185.0, 370.0, 555.0, 740.0, 925.0]);
        assert!(upper.iter().all(|line| line.from_mm == -1425.0 && line.to_mm == -75.0), "{upper:?}");
        let long = &mesh[2].lines;
        assert_eq!(
            long.iter().map(|line| line.at_mm).collect::<Vec<_>>(),
            [-1425.0, -1187.5, -950.0, -712.5, -475.0, -237.5, -75.0]
        );
        assert!(long.iter().all(|line| line.from_mm == -925.0 && line.to_mm == 925.0), "{long:?}");
        let under = &mesh[3].lines;
        assert_eq!(under.iter().map(|line| line.at_mm).collect::<Vec<_>>(), [237.5, 475.0, 712.5, 950.0, 1187.5, 1425.0]);
        assert!(under.iter().all(|line| line.from_mm == -925.0 && line.to_mm == -75.0), "{under:?}");
        // L or U by the development from the column faces standing on the chord, as the rectangular footing's rule: the
        // column in the upper arm (centre x = -750, 300 wide) leaves 525 mm to the nearer end of both chords along B, and
        // the development of a T10 (ECP 203-2025 4-2-5-1, fcu 30, fy 420: 510.4 mm, cut up to 550) is longer, so every bar
        // is a U.
        let (ld, _) = development_mm(crate::structural::col_schedule::Code::Ecp, 10.0, 30.0, 420.0, false).unwrap();
        assert_eq!(crate::structural::bbs::up(ld), 550.0, "{ld}");
        assert!(mesh.iter().all(|bar| bar.shape == Shape::U), "{:?}", mesh.iter().map(|bar| bar.shape).collect::<Vec<_>>());
        let found = mesh[1].development.as_ref().expect("development");
        assert_eq!(found.available_mm, 525.0);
        // The cut lengths: the run and a leg of 350 at each end.
        assert_eq!(mesh.iter().map(|bar| bar.length_mm).collect::<Vec<_>>(), [3550.0, 2050.0, 2550.0, 1550.0]);
        // The weight, d x d / 162 kg per metre, the bars of every group.
        let expected = 6.0 * 3.55 * kg_per_m(10.0) + 5.0 * 2.05 * kg_per_m(10.0) + 7.0 * 2.55 * kg_per_m(12.0) + 6.0 * 1.55 * kg_per_m(12.0);
        assert!((detail.bbs.total_kg - expected).abs() < 0.05, "{} {expected}", detail.bbs.total_kg);
        assert_eq!(detail.bbs.rows.len(), 4);
        assert!(footing.notes.iter().any(|note| note.contains("the outline is a polygon")), "{:?}", footing.notes);
        // Nothing of the rectangular footing is invented for it: no band, no pieces, no perimeter tie.
        assert!(mesh.iter().all(|bar| bar.band.is_none() && bar.pieces.is_empty()));
    }

    #[test]
    fn an_l_footing_turned_thirty_degrees_has_the_same_bars_in_its_own_frame() {
        use crate::structural::foot_detail::Layer;
        let (straight, _) = polygon_detail(0.0);
        let (turned, rotation) = polygon_detail(30.0);
        assert!((rotation - 30.0).abs() < 1.0e-6, "{rotation}");
        let shapes = |detail: &crate::structural::foot_detail::Detail| {
            detail.types[0]
                .bars
                .iter()
                .filter(|bar| bar.layer != Layer::Dowel)
                .map(|bar| (bar.layer, bar.count, bar.straight_mm, bar.shape, bar.length_mm))
                .collect::<Vec<_>>()
        };
        assert_eq!(shapes(&straight), shapes(&turned));
        for (a, b) in straight.types[0].bars.iter().zip(&turned.types[0].bars) {
            assert_eq!(a.lines.len(), b.lines.len());
            for (first, second) in a.lines.iter().zip(&b.lines) {
                assert!((first.at_mm - second.at_mm).abs() < 0.2 && (first.from_mm - second.from_mm).abs() < 0.2, "{first:?} {second:?}");
            }
        }
    }

    #[test]
    fn a_t_footing_has_bars_of_the_stem_the_flange_and_the_zones_between() {
        use crate::structural::col_schedule::Code;
        use crate::structural::foot_detail::{self, Layer};
        use crate::structural::rebar::{self, ColumnMaterials};
        let mut doc = with_floors(Some(-1.5));
        // A flange 3.0 x 1.0 m on a stem 1.0 m wide and 1.5 m tall: a column in the stem and one in the flange.
        let t = [[1.5, 0.5], [2.5, 0.5], [2.5, 2.0], [3.5, 2.0], [3.5, 3.0], [0.5, 3.0], [0.5, 2.0], [1.5, 2.0]];
        for at in [[2.0, 1.0], [1.0, 2.5]] {
            column(&mut doc, at, 30.0, 30.0, ColumnState::Continuous);
        }
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        polygon_footing(&mut doc, &t, "F1", Some(polygon_bars()));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) }).unwrap();
        let conn = analyzed(&doc);
        assert_eq!(conn.footing_facts()[0].columns.len(), 2);
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        let footing = &detail.types[0];
        assert_eq!(footing.outline_mm.as_ref().map(Vec::len), Some(8));
        let mut straights: Vec<f64> = footing.bars.iter().filter(|bar| bar.layer != Layer::Dowel).map(|bar| bar.straight_mm).collect();
        straights.sort_by(f64::total_cmp);
        straights.dedup();
        // Along the flange: 3000 in the flange, 1000 across the stem; along the stem: 2500 through the stem and the flange
        // above it, 1000 in the flange outside the stem; each less the two covers, down to 50 mm.
        assert_eq!(straights, [850.0, 2350.0, 2850.0], "{:?}", footing.notes);
        // Every bar of every mark is counted once.
        let total: u32 = footing.bars.iter().filter(|bar| bar.layer != Layer::Dowel).map(|bar| bar.count).sum();
        let lines: usize = footing.bars.iter().map(|bar| bar.lines.len()).sum();
        assert_eq!(total as usize, lines);
    }

    /// A shape the engineer chose stands for every mesh bar (ECP 203-2025 4-2-5-1, ACI 318-25 25.4.2 decide only
    /// Auto), a chosen L whose straight length does not develop the bar is told and still drawn, and the preview of a
    /// tried reinforcement counts exactly as the detail does.
    #[test]
    fn a_chosen_footing_bar_shape_stands_for_every_mesh_bar_and_a_short_l_is_told() {
        use crate::structural::bbs::BbsShape as Shape;
        use crate::structural::col_schedule::Code;
        use crate::structural::foot_detail::{self, FootingType, Layer};
        use crate::structural::rebar::{self, ColumnMaterials};
        use crate::structural::record::{FootingBarShape, FootingBars, FootingMesh};
        let mut doc = with_floors(Some(-1.5));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        reinforce(&mut doc, GF + 1.0, 1.0, Some(sample_bars()));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let mesh = |dia: f64| FootingMesh { diameter_mm: dia, spacing_mm: 150.0 };
        let bars = |dia: f64, top: Option<f64>, shape| FootingBars {
            bottom: [mesh(dia), mesh(dia)],
            top: top.map(|dia| [mesh(dia), mesh(dia)]),
            cover_mm: 75.0,
            shape,
            tie_mm: None,
            tie_split: false,
        };
        footing_with(&mut doc, [GF + 1.0, 1.0], "F1", None, Some(bars(16.0, None, FootingBarShape::U)));
        let meshes = |footing: &FootingType| -> Vec<foot_detail::DetailBar> {
            footing
                .bars
                .iter()
                .filter(|bar| matches!(bar.layer, Layer::B1 | Layer::B2 | Layer::T1 | Layer::T2))
                .cloned()
                .collect()
        };
        let tried = |tried: Option<FootingBars>| {
            foot_detail::preview(&doc, Code::Ecp, "F1", tried).expect("a preview").expect("the footing F1")
        };

        // The stored choice is read back as typed, and a footing with no choice stores and reads as Auto.
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        let stored = detail.types[0].reinforcement.as_ref().expect("the reinforcement as typed");
        assert_eq!(stored.bottom, ["T16@150", "T16@150"]);
        assert_eq!(stored.top, ["", ""]);
        assert_eq!((stored.cover_mm, stored.shape.as_str()), (75.0, "U"));
        assert!(meshes(&detail.types[0]).iter().all(|bar| bar.shape == Shape::U));
        assert!(tried(None).reinforcement.is_none() && meshes(&tried(None)).is_empty());
        assert_eq!(tried(Some(bars(16.0, None, FootingBarShape::Auto))).reinforcement.unwrap().shape, "Auto");
        assert!(foot_detail::preview(&doc, Code::Ecp, "F9", None).expect("a preview").is_none());

        // A chosen L stands for both bars, one leg each; the bar the column face does not develop is told, the other is not.
        let chosen_l = tried(Some(bars(16.0, None, FootingBarShape::L)));
        let found = meshes(&chosen_l);
        assert_eq!(found.len(), 2);
        for bar in &found {
            assert_eq!(bar.shape, Shape::L, "{bar:?}");
            assert_eq!(bar.length_mm, bar.straight_mm + bar.leg_mm);
            let development = bar.development.as_ref().expect("the development length is counted");
            let told = chosen_l.notes.iter().any(|note| note.starts_with(&format!("{:?}: the chosen L bar", bar.layer)));
            assert_eq!(told, development.available_mm < development.ld_mm, "{:?}", chosen_l.notes);
        }
        // The T16 is 850 mm to develop and the column face is 625 or 775 mm from the bar end inside the cover.
        assert!(chosen_l.notes.iter().any(|note| note.starts_with("B1: the chosen L bar") && note.contains("4-2-5-1")), "{:?}", chosen_l.notes);

        // Auto keeps the rule: T16 is a U here, T10 an L; a chosen U stands for the T10 bars the rule makes L.
        let auto_16 = tried(Some(bars(16.0, None, FootingBarShape::Auto)));
        assert!(meshes(&auto_16).iter().all(|bar| bar.shape == Shape::U));
        assert!(!auto_16.notes.iter().any(|note| note.contains("chosen")), "{:?}", auto_16.notes);
        let auto_10 = tried(Some(bars(10.0, None, FootingBarShape::Auto)));
        let rule = meshes(&auto_10);
        for bar in &rule {
            let development = bar.development.as_ref().expect("the development length is counted");
            assert!(development.available_mm >= development.ld_mm, "{bar:?}");
            assert_eq!(bar.shape, Shape::L);
        }
        let chosen_u = tried(Some(bars(10.0, None, FootingBarShape::U)));
        for (bar, ruled) in meshes(&chosen_u).iter().zip(&rule) {
            assert_eq!(bar.shape, Shape::U, "{bar:?}");
            assert_eq!(bar.straight_mm, ruled.straight_mm);
            assert_eq!(bar.length_mm, bar.straight_mm + 2.0 * bar.leg_mm);
            assert_eq!(bar.length_mm, ruled.length_mm + bar.leg_mm);
            assert_eq!(bar.length_mm % 50.0, 0.0);
        }
        assert!(!chosen_u.notes.iter().any(|note| note.contains("chosen")), "{:?}", chosen_u.notes);

        // A top mesh takes the choice too.
        let with_top = tried(Some(bars(10.0, Some(12.0), FootingBarShape::L)));
        let found = meshes(&with_top);
        assert_eq!(found.len(), 4);
        assert!(found.iter().all(|bar| bar.shape == Shape::L), "{found:?}");
    }

    /// A footing's perimeter tie (the engineer 2026-11-20) is ONE closed tie inside the upright legs of the bottom bars,
    /// cut as a column's closed tie is (ECP 203-2025 Table 4-7, 4-2-5-2(b); ACI 318-25 25.7.2.3, Table 25.3.2), with its
    /// own mark and its own BBS row; one beyond the stock bar is told, and cut in two bars only when the engineer ticks the
    /// option (2026-11-20): two equal U bars facing each other, one mark, lapped by the tension lap at the middle of each
    /// long side.
    #[test]
    fn a_footings_perimeter_tie_is_one_closed_tie_inside_the_legs_cut_as_a_column_tie() {
        use crate::structural::bbs::BbsShape as Shape;
        use crate::structural::col_schedule::{self, Code};
        use crate::structural::foot_detail::{self, Layer, STOCK_MM};
        use crate::structural::rebar::{self, ColumnMaterials};
        use crate::structural::record::{FootingBarShape, FootingBars, FootingMesh};
        let mut doc = with_floors(Some(-1.5));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        reinforce(&mut doc, GF + 1.0, 1.0, Some(sample_bars()));
        rebar::write(&mut doc, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        let mesh = |diameter_mm: f64| FootingMesh { diameter_mm, spacing_mm: 150.0 };
        let bars = |tie_mm| FootingBars {
            bottom: [mesh(16.0), mesh(14.0)],
            top: None,
            cover_mm: 75.0,
            shape: FootingBarShape::U,
            tie_mm,
            tie_split: false,
        };
        footing_with(&mut doc, [GF + 1.0, 1.0], "F1", None, Some(bars(Some(12.0))));
        let tried = |tie| foot_detail::preview(&doc, Code::Ecp, "F1", Some(bars(tie))).expect("a preview").expect("F1");

        // Without it, no such bar and no level; with it, one bar of its own, after every other bar.
        let plain = tried(None);
        assert!(plain.bars.iter().all(|bar| bar.layer != Layer::Ring) && plain.tie_level_mm.is_none());
        let tied = tried(Some(12.0));
        let ring: Vec<_> = tied.bars.iter().filter(|bar| bar.layer == Layer::Ring).collect();
        assert_eq!(ring.len(), 1);
        let ring = ring[0];
        assert_eq!(tied.bars.last().map(|bar| bar.mark.as_str()), Some(ring.mark.as_str()));
        assert_eq!(tied.bars.len(), plain.bars.len() + 1);
        assert_eq!(tied.reinforcement.as_ref().and_then(|typed| typed.tie_mm), Some(12.0));
        // The marks of the other bars do not move.
        assert!(plain.bars.iter().zip(&tied.bars).all(|(a, b)| a.mark == b.mark));
        // Count 1, its own mark, a closed tie.
        assert_eq!((ring.count, ring.dia_mm, ring.shape), (1, 12.0, Shape::Tie));
        assert!(plain.bars.iter().all(|bar| bar.mark != ring.mark));
        // Its size: B and L are 2000, cover 75, the bars along B are T16 and along L T14, so its outer sides are
        // 2000 - 150 - 32 = 1818 along B and 2000 - 150 - 28 = 1822 along L; the long side first.
        assert_eq!((ring.straight_mm, ring.leg_mm), (1822.0, 1818.0));
        // Its level: the legs rise to 75 + down(500 - 150) = 425 above the underside; the tie lies under that, half a bar.
        assert_eq!(tied.tie_level_mm, Some(425.0 - 6.0));
        // Its cut is the column's closed-tie rule on the same rectangle and diameter.
        let hooks = col_schedule::hooks(Code::Ecp, 12.0, 30.0, 420.0).expect("the hooks");
        let rule = col_schedule::closed_tie("P", 1822.0, 1818.0, Code::Ecp, &hooks);
        assert_eq!(ring.length_mm, rule.cut_mm());
        assert_eq!(ring.extra_mm, rule.legs[4]);
        assert_eq!(ring.length_mm % 50.0, 0.0);
        assert_eq!(ring.label, "1T12-[P.TIE]");
        assert!(!tied.notes.iter().any(|note| note.contains("perimeter tie")), "{:?}", tied.notes);
        // The same tie of a column, written by the column's own tie rule, has the same legs.
        let column_rule = col_schedule::closed_tie("T", 1822.0, 1818.0, Code::Ecp, &hooks);
        assert_eq!(column_rule.legs, rule.legs);
        // The footing as stored holds it, and it reaches the schedule as a row of its own: one bar, its mark, its cut.
        let detail = foot_detail::build(&doc, Code::Ecp).expect("a detail");
        assert_eq!(detail.types[0].bars.iter().filter(|bar| bar.layer == Layer::Ring).count(), 1);
        let row = detail.bbs.rows.iter().find(|row| row.mark == ring.mark).expect("the tie is a row of the schedule");
        assert_eq!((row.position.as_str(), row.per_element, row.dia_mm, row.shape), ("P.TIE", 1, 12.0, Shape::Tie));
        assert_eq!((row.length_mm, row.dims.clone()), (ring.length_mm, vec![1822.0, 1818.0, ring.extra_mm]));
        // A tie that is not a whole bar is refused with the reinforcement.
        assert!(FootingBars::from_texts("T16@150", "", "75", "", "12.5", false).is_err());

        // The option to cut the tie in two bars changes nothing for a tie that is not longer than a stock bar.
        let small = |split| FootingBars { tie_split: split, ..bars(Some(12.0)) };
        let two = foot_detail::preview(&doc, Code::Ecp, "F1", Some(small(true))).expect("a preview").expect("F1");
        assert!(two.bars.iter().filter(|bar| bar.layer == Layer::Ring).all(|bar| bar.pieces.is_empty()));
        assert_eq!(
            two.bars.iter().map(|bar| (bar.mark.clone(), bar.length_mm)).collect::<Vec<_>>(),
            tied.bars.iter().map(|bar| (bar.mark.clone(), bar.length_mm)).collect::<Vec<_>>()
        );
        assert_eq!(two.notes, tied.notes);

        // A footing whose tie is cut longer than a stock bar: with the option off it is one bar, counted, and told; the
        // engineer's option (2026-11-20) cuts the same closed tie in two equal U bars, two laps.
        let built = |width_cm: f64, length_cm: f64, depth_cm: f64, bars: FootingBars| {
            let mut big = with_floors(Some(-1.5));
            rebar::write(&mut big, &ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
                .expect("the materials are stored");
            let (half_b, half_l) = (width_cm / 200.0, length_cm / 200.0);
            let outline = crate::structural::model::test_support::polyline(
                &mut big,
                &rectangle(GF - half_b, -half_l, GF + half_b, half_l),
                true,
            );
            place(
                &mut big,
                outline,
                &StructRecord::Object(StructKind::Footing {
                    width_cm,
                    length_cm,
                    depth_cm,
                    pc_projection_cm: 10.0,
                    pc_thickness_cm: 10.0,
                    name: "F1".to_owned(),
                    founding_m: None,
                    bars: Some(bars),
                    polygon: None,
                }),
            );
            foot_detail::build(&big, Code::Ecp).expect("a detail")
        };
        let ring_of = |detail: &foot_detail::Detail| {
            detail.types[0].bars.iter().find(|bar| bar.layer == Layer::Ring).expect("the tie is counted").clone()
        };
        let rows_of = |detail: &foot_detail::Detail| {
            detail.bbs.rows.iter().filter(|row| row.position == "P.TIE").cloned().collect::<Vec<_>>()
        };
        let off = built(400.0, 500.0, 80.0, small(false));
        let one = ring_of(&off);
        assert!(one.length_mm > STOCK_MM && one.pieces.is_empty(), "{}", one.length_mm);
        assert!(
            off.types[0].notes.contains(&format!(
                "the perimeter tie T12 is cut {:.0} mm, longer than a 12000 mm stock bar: tick \"Perimeter tie in two bars\" to cut it in two bars",
                one.length_mm
            )),
            "{:?}",
            off.types[0].notes
        );
        assert_eq!(rows_of(&off).len(), 1);

        // On (the engineer's ruling, 2026-11-20: two equal bars, two laps): B 4000 with T16 along it and L 5000 with T14
        // along it, so the tie's sides are 4822 (long) and 3818 (short). Two equal U bars, no hooks: each wraps one short
        // side and runs along both long sides to their middle and past it by half the lap, a leg of (4822 + lap) / 2.
        // The lap is a multiple of 50, so the legs and the short side add to 4822 + lap + 3818 = 8640 + lap, which lacks
        // 10 mm of the next 50: each leg takes 5, so each bar is 8650 + lap and the two laps are lap + 10.
        let on = built(400.0, 500.0, 80.0, small(true));
        let ring = ring_of(&on);
        // The lap is the tension lap of a top bar (the tie lies more than 300 mm above the underside), up to 50 mm.
        let (lap, clause) = foot_detail::tension_lap_mm(Code::Ecp, 12.0, 30.0, 420.0, true).expect("a lap");
        let lap = crate::structural::bbs::up(lap);
        assert_eq!(ring.lap_mm, lap + 10.0);
        assert_eq!(ring.pieces.len(), 2, "{:?}", on.types[0].notes);
        let leg = (4822.0 + lap) / 2.0 + 5.0;
        let shapes: Vec<_> =
            ring.pieces.iter().map(|piece| (piece.start_leg_mm, piece.to_mm - piece.from_mm, piece.end_leg_mm)).collect();
        assert_eq!(shapes, vec![(leg, 3818.0, leg); 2]);
        for piece in &ring.pieces {
            assert_eq!(piece.shape, Shape::U);
            assert_eq!(piece.length_mm, piece.start_leg_mm + (piece.to_mm - piece.from_mm) + piece.end_leg_mm);
            assert_eq!(piece.length_mm % 50.0, 0.0);
            assert!(piece.length_mm <= STOCK_MM);
            assert_eq!(piece.length_text, format!("L={:.0} mm", piece.length_mm));
        }
        // Two equal bars of 8650 + lap each; the two legs of one lie over the other bar's by the lap (and its 10 mm).
        assert_eq!((ring.pieces[0].length_mm, ring.pieces[1].length_mm), (8650.0 + lap, 8650.0 + lap));
        assert_eq!(2.0 * leg - 4822.0, ring.lap_mm);
        assert!(ring.lap_mm >= lap);
        assert_eq!(ring.length_mm, 2.0 * (8650.0 + lap));
        assert_eq!(ring.kg_per_footing, (ring.length_mm / 1000.0 * col_schedule::kg_per_m(12.0) * 100.0).round() / 100.0);
        // Still the closed tie as it sits (the plan and the section draw it); one cut shape, so ONE mark for the two bars.
        assert_eq!((ring.shape, ring.count, ring.straight_mm, ring.leg_mm), (Shape::Tie, 1, 4822.0, 3818.0));
        assert_eq!(ring.pieces[0].mark, ring.pieces[1].mark);
        assert_eq!(ring.mark, ring.pieces[0].mark);
        assert_eq!(ring.label, "1T12-[P.TIE]");
        assert_eq!(
            on.types[0].notes.iter().filter(|note| note.contains("perimeter tie")).collect::<Vec<_>>(),
            vec![&format!("the perimeter tie T12 is cut in two bars lapped {lap:.0} mm ({clause})")],
            "{:?}",
            on.types[0].notes
        );
        // Its BBS rows: ONE row for the two bars (one mark, 2 per footing), a U: the leg, the short side, the leg.
        let rows = rows_of(&on);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].mark.as_str(), rows[0].per_element, rows[0].total), (ring.mark.as_str(), 2, 2));
        assert_eq!((rows[0].shape, rows[0].length_mm), (Shape::U, 8650.0 + lap));
        assert_eq!(rows[0].dims, vec![leg, 3818.0, leg]);
        assert_eq!(rows[0].dims.iter().sum::<f64>(), rows[0].length_mm);

        // A square tie (the same diameter both ways), sides 3818: the legs are (3818 + lap) / 2, the cut 7636 + lap lacks
        // 14 mm of the next 50, each leg takes 7; still two equal bars, one mark, one row of 2.
        let square = built(400.0, 400.0, 80.0, FootingBars { bottom: [mesh(16.0), mesh(16.0)], ..small(true) });
        let ring = ring_of(&square);
        assert_eq!(ring.pieces.len(), 2);
        assert_eq!(ring.pieces[0].mark, ring.pieces[1].mark);
        assert_eq!(ring.pieces[0].length_mm, 7650.0 + lap);
        assert_eq!(ring.pieces[0].length_mm, ring.pieces[1].length_mm);
        assert_eq!(ring.lap_mm, lap + 14.0);
        assert_eq!((ring.straight_mm, ring.leg_mm), (3818.0, 3818.0));
        let rows = rows_of(&square);
        assert_eq!(rows.len(), 1, "{rows:?}");
        assert_eq!((rows[0].mark.as_str(), rows[0].per_element, rows[0].total), (ring.mark.as_str(), 2, 2));

        // B 6000 with T16 and L 2000 with T14 (the tie is 5818 x 1822): legs (5818 + lap) / 2, the cut 7640 + lap lacks 10,
        // so each bar is 7650 + lap: two equal bars, one mark, two laps of lap + 10 at the middle of the two long sides.
        let strip = built(600.0, 200.0, 80.0, small(true));
        let ring = ring_of(&strip);
        let leg = (5818.0 + lap) / 2.0 + 5.0;
        assert_eq!((ring.straight_mm, ring.leg_mm), (5818.0, 1822.0));
        assert_eq!(ring.pieces.len(), 2, "{:?}", strip.types[0].notes);
        assert_eq!(ring.pieces[0].mark, ring.pieces[1].mark);
        for piece in &ring.pieces {
            assert_eq!((piece.start_leg_mm, piece.to_mm - piece.from_mm, piece.end_leg_mm), (leg, 1822.0, leg));
            assert_eq!(piece.length_mm, 7650.0 + lap);
        }
        assert_eq!(ring.lap_mm, lap + 10.0);
        assert_eq!(ring.length_mm, 2.0 * (7650.0 + lap));
        assert_eq!(rows_of(&strip).len(), 1);

        // Each bar still longer than a stock bar stays in two and is told.
        let huge = built(1000.0, 1000.0, 80.0, small(true));
        let ring = ring_of(&huge);
        assert_eq!(ring.pieces.len(), 2);
        assert!(ring.pieces[0].length_mm > STOCK_MM);
        assert!(
            huge.types[0].notes.contains(&format!(
                "the perimeter tie T12 in two bars: each bar is still cut {:.0} mm, longer than a 12000 mm stock bar",
                ring.pieces[0].length_mm
            )),
            "{:?}",
            huge.types[0].notes
        );
    }

    #[test]
    fn the_xbx_writes_a_footings_bottom_mats_and_cover_along_its_b_and_l() {
        use crate::structural::record::{FootingBars, FootingMesh};
        use crate::structural::xbx::{self, Request};
        let mut doc = with_floors(Some(-1.5));
        column(&mut doc, [GF + 1.0, 1.0], 30.0, 60.0, ColumnState::Continuous);
        slab(&mut doc, &rectangle(GF, 0.0, GF + 10.0, 10.0), 20.0);
        let bars = FootingBars {
            bottom: [
                FootingMesh { diameter_mm: 16.0, spacing_mm: 150.0 },
                FootingMesh { diameter_mm: 14.0, spacing_mm: 200.0 },
            ],
            top: None,
            cover_mm: 75.0,
            shape: crate::structural::record::FootingBarShape::Auto,
            tie_mm: None,
            tie_split: false,
        };
        let ten =ColumnBars { nb: 3, nh: 4, held_b: crate::structural::rebar::Held::even(3, 2).expect("legs"), held_h: crate::structural::rebar::Held::even(4, 2).expect("legs"), ..sample_bars() };
        reinforce(&mut doc, GF + 1.0, 1.0, Some(ten));
        crate::structural::rebar::write(&mut doc, &crate::structural::rebar::ColumnMaterials { cover: Some(25.0), fcu: Some(30.0), fy: Some(420.0) })
            .expect("the materials are stored");
        footing_with(&mut doc, [GF + 1.0, 1.0], "F1", None, Some(bars));
        let conn = analyzed(&doc);
        assert_eq!(conn.footing_facts()[0].bars, Some(bars));
        let request = Request {
            project: "demo",
            model_file: "demo.dxf",
            app_version: "test",
            exported_at: "2026-11-17T00:00:00.0000000Z",
        };
        let export = xbx::export(&conn, &request);
        assert!(
            !export.notices.iter().any(|line| line.starts_with("Footing F1") && line.contains("not in the drawing")),
            "the reinforcement is written: {:?}",
            export.notices
        );
        let mut archive = zip::ZipArchive::new(std::io::Cursor::new(export.file.expect("a file"))).expect("a ZIP");
        let (foundations, sound) = xbx_part(&mut archive, "foundations/foundations.json");
        assert!(sound);
        let design = &foundations["Footings"]["Storeys"][0]["Elements"][0]["Design"];
        assert_eq!(design["CoverBottom"], 75.0);
        // X is the kit's Length, the footing's B; Y its Width, the footing's L.
        assert_eq!(
            design["Mats"],
            serde_json::json!({
                "BottomX": {"Diameter": 16.0, "Spacing": 150.0},
                "BottomY": {"Diameter": 14.0, "Spacing": 200.0},
            })
        );
    }
}
