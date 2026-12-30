//! The structural objects of a drawing, read in plan and in metres.
//!
//! The ETABS export and the checks both read this model, so the nodes the
//! export writes are the nodes the checks judged. Drawing coordinates are
//! scaled to metres by [`drawing_to_metres`]; a size is centimetres in the
//! record and a half width is metres here.

use std::collections::HashMap;

use codec::entities::{EntityType, MLineJustification};
use codec::types::{Handle, Vector3};
use codec::CadDocument;
use kernel::geom2d::vec::Vec2;

use super::record::{StructError, StructKind, StructRecord};
use super::units::{drawing_unit_mm, metres_of};

/// Two points this close (metres) are one point. ETABS joins only exact
/// meetings; a micron is the noise a drawing carries, so it is the tolerance
/// for "exactly on" a centreline or a column face.
pub const COINCIDENCE_M: f64 = 1.0e-6;

// Twice the coincidence distance leaves cell-boundary rounding slack in the
// broad phase; the exact distance test still uses COINCIDENCE_M.
const NODE_CELL_M: f64 = 2.0 * COINCIDENCE_M;

/// What a model object is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Column,
    Beam,
    Wall,
    Slab,
    Opening,
}

impl Kind {
    /// The name a warning or refusal gives the object.
    pub fn label(self) -> &'static str {
        match self {
            Kind::Column => "Column",
            Kind::Beam => "Beam",
            Kind::Wall => "Wall",
            Kind::Slab => "Slab",
            Kind::Opening => "Opening",
        }
    }
}

/// A closed boundary: a column, a slab or an opening.
#[derive(Debug, Clone, PartialEq)]
pub struct Area {
    pub handle: Handle,
    pub kind: Kind,
    /// The object's ETABS name, before the `DXF ` prefix (`structural::etabs_name`).
    pub layer: String,
    /// The boundary in metres, without a repeated closing vertex.
    pub points: Vec<[f64; 2]>,
    /// Drawn open: not flagged closed, and its last vertex is not its first.
    pub open: bool,
}

/// A beam or a wall: its centreline in metres, one piece or a path.
#[derive(Debug, Clone, PartialEq)]
pub struct Member {
    pub handle: Handle,
    pub kind: Kind,
    /// The object's ETABS name, before the `DXF ` prefix (`structural::etabs_name`).
    pub layer: String,
    /// Half the section width (a beam) or the thickness (a wall), in metres.
    pub half_width: f64,
    /// The centreline vertices in metres, without a repeated closing vertex.
    pub path: Vec<[f64; 2]>,
    /// Whether the path closes back on its first vertex.
    pub closed: bool,
}

/// One straight piece of a member's centreline.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Segment {
    /// Index of the member in [`Model::members`].
    pub member: usize,
    /// Index of the piece along the member's path.
    pub index: usize,
    pub a: [f64; 2],
    pub b: [f64; 2],
}

/// The structural objects of one drawing.
#[derive(Debug, Clone)]
pub struct Model {
    pub areas: Vec<Area>,
    pub members: Vec<Member>,
    /// Structural entities the model cannot take, each with the reason. The
    /// export refuses while any remain; the checks leave them out.
    pub unsupported: Vec<String>,
    /// Metres per drawing unit, to name locations in drawing coordinates.
    pub metres_per_unit: f64,
    /// Insert entities in model space. Their contents (blocks and xrefs) are not read.
    pub inserts: usize,
}

