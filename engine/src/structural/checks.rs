//! Structural checks (`STRUCTCHECK`, and `ETABSOUT` runs them too).
//!
//! The checks only warn; they never edit. Each warning names the object, its
//! handle, the location in drawing coordinates and the measured gap, so the
//! engineer can find it. They read the same [`Model`] the ETABS export writes,
//! so what they judge is what ETABS receives.
//!
//! One judgement differs between the two commands. A beam end whose axis stops
//! short of a column, wall or beam while its body rests on it (the connection
//! model's bearing rule, `connect::bearing`) is drawn right: STRUCTCHECK gives a
//! note for it ([`notes`]), never a warning ([`findings`]). ETABS joins only the
//! ends that meet, so ETABSOUT ([`run`]) still warns of it as before.

use codec::types::Handle;
use kernel::geom2d::inset::{inset_polygon_per_edge, InsetError};
use kernel::geom2d::{
    contains, segment_crossing, Curve, Line as KLine, SegmentCrossing, Tolerance,
};

use super::connect::{self, Piece, TOLERANCE_M};
use super::model::{
    distance, distance_to_piece, point_on, tag, Area, Kind, Model, Segment, COINCIDENCE_M,
};
use super::rib_rule::{direction_name, hollow_of_name, rib_rule, TWO_WAY_ABOVE_M};
use super::schedule;
use super::SlabType;

/// A gap below this is a near miss: a meeting drawn almost but not exactly.
/// ETABS does not join it, so the warning says so.
const NEAR_MISS_M: f64 = 1.0e-3;

/// One warning with what a caller needs to take the engineer to it: the text
/// the warning prints, the handles of the objects the text names (in the order it
/// names them) and the place it names, in the drawing's own units.
#[derive(Debug, Clone, PartialEq)]
pub struct Finding {
    pub text: String,
    pub handles: Vec<u64>,
    pub at: Option<[f64; 2]>,
}

/// Runs every structural check on `model` as ETABSOUT reads it, returning the
/// warnings in the order the checks run: beam and wall ends, collinear members
/// sharing a stretch, slab vertices, open boundaries, overlapping slabs, hollow
/// slab rib directions. Every end that does not meet is warned, a beam end
/// carried by its body too. Model entities the model could not take are not
/// checked here; the caller reports them.
pub fn run(model: &Model) -> Vec<String> {
    checked(model, false)
        .0
        .into_iter()
        .map(|finding| finding.text)
        .collect()
}

/// STRUCTCHECK's warnings, in the order of [`run`], each with its handles and
/// place: those of [`run`] but a beam end carried by its body, which is a note
/// ([`notes`]).
pub fn findings(model: &Model) -> Vec<Finding> {
    checked(model, true).0
}

/// STRUCTCHECK's notes: each beam end whose axis does not reach the column,
/// wall or beam its body rests on, with the handles of the beam and the support
/// and the place of the end.
pub fn notes(model: &Model) -> Vec<Finding> {
    checked(model, true).1
}

/// Every check on `model`: the warnings, then the notes. `drawing` reads a beam
/// end carried by its body as the drawing has it (a note); without it, as the
/// analysis model joins it (a warning, as every end that does not meet).
fn checked(model: &Model, drawing: bool) -> (Vec<Finding>, Vec<Finding>) {
    let segments = model.segments();
    let columns: Vec<Ring> = model
        .areas
        .iter()
        .filter(|area| area.kind == Kind::Column)
        .map(|area| Ring::new(&area.points))
        .collect();
    let supports = if drawing { supports(model) } else { Vec::new() };
    let mut warnings = Vec::new();
    let mut notes = Vec::new();
    member_ends(model, &segments, &columns, &supports, &mut warnings, &mut notes);
    member_overlaps(model, &segments, &mut warnings);
    slab_vertices(model, &segments, &columns, &mut warnings);
    open_boundaries(model, &mut warnings);
    slab_overlaps(model, &mut warnings);
    rib_directions(model, &segments, &columns, &mut warnings);
    (warnings, notes)
}

/// A column, wall or beam a beam end may rest on by its body, as the connection
/// model reads it: a column's footprint or the body quads of a member, with the
/// axis of a beam, which a beam resting on it must cross.
struct Support {
    handle: Handle,
    kind: Kind,
    /// The member's index in [`Model::members`]; `None` for a column.
    member: Option<usize>,
    rings: Vec<schedule::Ring>,
    carrier: Option<Vec<Piece>>,
}

/// The columns, then the walls and beams, of `model` as supports; an outline the
/// model cannot ring, or a member whose body cannot be built, is left out (the
/// connection model refuses it).
fn supports(model: &Model) -> Vec<Support> {
    let mut out = Vec::new();
    for area in model.areas.iter().filter(|area| area.kind == Kind::Column) {
        if let Ok(ring) = schedule::Ring::new(area.points.clone(), Kind::Column, area.handle) {
            out.push(Support {
                handle: area.handle,
                kind: Kind::Column,
                member: None,
                rings: vec![ring],
                carrier: None,
            });
        }
    }
    for (index, member) in model.members.iter().enumerate() {
        let Ok(rings) = schedule::body(member) else {
            continue;
        };
        out.push(Support {
            handle: member.handle,
            kind: member.kind,
            member: Some(index),
            rings,
            carrier: (member.kind == Kind::Beam)
                .then(|| connect::pieces(&member.path, member.closed)),
        });
    }
    out
}

/// The support the body of beam `index` rests on at its first end (`first`) or
/// its last, where its axis does not touch that support, and how far the end of
/// the axis stops from it, in metres.
fn carried<'a>(
    model: &Model,
    index: usize,
    first: bool,
    point: [f64; 2],
    supports: &'a [Support],
) -> Option<(&'a Support, f64)> {
    let member = &model.members[index];
    if member.kind != Kind::Beam || member.closed || supports.is_empty() {
        return None;
    }
    let axis = connect::pieces(&member.path, member.closed);
    let bodies = schedule::body(member).ok()?;
    let length = connect::length_of(&axis);
    supports
        .iter()
        .filter(|support| support.member != Some(index))
        .find_map(|support| {
            let found = connect::body_bearing(
                &axis,
                member.closed,
                &bodies,
                &support.rings,
                support.carrier.as_deref(),
            )?;
            let here = if first {
                found.from <= TOLERANCE_M
            } else {
                found.to >= length - TOLERANCE_M
            };
            here.then(|| {
                let gap = support
                    .rings
                    .iter()
                    .map(|ring| Ring::new(&ring.points).distance(point))
                    .fold(f64::INFINITY, f64::min);
                (support, gap)
            })
        })
}

/// A closed boundary as the checks read it: its vertices, its edges, the curves
/// `contains` tests against, and the box its vertices span (which screens a
/// point before the exact test).
struct Ring {
    points: Vec<[f64; 2]>,
    edges: Vec<([f64; 2], [f64; 2])>,
    curves: Vec<Curve>,
    bounds: (f64, f64, f64, f64),
}

impl Ring {
    fn new(points: &[[f64; 2]]) -> Ring {
        let edges: Vec<([f64; 2], [f64; 2])> = points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .map(|(a, b)| (*a, *b))
            .collect();
        let curves = edges
            .iter()
            .map(|&(start, end)| Curve::Line(KLine { start, end }))
            .collect();
        let bounds = points.iter().fold(
            (
                f64::INFINITY,
                f64::NEG_INFINITY,
                f64::INFINITY,
                f64::NEG_INFINITY,
            ),
            |(x0, x1, y0, y1), p| (x0.min(p[0]), x1.max(p[0]), y0.min(p[1]), y1.max(p[1])),
        );
        Ring {
            points: points.to_vec(),
            edges,
            curves,
            bounds,
        }
    }

    /// The distance from `p` to the boundary.
    fn distance(&self, p: [f64; 2]) -> f64 {
        self.edges
            .iter()
            .map(|&(a, b)| distance_to_piece(p, a, b))
            .fold(f64::INFINITY, f64::min)
    }

    /// Whether `p` lies inside the boundary or on it. A point outside the box
    /// the boundary spans (grown by the tolerance) is screened out first.
    fn encloses(&self, p: [f64; 2]) -> bool {
        let tol = COINCIDENCE_M;
        let (x0, x1, y0, y1) = self.bounds;
        if p[0] < x0 - tol || p[0] > x1 + tol || p[1] < y0 - tol || p[1] > y1 + tol {
            return false;
        }
        contains(&self.curves, p, Tolerance::new(COINCIDENCE_M))
    }

    /// The box the boundary's vertices span: (min x, max x, min y, max y).
    fn bounds(&self) -> (f64, f64, f64, f64) {
        self.bounds
    }
}

/// How a free end reaches the drawing: joined, short of something, or alone.
enum Reach {
    /// On another beam or wall centreline, or inside or on a column.
    Joined,
    /// Not joined; the nearest thing is `metres` away, a column face or a centreline.
    Short { metres: f64, to_column: bool },
    /// Not joined, and nothing (no other centreline or column) is in the drawing.
    Alone,
}

/// Where the end of a beam or wall at `point` reaches. `own` is the piece the
/// end belongs to, which does not count as the thing it meets.
fn reach(point: [f64; 2], own: (usize, usize), segments: &[Segment], columns: &[Ring]) -> Reach {
    let line = segments
        .iter()
        .filter(|s| (s.member, s.index) != own)
        .map(|s| distance_to_piece(point, s.a, s.b))
        .fold(f64::INFINITY, f64::min);
    if line <= COINCIDENCE_M || columns.iter().any(|column| column.encloses(point)) {
        return Reach::Joined;
    }
    let column = columns
        .iter()
        .map(|column| column.distance(point))
        .fold(f64::INFINITY, f64::min);
    if line.is_infinite() && column.is_infinite() {
        Reach::Alone
    } else if column <= line {
        Reach::Short {
            metres: column,
            to_column: true,
        }
    } else {
        Reach::Short {
            metres: line,
            to_column: false,
        }
    }
}

/// A finding for `text`, which names `handles` and the place `at` (metres).
fn finding(model: &Model, text: String, handles: &[Handle], at: [f64; 2]) -> Finding {
    Finding {
        text,
        handles: handles.iter().map(|handle| handle.value()).collect(),
        at: Some(model.drawing_point(at)),
    }
}

