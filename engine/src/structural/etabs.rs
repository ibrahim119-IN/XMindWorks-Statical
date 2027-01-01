//! The ETABS DXF export (`ETABSOUT`).
//!
//! A fresh drawing in metres, each structural object on the layer ETABS reads:
//! `DXF ` plus its ETABS name. Columns, slabs and openings are closed
//! polylines (an opening also gets its two diagonals). Beams and walls are one
//! line per centreline piece; a proper mid-span crossing of two pieces splits
//! both at the crossing, the overlap ends of collinear pieces split them too,
//! and a T end is left as it is. A piece that repeats the same section is
//! written once; overlapping different sections refuse the export.
//! Every node is one f64 pair shared by the pieces that meet there. The source
//! drawing is only read.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

use codec::entities::{Line, LwPolyline, LwVertex};
use codec::types::Vector3;
use codec::{CadDocument, EntityType};
use kernel::geom2d::{contains, segment_crossing, Curve, Line as KLine, SegmentCrossing, Tolerance};

use super::model::{
    distance, distance_to_piece, param_on, point_on, resolve_node, tag, Kind, Member, Model,
    Nodes, PieceIndex, Segment, COINCIDENCE_M,
};
use super::{ensure_layer, etabs_layer};

/// `$INSUNITS` for metres, the unit of the ETABS DXF.
const INSUNITS_METRES: i16 = 6;

/// How far from a piece's end a crossing must lie to split the piece. A meeting
/// nearer its end than this is a joint or a T, which ETABS joins without a split.
const SPLIT_MARGIN_M: f64 = 1.0e-4;

/// Analytical snap margin beyond a supporting beam, wall or column face when
/// connecting secondary beams and eccentric/flush column beams to analytical nodes.
const ANALYTICAL_SNAP_MARGIN_M: f64 = 0.05;

/// Maximum analytical extension along a secondary beam's own axis so an acute
/// angle never shoots across a bay.
const MAX_ANALYTICAL_EXTENSION_M: f64 = 1.25;

/// Sine threshold below which two member axes are treated as parallel (~1.1 deg).
const PARALLEL_SINE: f64 = 0.02;

/// Entities written on one ETABS layer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LayerCount {
    pub lines: usize,
    pub polylines: usize,
}

/// The exported drawing and what it holds, per ETABS layer.
pub struct Export {
    pub document: CadDocument,
    pub layers: BTreeMap<String, LayerCount>,
    /// Objects that were not written, each with the reason. An open boundary is
    /// unsupported: it is not closed in the export, and the object is left out.
    pub skipped: Vec<String>,
    /// Objects written differently from their drawing, each with the reason.
    pub notes: Vec<String>,
}

/// Builds the ETABS drawing from `model`.
///
/// Refuses, with the reasons, while the model holds anything it cannot export
/// or holds nothing to export. Nothing is written by this function.
pub fn export(model: &Model) -> Result<Export, Vec<String>> {
    if !model.unsupported.is_empty() {
        return Err(model.unsupported.clone());
    }
    if model.areas.is_empty() && model.members.is_empty() {
        let mut message = "No structural objects to export".to_owned();
        if model.inserts > 0 {
            message.push_str(" (objects inside blocks or xrefs are not read)");
        }
        message.push('.');
        return Err(vec![message]);
    }
    let mut writer = Writer::new();
    write_areas(&mut writer, model).map_err(|error| vec![error])?;
    write_members(&mut writer, model).map_err(|error| vec![error])?;
    Ok(Export {
        document: writer.document,
        layers: writer.layers,
        skipped: writer.skipped,
        notes: writer.notes,
    })
}

/// Accumulates the export: the drawing, the count per layer, and what was
/// skipped or written differently.
struct Writer {
    document: CadDocument,
    layers: BTreeMap<String, LayerCount>,
    skipped: Vec<String>,
    notes: Vec<String>,
}

impl Writer {
    fn new() -> Self {
        let mut document = CadDocument::new();
        document.header.insertion_units = INSUNITS_METRES;
        Self {
            document,
            layers: BTreeMap::new(),
            skipped: Vec::new(),
            notes: Vec::new(),
        }
    }

    fn add(&mut self, entity: EntityType, layer: &str) -> Result<(), String> {
        ensure_layer(&mut self.document, layer);
        self.document
            .add_entity(entity)
            .map(|_| ())
            .map_err(|error| error.to_string())
    }

    /// A closed polyline through `points` (metres), with no repeated last vertex.
    fn polyline(&mut self, layer: &str, points: &[[f64; 2]]) -> Result<(), String> {
        let mut polyline = LwPolyline::new();
        polyline.common.layer = layer.to_owned();
        polyline.vertices = points
            .iter()
            .map(|p| LwVertex::from_coords(p[0], p[1]))
            .collect();
        polyline.is_closed = true;
        self.add(EntityType::LwPolyline(polyline), layer)?;
        self.layers.entry(layer.to_owned()).or_default().polylines += 1;
        Ok(())
    }

    fn line(&mut self, layer: &str, a: [f64; 2], b: [f64; 2]) -> Result<(), String> {
        let mut line =
            Line::from_points(Vector3::new(a[0], a[1], 0.0), Vector3::new(b[0], b[1], 0.0));
        line.common.layer = layer.to_owned();
        self.add(EntityType::Line(line), layer)?;
        self.layers.entry(layer.to_owned()).or_default().lines += 1;
        Ok(())
    }
}

fn write_areas(writer: &mut Writer, model: &Model) -> Result<(), String> {
    for area in &model.areas {
        if area.open {
            writer.skipped.push(format!(
                "{} {} is not exported (unsupported: its boundary is open, its last vertex is not its first)",
                area.kind.label(),
                tag(area.handle)
            ));
            continue;
        }
        let layer = etabs_layer(&area.layer);
        writer.polyline(&layer, &area.points)?;
        if area.kind == Kind::Opening {
            match area.points.as_slice() {
                [p0, p1, p2, p3] => {
                    writer.line(&layer, *p0, *p2)?;
                    writer.line(&layer, *p1, *p3)?;
                }
                other => writer.notes.push(format!(
                    "Opening {} has {} vertices: written as its ring, without diagonals",
                    tag(area.handle),
                    other.len()
                )),
            }
        }
    }
    Ok(())
}