impl Model {
    /// Reads the structural objects in the drawing's model space.
    ///
    /// Fails only when the drawing has no length units. An entity that cannot
    /// be exported is listed in [`Model::unsupported`] with the reason. Member
    /// vertices are joined on one coordinate per node (see [`join_members`]).
    pub fn read(doc: &CadDocument) -> Result<Model, StructError> {
        let mm = drawing_unit_mm(doc)?;
        let mut model = Model {
            areas: Vec::new(),
            members: Vec::new(),
            unsupported: Vec::new(),
            metres_per_unit: mm / 1000.0,
            inserts: doc
                .model_space_entities()
                .filter(|entity| {
                    matches!(entity, EntityType::Insert(_))
                        && !matches!(
                            StructRecord::from_xdata(&entity.common().extended_data),
                            Ok(Some(StructRecord::Object(
                                StructKind::Column { .. } | StructKind::ColumnGroup
                            )))
                        )
                })
                .count(),
        };
        for entity in doc.model_space_entities() {
            let handle = entity.common().handle;
            let kind = match StructRecord::from_xdata(&entity.common().extended_data) {
                // A footing is drafted here and is not analysed: ETABS and the checks do not see it.
                Ok(Some(StructRecord::Object(StructKind::Footing { .. }))) => continue,
                Ok(Some(StructRecord::Object(kind))) => kind,
                Ok(Some(StructRecord::Piece { .. })) | Ok(None) => continue,
                Err(error) => {
                    model.unsupported.push(format!(
                        "Entity {} has a structural record that cannot be used: {error}",
                        tag(handle)
                    ));
                    continue;
                }
            };
            if matches!(kind, StructKind::Column { .. } | StructKind::ColumnGroup) {
                let EntityType::Insert(insert) = entity else {
                    model.unsupported.push(format!(
                        "Column {} is not a column INSERT", tag(handle)
                    ));
                    continue;
                };
                if matches!(kind, StructKind::Column { .. }) {
                    if let Err(reason) = require_plan(insert.normal) {
                        model.unsupported.push(format!("Column {} {reason}", tag(handle)));
                        continue;
                    }
                }
                let columns = crate::modules::structure::column::instances_of(doc, entity, false);
                match columns {
                    Ok(columns) => {
                        for column in columns {
                            let z = if column.nested.is_none() {
                                insert.insert_point.z
                            } else {
                                0.0
                            };
                            let points = column.corners
                                .iter()
                                .map(|p| plan_point(p.x, p.y, z, mm))
                                .collect::<Result<Vec<_>, _>>();
                            match points {
                                Ok(points) => model.areas.push(Area {
                                    handle: column.nested.unwrap_or(column.entity),
                                    kind: Kind::Column,
                                    layer: "Col".to_owned(),
                                    points,
                                    open: false,
                                }),
                                Err(reason) => model.unsupported.push(format!(
                                    "Column {} {reason}", tag(handle)
                                )),
                            }
                        }
                    }
                    Err(error) => model.unsupported.push(if matches!(kind, StructKind::ColumnGroup) {
                        error.to_string()
                    } else {
                        format!("Column {} {error}", tag(handle))
                    }),
                }
                continue;
            }
            match read_object(entity, handle, &kind, mm) {
                Ok(Object::Area(area)) => model.areas.push(area),
                Ok(Object::Member(member)) => model.members.push(member),
                Err(reason) => model.unsupported.push(format!(
                    "{} {} {reason}",
                    kind_of(&kind).label(),
                    tag(handle)
                )),
            }
        }
        join_members(&mut model);
        Ok(model)
    }