/// The free ends of beams and walls: a warning for each that meets nothing, or,
/// with `supports` (STRUCTCHECK), a note in `notes` for a beam end carried by its
/// body ([`carried`]).
fn member_ends(
    model: &Model,
    segments: &[Segment],
    columns: &[Ring],
    supports: &[Support],
    out: &mut Vec<Finding>,
    notes: &mut Vec<Finding>,
) {
    for (index, member) in model.members.iter().enumerate() {
        if member.closed {
            continue;
        }
        let count = member.path.len();
        let ends = [
            (member.path.first().copied(), 0, true),
            (member.path.last().copied(), count.saturating_sub(2), false),
        ];
        for (point, piece, first) in ends {
            let Some(point) = point else { continue };
            let reach = reach(point, (index, piece), segments, columns);
            if matches!(reach, Reach::Joined) {
                continue;
            }
            if let Some((support, gap)) = carried(model, index, first, point, supports) {
                let text = format!(
                    "{}: carried by its body; its axis does not reach the {} ({} from it)",
                    end_name(model, member.kind, member.handle, point),
                    support.kind.label().to_ascii_lowercase(),
                    gap_text(gap)
                );
                notes.push(finding(model, text, &[member.handle, support.handle], point));
                continue;
            }
            if let Some(warning) = end_warning(model, member.kind, member.handle, point, reach) {
                out.push(finding(model, warning, &[member.handle], point));
            }
        }
    }
}

/// How a warning or note names the end of a beam or wall: its kind, handle and place.
fn end_name(model: &Model, kind: Kind, handle: Handle, point: [f64; 2]) -> String {
    format!(
        "{} {} end at {}",
        kind.label(),
        tag(handle),
        location(model, point)
    )
}

fn end_warning(
    model: &Model,
    kind: Kind,
    handle: Handle,
    point: [f64; 2],
    reach: Reach,
) -> Option<String> {
    let object = end_name(model, kind, handle, point);
    match reach {
        Reach::Joined => None,
        Reach::Alone => Some(format!("{object}: no beam, wall or column is within reach")),
        Reach::Short {
            metres,
            to_column: true,
        } => Some(format!(
            "{object}: {} short of column face{}",
            gap_text(metres),
            near_miss(metres)
        )),
        Reach::Short {
            metres,
            to_column: false,
        } => Some(format!(
            "{object}: {} from the nearest beam/wall centreline{}",
            gap_text(metres),
            near_miss(metres)
        )),
    }
}

/// A slab corner must lie exactly on a beam or wall centreline (the frame ETABS
/// carries the slab on) or in a column. A corner anywhere else is a warning with
/// its distance to the nearest centreline, also when it lies inside the width of
/// that beam or wall (the outer edge of a floor drawn at the beam face): the
/// export never moves it, so what ETABS receives is what the engineer drew. A
/// corner under a millimetre off is a near miss, as for beam ends; one is "inside
/// the width" only when the foot of the perpendicular lies on the piece, not when
/// it is past a free end.
fn slab_vertices(model: &Model, segments: &[Segment], columns: &[Ring], out: &mut Vec<Finding>) {
    for area in model.areas.iter().filter(|area| area.kind == Kind::Slab) {
        for &point in &area.points {
            if columns.iter().any(|column| column.encloses(point)) {
                continue;
            }
            let mut nearest: Option<(f64, &Segment)> = None;
            for segment in segments {
                let d = distance_to_piece(point, segment.a, segment.b);
                if nearest.is_none_or(|(best, _)| d < best) {
                    nearest = Some((d, segment));
                }
            }
            let at = location(model, point);
            match nearest {
                Some((metres, _)) if metres <= COINCIDENCE_M => {}
                Some((metres, segment)) => {
                    let member = model.members.get(segment.member);
                    let word = member.map_or("beam/wall".to_owned(), |member| {
                        member.kind.label().to_ascii_lowercase()
                    });
                    let inside = member.is_some_and(|member| metres <= member.half_width)
                        && foot_on_piece(point, segment.a, segment.b);
                    let how = if metres < NEAR_MISS_M {
                        near_miss(metres).to_owned()
                    } else if inside {
                        format!(", inside the {word} width")
                    } else {
                        String::new()
                    };
                    out.push(finding(
                        model,
                        format!(
                            "Slab {} vertex at {at}: {} from the nearest {word} centreline{how}; the export keeps it where it is",
                            tag(area.handle),
                            gap_text(metres),
                        ),
                        &[area.handle],
                        point,
                    ));
                }
                None => out.push(finding(
                    model,
                    format!(
                        "Slab {} vertex at {at}: no beam or wall centreline is in the drawing and it is not in a column",
                        tag(area.handle)
                    ),
                    &[area.handle],
                    point,
                )),
            }
        }
    }
}