struct ColumnTarget {
    edges: Vec<([f64; 2], [f64; 2])>,
    curves: Vec<Curve>,
    bounds: (f64, f64, f64, f64),
    centroid: [f64; 2],
}

impl ColumnTarget {
    fn new(points: &[[f64; 2]]) -> Option<Self> {
        if points.len() < 3 {
            return None;
        }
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
        let centroid = polygon_centroid(points);
        Some(Self {
            edges,
            curves,
            bounds,
            centroid,
        })
    }

    fn distance(&self, p: [f64; 2]) -> f64 {
        self.edges
            .iter()
            .map(|&(a, b)| distance_to_piece(p, a, b))
            .fold(f64::INFINITY, f64::min)
    }

    fn encloses(&self, p: [f64; 2]) -> bool {
        let tol = COINCIDENCE_M;
        let (x0, x1, y0, y1) = self.bounds;
        if p[0] < x0 - tol || p[0] > x1 + tol || p[1] < y0 - tol || p[1] > y1 + tol {
            return false;
        }
        contains(&self.curves, p, Tolerance::new(COINCIDENCE_M))
    }

    /// Distance `s > 0` where ray `origin + dir * s` first hits any edge of this column.
    fn ray_hit_distance(&self, origin: [f64; 2], dir: [f64; 2]) -> Option<f64> {
        let mut best = f64::INFINITY;
        for &(a, b) in &self.edges {
            let ex = b[0] - a[0];
            let ey = b[1] - a[1];
            let denom = dir[0] * ey - dir[1] * ex;
            if denom.abs() <= 1.0e-12 {
                continue;
            }
            let rx = a[0] - origin[0];
            let ry = a[1] - origin[1];
            let s = (rx * ey - ry * ex) / denom;
            let u = (rx * dir[1] - ry * dir[0]) / denom;
            if s > 0.0 && (-1.0e-6..=1.0 + 1.0e-6).contains(&u) && s < best {
                best = s;
            }
        }
        best.is_finite().then_some(best)
    }
}

fn polygon_centroid(points: &[[f64; 2]]) -> [f64; 2] {
    let mut twice_area = 0.0;
    let mut cx = 0.0;
    let mut cy = 0.0;
    let n = points.len();
    for i in 0..n {
        let a = points[i];
        let b = points[(i + 1) % n];
        let cross = a[0] * b[1] - b[0] * a[1];
        twice_area += cross;
        cx += (a[0] + b[0]) * cross;
        cy += (a[1] + b[1]) * cross;
    }
    if twice_area.abs() > 1.0e-12 {
        [cx / (3.0 * twice_area), cy / (3.0 * twice_area)]
    } else {
        let inv = 1.0 / n as f64;
        [
            points.iter().map(|p| p[0]).sum::<f64>() * inv,
            points.iter().map(|p| p[1]).sum::<f64>() * inv,
        ]
    }
}

fn unit_dir(from: [f64; 2], to: [f64; 2]) -> Option<[f64; 2]> {
    let dx = to[0] - from[0];
    let dy = to[1] - from[1];
    let len = dx.hypot(dy);
    (len.is_finite() && len > 1.0e-9).then_some([dx / len, dy / len])
}

fn members_segments(members: &[Member]) -> Vec<Segment> {
    let mut out = Vec::new();
    for (member, m) in members.iter().enumerate() {
        for (index, pair) in m.path.windows(2).enumerate() {
            out.push(Segment {
                member,
                index,
                a: pair[0],
                b: pair[1],
            });
        }
        let n = m.path.len();
        if m.closed && n >= 2 {
            if let (Some(&last), Some(&first)) = (m.path.last(), m.path.first()) {
                out.push(Segment {
                    member,
                    index: n - 1,
                    a: last,
                    b: first,
                });
            }
        }
    }
    out
}