    /// Every straight piece of every member's centreline, in member order.
    pub fn segments(&self) -> Vec<Segment> {
        let mut out = Vec::new();
        for (member, m) in self.members.iter().enumerate() {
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

    /// A point in metres, given in drawing coordinates as the drawing states them.
    pub fn drawing_point(&self, p: [f64; 2]) -> [f64; 2] {
        [p[0] / self.metres_per_unit, p[1] / self.metres_per_unit]
    }
}

/// Distance between two points in plan.
pub fn distance(a: [f64; 2], b: [f64; 2]) -> f64 {
    Vec2::from(a).distance(Vec2::from(b))
}

/// Distance from `p` to the straight piece from `a` to `b`.
pub fn distance_to_piece(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    Vec2::from(p).distance_to_segment(Vec2::from(a), Vec2::from(b))
}

/// The point the fraction `t` of the way from `a` to `b`.
pub fn point_on(a: [f64; 2], b: [f64; 2], t: f64) -> [f64; 2] {
    [a[0] + (b[0] - a[0]) * t, a[1] + (b[1] - a[1]) * t]
}

/// The node a point joins. The nearest node within [`COINCIDENCE_M`] is returned
/// exactly as stored; otherwise the point itself becomes a node. Every piece that
/// meets at a node writes the same f64 pair, so ETABS sees one coordinate.
pub(super) fn resolve_node(nodes: &mut Nodes, point: [f64; 2]) -> [f64; 2] {
    let mut cells = Vec::new();
    for x in [point[0] - NODE_CELL_M, point[0], point[0] + NODE_CELL_M] {
        for y in [point[1] - NODE_CELL_M, point[1], point[1] + NODE_CELL_M] {
            let cell = node_cell([x, y]);
            if !cells.contains(&cell) {
                cells.push(cell);
            }
        }
    }
    let nearest = cells
        .iter()
        .filter_map(|cell| nodes.cells.get(cell))
        .flatten()
        .map(|(index, node)| (distance(*node, point), *index, *node))
        .filter(|(d, _, _)| *d <= COINCIDENCE_M)
        .min_by(|x, y| x.0.total_cmp(&y.0).then(x.1.cmp(&y.1)));
    match nearest {
        Some((_, _, node)) => node,
        None => {
            nodes.insert(point);
            point
        }
    }
}

/// Node cells retain insertion order for the original nearest-node tie rule.
#[derive(Default)]
pub(super) struct Nodes {
    cells: HashMap<[u64; 2], Vec<(usize, [f64; 2])>>,
    len: usize,
}

impl Nodes {
    pub(super) fn insert(&mut self, point: [f64; 2]) {
        self.cells
            .entry(node_cell(point))
            .or_default()
            .push((self.len, point));
        self.len += 1;
    }
}

fn node_cell(point: [f64; 2]) -> [u64; 2] {
    point.map(|coordinate| {
        let scaled = coordinate / NODE_CELL_M;
        // Beyond finite cell coordinates, adjacent representable coordinates
        // are already farther apart than COINCIDENCE_M. Keep their own bits.
        let cell = if scaled.is_finite() {
            scaled.floor()
        } else {
            coordinate
        };
        if cell == 0.0 {
            0.0_f64.to_bits()
        } else {
            cell.to_bits()
        }
    })
}

/// Pieces sorted on x, with bounding unions over balanced ranges. Queries
/// skip ranges outside the box and return original piece order.
pub(super) struct PieceIndex {
    ranges: Vec<PieceRange>,
}

struct PieceRange {
    bounds: [f64; 4],
    children: Option<(usize, usize)>,
    piece: usize,
}

impl PieceIndex {
    pub(super) fn new(pieces: &[Segment]) -> Self {
        let mut entries: Vec<_> = pieces
            .iter()
            .enumerate()
            .map(|(index, piece)| {
                (
                    index,
                    [
                        piece.a[0].min(piece.b[0]),
                        piece.a[1].min(piece.b[1]),
                        piece.a[0].max(piece.b[0]),
                        piece.a[1].max(piece.b[1]),
                    ],
                )
            })
            .collect();
        entries.sort_by(|a, b| {
            a.1[0]
                .total_cmp(&b.1[0])
                .then(a.1[1].total_cmp(&b.1[1]))
                .then(a.0.cmp(&b.0))
        });
        let mut index = Self { ranges: Vec::new() };
        if !entries.is_empty() {
            index.build(&entries);
        }
        index
    }

    fn build(&mut self, entries: &[(usize, [f64; 4])]) -> usize {
        let at = self.ranges.len();
        self.ranges.push(PieceRange {
            bounds: entries[0].1,
            children: None,
            piece: entries[0].0,
        });
        if entries.len() > 1 {
            let middle = entries.len() / 2;
            let left = self.build(&entries[..middle]);
            let right = self.build(&entries[middle..]);
            let (a, b) = (self.ranges[left].bounds, self.ranges[right].bounds);
            self.ranges[at].bounds = [
                a[0].min(b[0]),
                a[1].min(b[1]),
                a[2].max(b[2]),
                a[3].max(b[3]),
            ];
            self.ranges[at].children = Some((left, right));
        }
        at
    }

    pub(super) fn query(&self, a: [f64; 2], b: [f64; 2]) -> Vec<usize> {
        let mut out = Vec::new();
        if !self.ranges.is_empty() {
            self.query_range(
                0,
                [
                    a[0].min(b[0]),
                    a[1].min(b[1]),
                    a[0].max(b[0]),
                    a[1].max(b[1]),
                ],
                &mut out,
            );
        }
        out.sort_unstable();
        out
    }

    fn query_range(&self, at: usize, bounds: [f64; 4], out: &mut Vec<usize>) {
        let range = &self.ranges[at];
        let other = range.bounds;
        if bounds[0] > other[2] + COINCIDENCE_M
            || other[0] > bounds[2] + COINCIDENCE_M
            || bounds[1] > other[3] + COINCIDENCE_M
            || other[1] > bounds[3] + COINCIDENCE_M
        {
            return;
        }
        if let Some((left, right)) = range.children {
            self.query_range(left, bounds, out);
            self.query_range(right, bounds, out);
        } else {
            out.push(range.piece);
        }
    }
}

/// The parameter, clamped to the piece from `a` to `b`, of the point of that
/// piece nearest to `p`. A piece with no length has parameter zero.
pub fn param_on(p: [f64; 2], a: [f64; 2], b: [f64; 2]) -> f64 {
    let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
    let length_squared = dx * dx + dy * dy;
    if length_squared <= 0.0 {
        return 0.0;
    }
    (((p[0] - a[0]) * dx + (p[1] - a[1]) * dy) / length_squared).clamp(0.0, 1.0)
}

/// Joins member vertices onto one coordinate per node, and moves an open member
/// end that stops within [`COINCIDENCE_M`] of another member's centreline onto
/// that centreline (its foot). Such a move is at most a micrometre, the distance
/// the checks already count as joined. The through member is not split.
fn join_members(model: &mut Model) {
    canonicalize_vertices(model);
    prune(model);

    let pieces = model.segments();
    let piece_index = PieceIndex::new(&pieces);
    let mut moves: Vec<(usize, bool, [f64; 2])> = Vec::new();
    for (index, member) in model.members.iter().enumerate() {
        if member.closed {
            continue;
        }
        let last_piece = member.path.len().saturating_sub(2);
        for (is_start, own) in [(true, 0), (false, last_piece)] {
            let end = if is_start {
                member.path.first()
            } else {
                member.path.last()
            };
            let Some(&end) = end else { continue };
            let candidates = piece_index.query(end, end);
            let nearest = candidates
                .iter()
                .map(|&index| &pieces[index])
                .filter(|piece| !(piece.member == index && piece.index == own))
                .map(|piece| (distance_to_piece(end, piece.a, piece.b), piece))
                .filter(|(d, _)| *d <= COINCIDENCE_M)
                .min_by(|x, y| x.0.total_cmp(&y.0));
            if let Some((_, piece)) = nearest {
                let foot = point_on(piece.a, piece.b, param_on(end, piece.a, piece.b));
                moves.push((index, is_start, foot));
            }
        }
    }
    for (index, is_start, foot) in moves {
        let Some(member) = model.members.get_mut(index) else {
            continue;
        };
        let end = if is_start {
            member.path.first_mut()
        } else {
            member.path.last_mut()
        };
        if let Some(point) = end {
            *point = foot;
        }
    }
    // The moved ends are new coordinates, so the node registry is rebuilt from the
    // final positions: a moved end's old coordinate must not be the node it joins.
    canonicalize_vertices(model);
    prune(model);
}

/// Gives every member vertex its node's coordinate, in member order, from an
/// empty registry. Vertices within the coincidence tolerance of each other come
/// out as one coordinate.
fn canonicalize_vertices(model: &mut Model) {
    let mut nodes = Nodes::default();
    for member in &mut model.members {
        for point in &mut member.path {
            *point = resolve_node(&mut nodes, *point);
        }
    }
}

/// Drops repeated vertices, closes a closed path that repeats its first vertex,
/// and removes members that no longer have enough vertices; each is listed as
/// unsupported rather than read.
fn prune(model: &mut Model) {
    for member in &mut model.members {
        member.path.dedup();
        if member.closed && member.path.len() >= 2 && member.path.first() == member.path.last() {
            member.path.pop();
        }
    }
    let members = std::mem::take(&mut model.members);
    for member in members {
        let minimum = if member.closed { 3 } else { 2 };
        if member.path.len() >= minimum {
            model.members.push(member);
        } else if member.closed {
            model.unsupported.push(format!(
                "{} {} is a closed path with fewer than three distinct vertices",
                member.kind.label(),
                tag(member.handle)
            ));
        } else {
            model.unsupported.push(format!(
                "{} {} has fewer than two distinct vertices",
                member.kind.label(),
                tag(member.handle)
            ));
        }
    }
}

/// The handle as the drawing shows it in its object names (`2A3`).
pub fn tag(handle: Handle) -> String {
    format!("{:X}", handle.value())
}

enum Object {
    Area(Area),
    Member(Member),
}

fn kind_of(kind: &StructKind) -> Kind {
    match kind {
        StructKind::Column { .. } | StructKind::ColumnGroup => Kind::Column,
        StructKind::Beam { .. } => Kind::Beam,
        StructKind::Slab { .. } => Kind::Slab,
        StructKind::Wall { .. } => Kind::Wall,
        StructKind::Opening => Kind::Opening,
        // `Model::read` leaves footings out before it asks.
        StructKind::Footing { .. } => unreachable!("a footing is not read into the model"),
    }
}

/// A centimetre size as metres.
fn metres(cm: f64) -> f64 {
    cm / 100.0
}

fn read_object(
    entity: &EntityType,
    handle: Handle,
    kind: &StructKind,
    mm: f64,
) -> Result<Object, String> {
    let layer = super::etabs_name(kind);
    let path = path_of(entity, mm)?;
    let (points, closed) = clean(path);
    match kind {
        StructKind::Footing { .. } => Err("is a footing, which is not analysed".to_owned()),
        StructKind::Column { .. } | StructKind::ColumnGroup | StructKind::Slab { .. }
        | StructKind::Opening => {
            if !matches!(entity, EntityType::LwPolyline(_)) {
                return Err("is not a closed polyline (LWPOLYLINE)".to_owned());
            }
            if points.len() < 3 {
                return Err("has fewer than three distinct vertices".to_owned());
            }
            Ok(Object::Area(Area {
                handle,
                kind: kind_of(kind),
                layer,
                points,
                open: !closed,
            }))
        }
        StructKind::Beam { width_cm, .. } => {
            if !matches!(entity, EntityType::MLine(_)) {
                return Err("is not a multiline (MLINE)".to_owned());
            }
            member(
                handle,
                Kind::Beam,
                layer,
                metres(*width_cm) / 2.0,
                points,
                closed,
            )
        }
        StructKind::Wall { thickness_cm, .. } => {
            if !matches!(entity, EntityType::LwPolyline(_) | EntityType::Line(_)) {
                return Err("is not a polyline or a line".to_owned());
            }
            member(
                handle,
                Kind::Wall,
                layer,
                metres(*thickness_cm) / 2.0,
                points,
                closed,
            )
        }
    }
}

fn member(
    handle: Handle,
    kind: Kind,
    layer: String,
    half_width: f64,
    points: Vec<[f64; 2]>,
    closed: bool,
) -> Result<Object, String> {
    if points.len() < 2 {
        return Err("has fewer than two distinct vertices".to_owned());
    }
    if closed && points.len() < 3 {
        return Err("is a closed path with fewer than three distinct vertices".to_owned());
    }
    Ok(Object::Member(Member {
        handle,
        kind,
        layer,
        half_width,
        path: points,
        closed,
    }))
}

/// A path's vertices in metres and whether its entity is flagged closed.
struct RawPath {
    points: Vec<[f64; 2]>,
    flagged_closed: bool,
}

/// The vertices of a polyline, line or multiline, in metres, refusing what
/// cannot be taken as plan geometry: arcs, off-plan normals and elevations.
fn path_of(entity: &EntityType, mm: f64) -> Result<RawPath, String> {
    match entity {
        EntityType::LwPolyline(p) => {
            require_plan(p.normal)?;
            if p.elevation != 0.0 {
                return Err("is not at plan level (its elevation is not zero)".to_owned());
            }
            if p.vertices.iter().any(|v| v.bulge != 0.0) {
                return Err(
                    "has an arc segment; ETABS takes straight segments, so it cannot be exported"
                        .to_owned(),
                );
            }
            let points = p
                .vertices
                .iter()
                .map(|v| plan_point(v.location.x, v.location.y, 0.0, mm))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(RawPath {
                points,
                flagged_closed: p.is_closed,
            })
        }
        EntityType::Line(l) => {
            require_plan(l.normal)?;
            let points = vec![
                plan_point(l.start.x, l.start.y, l.start.z, mm)?,
                plan_point(l.end.x, l.end.y, l.end.z, mm)?,
            ];
            Ok(RawPath {
                points,
                flagged_closed: false,
            })
        }
        EntityType::MLine(m) => {
            require_plan(m.normal)?;
            // The vertices are the centreline only when the multiline is justified
            // to its zero line; a top or bottom justification offsets it by half
            // the width, which the model does not take.
            if m.justification != MLineJustification::Zero {
                return Err(
                    "is justified to its top or bottom line, so its vertices are not the centreline; redraw it justified to zero"
                        .to_owned(),
                );
            }
            let points = m
                .vertices
                .iter()
                .map(|v| plan_point(v.position.x, v.position.y, v.position.z, mm))
                .collect::<Result<Vec<_>, _>>()?;
            Ok(RawPath {
                points,
                flagged_closed: m.is_closed(),
            })
        }
        _ => Err("is not a polyline, line or multiline".to_owned()),
    }
}

fn require_plan(normal: Vector3) -> Result<(), String> {
    if normal.x == 0.0 && normal.y == 0.0 && normal.z > 0.0 {
        Ok(())
    } else {
        Err("is not drawn flat on the plan (its normal is not up)".to_owned())
    }
}

/// A plan point in metres, each coordinate converted by [`metres_of`] with `mm`,
/// the drawing unit in millimetres. A point off the plan, or not a finite number,
/// is refused.
fn plan_point(x: f64, y: f64, z: f64, mm: f64) -> Result<[f64; 2], String> {
    if !(x.is_finite() && y.is_finite() && z.is_finite()) {
        return Err("has a coordinate that is not a finite number".to_owned());
    }
    if z != 0.0 {
        return Err("is not at plan level (a vertex has a Z value)".to_owned());
    }
    Ok([metres_of(x, mm), metres_of(y, mm)])
}

/// Drops vertices that repeat the one before, and a last vertex that repeats
/// the first, which closes the path. Returns the vertices and whether the path
/// is closed, by its flag or by that repeat.
fn clean(raw: RawPath) -> (Vec<[f64; 2]>, bool) {
    let mut points: Vec<[f64; 2]> = Vec::with_capacity(raw.points.len());
    for p in raw.points {
        if points
            .last()
            .is_none_or(|q| distance(*q, p) > COINCIDENCE_M)
        {
            points.push(p);
        }
    }
    let repeats_first = points.len() > 1
        && points
            .first()
            .zip(points.last())
            .is_some_and(|(first, last)| distance(*first, *last) <= COINCIDENCE_M);
    if repeats_first {
        points.pop();
    }
    (points, raw.flagged_closed || repeats_first)
}

/// Drawings the structural tests build through the real codec and record owners.
#[cfg(test)]
pub(crate) mod test_support {
    use codec::entities::{Line, LwPolyline, LwVertex, MLine};
    use codec::types::{Handle, Vector2, Vector3};
    use codec::{CadDocument, EntityType};

    use crate::structural::{BeamKind, ColumnState, SlabType, StructKind, StructRecord};

    /// A drawing in metres.
    pub(crate) fn metre_doc() -> CadDocument {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 6;
        doc
    }

    /// A lightweight polyline through `points`, flagged closed when asked.
    pub(crate) fn polyline(doc: &mut CadDocument, points: &[[f64; 2]], flagged: bool) -> Handle {
        let mut poly = LwPolyline::new();
        poly.vertices = points
            .iter()
            .map(|p| LwVertex::new(Vector2::new(p[0], p[1])))
            .collect();
        poly.is_closed = flagged;
        doc.add_entity(EntityType::LwPolyline(poly))
            .expect("the polyline is added")
    }

    /// A straight line from `a` to `b`.
    pub(crate) fn line(doc: &mut CadDocument, a: [f64; 2], b: [f64; 2]) -> Handle {
        doc.add_entity(EntityType::Line(Line::from_points(
            Vector3::new(a[0], a[1], 0.0),
            Vector3::new(b[0], b[1], 0.0),
        )))
        .expect("the line is added")
    }

    /// A multiline through `points`, closed when asked.
    pub(crate) fn mline(doc: &mut CadDocument, points: &[[f64; 2]], closed: bool) -> Handle {
        let positions: Vec<Vector3> = points
            .iter()
            .map(|p| Vector3::new(p[0], p[1], 0.0))
            .collect();
        let mut mline = MLine::from_points(&positions);
        if closed {
            mline.close();
        }
        doc.add_entity(EntityType::MLine(mline))
            .expect("the multiline is added")
    }

    /// Stores `record` on `handle`; the record is valid in every test that uses this.
    pub(crate) fn place(doc: &mut CadDocument, handle: Handle, record: &StructRecord) {
        if matches!(record, StructRecord::Object(StructKind::Column { .. }))
            && matches!(doc.get_entity(handle), Some(EntityType::LwPolyline(poly)) if crate::modules::structure::column::read_rectangle(poly).is_ok())
        {
            let had_catalogue = crate::structural::marks::read(doc).is_ok_and(|read| read.is_some());
            let mut app = crate::app::OpenCADStudio::new_drawing_for_test();
            std::mem::swap(&mut app.active_scene_for_test().document, doc);
            let previous = app
                .active_scene_for_test()
                .document
                .entities()
                .map(|entity| entity.common().handle)
                .collect::<Vec<_>>();
            for text in ["COLUMN"] {
                let _ = app.update(crate::app::Message::CommandInput(text.to_owned()));
                let _ = app.update(crate::app::Message::CommandSubmit);
            }
            if let StructRecord::Object(StructKind::Column { state, .. }) = record {
                for text in ["S", state.label(), "CONVERT"] {
                    let _ = app.update(crate::app::Message::CommandInput(text.to_owned()));
                    let _ = app.update(crate::app::Message::CommandSubmit);
                }
            }
            let _ =
                app.feed_command_for_test(crate::command::StepInput::SelectionComplete(vec![handle]));
            let _ = app.update(crate::app::Message::CommandSubmit);
            assert!(
                app.active_scene_for_test()
                    .document
                    .get_entity(handle)
                    .is_none(),
                "Convert erased its source"
            );
            let produced = app
                .active_scene_for_test()
                .document
                .entities()
                .find_map(|entity| {
                    (!previous.contains(&entity.common().handle)
                        && matches!(entity, EntityType::Insert(_)))
                    .then(|| StructRecord::from_xdata(&entity.common().extended_data).unwrap())
                    .flatten()
                });
            assert_eq!(produced.as_ref(), Some(record));
            std::mem::swap(&mut app.active_scene_for_test().document, doc);
            // The fixture stands for a record placed by hand in a drawing with no catalogue;
            // the command's commit numbered the type, so that is taken back.
            if !had_catalogue {
                crate::structural::marks::forget(doc);
            }
            return;
        }
        // Deliberately unsupported entity/record pairs remain malformed fixtures.
        record
            .write(doc, handle)
            .expect("the test record is valid and stored");
    }

    pub(crate) fn column_record(width_cm: f64, depth_cm: f64) -> StructRecord {
        StructRecord::Object(StructKind::Column {
            width_cm,
            depth_cm,
            state: ColumnState::Continuous,
            rebar: None,
        })
    }

    pub(crate) fn beam_record(width_cm: f64, kind: BeamKind) -> StructRecord {
        StructRecord::Object(StructKind::Beam {
            width_cm,
            depth_cm: 70.0,
            kind,
            upper_cm: if kind == BeamKind::Inverted { 40.0 } else { 0.0 },
            rebar: None,
        })
    }

    /// A hollow X slab of the given thickness (`X-DIR`).
    pub(crate) fn slab_record(thickness_cm: f64) -> StructRecord {
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::*;
    use super::*;
    use codec::xdata::XDataValue;
    use codec::{CadDocument, EntityType};

    use crate::structural::{BeamKind, ColumnState, PieceKind, SlabType, StructKind};

    fn column(width_cm: f64, depth_cm: f64) -> StructRecord {
        column_record(width_cm, depth_cm)
    }

    fn beam(width_cm: f64) -> StructRecord {
        beam_record(width_cm, BeamKind::Dropped)
    }

    #[test]
    fn every_kind_is_read_in_metres_with_its_layer() {
        let mut doc = metre_doc();
        let col = polyline(
            &mut doc,
            &[[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]],
            true,
        );
        place(&mut doc, col, &column(30.0, 70.0));
        let bm = mline(&mut doc, &[[0.0, 2.0], [4.0, 2.0]], false);
        beam(30.0).write(&mut doc, bm).unwrap();
        let wall = line(&mut doc, [0.0, 5.0], [4.0, 5.0]);
        StructRecord::Object(StructKind::Wall {
            thickness_cm: 25.0,
            state: ColumnState::Planted,
        })
        .write(&mut doc, wall)
        .unwrap();
        let slab = polyline(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 4.0]],
            true,
        );
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::HollowX,
            thickness_cm: 20.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
        .write(&mut doc, slab)
        .unwrap();

        let model = Model::read(&doc).expect("the drawing has units");
        assert!(model.unsupported.is_empty(), "{:?}", model.unsupported);
        assert_eq!(model.areas.len(), 2);
        let column_area = &model.areas[0];
        assert_eq!(column_area.kind, Kind::Column);
        assert_eq!(column_area.layer, "Col");
        assert_eq!(
            column_area.points,
            vec![[0.0, 0.0], [0.3, 0.0], [0.3, 0.7], [0.0, 0.7]]
        );
        assert!(!column_area.open);
        assert_eq!(model.areas[1].layer, "X-DIR");

        assert_eq!(model.members.len(), 2);
        let beam_member = &model.members[0];
        assert_eq!(beam_member.kind, Kind::Beam);
        assert_eq!(beam_member.layer, "B 30x70");
        assert!((beam_member.half_width - 0.15).abs() < 1e-12);
        assert_eq!(beam_member.path, vec![[0.0, 2.0], [4.0, 2.0]]);
        assert!(!beam_member.closed);
        let wall_member = &model.members[1];
        assert_eq!(wall_member.kind, Kind::Wall);
        assert!((wall_member.half_width - 0.125).abs() < 1e-12);
        assert_eq!(model.segments().len(), 2);
    }

    #[test]
    fn a_millimetre_drawing_is_scaled_to_metres() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 4;
        let col = polyline(
            &mut doc,
            &[[0.0, 0.0], [300.0, 0.0], [300.0, 700.0], [0.0, 700.0]],
            true,
        );
        place(&mut doc, col, &column(30.0, 70.0));

        let model = Model::read(&doc).unwrap();
        let corner = model.areas[0].points[2];
        assert_eq!(corner, [0.3, 0.7], "700 mm is exactly 0.7 m");
        assert!((model.metres_per_unit - 0.001).abs() < 1e-15);
        let drawn = model.drawing_point(corner);
        assert!((drawn[0] - 300.0).abs() < 1e-9 && (drawn[1] - 700.0).abs() < 1e-9);
    }