/// Whether the foot of the perpendicular from `p` to the line through `a` and `b`
/// lies on the piece from `a` to `b` (its ends included).
fn foot_on_piece(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> bool {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length_squared = dx * dx + dy * dy;
    if !(length_squared > 0.0) {
        return false;
    }
    let t = ((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length_squared;
    (0.0..=1.0).contains(&t)
}

fn open_boundaries(model: &Model, out: &mut Vec<Finding>) {
    for area in model.areas.iter().filter(|area| area.open) {
        if let (Some(&first), Some(&last)) = (area.points.first(), area.points.last()) {
            out.push(finding(
                model,
                format!(
                    "{} {} boundary is open: its last vertex at {} is {} from its first vertex",
                    area.kind.label(),
                    tag(area.handle),
                    location(model, last),
                    gap_text(distance(first, last))
                ),
                &[area.handle],
                last,
            ));
        }
    }
}

fn slab_overlaps(model: &Model, out: &mut Vec<Finding>) {
    let slabs: Vec<(&Area, Ring)> = model
        .areas
        .iter()
        .filter(|area| area.kind == Kind::Slab)
        .map(|area| (area, Ring::new(&area.points)))
        .collect();
    for (i, (first, first_ring)) in slabs.iter().enumerate() {
        for (second, second_ring) in slabs.iter().skip(i + 1) {
            if !bounds_meet(first_ring, second_ring) {
                continue;
            }
            match penetration(first_ring, second_ring) {
                Penetration::Apart => {}
                Penetration::Overlap { at } => out.push(finding(
                    model,
                    format!(
                        "Slabs {} and {} overlap near {}",
                        tag(first.handle),
                        tag(second.handle),
                        location(model, at)
                    ),
                    &[first.handle, second.handle],
                    at,
                )),
                Penetration::Sliver { metres, at } => out.push(finding(
                    model,
                    format!(
                        "Slabs {} and {} have edges {:.1} µm apart near {}: they penetrate by under 1 mm, so this is not an overlap",
                        tag(first.handle),
                        tag(second.handle),
                        metres * 1.0e6,
                        location(model, at)
                    ),
                    &[first.handle, second.handle],
                    at,
                )),
            }
        }
    }
}

/// A hollow slab whose stored rib direction differs from the rule
/// ([`rib_rule`]): the ribs along the long span of a bay, or one-way where the
/// short span is over the two-way limit, or two-way where it is not. The bay is the
/// slab's own outline, which a Pick or `SLAB All` slab draws on the centrelines. A slab
/// with a corner off every beam and wall centreline (and outside every column), such
/// as one drawn at the beam faces, has a span that is not the centreline span the rule
/// is stated on, so it is not judged here; [`slab_vertices`] already warns about that
/// corner. A slab whose outline fills under [`super::rib_rule::RULE_FILL_SHARE`] of its box (an L-shape, a
/// notched or skewed bay) is not described by the rule and is not judged. A solid
/// or flat slab has no ribs and an open boundary has no bay. The warning stands at
/// the middle of the box.
fn rib_directions(
    model: &Model,
    segments: &[Segment],
    columns: &[Ring],
    out: &mut Vec<Finding>,
) {
    let limit = format!("{:.2}", TWO_WAY_ABOVE_M);
    for area in model
        .areas
        .iter()
        .filter(|area| area.kind == Kind::Slab && !area.open)
    {
        let Some(stored) = hollow_of_name(&area.layer) else {
            continue;
        };
        let on_centrelines = area.points.iter().all(|&point| {
            columns.iter().any(|column| column.encloses(point))
                || segments
                    .iter()
                    .any(|segment| distance_to_piece(point, segment.a, segment.b) <= COINCIDENCE_M)
        });
        if !on_centrelines {
            continue;
        }
        let Some(rule) = rib_rule(&area.points) else {
            continue;
        };
        if !rule.describes_bay() || rule.accepts(stored) {
            continue;
        }
        let (short, long) = (rule.short_span_m(), rule.long_span_m());
        let at = {
            let (mut x0, mut x1, mut y0, mut y1) =
                (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
            for p in &area.points {
                x0 = x0.min(p[0]);
                x1 = x1.max(p[0]);
                y0 = y0.min(p[1]);
                y1 = y1.max(p[1]);
            }
            [(x0 + x1) / 2.0, (y0 + y1) / 2.0]
        };
        let expected = direction_name(rule.direction);
        let reason = if rule.direction == SlabType::HollowXY {
            format!("short span {short:.2} m is over {limit} m: two-way ({expected}) expected")
        } else if stored == SlabType::HollowXY {
            let gives = if rule.square {
                "X-DIR or Y-DIR".to_owned()
            } else {
                expected.to_owned()
            };
            format!(
                "two-way ribs ({}) where the short span {short:.2} m is within {limit} m; the rule gives {gives}",
                direction_name(stored)
            )
        } else {
            format!("ribs along the long span {long:.2} x {short:.2} m; the rule gives {expected}")
        };
        out.push(finding(
            model,
            format!(
                "Slab {} at {}: {reason}",
                tag(area.handle),
                location(model, at)
            ),
            &[area.handle],
            at,
        ));
    }
}

/// How two slabs' interiors relate.
enum Penetration {
    /// The interiors share no area.
    Apart,
    /// The interiors share area deeper than a millimetre, at `at`.
    Overlap { at: [f64; 2] },
    /// The interiors share area no deeper than a millimetre: the edges are
    /// `metres` apart, near `at`. Edges a few micrometres apart are not an overlap.
    Sliver { metres: f64, at: [f64; 2] },
}

/// Whether the interiors of `a` and `b` share area deeper than a millimetre.
///
/// A region is deeper than `d` when some point of it lies more than `d` from both
/// boundaries; the boundaries are moved inward by `d` and tested again. A shared
/// stretch no wider than a millimetre disappears under that inset. A ring that
/// collapses under the inset is thinner than a millimetre, so any overlap with it
/// is a sliver.
fn penetration(a: &Ring, b: &Ring) -> Penetration {
    let common = shared(a, b);
    let Some(at) = common.witness else {
        return Penetration::Apart;
    };
    let half = NEAR_MISS_M / 2.0;
    let deep = match (inset_ring(&a.points, half), inset_ring(&b.points, half)) {
        (Ok(a_in), Ok(b_in)) => shared(&Ring::new(&a_in), &Ring::new(&b_in))
            .witness
            .is_some(),
        (Err(error), _) | (_, Err(error)) => {
            !matches!(error, InsetError::Collapsed | InsetError::Degenerate)
        }
    };
    if deep {
        Penetration::Overlap { at }
    } else {
        Penetration::Sliver {
            metres: common.depth,
            at,
        }
    }
}

/// `points` moved inward by `distance` along each edge, or why it cannot be.
fn inset_ring(points: &[[f64; 2]], distance: f64) -> Result<Vec<[f64; 2]>, InsetError> {
    inset_polygon_per_edge(
        points,
        &vec![distance; points.len()],
        Tolerance::new(COINCIDENCE_M),
    )
}

/// Collinear members that share a stretch. A piece covered entirely by another
/// is a duplicate, written once; a partial overlap shares its stretch, also
/// written once. Either way the warning names the stretch.
fn member_overlaps(model: &Model, segments: &[Segment], out: &mut Vec<Finding>) {
    let tolerance = Tolerance::new(COINCIDENCE_M);
    for (i, &first) in segments.iter().enumerate() {
        for &second in segments.iter().skip(i + 1) {
            if !pieces_near(&first, &second) {
                continue;
            }
            let SegmentCrossing::Overlap {
                a: [t0, t1],
                b: [u0, u1],
            } = segment_crossing(
                KLine {
                    start: first.a,
                    end: first.b,
                },
                KLine {
                    start: second.a,
                    end: second.b,
                },
                tolerance,
            )
            else {
                continue;
            };
            let (length_first, length_second) =
                (distance(first.a, first.b), distance(second.a, second.b));
            let shared_first = (t1 - t0).abs() * length_first;
            let shared_second = (u1 - u0).abs() * length_second;
            if shared_first <= COINCIDENCE_M || shared_second <= COINCIDENCE_M {
                continue;
            }
            let (start, end) = (
                point_on(first.a, first.b, t0),
                point_on(first.a, first.b, t1),
            );
            let from = location(model, start);
            let to = location(model, end);
            let (word_a, tag_a) = member_name(model, &first);
            let (word_b, tag_b) = member_name(model, &second);
            let duplicate = (length_first - shared_first).abs() <= COINCIDENCE_M
                && (length_second - shared_second).abs() <= COINCIDENCE_M;
            let text = if duplicate {
                format!("duplicate {word_b} {tag_b} of {word_a} {tag_a} at {from} to {to}: written once")
            } else {
                format!(
                    "overlap: {word_a} {tag_a} and {word_b} {tag_b} share {from} to {to}; the shared stretch is written once"
                )
            };
            let handles: Vec<Handle> = [first.member, second.member]
                .into_iter()
                .filter_map(|index| model.members.get(index))
                .map(|member| member.handle)
                .collect();
            let middle = [(start[0] + end[0]) / 2.0, (start[1] + end[1]) / 2.0];
            out.push(finding(model, text, &handles, middle));
        }
    }
}

/// Whether two pieces' boxes overlap, with the tolerance: a cheap screen first.
fn pieces_near(first: &Segment, second: &Segment) -> bool {
    let tol = COINCIDENCE_M;
    first.a[0].min(first.b[0]) <= second.a[0].max(second.b[0]) + tol
        && second.a[0].min(second.b[0]) <= first.a[0].max(first.b[0]) + tol
        && first.a[1].min(first.b[1]) <= second.a[1].max(second.b[1]) + tol
        && second.a[1].min(second.b[1]) <= first.a[1].max(first.b[1]) + tol
}

/// The word and the handle a warning names a piece's member by.
fn member_name(model: &Model, segment: &Segment) -> (String, String) {
    match model.members.get(segment.member) {
        Some(member) => (member.kind.label().to_ascii_lowercase(), tag(member.handle)),
        None => ("member".to_owned(), "?".to_owned()),
    }
}

fn bounds_meet(a: &Ring, b: &Ring) -> bool {
    let (ax0, ax1, ay0, ay1) = a.bounds();
    let (bx0, bx1, by0, by1) = b.bounds();
    ax0 <= bx1 + COINCIDENCE_M
        && bx0 <= ax1 + COINCIDENCE_M
        && ay0 <= by1 + COINCIDENCE_M
        && by0 <= ay1 + COINCIDENCE_M
}

/// What two slab boundaries share.
struct Shared {
    /// A point where the interiors share area, or `None` when they share none.
    witness: Option<[f64; 2]>,
    /// How far the deeper boundary reaches inside the other: the largest distance
    /// from a piece's midpoint to the other boundary, over the pieces lying
    /// inside it. A sliver's depth is its width.
    depth: f64,
}

/// What `a` and `b` share.
///
/// Boundaries that cross have shared interiors at the crossing. Otherwise each
/// boundary is cut where it meets the other, and each piece that lies off the
/// other is tested: a piece inside the other puts the interiors together. A
/// boundary with no piece off the other is the same ring as it. Adjacent slabs
/// that only share an edge have pieces off each other that lie outside, so
/// they do not overlap.
fn shared(a: &Ring, b: &Ring) -> Shared {
    let tolerance = Tolerance::new(COINCIDENCE_M);
    let mut a_cuts: Vec<Vec<f64>> = vec![Vec::new(); a.edges.len()];
    let mut b_cuts: Vec<Vec<f64>> = vec![Vec::new(); b.edges.len()];
    let mut proper: Option<[f64; 2]> = None;
    for (i, &(a0, a1)) in a.edges.iter().enumerate() {
        for (j, &(b0, b1)) in b.edges.iter().enumerate() {
            let crossing = segment_crossing(
                KLine { start: a0, end: a1 },
                KLine { start: b0, end: b1 },
                tolerance,
            );
            match crossing {
                SegmentCrossing::Point { a: t, b: u } => {
                    let (on_a, on_b) = (inside_piece(t, a0, a1), inside_piece(u, b0, b1));
                    if on_a && on_b && proper.is_none() {
                        proper = Some(point_on(a0, a1, t));
                    }
                    if on_a {
                        a_cuts[i].push(t);
                    }
                    if on_b {
                        b_cuts[j].push(u);
                    }
                }
                SegmentCrossing::Overlap {
                    a: [t0, t1],
                    b: [u0, u1],
                } => {
                    for t in [t0, t1] {
                        if inside_piece(t, a0, a1) {
                            a_cuts[i].push(t);
                        }
                    }
                    for u in [u0, u1] {
                        if inside_piece(u, b0, b1) {
                            b_cuts[j].push(u);
                        }
                    }
                }
                SegmentCrossing::None => {}
            }
        }
    }
    let (inside_b, a_depth, a_off) = off_pieces(a, &a_cuts, b);
    let (inside_a, b_depth, b_off) = off_pieces(b, &b_cuts, a);
    // Without a piece off the other, the two rings are the same ring.
    let identical = !a_off || !b_off;
    let witness = proper.or(inside_b).or(inside_a).or(if identical {
        a.points.first().copied()
    } else {
        None
    });
    Shared {
        witness,
        depth: a_depth.max(b_depth),
    }
}

/// Whether the parameter `t` along the piece from `a` to `b` lies clear of its ends.
fn inside_piece(t: f64, a: [f64; 2], b: [f64; 2]) -> bool {
    let length = distance(a, b);
    t * length > COINCIDENCE_M && (1.0 - t) * length > COINCIDENCE_M
}

/// Scans the pieces of `ring` that lie off `other`, cut at `cuts`. Returns the
/// midpoint of the first such piece that lies inside `other`, the deepest such
/// midpoint's distance to `other`, and whether any piece lies off `other`.
fn off_pieces(ring: &Ring, cuts: &[Vec<f64>], other: &Ring) -> (Option<[f64; 2]>, f64, bool) {
    let mut any_off = false;
    let mut first_inside: Option<[f64; 2]> = None;
    let mut depth = 0.0_f64;
    for (k, &(a, b)) in ring.edges.iter().enumerate() {
        let length = distance(a, b);
        let mut params: Vec<f64> = cuts.get(k).cloned().unwrap_or_default();
        params.push(0.0);
        params.push(1.0);
        params.sort_by(f64::total_cmp);
        for pair in params.windows(2) {
            let (t0, t1) = (pair[0], pair[1]);
            if (t1 - t0) * length <= COINCIDENCE_M {
                continue;
            }
            let mid = point_on(a, b, (t0 + t1) / 2.0);
            if other.distance(mid) <= COINCIDENCE_M {
                continue;
            }
            any_off = true;
            if other.encloses(mid) {
                first_inside.get_or_insert(mid);
                depth = depth.max(other.distance(mid));
            }
        }
    }
    (first_inside, depth, any_off)
}

/// A gap as the warnings state it: centimetres, with decimals only where they
/// show something (`3.0 cm`, `0.04 cm`, `1.0e-4 cm`).
fn gap_text(metres: f64) -> String {
    let cm = metres * 100.0;
    if cm >= 1.0 {
        format!("{cm:.1} cm")
    } else if cm >= 0.01 {
        format!("{cm:.2} cm")
    } else {
        format!("{cm:.1e} cm")
    }
}

fn near_miss(metres: f64) -> &'static str {
    if metres < NEAR_MISS_M {
        " (near miss: ETABS will not join it)"
    } else {
        ""
    }
}

/// A point in the drawing's own coordinates, as the warnings name locations.
fn location(model: &Model, point: [f64; 2]) -> String {
    let drawn = model.drawing_point(point);
    format!("({:.2}, {:.2})", drawn[0], drawn[1])
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support::{
        beam_record, column_record, line, metre_doc, mline, place, polyline, slab_record,
    };
    use crate::structural::{etabs, BeamKind, ColumnState, SlabType, StructKind, StructRecord};
    use codec::{CadDocument, EntityType};
    use std::collections::HashSet;

    /// The warnings for the drawing `doc` holds, read through the real model owner.
    fn warnings_of(doc: &CadDocument) -> Vec<String> {
        let model = Model::read(doc).expect("the drawing has units");
        run(&model)
    }

    /// A column whose plan rectangle is `x0..x1` by `y0..y1` (metres).
    fn column_at(doc: &mut CadDocument, x0: f64, x1: f64, y0: f64, y1: f64) -> Handle {
        let handle = polyline(doc, &[[x0, y0], [x1, y0], [x1, y1], [x0, y1]], true);
        // Metres to centimetres: each side is its coordinate difference * 100;
        // these decimal fixtures have whole tenths of a centimetre.
        place(
            doc,
            handle,
            &column_record(
                ((x1 - x0) * 1000.0).round() / 10.0,
                ((y1 - y0) * 1000.0).round() / 10.0,
            ),
        );
        handle
    }

    fn beam_at(doc: &mut CadDocument, a: [f64; 2], b: [f64; 2], width_cm: f64) -> Handle {
        let handle = mline(doc, &[a, b], false);
        place(doc, handle, &beam_record(width_cm, BeamKind::Dropped));
        handle
    }

    fn wall_at(doc: &mut CadDocument, a: [f64; 2], b: [f64; 2]) -> Handle {
        let handle = line(doc, a, b);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Continuous,
            }),
        );
        handle
    }

    fn slab_on(doc: &mut CadDocument, points: &[[f64; 2]], flagged: bool) -> Handle {
        let handle = polyline(doc, points, flagged);
        place(doc, handle, &slab_record(20.0));
        handle
    }

    fn has(warnings: &[String], needle: &str) -> bool {
        warnings.iter().any(|w| w.contains(needle))
    }

    #[test]
    fn a_beam_end_short_of_a_column_face_is_named_with_its_gap() {
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        beam_at(&mut doc, [-3.0, 0.35], [-0.03, 0.35], 30.0);

        let warnings = warnings_of(&doc);
        assert!(
            has(&warnings, "3.0 cm short of column face"),
            "{warnings:?}"
        );
        assert!(
            warnings.iter().any(|w| w.starts_with("Beam ")),
            "{warnings:?}"
        );
        // STRUCTCHECK warns of it too: its body stops short of the column as its axis does.
        let model = Model::read(&doc).expect("the drawing has units");
        let texts: Vec<String> = findings(&model).into_iter().map(|f| f.text).collect();
        assert!(has(&texts, "3.0 cm short of column face"), "{texts:?}");
        assert!(notes(&model).is_empty());

        // A beam 50 cm wide whose axis passes 10 cm above the column (y = 0.7) and whose body rests 15 cm on it:
        // STRUCTCHECK notes that end and does not warn of it; ETABSOUT warns of it as before.
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        column_at(&mut doc, 2.85, 3.15, 0.65, 0.95);
        let beam = beam_at(&mut doc, [0.0, 0.8], [3.0, 0.8], 50.0);
        let model = Model::read(&doc).expect("the drawing has units");
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
        let said = notes(&model);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0].text.starts_with("Beam ")
                && said[0].text.ends_with(
                    ": carried by its body; its axis does not reach the column (10.0 cm from it)"
                ),
            "{said:?}"
        );
        assert_eq!(said[0].handles[0], beam.value());
        assert!(
            has(&run(&model), "10.0 cm short of column face"),
            "{:?}",
            run(&model)
        );

        // The same for an axis running 4 cm beside the column, inside the connection model's slack: a beam 30 cm
        // wide whose body rests 11 cm on it is carried by its body.
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        column_at(&mut doc, 2.85, 3.15, 0.65, 0.95);
        beam_at(&mut doc, [0.0, 0.74], [3.0, 0.74], 30.0);
        let model = Model::read(&doc).expect("the drawing has units");
        assert!(findings(&model).is_empty(), "{:?}", findings(&model));
        let said = notes(&model);
        assert_eq!(said.len(), 1, "{said:?}");
        assert!(
            said[0]
                .text
                .ends_with(": carried by its body; its axis does not reach the column (4.0 cm from it)"),
            "{said:?}"
        );
    }

    #[test]
    fn an_end_on_a_column_face_or_inside_a_column_is_joined() {
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        // The far ends sit in their own columns, so only the two joins are tested.
        column_at(&mut doc, -3.15, -2.85, 0.2, 0.5);
        column_at(&mut doc, 2.85, 3.15, 0.2, 0.5);
        beam_at(&mut doc, [-3.0, 0.35], [0.0, 0.35], 30.0);
        beam_at(&mut doc, [0.15, 0.35], [3.0, 0.35], 30.0);
        let warnings = warnings_of(&doc);
        assert!(warnings.is_empty(), "{warnings:?}");
    }

    #[test]
    fn a_t_end_on_a_mid_span_is_joined_and_a_wall_end_8_8_cm_off_the_lines_is_named() {
        let mut doc = metre_doc();
        // Every free end sits in a column, so only the deliberate defect remains.
        column_at(&mut doc, -0.15, 0.15, 4.65, 5.35);
        column_at(&mut doc, 9.85, 10.15, 4.65, 5.35);
        column_at(&mut doc, 4.85, 5.15, -0.15, 0.15);
        column_at(&mut doc, 4.85, 5.15, 7.65, 8.35);
        wall_at(&mut doc, [0.0, 5.0], [10.0, 5.0]);
        // The beam's end lands on the wall's mid-span: a T, joined.
        beam_at(&mut doc, [5.0, 0.0], [5.0, 5.0], 30.0);
        // This wall starts 8.8 cm above the wall's centreline.
        wall_at(&mut doc, [5.0, 5.088], [5.0, 8.0]);

        let warnings = warnings_of(&doc);
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(warnings[0].starts_with("Wall "), "{warnings:?}");
        assert!(
            warnings[0]
                .ends_with(" end at (5.00, 5.09): 8.8 cm from the nearest beam/wall centreline"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_sub_millimetre_near_miss_is_still_reported_and_named() {
        let mut doc = metre_doc();
        wall_at(&mut doc, [0.0, 5.0], [10.0, 5.0]);
        beam_at(&mut doc, [5.0, 5.0004], [5.0, 9.0], 30.0);

        let warnings = warnings_of(&doc);
        assert!(
            has(
                &warnings,
                "0.04 cm from the nearest beam/wall centreline (near miss: ETABS will not join it)"
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_slab_corner_on_a_centreline_or_in_a_column_is_valid() {
        let mut doc = metre_doc();
        column_at(&mut doc, -0.15, 0.15, -0.35, 0.35);
        column_at(&mut doc, 9.85, 10.15, -0.35, 0.35);
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        // Corners exactly on the centreline (5, 0), and in the two columns.
        slab_on(
            &mut doc,
            &[[0.0, 0.3], [5.0, 0.0], [10.0, 0.3], [5.0, 4.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert_eq!(
            warnings.iter().filter(|w| w.contains("vertex")).count(),
            1,
            "only (5.00, 4.00) is off every centreline: {warnings:?}"
        );
        assert!(has(&warnings, "vertex at (5.00, 4.00)"), "{warnings:?}");
    }

    #[test]
    fn a_slab_corner_at_the_beam_face_is_named_with_its_distance_and_the_width_it_is_in() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        // Two corners on the centreline, two at the outer face (0.15 off it).
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 0.15], [0.0, 0.15]],
            true,
        );

        let warnings = warnings_of(&doc);
        let vertices: Vec<&String> = warnings.iter().filter(|w| w.contains("vertex")).collect();
        assert_eq!(vertices.len(), 2, "{warnings:?}");
        for (warning, at) in vertices.iter().zip(["(10.00, 0.15)", "(0.00, 0.15)"]) {
            assert!(
                warning.contains(&format!("vertex at {at}: 15.0 cm from the nearest beam centreline, inside the beam width; the export keeps it where it is")),
                "{warning}"
            );
        }
    }

    #[test]
    fn a_slab_corner_beyond_the_beam_width_is_named_with_its_distance_only() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 0.18], [0.0, 0.18]],
            true,
        );

        let warnings = warnings_of(&doc);
        assert!(
            has(
                &warnings,
                "18.0 cm from the nearest beam centreline; the export keeps it where it is"
            ),
            "{warnings:?}"
        );
        assert!(!has(&warnings, "inside the beam width"), "{warnings:?}");
    }

    #[test]
    fn a_slab_corner_under_a_millimetre_off_a_centreline_is_a_near_miss() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 4.0], [5.0, 0.0004]],
            true,
        );
        let warnings = warnings_of(&doc);
        let vertices: Vec<&String> = warnings.iter().filter(|w| w.contains("vertex")).collect();
        assert_eq!(vertices.len(), 2, "(10, 4) and the near miss: {warnings:?}");
        assert!(
            vertices[1].ends_with(
                "vertex at (5.00, 0.00): 0.04 cm from the nearest beam centreline (near miss: ETABS will not join it); the export keeps it where it is"
            ),
            "{}",
            vertices[1]
        );
        assert!(!vertices[1].contains("inside"), "{}", vertices[1]);
    }

    #[test]
    fn a_slab_corner_past_a_free_beam_end_is_not_inside_the_beam_width() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        // 10 cm along and 5 cm across from the free end: within the 15 cm half width
        // of the end point, but the foot of its perpendicular is past the beam.
        slab_on(&mut doc, &[[0.0, 0.0], [10.1, 0.05], [10.0, 4.0]], true);
        let warnings = warnings_of(&doc);
        let corner = warnings
            .iter()
            .find(|w| w.contains("vertex at (10.10, 0.05)"))
            .expect("the corner is named");
        assert!(
            corner.contains("11.2 cm from the nearest beam centreline;")
                && !corner.contains("inside"),
            "{corner}"
        );
        // Along the beam, with the foot on it, the same distance is inside the width.
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [10.0, 0.0], 30.0);
        slab_on(&mut doc, &[[0.0, 0.0], [9.9, 0.05], [10.0, 4.0]], true);
        let warnings = warnings_of(&doc);
        assert!(
            has(&warnings, "vertex at (9.90, 0.05): 5.0 cm from the nearest beam centreline, inside the beam width"),
            "{warnings:?}"
        );
    }

    #[test]
    fn a_slab_corner_inside_a_wall_thickness_says_wall() {
        let mut doc = metre_doc();
        wall_at(&mut doc, [0.0, 0.0], [10.0, 0.0]);
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [10.0, 0.0], [10.0, 0.1], [0.0, 0.1]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(
            has(
                &warnings,
                "10.0 cm from the nearest wall centreline, inside the wall width"
            ),
            "{warnings:?}"
        );
    }

    #[test]
    fn an_open_column_or_slab_boundary_is_named() {
        let mut doc = metre_doc();
        let open_column = polyline(&mut doc, &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7]], false);
        place(&mut doc, open_column, &column_record(30.0, 70.0));
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0], [0.0, 0.0]],
            false,
        );
        slab_on(
            &mut doc,
            &[[10.0, 0.0], [14.0, 0.0], [14.0, 4.0], [10.0, 4.0]],
            false,
        );

        let warnings = warnings_of(&doc);
        assert!(
            Model::read(&doc)
                .unwrap()
                .unsupported
                .iter()
                .any(|warning| warning.contains("Column ") && warning.contains("column INSERT"))
                && has(&warnings, "boundary is open"),
            "{warnings:?}"
        );
        assert_eq!(
            warnings.iter().filter(|w| w.contains("boundary is open")).count(),
            1,
            "the malformed column is unsupported; only the open slab has an open boundary: {warnings:?}"
        );
    }

    #[test]
    fn slabs_sharing_an_edge_on_a_beam_do_not_overlap() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [4.0, 0.0], [4.0, 4.0], 30.0);
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        slab_on(
            &mut doc,
            &[[4.0, 0.0], [8.0, 0.0], [8.0, 4.0], [4.0, 4.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(!has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn adjacent_slabs_sharing_an_exact_edge_do_not_overlap() {
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[
                [-8.55, 21.25],
                [-4.3, 21.25],
                [-4.3, 16.525],
                [-8.55, 16.525],
            ],
            true,
        );
        slab_on(
            &mut doc,
            &[
                [-4.3, 21.25],
                [-1.8832, 21.25],
                [-1.8832, 16.525],
                [-4.3, 16.525],
            ],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(!has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn a_two_micron_sliver_where_two_slab_edges_miss_each_other_is_not_an_overlap() {
        // Ibrahim's sample has edges like this: the second slab's left edge sits
        // 2.2 micrometres left of the first slab's right edge. A penetration under
        // 1 mm is not an overlap; it is reported as the edges' distance.
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[
                [-8.55, 21.25],
                [-4.300_000_36, 21.25],
                [-4.300_000_36, 16.525],
                [-8.55, 16.525],
            ],
            true,
        );
        slab_on(
            &mut doc,
            &[
                [-4.300_002_6, 21.25],
                [-1.88, 21.25],
                [-1.88, 16.525],
                [-4.300_002_6, 16.525],
            ],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(!has(&warnings, "overlap near"), "{warnings:?}");
        assert!(has(&warnings, "edges 2.2 µm apart"), "{warnings:?}");
    }

    #[test]
    fn identical_slabs_overlap() {
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn a_slab_inside_another_overlaps_even_when_they_share_edges() {
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [8.0, 0.0], [8.0, 8.0], [0.0, 8.0]],
            true,
        );
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn crossing_slabs_overlap() {
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        slab_on(
            &mut doc,
            &[[2.0, 2.0], [6.0, 2.0], [6.0, 6.0], [2.0, 6.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn disjoint_slabs_do_not_overlap() {
        let mut doc = metre_doc();
        slab_on(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        slab_on(
            &mut doc,
            &[[6.0, 0.0], [10.0, 0.0], [10.0, 4.0], [6.0, 4.0]],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(!has(&warnings, "overlap"), "{warnings:?}");
    }

    #[test]
    fn a_drawing_with_nothing_wrong_has_no_warnings() {
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        column_at(&mut doc, 9.85, 10.15, 0.0, 0.7);
        column_at(&mut doc, 4.85, 5.15, 4.65, 5.35);
        beam_at(&mut doc, [0.15, 0.35], [10.0, 0.35], 30.0);
        // Its start meets the first beam's mid-span: a T, joined.
        beam_at(&mut doc, [5.0, 0.35], [5.0, 5.0], 30.0);
        assert!(warnings_of(&doc).is_empty(), "{:?}", warnings_of(&doc));
    }

    #[test]
    fn gap_text_keeps_the_decimals_a_gap_needs() {
        assert_eq!(gap_text(0.03), "3.0 cm");
        assert_eq!(gap_text(0.088), "8.8 cm");
        assert_eq!(gap_text(0.0004), "0.04 cm");
        assert_eq!(gap_text(0.000_001), "1.0e-4 cm");
    }

    #[test]
    fn a_beam_repeated_on_the_same_line_is_warned_as_a_duplicate() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [6.0, 0.0], 30.0);
        beam_at(&mut doc, [6.0, 0.0], [0.0, 0.0], 30.0);
        let warnings = warnings_of(&doc);
        assert!(has(&warnings, "duplicate beam"), "{warnings:?}");
    }

    #[test]
    fn collinear_beams_that_share_a_stretch_are_warned_as_an_overlap() {
        let mut doc = metre_doc();
        beam_at(&mut doc, [0.0, 0.0], [6.0, 0.0], 30.0);
        beam_at(&mut doc, [4.0, 0.0], [10.0, 0.0], 30.0);
        let warnings = warnings_of(&doc);
        assert!(
            has(&warnings, "overlap") && has(&warnings, "(4.00, 0.00) to (6.00, 0.00)"),
            "{warnings:?}"
        );
    }

    #[test]
    fn the_corners_at_the_face_of_two_perpendicular_beams_are_named_including_the_miter_corner() {
        // Two beams leave the node (0, 0) at right angles. A slab drawn on their
        // faces has no corner on a centreline (the old rule let the miter corner
        // (-hw, -hw) through as a square cap): all four are named.
        let mut doc = metre_doc();
        column_at(&mut doc, 3.85, 4.15, -0.15, 0.15);
        column_at(&mut doc, -0.15, 0.15, 3.85, 4.15);
        beam_at(&mut doc, [0.0, 0.0], [4.0, 0.0], 30.0);
        beam_at(&mut doc, [0.0, 0.0], [0.0, 4.0], 30.0);
        slab_on(
            &mut doc,
            &[[-0.15, -0.15], [0.15, -0.15], [0.15, 0.15], [-0.15, 0.15]],
            true,
        );
        let warnings = warnings_of(&doc);
        let vertices: Vec<&String> = warnings.iter().filter(|w| w.contains("vertex")).collect();
        assert_eq!(vertices.len(), 4, "{warnings:?}");
        assert!(
            vertices[0]
                .contains("vertex at (-0.15, -0.15): 21.2 cm from the nearest beam centreline;"),
            "the miter corner is past both beams' ends: {}",
            vertices[0]
        );
        for warning in &vertices[1..] {
            assert!(
                warning.contains("15.0 cm from the nearest beam centreline, inside the beam width"),
                "{warning}"
            );
        }
    }

    #[test]
    fn a_slab_corner_far_from_both_beams_is_named() {
        let mut doc = metre_doc();
        column_at(&mut doc, 3.85, 4.15, -0.15, 0.15);
        column_at(&mut doc, -0.15, 0.15, 3.85, 4.15);
        beam_at(&mut doc, [0.0, 0.0], [4.0, 0.0], 30.0);
        beam_at(&mut doc, [0.0, 0.0], [0.0, 4.0], 30.0);
        slab_on(
            &mut doc,
            &[
                [-0.4, -0.4],
                [-0.15, -0.4],
                [-0.15, -0.15],
                [0.15, -0.15],
                [0.15, 0.15],
                [-0.15, 0.15],
            ],
            true,
        );
        let warnings = warnings_of(&doc);
        assert!(
            has(&warnings, "Slab ") && has(&warnings, "vertex at (-0.40, -0.40)"),
            "{warnings:?}"
        );
    }

    /// Whether `at` is the point `expected` (drawing units) up to rounding.
    fn is_at(at: Option<[f64; 2]>, expected: [f64; 2]) -> bool {
        at.is_some_and(|p| (p[0] - expected[0]).abs() < 1e-6 && (p[1] - expected[1]).abs() < 1e-6)
    }

    #[test]
    fn a_finding_has_the_text_of_its_warning_the_handles_it_names_and_its_place() {
        let mut doc = metre_doc();
        column_at(&mut doc, 0.0, 0.3, 0.0, 0.7);
        let short = beam_at(&mut doc, [-3.0, 0.35], [-0.03, 0.35], 30.0);
        let first = beam_at(&mut doc, [10.0, 0.0], [16.0, 0.0], 30.0);
        let second = beam_at(&mut doc, [14.0, 0.0], [20.0, 0.0], 30.0);
        let model = Model::read(&doc).expect("the drawing has units");
        let found = findings(&model);

        // `run` is the same warnings as plain texts, in the same order.
        let texts: Vec<String> = found.iter().map(|f| f.text.clone()).collect();
        assert_eq!(texts, run(&model));
        // Every finding names at least one object, every handle is in its text, and it has a place.
        for finding in &found {
            assert!(!finding.handles.is_empty(), "{finding:?}");
            for handle in &finding.handles {
                assert!(finding.text.contains(&format!("{handle:X}")), "{finding:?}");
            }
            assert!(finding.at.is_some(), "{finding:?}");
        }

        let find = |needle: &str| {
            found
                .iter()
                .find(|f| f.text.contains(needle))
                .unwrap_or_else(|| panic!("no finding with {needle:?}: {found:?}"))
        };
        // A beam end 3 cm short of a column face: the beam, at its end (a metre drawing is in metres).
        let end = find("3.0 cm short of column face");
        assert_eq!(end.handles, vec![short.value()]);
        assert!(is_at(end.at, [-0.03, 0.35]), "{end:?}");
        // Two beams sharing 14 m to 16 m on one line: both beams, at the middle of the shared stretch.
        let overlap = find("overlap: beam");
        assert_eq!(overlap.handles, vec![first.value(), second.value()]);
        assert!(is_at(overlap.at, [15.0, 0.0]), "{overlap:?}");
    }

    #[test]
    fn a_millimetre_drawing_gives_its_finding_places_in_millimetres() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4;
        // An open slab with no beam or wall in the drawing: each of its four vertices is a warning,
        // then its open boundary (at the last vertex).
        let slab = slab_on(
            &mut doc,
            &[
                [10000.0, 0.0],
                [14000.0, 0.0],
                [14000.0, 4000.0],
                [10000.0, 4000.0],
            ],
            false,
        );
        let found = findings(&Model::read(&doc).expect("the drawing has units"));
        assert_eq!(found.len(), 5, "{found:?}");
        let places = [
            [10000.0, 0.0],
            [14000.0, 0.0],
            [14000.0, 4000.0],
            [10000.0, 4000.0],
            [10000.0, 4000.0],
        ];
        for (finding, place) in found.iter().zip(places) {
            assert_eq!(finding.handles, vec![slab.value()], "{finding:?}");
            assert!(
                is_at(finding.at, place),
                "{finding:?} should be at {place:?}"
            );
        }
        assert!(found[4].text.contains("boundary is open"), "{found:?}");
    }

    /// A closed slab outline of `slab_type` and 20 cm over `points`.
    fn slab_of(doc: &mut CadDocument, points: &[[f64; 2]], slab_type: SlabType) -> Handle {
        let handle = polyline(doc, points, true);
        place(
            doc,
            handle,
            &StructRecord::Object(StructKind::Slab {
                slab_type,
                thickness_cm: 20.0,
                band_cm: 30.0,
                topping_cm: 7.0,
                rib: None,
                level: None,
            }),
        );
        handle
    }

    /// A 30 cm beam on every edge of `points`: the bay the slab over them is drawn on.
    fn frame(doc: &mut CadDocument, points: &[[f64; 2]]) {
        for (index, a) in points.iter().enumerate() {
            beam_at(doc, *a, points[(index + 1) % points.len()], 30.0);
        }
    }

    /// The rectangle `0..x` by `0..y` (metres), counter-clockwise.
    fn bay(x: f64, y: f64) -> Vec<[f64; 2]> {
        vec![[0.0, 0.0], [x, 0.0], [x, y], [0.0, y]]
    }

    /// The findings about rib direction in `doc` (the other slab warnings are left out).
    fn rib_findings(doc: &CadDocument) -> Vec<Finding> {
        let model = Model::read(doc).expect("the drawing has units");
        findings(&model)
            .into_iter()
            .filter(|f| {
                f.text.contains("the rule gives") || f.text.contains("two-way (XY-DIR) expected")
            })
            .collect()
    }

    /// The rib finding of one slab of `slab_type` over a `x` by `y` m bay, if any.
    fn rib_text(x: f64, y: f64, slab_type: SlabType) -> Option<String> {
        let mut doc = metre_doc();
        frame(&mut doc, &bay(x, y));
        let slab = slab_of(&mut doc, &bay(x, y), slab_type);
        let found = rib_findings(&doc);
        assert!(found.len() <= 1, "{found:?}");
        found.first().map(|f| {
            assert_eq!(f.handles, vec![slab.value()], "{f:?}");
            assert!(
                f.text.starts_with(&format!("Slab {:X} at (", slab.value())),
                "{f:?}"
            );
            f.text.clone()
        })
    }

    #[test]
    fn ribs_along_the_long_span_are_warned_with_the_direction_the_rule_gives() {
        // 7.20 along X by 4.00 along Y: the short span is Y, so the rule gives Y-DIR (ribs along Y).
        let mut doc = metre_doc();
        frame(&mut doc, &bay(7.2, 4.0));
        let slab = slab_of(&mut doc, &bay(7.2, 4.0), SlabType::HollowX);
        let found = rib_findings(&doc);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(
            found[0].text,
            format!(
                "Slab {:X} at (3.60, 2.00): ribs along the long span 7.20 x 4.00 m; the rule gives Y-DIR",
                slab.value()
            )
        );
        assert_eq!(found[0].handles, vec![slab.value()]);
        assert!(is_at(found[0].at, [3.6, 2.0]), "{found:?}");
        // The same text comes out of `run`.
        assert!(has(&warnings_of(&doc), &found[0].text));
    }

    #[test]
    fn the_direction_the_rule_gives_has_no_warning_and_the_tall_bay_is_the_mirror() {
        assert_eq!(rib_text(7.2, 4.0, SlabType::HollowY), None);
        // 4.00 along X by 7.20 along Y: X-DIR is right and Y-DIR is along the long span.
        assert_eq!(rib_text(4.0, 7.2, SlabType::HollowX), None);
        let wrong = rib_text(4.0, 7.2, SlabType::HollowY).expect("Y-DIR is along the long span");
        assert!(
            wrong.ends_with(": ribs along the long span 7.20 x 4.00 m; the rule gives X-DIR"),
            "{wrong}"
        );
    }

    #[test]
    fn a_short_span_over_five_metres_wants_two_way_ribs_and_exactly_five_does_not() {
        // 6 x 6: two-way is right, one-way is warned.
        assert_eq!(rib_text(6.0, 6.0, SlabType::HollowXY), None);
        for one_way in [SlabType::HollowX, SlabType::HollowY] {
            let text = rib_text(6.0, 6.0, one_way).expect("a one-way 6 x 6 bay is warned");
            assert!(
                text.ends_with(": short span 6.00 m is over 5.00 m: two-way (XY-DIR) expected"),
                "{text}"
            );
        }
        // 6 x 5.00: exactly 5.00 stays one-way (ribs along Y), and two-way is the one warned.
        assert_eq!(rib_text(6.0, 5.0, SlabType::HollowY), None);
        let text = rib_text(6.0, 5.0, SlabType::HollowXY).expect("two-way at 5.00 is warned");
        assert!(
            text.ends_with(
                ": two-way ribs (XY-DIR) where the short span 5.00 m is within 5.00 m; the rule gives Y-DIR"
            ),
            "{text}"
        );
        // 6 x 5.01: one centimetre over: two-way.
        assert_eq!(rib_text(6.0, 5.01, SlabType::HollowXY), None);
        let text = rib_text(6.0, 5.01, SlabType::HollowY).expect("one-way at 5.01 is warned");
        assert!(
            text.ends_with(": short span 5.01 m is over 5.00 m: two-way (XY-DIR) expected"),
            "{text}"
        );
    }

    #[test]
    fn a_square_bay_takes_either_one_way_direction() {
        assert_eq!(rib_text(4.0, 4.0, SlabType::HollowX), None);
        assert_eq!(rib_text(4.0, 4.0, SlabType::HollowY), None);
        let text = rib_text(4.0, 4.0, SlabType::HollowXY).expect("two-way at 4 x 4 is warned");
        assert!(
            text.ends_with(
                ": two-way ribs (XY-DIR) where the short span 4.00 m is within 5.00 m; the rule gives X-DIR or Y-DIR"
            ),
            "{text}"
        );
    }

    #[test]
    fn a_slab_drawn_at_the_beam_faces_is_not_judged_on_a_span_that_is_not_the_centreline_span() {
        // The beams make a 5.15 x 6.00 m bay on their centrelines: the short span is over
        // 5.00 m, so the rule gives XY-DIR. A hand-drawn outline at the faces of 30 cm
        // beams is 4.85 m across, which would read as a false "within 5.00 m" warning.
        let centres = [[0.0, 0.0], [5.15, 0.0], [5.15, 6.0], [0.0, 6.0]];
        let faces = [[0.15, 0.15], [5.0, 0.15], [5.0, 5.85], [0.15, 5.85]];
        let mut doc = metre_doc();
        frame(&mut doc, &centres);
        slab_of(&mut doc, &faces, SlabType::HollowXY);
        assert!(rib_findings(&doc).is_empty(), "{:?}", rib_findings(&doc));
        // The corners off the centrelines are still reported by their own check.
        assert!(has(&warnings_of(&doc), "vertex at"), "{:?}", warnings_of(&doc));
        // The same outline on the centrelines is judged: one-way ribs are warned.
        let mut doc = metre_doc();
        frame(&mut doc, &centres);
        slab_of(&mut doc, &centres, SlabType::HollowY);
        let found = rib_findings(&doc);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0].text.ends_with(": short span 5.15 m is over 5.00 m: two-way (XY-DIR) expected"),
            "{found:?}"
        );
    }

    #[test]
    fn a_bay_that_does_not_fill_its_rectangle_is_not_judged() {
        // An L-shape: 44 of the 64 square metres of its 8 x 8 box.
        let mut doc = metre_doc();
        slab_of(
            &mut doc,
            &[[0.0, 0.0], [8.0, 0.0], [8.0, 3.0], [4.0, 3.0], [4.0, 8.0], [0.0, 8.0]],
            SlabType::HollowX,
        );
        assert!(rib_findings(&doc).is_empty());

        // An 8 x 4 bay with a 2 x 2 corner cut away fills 87.5 %: not judged.
        let mut doc = metre_doc();
        slab_of(
            &mut doc,
            &[[0.0, 0.0], [8.0, 0.0], [8.0, 2.0], [6.0, 2.0], [6.0, 4.0], [0.0, 4.0]],
            SlabType::HollowX,
        );
        assert!(rib_findings(&doc).is_empty());

        // The same bay with a 1 x 1 cut fills 96.9 %: judged by its box, 8 x 4, so X-DIR is along the long span.
        let mut doc = metre_doc();
        let cut = [[0.0, 0.0], [8.0, 0.0], [8.0, 3.0], [7.0, 3.0], [7.0, 4.0], [0.0, 4.0]];
        frame(&mut doc, &cut);
        slab_of(&mut doc, &cut, SlabType::HollowX);
        let found = rib_findings(&doc);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(
            found[0]
                .text
                .ends_with(": ribs along the long span 8.00 x 4.00 m; the rule gives Y-DIR"),
            "{found:?}"
        );

        // A square turned 45 degrees fills half its box: not judged.
        let mut doc = metre_doc();
        slab_of(
            &mut doc,
            &[[4.0, 0.0], [8.0, 4.0], [4.0, 8.0], [0.0, 4.0]],
            SlabType::HollowXY,
        );
        assert!(rib_findings(&doc).is_empty());
    }

    #[test]
    fn solid_flat_and_open_slabs_have_no_rib_direction_to_warn_about() {
        for slab_type in [SlabType::Solid, SlabType::Flat] {
            assert_eq!(rib_text(7.2, 4.0, slab_type), None, "{slab_type:?}");
            assert_eq!(rib_text(6.0, 6.0, slab_type), None, "{slab_type:?}");
        }
        // An open boundary has no bay.
        let mut doc = metre_doc();
        slab_on(&mut doc, &bay(7.2, 4.0), false);
        assert!(rib_findings(&doc).is_empty());
    }

    #[test]
    fn the_rib_warning_comes_last_and_every_other_line_is_as_it_was() {
        // A drawing with an existing warning (a beam drawn twice on one line, the slab corners all
        // on centrelines) and a slab with the wrong direction.
        let mut wrong = metre_doc();
        frame(&mut wrong, &bay(7.2, 4.0));
        beam_at(&mut wrong, [0.0, 0.0], [7.2, 0.0], 30.0);
        slab_of(&mut wrong, &bay(7.2, 4.0), SlabType::HollowX);
        let mut right = metre_doc();
        frame(&mut right, &bay(7.2, 4.0));
        beam_at(&mut right, [0.0, 0.0], [7.2, 0.0], 30.0);
        slab_of(&mut right, &bay(7.2, 4.0), SlabType::HollowY);

        let with = warnings_of(&wrong);
        let without = warnings_of(&right);
        assert!(!without.is_empty(), "the fixture needs an existing warning");
        assert!(!has(&without, "the rule gives"), "{without:?}");
        // Warning off: the lines are exactly the old ones; warning on: the same lines, then the new one.
        assert_eq!(with.len(), without.len() + 1, "{with:?}");
        assert_eq!(&with[..without.len()], &without[..]);
        assert!(has(
            &with[without.len()..],
            "ribs along the long span 7.20 x 4.00 m; the rule gives Y-DIR"
        ));
    }

    #[test]
    fn a_millimetre_drawing_gives_the_rib_warning_its_place_in_millimetres() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4;
        // 7200 x 4000 mm drawn 10 m out from the origin.
        let outline = [
            [10000.0, 0.0],
            [17200.0, 0.0],
            [17200.0, 4000.0],
            [10000.0, 4000.0],
        ];
        frame(&mut doc, &outline);
        let slab = polyline(&mut doc, &outline, true);
        place(&mut doc, slab, &slab_record(20.0));
        let found = rib_findings(&doc);
        assert_eq!(found.len(), 1, "{found:?}");
        assert!(is_at(found[0].at, [13600.0, 2000.0]), "{found:?}");
        assert_eq!(
            found[0].text,
            format!(
                "Slab {:X} at (13600.00, 2000.00): ribs along the long span 7.20 x 4.00 m; the rule gives Y-DIR",
                slab.value()
            )
        );
    }

    /// Ibrahim's ETABS sample, read from disk: it is an Autodesk-saved drawing,
    /// so it is not committed. `TYREX_ETABS_SAMPLE` names another copy.
    fn sample_path() -> std::path::PathBuf {
        std::env::var_os("TYREX_ETABS_SAMPLE")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::PathBuf::from(r"L:\TYREX_CAD\TYREX-CAD-build\logs\struct\etabs.dxf")
            })
    }

    /// The sample's layers, read as the records they imply (test adapter only).
    ///
    /// `DXF B wxd` / `DXF HB wxd` / `DXF RIP wxd` / `DXF IB wxd` lines become MLINE
    /// beams of that section (an inverted beam takes the default upper height,
    /// clamped to its depth);
    /// `ET Wall` lines become 25 cm walls; `DXF Col` polylines take their size
    /// from their rectangle; the slab layers become slabs; `DXF Opening`
    /// polylines become openings, and its loose lines (the diagonals the export
    /// makes itself) are dropped. The sample's header says inches, but its
    /// coordinates are metres (its column is 0.75 m across), so the adapter
    /// declares metres.
    fn adapt_sample(source: &CadDocument) -> (CadDocument, Vec<f64>) {
        use crate::structural::{
            BeamKind, ColumnState, SlabType, StructKind, StructRecord, DEFAULT_INVERTED_UPPER_CM,
        };
        use codec::entities::MLine;
        use codec::types::{Handle, Vector3};
        use codec::EntityType;

        let mut doc = CadDocument::new();
        // The measured sizes (cm) that Convert would have to round, because they
        // stand more than 0.01 mm off a tenth.
        let mut adjusted: Vec<f64> = Vec::new();
        doc.header.insertion_units = 6;
        let place_clone = |doc: &mut CadDocument, mut entity: EntityType| -> Handle {
            entity.common_mut().handle = Handle::NULL;
            entity.common_mut().owner_handle = Handle::NULL;
            doc.add_entity(entity).expect("the sample entity is added")
        };
        // Columns are drawn with COLUMN, which regenerates the slabs around a
        // new column. The sample's slab outlines are copied as drawn (one
        // crosses itself by under a micrometre), so the columns go in first and
        // no slab is regenerated while the sample is transcribed.
        let is_column = |entity: &&EntityType| entity.common().layer == "DXF Col";
        let columns_first = source
            .entities()
            .filter(is_column)
            .chain(source.entities().filter(|entity| !is_column(entity)));
        for entity in columns_first {
            let layer = entity.common().layer.clone();
            match entity {
                EntityType::Line(line) => {
                    let beam = layer
                        .strip_prefix("DXF B ")
                        .map(|size| (size, BeamKind::Dropped))
                        .or_else(|| {
                            layer
                                .strip_prefix("DXF HB ")
                                .map(|size| (size, BeamKind::Hidden))
                        })
                        .or_else(|| {
                            layer
                                .strip_prefix("DXF RIP ")
                                .map(|size| (size, BeamKind::RibUnderWall))
                        })
                        .or_else(|| {
                            layer
                                .strip_prefix("DXF IB ")
                                .map(|size| (size, BeamKind::Inverted))
                        });
                    if let Some((size, kind)) = beam {
                        let (width, depth) = parse_size(size);
                        let (a, b) = (line.start, line.end);
                        if a == b {
                            continue;
                        }
                        let mline = MLine::from_points(&[
                            Vector3::new(a.x, a.y, 0.0),
                            Vector3::new(b.x, b.y, 0.0),
                        ]);
                        let handle = doc
                            .add_entity(EntityType::MLine(mline))
                            .expect("the beam is added");
                        StructRecord::Object(StructKind::Beam {
                            width_cm: width,
                            depth_cm: depth,
                            kind,
                            upper_cm: if kind == BeamKind::Inverted {
                                DEFAULT_INVERTED_UPPER_CM.min(depth)
                            } else {
                                0.0
                            },
                            rebar: None,
                        })
                        .write(&mut doc, handle)
                        .expect("the beam record is stored");
                    } else if layer == "ET Wall" {
                        let handle = place_clone(&mut doc, EntityType::Line(line.clone()));
                        StructRecord::Object(StructKind::Wall {
                            thickness_cm: 25.0,
                            state: ColumnState::Continuous,
                        })
                        .write(&mut doc, handle)
                        .expect("the wall record is stored");
                    }
                }
                EntityType::LwPolyline(poly) => {
                    let record = match layer.as_str() {
                        "DXF Col" => {
                            let mut rectangle = poly.clone();
                            rectangle.is_closed = true;
                            // One sample column is open with a fifth vertex part-way
                            // along its closing side: (11.350000007103517, 17.2499999)
                            // lies between the fourth corner (same x, 17.8999997) and the
                            // first (x 1.1e-9 m off), within the 1e-6 right-angle
                            // tolerance read_rectangle uses, so that vertex is dropped.
                            if rectangle.vertices.len() == 5 {
                                let v = |k: usize| rectangle.vertices[k].location;
                                let (p3, p4, p0) = (v(3), v(4), v(0));
                                let cross = (p0.x - p3.x) * (p4.y - p3.y) - (p0.y - p3.y) * (p4.x - p3.x);
                                let dot = (p4.x - p3.x) * (p0.x - p3.x) + (p4.y - p3.y) * (p0.y - p3.y);
                                let side2 = (p0.x - p3.x).powi(2) + (p0.y - p3.y).powi(2);
                                if cross.abs() <= 1.0e-6 * side2 && dot > 0.0 && dot < side2 {
                                    rectangle.vertices.pop();
                                }
                            }
                            if rectangle.vertices.len() == 3 {
                                // Three successive rectangle corners determine the fourth:
                                // p3 = p0 + p2 - p1. The fixture now draws a complete column.
                                let p0 = rectangle.vertices[0].location;
                                let p1 = rectangle.vertices[1].location;
                                let p2 = rectangle.vertices[2].location;
                                rectangle.vertices.push(codec::entities::LwVertex::new(
                                    codec::types::Vector2::new(
                                        p0.x + p2.x - p1.x,
                                        p0.y + p2.y - p1.y,
                                    ),
                                ));
                            }
                            let rectangle =
                                crate::modules::structure::column::read_rectangle(&rectangle)
                                    .expect("sample rectangle");
                            let mut size = |name, measured: f64| {
                                let (size, moved) =
                                    crate::structural::record::rounded_size(name, measured * 100.0)
                                        .expect("sample column size");
                                if moved {
                                    adjusted.push(measured * 100.0);
                                }
                                size
                            };
                            let width = size("Width", rectangle.width);
                            let depth = size("Depth", rectangle.depth);
                            let centre =
                                rectangle.corners.iter().copied().sum::<glam::DVec2>() / 4.0;
                            let along = rectangle.corners[1] - rectangle.corners[0];
                            let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
                            std::mem::swap(&mut app.active_scene_for_test().document, &mut doc);
                            crate::modules::structure::column::test_support::draw(
                                &mut app,
                                width,
                                depth,
                                ColumnState::Continuous,
                                glam::DVec3::new(centre.x, centre.y, 0.0),
                                along.y.atan2(along.x).to_degrees(),
                            );
                            std::mem::swap(&mut app.active_scene_for_test().document, &mut doc);
                            continue;
                        }
                        "DXF X-DIR" => Some(slab(SlabType::HollowX, 20.0)),
                        "DXF Y-DIR" => Some(slab(SlabType::HollowY, 20.0)),
                        "DXF XY-DIR" => Some(slab(SlabType::HollowXY, 20.0)),
                        "DXF Solid" => Some(slab(SlabType::Solid, 15.0)),
                        "DXF SLAB" => Some(slab(SlabType::Flat, 20.0)),
                        "DXF Opening" => Some(StructRecord::Object(StructKind::Opening)),
                        _ => None,
                    };
                    if let Some(record) = record {
                        let handle = place_clone(&mut doc, EntityType::LwPolyline(poly.clone()));
                        record
                            .write(&mut doc, handle)
                            .expect("the record is stored");
                    }
                }
                _ => {}
            }
        }
        (doc, adjusted)
    }

    fn slab(slab_type: SlabType, thickness_cm: f64) -> crate::structural::StructRecord {
        crate::structural::StructRecord::Object(crate::structural::StructKind::Slab {
            slab_type,
            thickness_cm,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
    }

    /// `30x70` or `35X70` as (width, depth) in centimetres.
    fn parse_size(text: &str) -> (f64, f64) {
        let lower = text.to_ascii_lowercase();
        let (w, d) = lower.split_once('x').expect("a beam layer names its size");
        (
            w.trim().parse().expect("a width"),
            d.trim().parse().expect("a depth"),
        )
    }

    #[test]
    #[ignore = "needs Ibrahim's ETABS sample on disk; run with --ignored"]
    fn the_etabs_sample_reports_its_measured_defects_and_its_nodes_are_reproduced() {
        let path = sample_path();
        let bytes = std::fs::read(&path)
            .unwrap_or_else(|error| panic!("the sample is at {}: {error}", path.display()));
        let source = crate::io::load_bytes("etabs.dxf", bytes).expect("the sample loads");
        let (doc, adjusted) = adapt_sample(&source);
        // Only one sample column is off the tenth by more than drawing noise (a
        // 58.2288 cm side); the 84.99997 ones convert with no adjustment.
        assert_eq!(adjusted.len(), 1, "{adjusted:?}");
        assert!((adjusted[0] - 58.2288).abs() < 1.0e-3, "{adjusted:?}");

        let model = Model::read(&doc).expect("the adapted sample has units");
        assert!(model.unsupported.is_empty(), "{:?}", model.unsupported);
        let count = |kind: Kind| model.members.iter().filter(|m| m.kind == kind).count();
        let areas = |kind: Kind| model.areas.iter().filter(|a| a.kind == kind).count();
        eprintln!(
            "objects: beams {} walls {} columns {} slabs {} openings {} (open columns {}, open slabs {})",
            count(Kind::Beam),
            count(Kind::Wall),
            areas(Kind::Column),
            areas(Kind::Slab),
            areas(Kind::Opening),
            model.areas.iter().filter(|a| a.kind == Kind::Column && a.open).count(),
            model.areas.iter().filter(|a| a.kind == Kind::Slab && a.open).count(),
        );

        let warnings = run(&model);
        for warning in &warnings {
            eprintln!("warning: {warning}");
        }
        eprintln!("total warnings: {}", warnings.len());
        let mentions = |needle: &str| warnings.iter().filter(|w| w.contains(needle)).count();
        // Measured on the sample (see the handoff): two wall ends 8.8 cm off every
        // line, two sub-millimetre beam near misses. The sample's two
        // open column outlines are drawn as complete COLUMN blocks.
        // The brief's six beam ends "1-5 cm short of a column face" are not in
        // the sample: no free beam end lies within 5 cm of a column face.
        assert_eq!(mentions("8.8 cm from the nearest beam/wall centreline"), 2);
        let near_miss_ends = warnings
            .iter()
            .filter(|w| w.starts_with("Beam ") && w.contains("(near miss: ETABS will not join it)"))
            .count();
        assert_eq!(near_miss_ends, 2);
        assert_eq!(mentions("short of column face"), 0);
        assert_eq!(
            mentions("Column "),
            0,
            "COLUMN draws closed nominal block outlines"
        );

        // Slab corners off the centrelines, now also those inside a beam's width
        // (the outer floor edge at the beam face). Measured on the sample: ten, not
        // the nine S1.md counted: five on the big floor outline 15-18 cm off a wall
        // line, two 7.5 cm off a beam line, and three sub-millimetre near misses
        // (2.8e-4 cm twice, 1.7e-3 cm) that a micrometre tolerance still counts.
        let distance_cm = |warning: &str| -> f64 {
            warning
                .split_once("): ")
                .and_then(|(_, rest)| rest.split_whitespace().next())
                .and_then(|token| token.parse().ok())
                .unwrap_or_else(|| panic!("a distance in {warning}"))
        };
        let slab_vertices: Vec<&String> = warnings
            .iter()
            .filter(|w| {
                w.starts_with("Slab ")
                    && w.contains(" vertex at (")
                    && !w.contains("boundary is open")
            })
            .collect();
        assert_eq!(slab_vertices.len(), 10, "{slab_vertices:?}");
        let far = slab_vertices
            .iter()
            .filter(|w| (7.0..=18.0).contains(&distance_cm(w)))
            .count();
        let near = slab_vertices
            .iter()
            .filter(|w| distance_cm(w) < 0.01)
            .count();
        assert_eq!((far, near), (7, 3), "{slab_vertices:?}");
        assert!(slab_vertices
            .iter()
            .all(|w| w.ends_with("; the export keeps it where it is")));
        // The three sub-millimetre ones say near miss, as the beam ends do, and the
        // 7.5 cm ones say they are inside the beam width.
        assert_eq!(
            slab_vertices
                .iter()
                .filter(|w| w.contains("(near miss: ETABS will not join it)"))
                .count(),
            3
        );
        assert_eq!(
            slab_vertices
                .iter()
                .filter(|w| w.contains("inside the beam width"))
                .count(),
            2
        );

        let export = etabs::export(&model).expect("the sample exports");
        let sample_nodes: Vec<[f64; 2]> = source
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(l)
                    if l.common.layer.starts_with("DXF B ")
                        || l.common.layer.starts_with("DXF HB ")
                        || l.common.layer.starts_with("DXF RIP ")
                        || l.common.layer.starts_with("DXF IB ")
                        || l.common.layer == "ET Wall" =>
                {
                    Some([[l.start.x, l.start.y], [l.end.x, l.end.y]])
                }
                _ => None,
            })
            .flatten()
            .collect();
        // The sample's centreline pieces, to tell a joined end from a stray one.
        let sample_pieces: Vec<([f64; 2], [f64; 2])> = source
            .entities()
            .filter_map(|entity| match entity {
                EntityType::Line(l)
                    if l.common.layer.starts_with("DXF B ")
                        || l.common.layer.starts_with("DXF HB ")
                        || l.common.layer.starts_with("DXF RIP ")
                        || l.common.layer.starts_with("DXF IB ")
                        || l.common.layer == "ET Wall" =>
                {
                    Some(([l.start.x, l.start.y], [l.end.x, l.end.y]))
                }
                _ => None,
            })
            .collect();
        let mut exported_members = 0;
        let mut moved = 0;
        for exported in export.document.entities() {
            if let EntityType::Line(l) = exported {
                let member_layer = l.common.layer.starts_with("DXF B ")
                    || l.common.layer.starts_with("DXF HB ")
                    || l.common.layer.starts_with("DXF RIP ")
                    || l.common.layer.starts_with("DXF IB ")
                    || l.common.layer.starts_with("DXF Wall ");
                if !member_layer {
                    continue;
                }
                exported_members += 1;
                for end in [[l.start.x, l.start.y], [l.end.x, l.end.y]] {
                    if sample_nodes.contains(&end) {
                        continue;
                    }
                    // Joined by the model: an end within a micrometre of another
                    // end, or of a centreline, is written on that node or on the line.
                    let on_node = sample_nodes
                        .iter()
                        .any(|node| distance(*node, end) <= COINCIDENCE_M);
                    let on_line = sample_pieces
                        .iter()
                        .any(|(a, b)| distance_to_piece(end, *a, *b) <= COINCIDENCE_M);
                    assert!(
                        on_node || on_line,
                        "exported end {end:?} is more than a micrometre from the sample"
                    );
                    moved += 1;
                }
            }
        }
        eprintln!("exported ends written on a joined node or centreline, not the sample's own bits: {moved}");
        eprintln!("exported beam and wall lines: {exported_members}");
        assert_eq!(
            exported_members, 68,
            "59 beams and 9 walls, no mid-span crossings"
        );

        // The export never moves a slab corner, the ones the checks name included:
        // every exported slab vertex is a vertex of a sample slab polyline, bit for bit.
        let slab_layers = [
            "DXF X-DIR",
            "DXF Y-DIR",
            "DXF XY-DIR",
            "DXF Solid",
            "DXF SLAB",
        ];
        let drawn: HashSet<[u64; 2]> = source
            .entities()
            .filter_map(|entity| match entity {
                EntityType::LwPolyline(p) if slab_layers.contains(&p.common.layer.as_str()) => {
                    Some(p)
                }
                _ => None,
            })
            .flat_map(|p| p.vertices.iter())
            .map(|v| [v.location.x.to_bits(), v.location.y.to_bits()])
            .collect();
        let mut written = 0;
        for exported in export.document.entities() {
            if let EntityType::LwPolyline(p) = exported {
                let layer = p.common.layer.as_str();
                if !(layer == "DXF X-DIR"
                    || layer == "DXF Y-DIR"
                    || layer == "DXF XY-DIR"
                    || layer.starts_with("DXF Solid "))
                {
                    continue;
                }
                for v in &p.vertices {
                    written += 1;
                    assert!(
                        drawn.contains(&[v.location.x.to_bits(), v.location.y.to_bits()]),
                        "slab vertex {:?} on {layer} is not a drawn vertex",
                        (v.location.x, v.location.y)
                    );
                }
            }
        }
        assert!(written > 100);
    }
}