/// Builds the analytical frame/wall members for ETABS export without mutating
/// the drafted `Model`:
/// 1. Beams ending on a column face or sitting eccentrically/flush inside a
///    column connect cleanly onto the column's centroid node.
/// 2. Secondary beams whose ends stop on the face (or within the body) of a
///    supporting beam or shear wall extend cleanly along their own axis to
///    intersect the supporting member's centreline at an exact shared Node.
/// 3. Already-joined column-centre and beam-centre models remain bit-identical.
fn analytical_members(model: &Model) -> Vec<Member> {
    let columns: Vec<ColumnTarget> = model
        .areas
        .iter()
        .filter(|area| area.kind == Kind::Column && !area.open)
        .filter_map(|area| ColumnTarget::new(&area.points))
        .collect();

    let orig_paths: Vec<Vec<[f64; 2]>> = model.members.iter().map(|m| m.path.clone()).collect();
    let mut members: Vec<Member> = model.members.clone();
    let mut snapped_to_col: Vec<Vec<bool>> = members
        .iter()
        .map(|m| vec![false; m.path.len()])
        .collect();

    // Pass 1: Snap eccentric/flush/face-ending beam vertices to column centroid nodes.
    if !columns.is_empty() {
        for (mi, member) in members.iter_mut().enumerate() {
            if member.kind != Kind::Beam || member.path.len() < 2 {
                continue;
            }
            let last = member.path.len() - 1;
            let orig = &orig_paths[mi];
            for idx in 0..member.path.len() {
                let p = orig[idx];
                let is_open_end = !member.closed && (idx == 0 || idx == last);
                if let Some(col) = columns
                    .iter()
                    .find(|c| distance(p, c.centroid) <= COINCIDENCE_M)
                {
                    let _ = col;
                    snapped_to_col[mi][idx] = true;
                    continue;
                }
                let outward = if is_open_end {
                    let neighbour = if idx == 0 { orig[1] } else { orig[last - 1] };
                    unit_dir(neighbour, p)
                } else {
                    None
                };
                let mut best: Option<(f64, [f64; 2])> = None;
                for col in &columns {
                    let hit = if col.encloses(p) {
                        Some(0.0)
                    } else if is_open_end {
                        let d = col.distance(p);
                        if d <= ANALYTICAL_SNAP_MARGIN_M {
                            Some(d)
                        } else if d <= member.half_width + ANALYTICAL_SNAP_MARGIN_M {
                            outward
                                .and_then(|dir| col.ray_hit_distance(p, dir))
                                .filter(|&s| s <= member.half_width + ANALYTICAL_SNAP_MARGIN_M)
                        } else {
                            None
                        }
                    } else {
                        None
                    };
                    if let Some(score) = hit {
                        let cand = (score, col.centroid);
                        if best.is_none_or(|b| {
                            cand.0 < b.0 - 1.0e-9
                                || ((cand.0 - b.0).abs() <= 1.0e-9
                                    && distance(p, cand.1) < distance(p, b.1))
                        }) {
                            best = Some(cand);
                        }
                    }
                }
                if let Some((_, centroid)) = best {
                    member.path[idx] = centroid;
                    snapped_to_col[mi][idx] = true;
                }
            }

            // Preserve straightness of cantilevered flush beams passing over columns.
            if !member.closed && member.path.len() == 2 {
                let (s0, s1) = (snapped_to_col[mi][0], snapped_to_col[mi][1]);
                if !(s0 && s1) {
                    if let Some(dir) = unit_dir(orig[0], orig[1]) {
                        let normal = [-dir[1], dir[0]];
                        let mut perps = Vec::new();
                        for col in &columns {
                            let t = param_on(col.centroid, orig[0], orig[1]);
                            let foot = point_on(orig[0], orig[1], t);
                            if col.encloses(foot) {
                                let d = (col.centroid[0] - foot[0]) * normal[0]
                                    + (col.centroid[1] - foot[1]) * normal[1];
                                perps.push(d);
                            }
                        }
                        if !perps.is_empty() {
                            let min_p = perps.iter().copied().fold(f64::INFINITY, f64::min);
                            let max_p = perps.iter().copied().fold(f64::NEG_INFINITY, f64::max);
                            if max_p - min_p <= 0.02 {
                                let avg = perps.iter().sum::<f64>() / perps.len() as f64;
                                if avg.abs() > COINCIDENCE_M {
                                    let shift = [normal[0] * avg, normal[1] * avg];
                                    if !s0 {
                                        member.path[0] =
                                            [orig[0][0] + shift[0], orig[0][1] + shift[1]];
                                    }
                                    if !s1 {
                                        member.path[1] =
                                            [orig[1][0] + shift[0], orig[1][1] + shift[1]];
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
    }

    // Pass 2: Extend/snap open beam/wall ends stopping at another beam or wall
    // face onto the supporting member's centreline at an exact analytical Node.
    let orig_segments = model.segments();
    let cur_segments = members_segments(&members);
    if orig_segments.len() == cur_segments.len() && !cur_segments.is_empty() {
        let mut updates: Vec<(usize, usize, [f64; 2])> = Vec::new();
        for (mi, member) in members.iter().enumerate() {
            if member.closed || member.path.len() < 2 {
                continue;
            }
            let last = member.path.len() - 1;
            for (end_idx, prev_idx) in [(0usize, 1usize), (last, last - 1)] {
                if snapped_to_col[mi][end_idx] {
                    continue;
                }
                let orig_end = orig_paths[mi][end_idx];
                let cur_end = member.path[end_idx];
                let cur_prev = member.path[prev_idx];
                // Already resting on another member's centreline: leave untouched.
                let already_on_axis = cur_segments
                    .iter()
                    .any(|seg| seg.member != mi && distance_to_piece(cur_end, seg.a, seg.b) <= COINCIDENCE_M);
                if already_on_axis {
                    continue;
                }
                let Some(dir) = unit_dir(cur_prev, cur_end) else {
                    continue;
                };
                let mut best: Option<(f64, f64, [f64; 2])> = None;
                for (orig_seg, cur_seg) in orig_segments.iter().zip(&cur_segments) {
                    if cur_seg.member == mi {
                        continue;
                    }
                    let target_half = members[cur_seg.member].half_width;
                    let reach = target_half + ANALYTICAL_SNAP_MARGIN_M;
                    let orig_dist = distance_to_piece(orig_end, orig_seg.a, orig_seg.b);
                    let cur_dist = distance_to_piece(cur_end, cur_seg.a, cur_seg.b);
                    if orig_dist > reach && cur_dist > reach {
                        continue;
                    }
                    let sx = cur_seg.b[0] - cur_seg.a[0];
                    let sy = cur_seg.b[1] - cur_seg.a[1];
                    let seg_len = sx.hypot(sy);
                    if seg_len <= 1.0e-9 {
                        continue;
                    }
                    let sin_angle = (dir[0] * (sy / seg_len) - dir[1] * (sx / seg_len)).abs();
                    if sin_angle <= PARALLEL_SINE {
                        continue;
                    }
                    let denom = dir[0] * sy - dir[1] * sx;
                    if denom.abs() <= 1.0e-12 {
                        continue;
                    }
                    let rx = cur_seg.a[0] - cur_end[0];
                    let ry = cur_seg.a[1] - cur_end[1];
                    let s = (rx * sy - ry * sx) / denom;
                    let u = (rx * dir[1] - ry * dir[0]) / denom;
                    let u_slack = reach / seg_len;
                    if u < -u_slack || u > 1.0 + u_slack {
                        continue;
                    }
                    let target_shift = distance(orig_seg.a, cur_seg.a)
                        .max(distance(orig_seg.b, cur_seg.b));
                    let max_forward = ((reach / sin_angle.max(0.25)) + target_shift)
                        .min(MAX_ANALYTICAL_EXTENSION_M);
                    let max_backward = reach + target_shift;
                    if s < -max_backward || s > max_forward {
                        continue;
                    }
                    let u_clamped = u.clamp(0.0, 1.0);
                    let hit = point_on(cur_seg.a, cur_seg.b, u_clamped);
                    let new_len_proj =
                        (hit[0] - cur_prev[0]) * dir[0] + (hit[1] - cur_prev[1]) * dir[1];
                    if new_len_proj <= 1.0e-4 {
                        continue;
                    }
                    let score_dist = orig_dist.min(cur_dist);
                    let score_s = s.abs();
                    if best.is_none_or(|(bd, bs, _)| {
                        score_dist < bd - 1.0e-6
                            || ((score_dist - bd).abs() <= 1.0e-6 && score_s < bs)
                    }) {
                        best = Some((score_dist, score_s, hit));
                    }
                }
                if let Some((_, _, hit)) = best {
                    updates.push((mi, end_idx, hit));
                }
            }
        }
        for (mi, end_idx, hit) in updates {
            members[mi].path[end_idx] = hit;
        }
    }

    // Pass 3: Canonicalize nodes so every snapped endpoint and vertex within
    // COINCIDENCE_M shares one bit-exact f64 coordinate pair.
    let mut nodes = Nodes::default();
    for member in &mut members {
        for point in &mut member.path {
            *point = resolve_node(&mut nodes, *point);
        }
    }
    members
}

fn write_members(writer: &mut Writer, model: &Model) -> Result<(), String> {
    let members = analytical_members(model);
    let segments = members_segments(&members);
    // Every member vertex is a node already; the registry starts from them.
    let mut nodes = Nodes::default();
    let mut known: HashSet<[u64; 2]> = HashSet::new();
    for segment in &segments {
        for point in [segment.a, segment.b] {
            if known.insert([point[0].to_bits(), point[1].to_bits()]) {
                nodes.insert(point);
            }
        }
    }
    let cuts = split_points(&segments, &mut nodes, &members)?;
    let mut written: HashMap<([u64; 2], [u64; 2]), usize> = HashMap::new();
    for (segment, cut) in segments.iter().zip(cuts) {
        let Some(member) = members.get(segment.member) else {
            return Err("internal: a centreline piece names no member".to_owned());
        };
        let layer = etabs_layer(&member.layer);
        let mut chain = vec![segment.a];
        chain.extend(cut);
        chain.push(segment.b);
        for pair in chain.windows(2) {
            if distance(pair[0], pair[1]) <= COINCIDENCE_M {
                continue;
            }
            let key = piece_key(pair[0], pair[1]);
            if let Some(&previous) = written.get(&key) {
                let Some(first) = members.get(previous) else {
                    return Err("internal: a centreline piece names no member".to_owned());
                };
                if first.layer != member.layer {
                    return Err(overlap_refusal(first, member, pair[0], pair[1]));
                }
                continue;
            }
            written.insert(key, segment.member);
            writer.line(&layer, pair[0], pair[1])?;
        }
    }
    Ok(())
}

fn overlap_refusal(first: &Member, second: &Member, from: [f64; 2], to: [f64; 2]) -> String {
    format!(
        "overlap: {} {} ({}) and {} {} ({}) share ({:.2}, {:.2}) m to ({:.2}, {:.2}) m; different sections cannot be exported",
        first.kind.label().to_ascii_lowercase(), tag(first.handle), first.layer,
        second.kind.label().to_ascii_lowercase(), tag(second.handle), second.layer,
        from[0], from[1], to[0], to[1],
    )
}

/// A piece's endpoints as bit patterns, the smaller end first: the same piece
/// has the same key whichever way it runs.
fn piece_key(a: [f64; 2], b: [f64; 2]) -> ([u64; 2], [u64; 2]) {
    let first = [a[0].to_bits(), a[1].to_bits()];
    let second = [b[0].to_bits(), b[1].to_bits()];
    if first <= second {
        (first, second)
    } else {
        (second, first)
    }
}

/// The points each centreline piece is split at, in order along it: every
/// proper mid-span crossing with another piece.
///
/// A crossing is computed once, from the first piece's parameter, and both
/// pieces take that same point, so they meet exactly. Crossings that land on
/// the same place share one point.
fn split_points(
    segments: &[Segment],
    nodes: &mut Nodes,
    members: &[Member],
) -> Result<Vec<Vec<[f64; 2]>>, String> {
    let tolerance = Tolerance::new(COINCIDENCE_M);
    let mut cuts: Vec<Vec<(f64, [f64; 2])>> = vec![Vec::new(); segments.len()];
    let index = PieceIndex::new(segments);
    for i in 0..segments.len() {
        for j in index
            .query(segments[i].a, segments[i].b)
            .into_iter()
            .filter(|&j| j > i)
        {
            let (first, second) = (segments[i], segments[j]);
            if !boxes_meet(&first, &second) {
                continue;
            }
            match segment_crossing(piece(&first), piece(&second), tolerance) {
                SegmentCrossing::Point { a: u, b: v } => {
                    // A crossing mid-span of both pieces; a meeting at an end is a T.
                    if is_mid_span(u, &first) && is_mid_span(v, &second) {
                        let node = resolve_node(nodes, point_on(first.a, first.b, u));
                        add_cut(&mut cuts[i], node, &first);
                        add_cut(&mut cuts[j], node, &second);
                    }
                }
                SegmentCrossing::Overlap { a: [t0, t1], .. } => {
                    let (Some(member_a), Some(member_b)) = (
                        members.get(first.member),
                        members.get(second.member),
                    ) else {
                        return Err("internal: a centreline piece names no member".to_owned());
                    };
                    if member_a.layer != member_b.layer {
                        return Err(overlap_refusal(
                            member_a,
                            member_b,
                            point_on(first.a, first.b, t0),
                            point_on(first.a, first.b, t1),
                        ));
                    }
                    // Collinear pieces that share a stretch: the stretch's ends cut both.
                    for t in [t0, t1] {
                        let node = resolve_node(nodes, point_on(first.a, first.b, t));
                        add_cut(&mut cuts[i], node, &first);
                        add_cut(&mut cuts[j], node, &second);
                    }
                }
                SegmentCrossing::None => {}
            }
        }
    }
    Ok(cuts
        .into_iter()
        .map(|mut list| {
            list.sort_by(|x, y| x.0.total_cmp(&y.0));
            let mut out: Vec<[f64; 2]> = Vec::new();
            for (_, node) in list {
                if out.last() != Some(&node) {
                    out.push(node);
                }
            }
            out
        })
        .collect())
}

/// Adds `node` as a cut of `segment` when it lies mid-span of that piece.
fn add_cut(list: &mut Vec<(f64, [f64; 2])>, node: [f64; 2], segment: &Segment) {
    let t = param_on(node, segment.a, segment.b);
    if is_mid_span(t, segment) {
        list.push((t, node));
    }
}

fn piece(segment: &Segment) -> KLine {
    KLine {
        start: segment.a,
        end: segment.b,
    }
}

/// Whether the parameter `t` along `segment` is clear of both its ends.
fn is_mid_span(t: f64, segment: &Segment) -> bool {
    let length = distance(segment.a, segment.b);
    t * length > SPLIT_MARGIN_M && (1.0 - t) * length > SPLIT_MARGIN_M
}

/// Whether two pieces' bounding boxes overlap, with the tolerance: a cheap test
/// before the exact crossing test.
fn boxes_meet(first: &Segment, second: &Segment) -> bool {
    let tol = COINCIDENCE_M;
    let (x0, x1) = (first.a[0].min(first.b[0]), first.a[0].max(first.b[0]));
    let (y0, y1) = (first.a[1].min(first.b[1]), first.a[1].max(first.b[1]));
    let (u0, u1) = (second.a[0].min(second.b[0]), second.a[0].max(second.b[0]));
    let (v0, v1) = (second.a[1].min(second.b[1]), second.a[1].max(second.b[1]));
    x0 <= u1 + tol && u0 <= x1 + tol && y0 <= v1 + tol && v0 <= y1 + tol
}

/// The path to write: a `.dxf` name, with the extension added when none is given.
/// ETABSOUT in ExtremeCAD and in the AutoCAD plugin (AC1) both use it.
pub fn dxf_path(path: &Path) -> Result<PathBuf, String> {
    match path.extension().and_then(|ext| ext.to_str()) {
        None => Ok(path.with_extension("dxf")),
        Some(ext) if ext.eq_ignore_ascii_case("dxf") => Ok(path.to_path_buf()),
        Some(_) => {
            Err("the ETABS export writes DXF; name the file with a .dxf extension.".to_owned())
        }
    }
}

/// Whether two paths name one file: by canonical path when both exist, else by
/// their text, ignoring case. ETABSOUT uses it to refuse an open drawing's file.
pub fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a
            .to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structural::model::test_support::{
        beam_record, column_record, line, metre_doc, mline, place, polyline, slab_record,
    };
    use crate::structural::{BeamKind, ColumnState, StructKind, StructRecord};

    /// The exported drawing's entities as (layer, kind, points) for assertions.
    #[derive(Debug, PartialEq)]
    enum Out {
        Line([f64; 2], [f64; 2]),
        Closed(Vec<[f64; 2]>),
    }

    fn exported(export: &Export) -> Vec<(String, Out)> {
        export
            .document
            .model_space_entities()
            .filter_map(|entity| match entity {
                EntityType::Line(l) => Some((
                    l.common.layer.clone(),
                    Out::Line([l.start.x, l.start.y], [l.end.x, l.end.y]),
                )),
                EntityType::LwPolyline(p) => Some((
                    p.common.layer.clone(),
                    Out::Closed(
                        p.vertices
                            .iter()
                            .map(|v| [v.location.x, v.location.y])
                            .collect(),
                    ),
                )),
                _ => None,
            })
            .collect()
    }

    fn export_of(doc: &CadDocument) -> Export {
        let model = Model::read(doc).expect("the drawing has units");
        export(&model).expect("the drawing exports")
    }

    #[test]
    fn columns_slabs_and_openings_are_closed_polylines_on_their_layers() {
        let mut doc = metre_doc();
        let col = polyline(
            &mut doc,
            &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]],
            true,
        );
        place(&mut doc, col, &column_record(30.0, 70.0));
        let slab = polyline(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0], [0.0, 0.0]],
            false,
        );
        place(&mut doc, slab, &slab_record(20.0));
        let opening = polyline(
            &mut doc,
            &[[1.0, 1.0], [2.0, 1.0], [2.0, 2.0], [1.0, 2.0]],
            true,
        );
        place(
            &mut doc,
            opening,
            &StructRecord::Object(StructKind::Opening),
        );

        let out = exported(&export_of(&doc));
        assert_eq!(
            out.iter()
                .map(|(layer, _)| layer.as_str())
                .collect::<Vec<_>>(),
            vec![
                "DXF Col",
                "DXF X-DIR",
                "DXF Opening",
                "DXF Opening",
                "DXF Opening"
            ],
        );
        assert_eq!(
            out[0].1,
            Out::Closed(vec![[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]])
        );
        assert_eq!(
            out[1].1,
            Out::Closed(vec![[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]]),
            "the repeated last vertex is dropped"
        );
        assert_eq!(
            out[3].1,
            Out::Line([1.0, 1.0], [2.0, 2.0]),
            "first diagonal"
        );
        assert_eq!(
            out[4].1,
            Out::Line([2.0, 1.0], [1.0, 2.0]),
            "second diagonal"
        );
    }

    #[test]
    fn the_export_is_in_metres_and_leaves_the_source_as_it_was() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4;
        let col = polyline(
            &mut doc,
            &[[0.0, 0.0], [300.0, 0.0], [300.0, 700.0], [0.0, 700.0]],
            true,
        );
        place(&mut doc, col, &column_record(30.0, 70.0));
        let before = doc.entities().count();

        let export = export_of(&doc);
        assert_eq!(export.document.header.insertion_units, 6);
        assert_eq!(
            doc.entities().count(),
            before,
            "the source drawing is not changed"
        );
        let out = exported(&export);
        let Out::Closed(points) = &out[0].1 else {
            panic!("a column is a polyline");
        };
        assert!((points[2][0] - 0.3).abs() < 1e-12 && (points[2][1] - 0.7).abs() < 1e-12);
    }

    #[test]
    fn beam_pieces_are_lines_and_a_closed_multiline_closes_its_loop() {
        let mut doc = metre_doc();
        let open = mline(&mut doc, &[[0.0, 0.0], [0.0, 3.0], [4.0, 3.0]], false);
        place(&mut doc, open, &beam_record(30.0, BeamKind::Dropped));
        let square = mline(
            &mut doc,
            &[[10.0, 0.0], [14.0, 0.0], [14.0, 4.0], [10.0, 4.0]],
            true,
        );
        place(&mut doc, square, &beam_record(30.0, BeamKind::Hidden));

        let out = exported(&export_of(&doc));
        let open_lines: Vec<_> = out
            .iter()
            .filter(|(layer, _)| layer == "DXF B 30x70")
            .collect();
        assert_eq!(open_lines.len(), 2);
        let hidden: Vec<_> = out
            .iter()
            .filter(|(layer, _)| layer == "DXF HB 30x70")
            .collect();
        assert_eq!(hidden.len(), 4, "the closing piece is written");
        assert!(hidden
            .iter()
            .any(|(_, o)| *o == Out::Line([10.0, 4.0], [10.0, 0.0])));
    }

    #[test]
    fn a_t_end_is_kept_and_a_mid_span_crossing_splits_both_pieces_at_one_node() {
        let mut doc = metre_doc();
        let through = mline(&mut doc, &[[0.0, 0.0], [10.0, 0.0]], false);
        place(&mut doc, through, &beam_record(30.0, BeamKind::Dropped));
        let crossing = mline(&mut doc, &[[5.0, -3.0], [5.0, 3.0]], false);
        place(&mut doc, crossing, &beam_record(30.0, BeamKind::Dropped));
        let stem = mline(&mut doc, &[[2.0, 4.0], [2.0, 0.0]], false);
        place(&mut doc, stem, &beam_record(30.0, BeamKind::Dropped));

        let out = exported(&export_of(&doc));
        assert_eq!(
            out.len(),
            5,
            "the through beam and the vertical beam split; the stem does not: {out:?}"
        );
        let lines: Vec<([f64; 2], [f64; 2])> = out
            .iter()
            .filter_map(|(_, o)| match o {
                Out::Line(a, b) => Some((*a, *b)),
                _ => None,
            })
            .collect();
        let at_node = lines
            .iter()
            .filter(|(a, b)| *a == [5.0, 0.0] || *b == [5.0, 0.0])
            .count();
        assert_eq!(
            at_node, 4,
            "both pieces of each crossing beam end at the same node"
        );
        assert!(
            lines.contains(&([2.0, 4.0], [2.0, 0.0])),
            "the T stem is kept whole"
        );
        let ending_at_t: Vec<_> = lines
            .iter()
            .filter(|(a, b)| *a == [2.0, 0.0] || *b == [2.0, 0.0])
            .collect();
        assert_eq!(
            ending_at_t.len(),
            1,
            "only the stem ends at the T: the through beam is not split there: {ending_at_t:?}"
        );
    }

    #[test]
    fn the_export_refuses_unsupported_objects_and_empty_drawings() {
        let mut doc = metre_doc();
        let arc = polyline(&mut doc, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], true);
        place(&mut doc, arc, &column_record(30.0, 70.0));
        if let Some(EntityType::LwPolyline(p)) = doc.get_entity_mut(arc) {
            p.vertices[1].bulge = 1.0;
        }
        let model = Model::read(&doc).unwrap();
        let refusal = export(&model).err().expect("an arc is refused");
        assert!(refusal[0].contains("column INSERT"), "{refusal:?}");

        let empty = Model::read(&metre_doc()).unwrap();
        assert_eq!(
            export(&empty).err().unwrap(),
            vec!["No structural objects to export.".to_owned()]
        );
    }

    #[test]
    fn the_dxf_keeps_the_metres_and_the_layers() {
        let mut doc = metre_doc();
        let wall = line(&mut doc, [0.0, 0.0], [4.0, 0.0]);
        place(
            &mut doc,
            wall,
            &StructRecord::Object(StructKind::Wall {
                thickness_cm: 25.0,
                state: ColumnState::Continuous,
            }),
        );
        let export = export_of(&doc);
        let bytes = crate::io::save_to_bytes(&export.document, "dxf", codec::DxfVersion::AC1032)
            .expect("the export saves as DXF");
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("DXF Wall 25"), "the wall layer is written");
        let reloaded = crate::io::load_bytes("etabs.dxf", bytes).expect("it reloads");
        assert_eq!(reloaded.header.insertion_units, 6);
        assert!(reloaded.layers.contains("DXF Wall 25"));
    }

    #[test]
    fn an_opening_that_is_not_a_rectangle_is_written_without_diagonals_and_says_so() {
        let mut doc = metre_doc();
        let opening = polyline(
            &mut doc,
            &[[0.0, 0.0], [2.0, 0.0], [2.0, 1.0], [1.0, 1.5], [0.0, 1.0]],
            true,
        );
        place(
            &mut doc,
            opening,
            &StructRecord::Object(StructKind::Opening),
        );

        let export = export_of(&doc);
        assert_eq!(export.layers["DXF Opening"].lines, 0, "no diagonals");
        assert!(
            export
                .notes
                .iter()
                .any(|note| note.contains("5 vertices") && note.contains("without diagonals")),
            "{:?}",
            export.notes
        );
    }

    /// A drawing in the INSUNITS code `units` (4 millimetres, 5 centimetres, 6 metres).
    fn doc_in_units(units: i16) -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = units;
        doc
    }

    /// Every endpoint of every exported line.
    fn line_ends(export: &Export) -> Vec<[f64; 2]> {
        exported(export)
            .into_iter()
            .flat_map(|(_, out)| match out {
                Out::Line(a, b) => vec![a, b],
                Out::Closed(_) => Vec::new(),
            })
            .collect()
    }

    /// Exported ends within the coincidence tolerance are one node, so they are bit-equal.
    fn assert_nodes_bit_equal(export: &Export) {
        let ends = line_ends(export);
        for p in &ends {
            for q in &ends {
                if distance(*p, *q) <= COINCIDENCE_M {
                    assert_eq!(p[0].to_bits(), q[0].to_bits(), "x of {p:?} and {q:?}");
                    assert_eq!(p[1].to_bits(), q[1].to_bits(), "y of {p:?} and {q:?}");
                }
            }
        }
    }

    #[test]
    fn a_crossing_snaps_to_the_end_it_meets_and_every_piece_shares_its_bits() {
        for (units, scale) in [(6, 1.0), (5, 100.0), (4, 1000.0)] {
            let mut doc = doc_in_units(units);
            let at = |x: f64, y: f64| [x * scale, y * scale];
            let a = mline(&mut doc, &[at(0.0, 0.0), at(10.0, 10.0)], false);
            place(&mut doc, a, &beam_record(30.0, BeamKind::Dropped));
            let b = mline(&mut doc, &[at(0.0, 10.0), at(10.0, 0.0)], false);
            place(&mut doc, b, &beam_record(30.0, BeamKind::Dropped));
            // C ends 0.57 micrometres from where A and B cross.
            let c = mline(
                &mut doc,
                &[at(5.0, 8.0), at(5.0 + 4.0e-7, 5.0 + 4.0e-7)],
                false,
            );
            place(&mut doc, c, &beam_record(30.0, BeamKind::Dropped));

            let export = export_of(&doc);
            let lines = exported(&export);
            assert_eq!(
                lines.len(),
                5,
                "A and B split once, C whole ({units}): {lines:?}"
            );
            assert_nodes_bit_equal(&export);
            let node = [5.0 + 4.0e-7, 5.0 + 4.0e-7];
            let at_node = line_ends(&export)
                .into_iter()
                .filter(|p| distance(*p, node) <= 1.0e-9)
                .count();
            assert_eq!(
                at_node, 5,
                "the four pieces and C meet at C's end ({units})"
            );
        }
    }

    #[test]
    fn a_t_end_a_micrometre_off_a_centreline_is_written_on_it() {
        let mut doc = metre_doc();
        let through = mline(&mut doc, &[[0.0, 0.0], [4.0, 0.0]], false);
        place(&mut doc, through, &beam_record(30.0, BeamKind::Dropped));
        let stem = mline(&mut doc, &[[2.0, 4.0], [2.0, 1.0e-7]], false);
        place(&mut doc, stem, &beam_record(30.0, BeamKind::Dropped));

        let ends = line_ends(&export_of(&doc));
        assert!(
            ends.contains(&[2.0, 0.0]),
            "the stem's end is written on the through beam: {ends:?}"
        );
        assert_eq!(
            exported(&export_of(&doc)).len(),
            2,
            "the through beam is not split at a T"
        );
    }

    #[test]
    fn collinear_overlapping_beams_share_the_overlap_as_one_piece() {
        let mut doc = metre_doc();
        let first = mline(&mut doc, &[[0.0, 0.0], [6.0, 0.0]], false);
        place(&mut doc, first, &beam_record(30.0, BeamKind::Dropped));
        let second = mline(&mut doc, &[[4.0, 0.0], [10.0, 0.0]], false);
        place(&mut doc, second, &beam_record(30.0, BeamKind::Dropped));

        let export = export_of(&doc);
        let out = exported(&export);
        assert_eq!(out.len(), 3, "0-4, the overlap 4-6 once, and 6-10: {out:?}");
        assert!(out
            .iter()
            .any(|(_, o)| *o == Out::Line([4.0, 0.0], [6.0, 0.0])));
        assert_nodes_bit_equal(&export);
    }

    #[test]
    fn a_duplicated_beam_is_exported_once_in_either_direction() {
        let mut doc = metre_doc();
        let first = mline(&mut doc, &[[0.0, 0.0], [6.0, 0.0]], false);
        place(&mut doc, first, &beam_record(30.0, BeamKind::Dropped));
        let reversed = mline(&mut doc, &[[6.0, 0.0], [0.0, 0.0]], false);
        place(&mut doc, reversed, &beam_record(30.0, BeamKind::Dropped));

        assert_eq!(exported(&export_of(&doc)).len(), 1);
    }

    #[test]
    fn an_open_boundary_is_not_closed_and_is_left_out_of_the_export() {
        let mut doc = metre_doc();
        let closed = polyline(
            &mut doc,
            &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]],
            true,
        );
        place(&mut doc, closed, &column_record(30.0, 70.0));
        let open = polyline(&mut doc, &[[5.0, 0.0], [5.3, 0.0], [5.3, 0.7]], false);
        place(&mut doc, open, &slab_record(20.0));

        let export = export_of(&doc);
        assert_eq!(
            export.layers["DXF Col"].polylines, 1,
            "only the closed column is written"
        );
    }

    #[test]
    fn a_slab_is_exported_whole_bit_for_bit_with_none_of_its_drawing_only_pieces() {
        use crate::structural::PieceKind;
        let mut doc = metre_doc();
        let beam = mline(&mut doc, &[[0.0, 0.0], [6.0, 0.0]], false);
        place(&mut doc, beam, &beam_record(30.0, BeamKind::Dropped));
        // Corners with awkward doubles, two at the beam face (0.15 off the line)
        // and one inside its width at a point no centreline holds.
        let corners = [
            [0.0, 0.0],
            [6.0, 0.0],
            [6.0, 0.1 + 0.2 + 3.7],
            [0.1 + 0.2, 0.15],
            [0.123_456_789_012_345_67, 0.15],
        ];
        let slab = polyline(&mut doc, &corners, true);
        place(&mut doc, slab, &slab_record(20.0));
        // The drawing-only pieces of the slab: its solid band, ribs and mark.
        let pieces: [(PieceKind, EntityType); 3] = [
            (PieceKind::SolidBand, {
                let mut band = LwPolyline::new();
                band.vertices = [[0.5, 0.5], [5.5, 0.5], [5.5, 3.5]]
                    .iter()
                    .map(|p| LwVertex::from_coords(p[0], p[1]))
                    .collect();
                band.is_closed = true;
                EntityType::LwPolyline(band)
            }),
            (
                PieceKind::Ribs,
                EntityType::Hatch(
                    crate::structural::hatch::state_hatch(
                        &[
                            codec::types::Vector2::new(0.5, 0.5),
                            codec::types::Vector2::new(5.5, 0.5),
                            codec::types::Vector2::new(5.5, 3.5),
                        ],
                        codec::types::Vector3::new(0.0, 0.0, 1.0),
                        0.0,
                        ColumnState::Continuous,
                        1.0,
                    )
                    .expect("a hatch builds"),
                ),
            ),
            (
                PieceKind::SlabMark,
                EntityType::Text(codec::entities::Text::new()),
            ),
        ];
        let before = doc.entities().count();
        for (part, mut piece) in pieces {
            piece.common_mut().handle = codec::types::Handle::NULL;
            piece.common_mut().layer = crate::structural::piece_layer(part).to_owned();
            crate::structural::StructRecord::Piece { part, parent: slab }
                .write_xdata(&mut piece.common_mut().extended_data)
                .expect("the piece record is written");
            doc.add_entity(piece).expect("the piece is added");
        }
        assert_eq!(
            doc.entities().count(),
            before + 3,
            "beam, slab and three pieces"
        );

        let export = export_of(&doc);
        let layers: Vec<&str> = export.layers.keys().map(String::as_str).collect();
        assert_eq!(
            layers,
            vec!["DXF B 30x70", "DXF X-DIR"],
            "no band, rib or mark layer"
        );
        assert_eq!(
            export.document.entities().count(),
            2,
            "the beam line and the slab"
        );
        let out = exported(&export);
        let (_, written) = out
            .iter()
            .find(|(layer, _)| layer == "DXF X-DIR")
            .expect("the slab is written");
        let Out::Closed(vertices) = written else {
            panic!("the slab is a closed polyline");
        };
        assert_eq!(vertices.len(), corners.len());
        for (written, drawn) in vertices.iter().zip(corners) {
            assert_eq!(
                [written[0].to_bits(), written[1].to_bits()],
                [drawn[0].to_bits(), drawn[1].to_bits()],
                "{written:?} is the drawn corner {drawn:?}, bit for bit"
            );
        }
    }

    #[test]
    fn an_object_whose_stored_size_is_off_the_step_is_refused_naming_the_field_and_value() {
        let mut doc = metre_doc();
        let handle = polyline(
            &mut doc,
            &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]],
            true,
        );
        let mut values = column_record(30.0, 70.0).encode().unwrap();
        values[3] = codec::xdata::XDataValue::Real(25.25);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut doc,
            handle,
            crate::structural::APP_NAME,
            Some(values),
        );
        let model = Model::read(&doc).unwrap();
        let refusal = export(&model).err().expect("the object cannot be exported");
        assert_eq!(refusal.len(), 1, "{refusal:?}");
        assert!(
            refusal[0].contains("Width 25.25 cm is not a whole multiple of 0.1 cm"),
            "{refusal:?}"
        );
        assert!(!refusal[0].contains("damaged"), "{refusal:?}");
    }

    #[test]
    fn an_empty_model_inside_a_drawing_with_inserts_says_blocks_are_not_read() {
        let mut doc = metre_doc();
        doc.add_entity(EntityType::Insert(codec::entities::Insert::new(
            "BLOCK1",
            codec::types::Vector3::new(0.0, 0.0, 0.0),
        )))
        .expect("the insert is added");
        let model = Model::read(&doc).unwrap();
        let refusal = export(&model).err().expect("nothing to export");
        assert!(
            refusal[0].contains("blocks or xrefs are not read"),
            "{refusal:?}"
        );
    }

    #[test]
    fn a_slab_level_and_its_marks_change_nothing_in_the_etabs_drawing() {
        use crate::structural::{MarkSpot, PieceKind, SlabLevel, SlabType};
        let build = |level: Option<SlabLevel>| {
            let mut doc = metre_doc();
            let slab = polyline(
                &mut doc,
                &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
                true,
            );
            place(
                &mut doc,
                slab,
                &StructRecord::Object(StructKind::Slab {
                    slab_type: SlabType::Solid,
                    thickness_cm: 20.0,
                    band_cm: 30.0,
                    topping_cm: 7.0,
                    rib: None,
                    level,
                }),
            );
            if level.is_some() {
                // The level mark and the sunk hatch are drawing pieces, not structure.
                for part in [PieceKind::SlabLevelMark, PieceKind::SlabSunk] {
                    let piece = line(&mut doc, [1.0, 1.0], [1.5, 1.5]);
                    StructRecord::Piece { part, parent: slab }
                        .write(&mut doc, piece)
                        .unwrap();
                }
            }
            doc
        };
        let plain = export_of(&build(None));
        let leveled = export_of(&build(Some(SlabLevel {
            cm: -30.0,
            spot: MarkSpot::Centre,
        })));
        assert_eq!(exported(&leveled), exported(&plain));
        assert_eq!(leveled.layers, plain.layers);
        assert_eq!(leveled.skipped, plain.skipped);
        assert_eq!(leveled.notes, plain.notes);
    }
}