    #[test]
    fn a_unitless_drawing_is_refused() {
        let mut doc = CadDocument::new();
        doc.header.insertion_units = 0;
        assert_eq!(Model::read(&doc).err(), Some(StructError::UnitlessDrawing));
    }

    #[test]
    fn plain_entities_and_drawing_pieces_are_not_structure() {
        let mut doc = metre_doc();
        line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
        let piece = line(&mut doc, [0.0, 0.0], [1.0, 1.0]);
        StructRecord::Piece {
            part: PieceKind::Ribs,
            parent: Handle::new(0x2A),
        }
        .write(&mut doc, piece)
        .unwrap();

        let model = Model::read(&doc).unwrap();
        assert!(model.areas.is_empty() && model.members.is_empty());
        assert!(model.unsupported.is_empty());
    }

    #[test]
    fn arcs_and_wrong_entity_types_are_listed_not_read() {
        let mut doc = metre_doc();
        let arc_column = polyline(&mut doc, &[[0.0, 0.0], [1.0, 0.0], [1.0, 1.0]], true);
        column(30.0, 70.0).write(&mut doc, arc_column).unwrap();
        if let Some(EntityType::LwPolyline(p)) = doc.get_entity_mut(arc_column) {
            p.vertices[0].bulge = 0.5;
        }
        let line_column = line(&mut doc, [0.0, 0.0], [1.0, 1.0]);
        column(30.0, 70.0).write(&mut doc, line_column).unwrap();
        let line_beam = line(&mut doc, [0.0, 0.0], [1.0, 1.0]);
        beam(30.0).write(&mut doc, line_beam).unwrap();

        let model = Model::read(&doc).unwrap();
        assert!(model.areas.is_empty() && model.members.is_empty());
        assert_eq!(model.unsupported.len(), 3, "{:?}", model.unsupported);
        assert!(model.unsupported[0].contains("column INSERT"));
        assert!(model.unsupported[1].contains("column INSERT"));
        assert!(model.unsupported[2].contains("multiline"));
    }

    #[test]
    fn a_damaged_record_is_listed() {
        let mut doc = metre_doc();
        let handle = line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
        let mut values = column(30.0, 70.0).encode().unwrap();
        values[1] = XDataValue::Integer16(crate::structural::MAX_FORMAT_VERSION + 1);
        crate::scene::view::dispatch::set_entity_xdata(
            &mut doc,
            handle,
            crate::structural::APP_NAME,
            Some(values),
        );
        let model = Model::read(&doc).unwrap();
        assert_eq!(model.unsupported.len(), 1);
        assert!(model.unsupported[0].contains("structural record that cannot be used"));
    }

    #[test]
    fn a_stored_size_out_of_range_is_listed_with_its_field_and_no_object_is_read() {
        for bad in [1.0e-7, 0.5, 5000.0, 1.0e300, 30.04] {
            let mut doc = metre_doc();
            let handle = line(&mut doc, [0.0, 0.0], [1.0, 0.0]);
            let mut values = StructRecord::Object(StructKind::Beam {
                width_cm: 30.0,
                depth_cm: 70.0,
                kind: BeamKind::Dropped,
                upper_cm: 0.0,
                rebar: None,
            })
            .encode()
            .unwrap();
            values[3] = XDataValue::Real(bad);
            crate::scene::view::dispatch::set_entity_xdata(
                &mut doc,
                handle,
                crate::structural::APP_NAME,
                Some(values),
            );
            let model = Model::read(&doc).unwrap();
            assert_eq!(model.unsupported.len(), 1, "width {bad}");
            // The listing names the field, not "damaged or incomplete", so the
            // refusal of ETABSOUT and STRUCTCHECK say what to fix.
            assert!(
                model.unsupported[0].contains("structural record that cannot be used")
                    && model.unsupported[0].contains("Width")
                    && !model.unsupported[0].contains("damaged"),
                "{}",
                model.unsupported[0]
            );
            assert!(model.members.is_empty(), "width {bad} is not used");
        }
    }

    #[test]
    fn a_repeated_last_vertex_closes_and_an_unflagged_open_boundary_is_open() {
        let mut doc = metre_doc();
        let closed_by_repeat = polyline(
            &mut doc,
            &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0], [0.0, 0.0]],
            false,
        );
        StructRecord::Object(StructKind::Opening)
            .write(&mut doc, closed_by_repeat)
            .unwrap();
        let open_slab = polyline(&mut doc, &[[0.0, 0.0], [4.0, 0.0], [4.0, 4.0]], false);
        StructRecord::Object(StructKind::Slab {
            slab_type: SlabType::Solid,
            thickness_cm: 15.0,
            band_cm: 30.0,
            topping_cm: 7.0,
            rib: None,
            level: None,
        })
        .write(&mut doc, open_slab)
        .unwrap();

        let model = Model::read(&doc).unwrap();
        let opening = model
            .areas
            .iter()
            .find(|a| a.kind == Kind::Opening)
            .unwrap();
        assert!(!opening.open, "a repeated first vertex closes the boundary");
        assert_eq!(opening.points.len(), 3, "the repeated vertex is dropped");
        let slab = model.areas.iter().find(|a| a.kind == Kind::Slab).unwrap();
        assert!(slab.open, "an open boundary is reported as open");
        assert_eq!(slab.layer, "Solid 15");
    }

    #[test]
    fn segments_include_the_closing_piece_of_a_closed_path() {
        let mut doc = metre_doc();
        let wall = polyline(&mut doc, &[[0.0, 0.0], [4.0, 0.0], [4.0, 3.0]], true);
        StructRecord::Object(StructKind::Wall {
            thickness_cm: 20.0,
            state: ColumnState::Continuous,
        })
        .write(&mut doc, wall)
        .unwrap();
        let model = Model::read(&doc).unwrap();
        let segments = model.segments();
        assert_eq!(segments.len(), 3);
        assert_eq!(segments[2].a, [4.0, 3.0]);
        assert_eq!(segments[2].b, [0.0, 0.0]);
        assert_eq!(segments[2].index, 2);
    }

    #[test]
    fn a_beam_justified_to_its_top_or_bottom_line_is_refused_not_offset() {
        let mut doc = metre_doc();
        let handle = mline(&mut doc, &[[0.0, 0.0], [4.0, 0.0]], false);
        beam(30.0).write(&mut doc, handle).unwrap();
        if let Some(EntityType::MLine(m)) = doc.get_entity_mut(handle) {
            m.justification = codec::entities::MLineJustification::Top;
        }
        let model = Model::read(&doc).unwrap();
        assert!(
            model.members.is_empty(),
            "the offset centreline is not taken"
        );
        assert!(
            model.unsupported[0].contains("justified"),
            "{:?}",
            model.unsupported
        );
    }
}
