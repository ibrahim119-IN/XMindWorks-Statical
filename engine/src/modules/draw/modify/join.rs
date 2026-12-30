// JOIN command — stitch Lines and Arcs that touch end-to-end into one
// entity. Segments join wherever their endpoints meet; the angle between
// them is irrelevant (a broken polyline rejoins fine).
//
// Result:
//   collinear straight run → single Line
//   planar chain           → LwPolyline (arcs carried as bulges)
//   chain with varying Z   → Polyline3D (straight segments only)
//
// Workflow: select objects then press Enter to join.

use codec::types::{Vector2, Vector3};
use codec::{EntityType, Handle};
use glam::DVec3;

use crate::command::{CadCommand, CmdResult};

// ── Command ────────────────────────────────────────────────────────────────

pub struct JoinCommand {
    source: Option<(Handle, EntityType)>,
    picked: Option<EntityType>,
    handles: Vec<Handle>,
}
impl JoinCommand {
    pub fn new() -> Self { Self { source: None, picked: None, handles: Vec::new() } }
    pub fn with_source(mut self, handle: Handle, entity: EntityType) -> Self {
        self.picked = Some(entity); self.on_entity_pick(handle, DVec3::ZERO); self
    }
    fn has_arc_source(&self) -> bool { matches!(&self.source, Some((_, EntityType::Arc(_)))) }
}
impl CadCommand for JoinCommand {
    fn name(&self) -> &'static str { "JOIN" }
    fn prompt(&self) -> String {
        match self.source.as_ref().map(|(_, entity)| entity) {
            None => "Select source object or multiple objects to join at once:".into(),
            Some(EntityType::Line(_)) => "JOIN  Select lines to join to source (Enter to apply):".into(),
            Some(EntityType::Arc(_)) => "JOIN  Select arcs to join to source or [cLose] (Enter to apply):".into(),
            Some(EntityType::Spline(_)) => "JOIN  Select open curves to join to source (Enter to apply):".into(),
            _ => "JOIN  Select objects to join to source (Enter to apply):".into(),
        }
    }
    fn options(&self) -> Vec<crate::command::CmdOption> {
        if matches!(&self.source,Some((_,EntityType::Arc(_)))) { vec![crate::command::CmdOption::new("Close","L")] } else {Vec::new()}
    }
    fn wants_text_input(&self) -> bool { self.has_arc_source() }
    fn point_step_accepts_keywords(&self) -> bool { self.has_arc_source() }
    fn on_text_input(&mut self,text:&str) -> Option<CmdResult> {
        if matches!(text.trim().to_ascii_uppercase().as_str(),"L"|"CLOSE") {
            if let Some((handle,EntityType::Arc(arc)))=&self.source {
                let mut circle=codec::entities::Circle::new();
                circle.common=arc.common.clone();circle.common.handle=Handle::NULL;
                circle.center=arc.center.clone();circle.normal=arc.normal.clone();circle.radius=arc.radius;circle.thickness=arc.thickness;
                return Some(CmdResult::ReplaceMany(vec![(*handle,vec![EntityType::Circle(circle)])],Vec::new()));
            }
        }
        None
    }
    fn needs_entity_pick(&self) -> bool { self.source.is_none() && self.handles.is_empty() }
    fn entity_pick_accepts_points(&self) -> bool { true }
    fn inject_before_entity_pick(&self) -> bool { true }
    fn inject_picked_entity(&mut self, entity: EntityType) { self.picked = Some(entity); }
    fn on_entity_pick(&mut self, handle: Handle, _: DVec3) -> CmdResult {
        if handle.is_null() { return CmdResult::NeedPoint; }
        if let Some(entity) = self.picked.take() {
            let supported = match &entity {
                EntityType::Line(_) | EntityType::Arc(_) | EntityType::Ellipse(_) => true,
                EntityType::LwPolyline(p) => !p.is_closed,
                EntityType::Polyline2D(p) => !p.is_closed(),
                EntityType::Spline(p) => !p.flags.closed && !p.flags.periodic,
                _ => false,
            };
            if supported { self.source = Some((handle, entity)); }
            else { return CmdResult::ReportError(join_refusal(&entity)); }
        }
        CmdResult::NeedPoint
    }
    fn is_selection_gathering(&self) -> bool { true }
    fn inject_selection_entities(&mut self, entities: Vec<crate::command::SelectionEntity>) {
        if self.source.is_none() && self.handles.is_empty() {
            if let [picked] = entities.as_slice() {
                self.picked = Some(picked.entity.clone());
            }
        }
    }
    fn on_selection_complete(&mut self, handles: Vec<Handle>) -> CmdResult {
        if self.source.is_none() && self.handles.is_empty() && handles.len() == 1 {
            if let Some(handle) = handles.first() {
                return self.on_entity_pick(*handle, DVec3::ZERO);
            }
        }
        self.handles = handles.into_iter().filter(|handle| self.source.as_ref().is_none_or(|(source,_)| handle != source)).collect(); CmdResult::NeedPoint
    }
    fn on_point(&mut self, _: DVec3) -> CmdResult { CmdResult::NeedPoint }
    fn on_enter(&mut self) -> CmdResult {
        let Some((source, _)) = self.source.as_ref() else {
            return if self.handles.len() >= 2 {
                CmdResult::JoinEntities(self.handles.clone())
            } else {
                CmdResult::Cancel
            };
        };
        if self.handles.is_empty() { return CmdResult::Cancel; }
        CmdResult::JoinToSource { source: *source, handles: self.handles.clone() }
    }
}

#[cfg(test)]
thread_local! {
    pub(crate) static JOIN_ENTITIES_CALLS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

fn join_endpoints(entity: &EntityType) -> Option<[DVec3; 2]> {
    let points = match entity {
        EntityType::Line(line) => [
            DVec3::new(line.start.x, line.start.y, line.start.z),
            DVec3::new(line.end.x, line.end.y, line.end.z),
        ],
        EntityType::Ellipse(_) => {
            let curve = crate::entities::curve::entity_curve(entity)?;
            [DVec3::from_array(curve.point_at(0.0)), DVec3::from_array(curve.point_at(1.0))]
        }
        EntityType::Spline(spline) if !spline.flags.closed && !spline.flags.periodic => {
            let curve = crate::entities::curve::entity_spatial_measurement(entity)?;
            [DVec3::from_array(curve.point_at(0.0)), DVec3::from_array(curve.point_at(1.0))]
        }
        EntityType::Arc(_) | EntityType::LwPolyline(_) | EntityType::Polyline2D(_) => {
            let segments = segs_of(entity)?;
            [segments.first()?.a, segments.last()?.b]
        }
        _ => return None,
    };
    points.iter().all(|point| point.is_finite()).then_some(points)
}

fn component_root(parents: &mut [usize], mut index: usize) -> usize {
    while parents[index] != index {
        parents[index] = parents[parents[index]];
        index = parents[index];
    }
    index
}

/// Join each endpoint-connected component once. PEDIT restricts this to its target.
pub fn join_selection(
    entities: &[(Handle, &EntityType)],
    target_only: bool,
) -> Option<(Vec<Handle>, Vec<EntityType>)> {
    use rustc_hash::FxHashMap;
    let supported: Vec<_> = entities.iter().enumerate().filter_map(|(index, pair)| {
        join_endpoints(pair.1).map(|points| (index, *pair, points))
    }).collect();
    let fuzz = join_fuzz(supported.iter().map(|(_, (_, entity), _)| *entity));
    if !fuzz.is_finite() || fuzz <= 0.0 { return None; }
    let mut parents: Vec<_> = (0..supported.len()).collect();
    let mut ranks = vec![0; supported.len()];
    let mut buckets: FxHashMap<[i64; 3], Vec<(DVec3, usize)>> = FxHashMap::default();
    for (index, (_, _, points)) in supported.iter().enumerate() {
        for point in points {
            let scaled = (*point / fuzz).floor();
            // A cell and its two neighbours must fit without saturating the coordinate.
            if !scaled.is_finite() || scaled.to_array().iter().any(|value|
                *value <= i64::MIN as f64 || *value >= i64::MAX as f64)
            { return None; }
            let cell = [scaled.x as i64, scaled.y as i64, scaled.z as i64];
            for dx in -1..=1 {
                for dy in -1..=1 {
                    for dz in -1..=1 {
                        if let Some(neighbours) = buckets.get(&[cell[0] + dx, cell[1] + dy, cell[2] + dz]) {
                            for (other, candidate) in neighbours {
                                let distance = (point.x - other.x).hypot(point.y - other.y)
                                    .hypot(point.z - other.z);
                                if distance > fuzz { continue; }
                                let a = component_root(&mut parents, index);
                                let b = component_root(&mut parents, *candidate);
                                if a == b { continue; }
                                if ranks[a] < ranks[b] { parents[a] = b; }
                                else {
                                    parents[b] = a;
                                    if ranks[a] == ranks[b] { ranks[a] += 1; }
                                }
                            }
                        }
                    }
                }
            }
            buckets.entry(cell).or_default().push((*point, index));
        }
    }
    let target = supported.iter().position(|(index, _, _)| *index == 0);
    let target_root = target.map(|index| component_root(&mut parents, index));
    let mut groups: Vec<Vec<(Handle, &EntityType)>> = vec![Vec::new(); supported.len()];
    for (index, (_, pair, _)) in supported.iter().enumerate() {
        let root = component_root(&mut parents, index);
        if !target_only || target_root == Some(root) { groups[root].push(*pair); }
    }
    let mut removed = Vec::new();
    let mut merged = Vec::new();
    for group in groups.iter().filter(|group| group.len() >= 2) {
        if let Some((handles, result)) = join_entities(group) {
            removed.extend(handles);
            merged.extend(result);
        }
    }
    (!removed.is_empty()).then_some((removed, merged))
}

/// Join compatible candidates while preserving the source identity and style.
pub fn join_to_source(source: &EntityType, candidates: &[(Handle, &EntityType)]) -> Option<(EntityType, Vec<Handle>)> {
    let fuzz = join_fuzz(
        std::iter::once(source).chain(candidates.iter().map(|(_, entity)| *entity)),
    );
    let mut result = source.clone(); let mut consumed = Vec::new();
    loop {
        let mut progress = false;
        for (handle, candidate) in candidates {
            if consumed.contains(handle) { continue; }
            let next = match (&result, *candidate) {
                (EntityType::Line(a), EntityType::Line(b)) => {
                    let point = |p: &Vector3| [p.x,p.y,p.z];
                    kernel::space::source_join::join_collinear_lines([point(&a.start),point(&a.end)],[point(&b.start),point(&b.end)],fuzz).map(|span| {
                        let mut line = a.clone(); line.start = Vector3::new(span[0][0],span[0][1],span[0][2]); line.end = Vector3::new(span[1][0],span[1][1],span[1][2]); EntityType::Line(line)
                    })
                }
                (EntityType::Arc(a), EntityType::Arc(b)) => {
                    let data = |a: &codec::entities::Arc| ([a.center.x,a.center.y,a.center.z],[a.normal.x,a.normal.y,a.normal.z],a.radius,[a.start_angle,a.end_angle]);
                    kernel::space::source_join::join_cocircular_arcs(data(a),data(b),fuzz).map(|span| {
                        if span[1]-span[0] >= std::f64::consts::TAU {
                            let mut circle = codec::entities::Circle::new(); circle.common = a.common.clone(); circle.center = a.center.clone(); circle.normal = a.normal.clone(); circle.radius = a.radius; circle.thickness = a.thickness; EntityType::Circle(circle)
                        } else { let mut arc = a.clone(); arc.start_angle = span[0]; arc.end_angle = span[1].rem_euclid(std::f64::consts::TAU); EntityType::Arc(arc) }
                    })
                }
                (EntityType::Spline(source), candidate) => {
                    let curve = |s:&codec::entities::Spline| {
                        if s.flags.closed || s.flags.periodic {return None;}
                        if s.control_points.is_empty() && s.fit_points.len() >= 2 {
                            use kernel::space::{NurbsCurve3, Parameterization};
                            let points: Vec<_> = s.fit_points.iter().map(|point| [point.x,point.y,point.z]).collect();
                            let parameterization = match s.knot_parameterization {
                                1 => Parameterization::Centripetal, 2 => Parameterization::Uniform, _ => Parameterization::Chord,
                            };
                            let tangent = |point: &Vector3| (point.x != 0.0 || point.y != 0.0 || point.z != 0.0)
                                .then_some([point.x,point.y,point.z]);
                            return NurbsCurve3::interpolate_fit(&points,tangent(&s.begin_tangent),tangent(&s.end_tangent),parameterization)?
                                .compact_knots(s.control_tolerance.max(1e-9));
                        }
                        let weights=if s.weights.is_empty(){vec![1.0;s.control_points.len()]}else{s.weights.clone()};
                        kernel::space::NurbsCurve3::new_strict(s.degree as usize,s.control_points.iter().map(|p|[p.x,p.y,p.z]).collect(),s.knots.clone(),weights)
                    };
                    curve(source).and_then(|a| {
                        let b=match candidate {
                            EntityType::Spline(s)=>curve(s),
                            EntityType::Line(line)=>kernel::space::source_join::line_as_nurbs([[line.start.x,line.start.y,line.start.z],[line.end.x,line.end.y,line.end.z]],a.degree()),
                            _=>None,
                        }?;
                        let joined=kernel::space::source_join::join_nurbs_curves(&a,&b,fuzz)?;
                        let mut spline=source.clone();
                        spline.degree=joined.degree() as i32;
                        spline.control_points=joined.control_points().iter().map(|p|Vector3::new(p[0],p[1],p[2])).collect();
                        spline.knots=joined.knots().to_vec();spline.weights=joined.weights().to_vec();
                        spline.fit_points.clear();spline.flags.rational=joined.is_rational();
                        spline.dwg_flags1 &= !1;spline.dxf_flags &= !(32 | 1024);
                        spline.flags.planar=kernel::space::are_coplanar(joined.control_points(),&[]);
                        spline.begin_tangent=Vector3::new(0.0,0.0,0.0);spline.end_tangent=Vector3::new(0.0,0.0,0.0);
                        Some(EntityType::Spline(spline))
                    })
                }
                (EntityType::LwPolyline(_) | EntityType::Polyline2D(_), _) => {
                    join_entities(&[(result.common().handle,&result),(*handle,*candidate)]).and_then(|(_,mut entities)| {
                        let entity = entities.pop()?;
                        if matches!(&entity,EntityType::Line(_)) { super::pedit::convert_to_polyline(&entity) } else { Some(entity) }
                    })
                }
                // Line-arc and line-polyline mixes join as the batch JOIN joins them,
                // so the same objects give the same result from either entry point.
                _ => join_entities(&[(result.common().handle, &result), (*handle, *candidate)])
                    .and_then(|(removed, mut entities)| {
                        if !removed.contains(handle) || entities.len() != 1 {
                            return None;
                        }
                        entities.pop()
                    }),
            };
            if let Some(mut entity) = next {
                *entity.common_mut() = source.common().clone(); result = entity; consumed.push(*handle); progress = true;
            }
        }
        if !progress { break; }
    }
    (!consumed.is_empty()).then_some((result,consumed))
}

/// Endpoint-match fuzz as a fraction of the largest coordinate involved.
/// Rounding in a coordinate is proportional to its magnitude, so a fixed
/// absolute fuzz is wrong at both ends: at 1e-3 drawing scale it joins a real
/// 5e-7 gap, and at survey coordinates near 1e6 it refuses segments that meet
/// to rounding.
const JOIN_RELATIVE_FUZZ: f64 = 1e-9;

/// The endpoint fuzz for JOIN over `entities`: [`JOIN_RELATIVE_FUZZ`] of the
/// largest coordinate any of them reaches.
fn join_fuzz<'a>(entities: impl IntoIterator<Item = &'a EntityType>) -> f64 {
    let largest = entities
        .into_iter()
        .map(|entity| {
            let bounds = entity.as_entity().bounding_box();
            [bounds.min, bounds.max]
                .iter()
                .map(|p| p.x.abs().max(p.y.abs()).max(p.z.abs()))
                .fold(0.0, f64::max)
        })
        .fold(0.0, f64::max);
    (largest * JOIN_RELATIVE_FUZZ).max(f64::EPSILON)
}

/// Why `entity` cannot be the JOIN source, in the words of the command line.
fn join_refusal(entity: &EntityType) -> String {
    match entity {
        EntityType::LwPolyline(_) | EntityType::Polyline2D(_) => crate::t!(
            "JOIN: a closed polyline cannot be joined; pick a line, arc, open polyline or open spline."
        )
        .into_owned(),
        EntityType::Spline(_) => crate::t!(
            "JOIN: a closed spline cannot be joined; pick a line, arc, open polyline or open spline."
        )
        .into_owned(),
        _ => crate::t!(
            "JOIN: this object cannot be joined; pick a line, arc, open polyline or open spline."
        )
        .into_owned(),
    }
}

/// One directed segment of the join chain. `bulge` is the LwPolyline bulge
/// for the arc from `a` to `b` (0 for a straight line); it is only
/// meaningful when the whole chain turns out planar in XY.
#[derive(Clone)]
struct Seg {
    a: DVec3,
    b: DVec3,
    bulge: f64,
    widths: Option<(f64, f64)>,
}

impl Seg {
    fn flip(&mut self) {
        std::mem::swap(&mut self.a, &mut self.b);
        self.bulge = -self.bulge;
        self.widths = self.widths.map(|(start,end)| (end,start));
    }
}

fn v3(p: DVec3) -> Vector3 {
    Vector3::new(p.x, p.y, p.z)
}

fn extrusion(entity: &EntityType) -> Option<(f64, DVec3)> {
    let mut thickness = crate::scene::view::dispatch::entity_thickness(entity)?;
    let normal = match entity {
        EntityType::Arc(entity) => &entity.normal,
        EntityType::Line(entity) => &entity.normal,
        EntityType::LwPolyline(entity) => &entity.normal,
        EntityType::Polyline2D(entity) => &entity.normal,
        _ => return None,
    };
    let normal = DVec3::new(normal.x, normal.y, normal.z);
    if thickness == 0.0 {
        return Some((0.0, normal.try_normalize().unwrap_or(DVec3::Z)));
    }
    let length = normal.length();
    let normal = normal.try_normalize()?;
    thickness *= length;
    (thickness.is_finite() && normal.is_finite()).then_some((thickness, normal))
}

/// Build the chain segments for one entity, or `None` for an entity type
/// JOIN can't carry (which aborts the whole join). Lines and arcs contribute
/// one segment; an OPEN polyline contributes one per span (bulges kept), so
/// polylines merge with their neighbours too — the PEDIT Join set always
/// contains the target polyline (#263). A closed polyline can't be joined.
fn segs_of(e: &EntityType) -> Option<Vec<Seg>> {
    match e {
        EntityType::Line(l) => Some(vec![Seg {
            a: DVec3::new(l.start.x, l.start.y, l.start.z),
            b: DVec3::new(l.end.x, l.end.y, l.end.z),
            bulge: 0.0,
            widths: None,
        }]),
        EntityType::Arc(arc) => {
            // Only an arc whose normal is along Z joins: the plan segment is read through
            // the arc's own plane, and its bulge takes the orientation of that plane. A
            // negative extrusion runs clockwise in plan, so its bulge is negative.
            if arc.normal.x.abs() > 1e-6 || arc.normal.y.abs() > 1e-6 || arc.normal.z.abs() <= 1e-12 {
                return None;
            }
            let plane = crate::entities::curve::ocs_plane(arc.normal, arc.center.z);
            let (cx, cy) = (arc.center.x, arc.center.y);
            let r = arc.radius;
            let (sa, ea) = (arc.start_angle, arc.end_angle);
            let swept = (ea - sa).rem_euclid(std::f64::consts::TAU);
            let orientation = if arc.normal.z > 0.0 { 1.0 } else { -1.0 };
            let a = plane.point_at([cx + r * sa.cos(), cy + r * sa.sin()]);
            let b = plane.point_at([cx + r * ea.cos(), cy + r * ea.sin()]);
            Some(vec![Seg {
                a: DVec3::new(a[0], a[1], a[2]),
                b: DVec3::new(b[0], b[1], b[2]),
                bulge: orientation * (swept / 4.0).tan(),
                widths: None,
            }])
        }
        EntityType::LwPolyline(p) => {
            let p = crate::entities::curve::lwpolyline_world_xy(p)?;
            if p.is_closed || p.vertices.len() < 2 {
                return None;
            }
            let z = p.elevation;
            Some(
                p.vertices
                    .windows(2)
                    .map(|w| Seg {
                        a: DVec3::new(w[0].location.x, w[0].location.y, z),
                        b: DVec3::new(w[1].location.x, w[1].location.y, z),
                        bulge: w[0].bulge,
                        widths: Some(if p.constant_width != 0.0 { (p.constant_width,p.constant_width) } else { (w[0].start_width,w[0].end_width) }),
                    })
                    .collect(),
            )
        }
        EntityType::Polyline2D(p) => {
            if p.is_closed() || p.vertices.len() < 2 {
                return None;
            }
            let normal = DVec3::new(p.normal.x, p.normal.y, p.normal.z).try_normalize()?;
            if normal.x.abs() > 1e-12 || normal.y.abs() > 1e-12 {
                return None;
            }
            let kernel::geom2d::Curve::Polyline(curve) =
                crate::entities::curve::entity_curve_xy(&EntityType::Polyline2D(p.clone()))?
            else {
                return None;
            };
            let z = crate::entities::curve::ocs_plane(p.normal.clone(), p.elevation).origin[2];
            Some(
                curve
                    .vertices
                    .windows(2)
                    .enumerate()
                    .map(|(index,w)| Seg {
                        a: DVec3::new(w[0].position[0], w[0].position[1], z),
                        b: DVec3::new(w[1].position[0], w[1].position[1], z),
                        bulge: w[0].bulge,
                        widths: Some((if p.vertices[index].start_width == 0.0 {p.start_width} else {p.vertices[index].start_width}, if p.vertices[index].end_width == 0.0 {p.end_width} else {p.vertices[index].end_width})),
                    })
                    .collect(),
            )
        }
        _ => None,
    }
}

/// Join all `entities` end-to-end into a single entity. Segments join
/// wherever their endpoints touch — the angle between them is irrelevant.
/// A collinear straight run collapses to one `Line`; a planar chain
/// becomes an `LwPolyline` (arcs kept as bulges); a chain with varying Z
/// becomes a `Polyline3D` (straight segments only). Returns
/// `(removed_handles, new_entities)`, or `None` when the selection isn't a
/// single connected chain or holds an unsupported entity.
pub fn join_entities(entities: &[(Handle, &EntityType)]) -> Option<(Vec<Handle>, Vec<EntityType>)> {
    #[cfg(test)]
    JOIN_ENTITIES_CALLS.with(|calls| calls.set(calls.get() + 1));
    if entities.len() < 2 {
        return None;
    }
    if let Some((source_handle, source)) = entities.first().copied() {
        if matches!(source, EntityType::Arc(_))
            && entities.iter().all(|(_, entity)| matches!(entity, EntityType::Arc(_)))
        {
            if let Some((result, consumed)) = join_to_source(source, &entities[1..]) {
                if consumed.len() == entities.len() - 1 {
                    let mut removed = vec![source_handle];
                    removed.extend(consumed);
                    return Some((removed, vec![result]));
                }
            }
        }
    }
    if entities.iter().all(|(_, e)| matches!(e, EntityType::Ellipse(_))) {
        return join_ellipse_arcs(entities);
    }
    // A spline joins pairwise, through the spline source's own rule, from the first
    // spline in the selection, so the same objects join the same way from either
    // entry point.
    if let Some(position) = entities
        .iter()
        .position(|(_, e)| matches!(e, EntityType::Spline(_)))
    {
        let (source_handle, source) = entities[position];
        let candidates: Vec<(Handle, &EntityType)> = entities
            .iter()
            .enumerate()
            .filter(|(index, _)| *index != position)
            .map(|(_, pair)| *pair)
            .collect();
        let (result, consumed) = join_to_source(source, &candidates)?;
        if consumed.len() != candidates.len() {
            return None;
        }
        let mut removed = vec![source_handle];
        removed.extend(consumed);
        return Some((removed, vec![result]));
    }

    let mut segs = Vec::with_capacity(entities.len());
    for (_, e) in entities {
        segs.extend(segs_of(e)?);
    }
    let handles: Vec<Handle> = entities.iter().map(|(h, _)| *h).collect();
    let common = entities[0].1.common().clone();
    let (thickness, normal) = extrusion(entities[0].1)?;

    let fuzz = join_fuzz(entities.iter().map(|(_, entity)| *entity));
    let (mut chain, closed) = stitch(segs, fuzz)?;
    // Newly appended line/arc spans inherit the adjoining polyline width.
    let mut width = chain.iter().find_map(|segment| segment.widths.map(|pair| pair.0)).unwrap_or(0.0);
    for segment in &mut chain {
        if let Some((_,end)) = segment.widths { width = end; }
        else { segment.widths = Some((width,width)); }
    }

    // Ordered vertices, each tagged with the bulge of the segment that
    // starts there. A closed chain reuses the first vertex as the wrap
    // point, so it gets exactly one vertex per segment.
    let mut verts: Vec<(DVec3, f64)> = chain.iter().map(|s| (s.a, s.bulge)).collect();
    if !closed {
        verts.push((chain.last().unwrap().b, 0.0));
    }

    let has_arc = chain.iter().any(|s| s.bulge.abs() > 1e-12);
    let z0 = verts[0].0.z;
    let planar = verts.iter().all(|(p, _)| (p.z - z0).abs() <= fuzz);

    // An open run of collinear straight segments collapses back to one Line.
    if !closed && !has_arc && chain.iter().all(|segment| segment.widths == Some((0.0,0.0))) && !matches!(entities[0].1, EntityType::LwPolyline(_) | EntityType::Polyline2D(_)) && is_collinear(&verts, fuzz) {
        let mut line = codec::entities::Line::new();
        line.common = common;
        line.common.handle = Handle::NULL;
        line.start = v3(verts.first().unwrap().0);
        line.end = v3(verts.last().unwrap().0);
        line.normal = v3(normal);
        line.thickness = thickness;
        return Some((handles, vec![EntityType::Line(line)]));
    }

    if planar {
        if thickness != 0.0 && normal.x.hypot(normal.y) > 1e-9 {
            return None;
        }
        let flipped = thickness != 0.0 && normal.z < 0.0;
        let lw_verts: Vec<codec::entities::LwVertex> = verts
            .iter().enumerate()
            .map(|(index,(p, bulge))| {
                let mut v = codec::entities::LwVertex::new(Vector2::new(
                    if flipped { -p.x } else { p.x },
                    p.y,
                ));
                v.bulge = if flipped { -*bulge } else { *bulge };
                let (start,end) = chain.get(index).and_then(|segment| segment.widths)
                    .unwrap_or_else(|| {let width=chain.last().and_then(|segment| segment.widths).map_or(0.0,|pair|pair.1);(width,width)});
                v.start_width = start; v.end_width = end;
                v
            })
            .collect();
        let mut pl = codec::entities::LwPolyline::new();
        pl.common = common;
        pl.common.handle = Handle::NULL;
        pl.vertices = lw_verts;
        pl.is_closed = closed;
        pl.elevation = if flipped { -z0 } else { z0 };
        pl.thickness = thickness;
        if flipped {
            pl.normal = Vector3::new(0.0, 0.0, -1.0);
        }
        if let EntityType::Polyline2D(source) = entities[0].1 {
            let mut polyline = source.clone();
            let input = crate::entities::curve::ocs_plane(pl.normal.clone(),pl.elevation);
            let output = crate::entities::curve::ocs_plane(source.normal.clone(),source.elevation);
            polyline.vertices = pl.vertices.iter().map(|vertex| {
                let point = output.project(input.point_at([vertex.location.x,vertex.location.y]))?;
                let mut result = codec::entities::polyline::Vertex2D::new(Vector3::new(point[0],point[1],source.elevation));
                result.bulge = if kernel::space::Vec3::from(input.normal()?).dot(kernel::space::Vec3::from(output.normal()?)) < 0.0 {-vertex.bulge} else {vertex.bulge}; result.start_width = vertex.start_width; result.end_width = vertex.end_width;
                Some(result)
            }).collect::<Option<Vec<_>>>()?;
            polyline.start_width = 0.0; polyline.end_width = 0.0;
            polyline.flags.set_closed(pl.is_closed);
            return Some((handles,vec![EntityType::Polyline2D(polyline)]));
        }
        if let EntityType::LwPolyline(source) = entities[0].1 {
            pl.plinegen = source.plinegen;
            if source.constant_width != 0.0 && pl.vertices.iter().all(|vertex| vertex.start_width == source.constant_width && vertex.end_width == source.constant_width) {
                pl.constant_width = source.constant_width;
            }
        }
        return Some((handles, vec![EntityType::LwPolyline(pl)]));
    }

    // Non-planar: a 3D polyline carries no bulge, so a curved segment can't
    // be represented — refuse rather than silently flatten it.
    if has_arc {
        return None;
    }
    if thickness != 0.0 {
        return None;
    }
    let mut pl = codec::entities::Polyline3D::new();
    pl.common = common;
    pl.common.handle = Handle::NULL;
    pl.vertices = verts
        .iter()
        .map(|(p, _)| codec::entities::Vertex3DPolyline::new(v3(*p)))
        .collect();
    if closed {
        pl.close();
    }
    Some((handles, vec![EntityType::Polyline3D(pl)]))
}

/// Stitch directed segments into a single chain by matching endpoints,
/// flipping each segment so the chain runs head-to-tail. Returns the
/// ordered chain and whether it closes on itself, or `None` when the
/// segments don't form one connected path (a gap or a branch).
/// JOIN of elliptical arcs that lie on one ellipse: they merge into one arc, or
/// into the whole ellipse when together they cover it. Arcs on different
/// ellipses, or with a gap between them, are refused (`None`).
fn join_ellipse_arcs(entities: &[(Handle, &EntityType)]) -> Option<(Vec<Handle>, Vec<EntityType>)> {
    let ellipses: Vec<&codec::entities::Ellipse> = entities
        .iter()
        .filter_map(|(_, entity)| match entity {
            EntityType::Ellipse(ellipse) => Some(ellipse),
            _ => None,
        })
        .collect();
    if ellipses.len() != entities.len() {
        return None;
    }
    let fuzz = join_fuzz(entities.iter().map(|(_, entity)| *entity));
    let axes = |e: &codec::entities::Ellipse| {
        (
            [e.center.x, e.center.y, e.center.z],
            [e.major_axis.x, e.major_axis.y, e.major_axis.z],
            [e.normal.x, e.normal.y, e.normal.z],
            e.minor_axis_ratio,
        )
    };
    let span = |e: &codec::entities::Ellipse| [e.start_parameter, e.end_parameter];
    let (center, major, normal, ratio) = axes(ellipses[0]);
    let mut current = span(ellipses[0]);
    let mut pending: Vec<usize> = (1..ellipses.len()).collect();
    // Merge until no remaining arc touches the joined span, so the order the
    // arcs were picked in does not decide whether they join.
    loop {
        let before = pending.len();
        pending.retain(|&index| {
            let (c2, m2, n2, r2) = axes(ellipses[index]);
            match kernel::space::source_join::join_coelliptical_arcs(
                (center, major, normal, ratio, current),
                (c2, m2, n2, r2, span(ellipses[index])),
                fuzz,
            ) {
                Some(joined) => {
                    current = joined;
                    false
                }
                None => true,
            }
        });
        if pending.is_empty() || pending.len() == before {
            break;
        }
    }
    if !pending.is_empty() {
        return None;
    }
    let mut joined = ellipses[0].clone();
    let whole = current[1] - current[0] >= std::f64::consts::TAU - 1e-12;
    joined.start_parameter = if whole { 0.0 } else { current[0].rem_euclid(std::f64::consts::TAU) };
    joined.end_parameter = if whole { std::f64::consts::TAU } else { joined.start_parameter + (current[1] - current[0]) };
    let handles: Vec<Handle> = entities.iter().map(|(handle, _)| *handle).collect();
    Some((handles, vec![EntityType::Ellipse(joined)]))
}

fn stitch(mut segs: Vec<Seg>, fuzz: f64) -> Option<(Vec<Seg>, bool)> {
    let mut chain = vec![segs.remove(0)];

    // Grow off the tail.
    loop {
        let end = chain.last().unwrap().b;
        let Some(idx) = segs
            .iter()
            .position(|s| s.a.distance(end) <= fuzz || s.b.distance(end) <= fuzz)
        else {
            break;
        };
        let mut s = segs.remove(idx);
        if s.a.distance(end) > fuzz {
            s.flip();
        }
        chain.push(s);
    }

    // Grow off the head.
    loop {
        let start = chain.first().unwrap().a;
        let Some(idx) = segs
            .iter()
            .position(|s| s.a.distance(start) <= fuzz || s.b.distance(start) <= fuzz)
        else {
            break;
        };
        let mut s = segs.remove(idx);
        if s.b.distance(start) > fuzz {
            s.flip();
        }
        chain.insert(0, s);
    }

    if !segs.is_empty() {
        return None; // disconnected or branched selection
    }
    let closed = chain.len() >= 2
        && chain.first().unwrap().a.distance(chain.last().unwrap().b) <= fuzz;
    Some((chain, closed))
}

#[cfg(test)]
mod join_tests {
    use super::*;
    use codec::entities::{Line as LineEnt, LwVertex};
    use codec::Handle;

    fn line(x0: f64, y0: f64, x1: f64, y1: f64, thickness: f64) -> EntityType {
        let mut l = LineEnt::new();
        l.start = Vector3::new(x0, y0, 0.0);
        l.end = Vector3::new(x1, y1, 0.0);
        l.thickness = thickness;
        EntityType::Line(l)
    }

    fn lw_2pts(p0: (f64, f64), p1: (f64, f64), thickness: f64) -> EntityType {
        let mut pl = codec::entities::LwPolyline::new();
        pl.vertices = vec![
            LwVertex::new(Vector2::new(p0.0, p0.1)),
            LwVertex::new(Vector2::new(p1.0, p1.1)),
        ];
        pl.thickness = thickness;
        EntityType::LwPolyline(pl)
    }

    // JOIN rebuilds the result entity; thickness must follow the chain's first
    // entity (the same source `common` comes from), not reset to 0 (#916).
    #[test]
    fn join_keeps_source_thickness() {
        let h1 = Handle::new(1);
        let h2 = Handle::new(2);
        let mut e1 = lw_2pts((0.0, 0.0), (10.0, 0.0), 2.5);
        let EntityType::LwPolyline(source) = &mut e1 else {
            unreachable!();
        };
        source.normal = Vector3::new(0.0, 0.0, -1.0);
        // The -Z normal maps the source endpoint to world X=-10.
        let e2 = line(-10.0, 0.0, -10.0, 10.0, 0.0);
        let (removed, out) = join_entities(&[(h1, &e1), (h2, &e2)]).expect("chain joins");
        assert_eq!(removed.len(), 2);
        let Some(EntityType::LwPolyline(pl)) = out.first() else {
            panic!("expected joined lwpolyline");
        };
        assert!(
            (pl.thickness - 2.5).abs() < 1e-12,
            "joined polyline must keep source thickness, got {}",
            pl.thickness
        );
        assert_eq!(pl.normal, Vector3::new(0.0, 0.0, -1.0));
    }

    // A collinear straight run collapses to a single Line; its thickness must
    // come from the first source entity too, not default to 0.
    #[test]
    fn collinear_join_keeps_thickness() {
        let h1 = Handle::new(1);
        let h2 = Handle::new(2);
        let e1 = line(0.0, 0.0, 5.0, 0.0, 1.25);
        let e2 = line(5.0, 0.0, 10.0, 0.0, 0.0);
        let (_, out) = join_entities(&[(h1, &e1), (h2, &e2)]).expect("chain joins");
        let Some(EntityType::Line(l)) = out.first() else {
            panic!("expected collapsed line");
        };
        assert!(
            (l.thickness - 1.25).abs() < 1e-12,
            "collapsed line must keep source thickness, got {}",
            l.thickness
        );
    }

    /// An arc with a negative extrusion joins a line at its end as an ordinary arc:
    /// the joined polyline runs through the arc's plan points with a negative bulge
    /// (clockwise in plan), and nothing is refused.
    #[test]
    fn negative_extrusion_arc_joins_a_line_at_its_plan_end() {
        use codec::entities::Arc as ArcEnt;
        let mut arc = ArcEnt::new();
        arc.normal = Vector3::new(0.0, 0.0, -1.0);
        arc.center = Vector3::new(0.0, 0.0, 0.0);
        arc.radius = 5.0;
        arc.start_angle = 0.0;
        arc.end_angle = std::f64::consts::FRAC_PI_2;
        let arc_entity = EntityType::Arc(arc);
        // The arc's plan end is world (0, 5), where the line starts.
        let mut joining = line(0.0, 5.0, 10.0, 5.0, 0.0);
        joining.common_mut().handle = Handle::new(32);
        let (result, consumed) = join_to_source(&arc_entity, &[(Handle::new(32), &joining)])
            .expect("a negative-extrusion arc joins a line at its end");
        assert_eq!(consumed, vec![Handle::new(32)]);
        let EntityType::LwPolyline(joined) = &result else {
            panic!("expected one polyline, got {result:?}");
        };
        let first = &joined.vertices[0];
        assert!(
            (first.location.x + 5.0).abs() <= 1e-9 && first.location.y.abs() <= 1e-9,
            "starts at the arc's world start (-5, 0): {:?}",
            first.location
        );
        let quarter = (std::f64::consts::FRAC_PI_2 / 4.0).tan();
        assert!(
            (first.bulge + quarter).abs() <= 1e-9,
            "a clockwise quarter turn in plan: bulge {} expected {}",
            first.bulge,
            -quarter
        );
    }

    /// A line source and a tangent arc join to one polyline with the arc's bulge,
    /// as the preselected JOIN of the same two objects does.
    #[test]
    fn line_source_joins_a_tangent_arc_as_the_batch_join_does() {
        use codec::entities::Arc as ArcEnt;
        let mut source = line(0.0, 0.0, 10.0, 0.0, 0.0);
        source.common_mut().handle = Handle::new(21);
        let mut arc = ArcEnt::new();
        arc.center = Vector3::new(10.0, 5.0, 0.0);
        arc.radius = 5.0;
        arc.start_angle = -std::f64::consts::FRAC_PI_2;
        arc.end_angle = std::f64::consts::FRAC_PI_2;
        let arc_handle = Handle::new(22);
        let arc_entity = EntityType::Arc(arc);
        let (result, consumed) =
            join_to_source(&source, &[(arc_handle, &arc_entity)]).expect("a tangent arc joins");
        assert_eq!(consumed, vec![arc_handle]);
        let EntityType::LwPolyline(joined) = &result else {
            panic!("expected one polyline, got {result:?}");
        };
        let points: Vec<(f64, f64)> =
            joined.vertices.iter().map(|v| (v.location.x, v.location.y)).collect();
        assert_eq!(points.len(), 3, "start, the joint, and the arc end: {points:?}");
        assert!((points[2].0 - 10.0).abs() <= 1e-9 && (points[2].1 - 10.0).abs() <= 1e-9);
        assert!(
            (joined.vertices[1].bulge - 1.0).abs() <= 1e-9,
            "the arc's half turn is a bulge of 1 at the joint, got {}",
            joined.vertices[1].bulge
        );
        // The same two objects through the batch route give the same polyline.
        let (_, batch) = join_entities(&[
            (Handle::new(21), &source),
            (arc_handle, &arc_entity),
        ])
        .expect("the batch join joins them");
        assert_eq!(batch.len(), 1);
        // The source route keeps the source's identity; the geometry is the same.
        let EntityType::LwPolyline(batch_polyline) = &batch[0] else {
            panic!("the batch join gives a polyline, got {:?}", batch[0]);
        };
        assert_eq!(batch_polyline.vertices, joined.vertices, "both routes give the same vertices");
    }

    #[test]
    fn source_join_consumes_only_compatible_lines_and_keeps_direction() {
        let source_handle = Handle::new(11);
        let rejected_handle = Handle::new(12);
        let joined_handle = Handle::new(13);
        let mut source = line(5.0, 0.0, 1.0, 0.0, 2.0);
        source.common_mut().handle = source_handle;
        let rejected = line(1.0, 0.0, 1.0, 2.0, 0.0);
        let joined = line(8.0, 0.0, 6.0, 0.0, 0.0);
        let (result, consumed) = join_to_source(
            &source,
            &[(rejected_handle, &rejected), (joined_handle, &joined)],
        )
        .unwrap();
        assert_eq!(consumed, vec![joined_handle]);
        let EntityType::Line(result) = result else {
            panic!("expected a line");
        };
        assert_eq!(result.common.handle, source_handle);
        assert_eq!(result.start, Vector3::new(8.0, 0.0, 0.0));
        assert_eq!(result.end, Vector3::new(1.0, 0.0, 0.0));
        assert_eq!(result.thickness, 2.0);
    }

    #[test]
    fn source_join_elevates_splines_and_clears_fit_representation() {
        let source_handle = Handle::new(21);
        let candidate_handle = Handle::new(22);
        let mut source = codec::entities::Spline::new();
        source.common.handle = source_handle;
        source.degree = 1;
        source.control_points = vec![
            Vector3::new(0.0, 0.0, 0.0),
            Vector3::new(1.0, 0.0, 0.0),
        ];
        source.knots = vec![0.0, 0.0, 1.0, 1.0];
        source.fit_points = vec![Vector3::new(0.0, 0.0, 0.0)];
        source.dwg_flags1 = 1;
        source.dxf_flags = 32 | 1024;
        let mut candidate = codec::entities::Spline::new();
        candidate.degree = 3;
        candidate.control_points = vec![
            Vector3::new(1.0, 0.0, 0.0),
            Vector3::new(1.3, 0.2, 0.0),
            Vector3::new(1.7, 0.8, 0.0),
            Vector3::new(2.0, 1.0, 0.0),
        ];
        candidate.knots = vec![0.0, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1.0];
        let candidate_entity = EntityType::Spline(candidate);
        let (result, consumed) = join_to_source(
            &EntityType::Spline(source),
            &[(candidate_handle, &candidate_entity)],
        )
        .unwrap();
        assert_eq!(consumed, vec![candidate_handle]);
        let EntityType::Spline(result) = result else {
            panic!("expected a spline");
        };
        assert_eq!(result.common.handle, source_handle);
        assert_eq!(result.degree, 3);
        assert!(result.fit_points.is_empty());
        assert_eq!(result.dwg_flags1 & 1, 0);
        assert_eq!(result.dxf_flags & (32 | 1024), 0);
        assert!(result.flags.planar);
    }

    #[test]
    fn arc_source_accepts_the_typed_close_option() {
        let handle = Handle::new(31);
        let mut arc = codec::entities::Arc::new();
        arc.common.handle = handle;
        arc.center = Vector3::new(2.0, 3.0, 4.0);
        arc.radius = 5.0;
        arc.thickness = 0.75;
        let mut command = JoinCommand::new().with_source(handle, EntityType::Arc(arc));
        assert!(command.input_kind().wants_text());
        assert!(command.point_step_accepts_keywords());
        let Some(CmdResult::ReplaceMany(mut replacements, _)) = command.on_text_input("Close") else {
            panic!("expected the arc to close");
        };
        let Some(EntityType::Circle(circle)) = replacements[0].1.pop() else {
            panic!("expected a circle");
        };
        assert_eq!(circle.center, Vector3::new(2.0, 3.0, 4.0));
        assert_eq!(circle.radius, 5.0);
        assert_eq!(circle.thickness, 0.75);
    }

    // A fixed 1e-6 endpoint fuzz joined a 5e-7 gap in a drawing whose
    // coordinates are around 1e-3: a real gap, not rounding noise.
    #[test]
    fn join_keeps_a_real_gap_in_a_small_scale_drawing() {
        let e1 = line(0.0, 0.0, 1.0e-3, 0.0, 0.0);
        let e2 = line(1.0e-3 + 5.0e-7, 0.0, 2.0e-3, 0.0, 0.0);
        let joined = join_entities(&[(Handle::new(1), &e1), (Handle::new(2), &e2)]);
        assert!(joined.is_none(), "a 5e-7 gap at 1e-3 scale must not join: {joined:?}");
    }

    // The same fuzz refused a rounding-level gap at survey coordinates, where
    // the spacing between representable values is far above 1e-6.
    #[test]
    fn join_bridges_rounding_gap_at_survey_coordinates() {
        let e1 = line(1.0e6, 0.0, 1.0e6 + 10.0, 0.0, 0.0);
        let e2 = line(1.0e6 + 10.0 + 5.0e-6, 0.0, 1.0e6 + 20.0, 0.0, 0.0);
        let (removed, out) = join_entities(&[(Handle::new(1), &e1), (Handle::new(2), &e2)])
            .expect("a rounding-level gap at 1e6 coordinates joins");
        assert_eq!(removed.len(), 2);
        assert!(matches!(out.first(), Some(EntityType::Line(_))));
    }

    // Ellipses and circles can't be joined; the source pick says so instead of
    // silently staying at the source prompt.
    #[test]
    fn join_source_refuses_a_circle_with_a_message() {
        let mut circle = codec::entities::Circle::new();
        circle.radius = 2.0;
        circle.common.handle = Handle::new(7);
        let mut command = JoinCommand::new();
        command.inject_picked_entity(EntityType::Circle(circle));
        let result = command.on_entity_pick(Handle::new(7), DVec3::ZERO);
        assert!(
            matches!(
                &result,
                CmdResult::ReportError(message) if message.contains("cannot be joined")
            ),
            "expected a cannot-be-joined message"
        );
    }

    fn ellipse_arc(handle: u64, start: f64, end: f64) -> EntityType {
        let mut ellipse = codec::entities::Ellipse::new();
        ellipse.common.handle = Handle::new(handle);
        ellipse.center = Vector3::new(0.0, 0.0, 0.0);
        ellipse.major_axis = Vector3::new(10.0, 0.0, 0.0);
        ellipse.normal = Vector3::new(0.0, 0.0, 1.0);
        ellipse.minor_axis_ratio = 0.5;
        ellipse.start_parameter = start;
        ellipse.end_parameter = end;
        EntityType::Ellipse(ellipse)
    }

    #[test]
    fn two_elliptical_halves_join_into_the_whole_ellipse() {
        use std::f64::consts::{PI, TAU};
        let (a, b) = (ellipse_arc(1, 0.0, PI), ellipse_arc(2, PI, TAU));
        let (removed, merged) = join_entities(&[(Handle::new(1), &a), (Handle::new(2), &b)])
            .expect("the halves cover the ellipse and join");
        assert_eq!(removed.len(), 2);
        let [EntityType::Ellipse(whole)] = merged.as_slice() else {
            panic!("expected one ellipse, got {merged:?}");
        };
        assert_eq!(whole.start_parameter, 0.0);
        assert!((whole.end_parameter - TAU).abs() < 1e-12);
    }

    #[test]
    fn contiguous_elliptical_arcs_join_into_one_arc_in_any_pick_order() {
        use std::f64::consts::{FRAC_PI_2, PI};
        let (a, b, c) = (
            ellipse_arc(1, 0.0, FRAC_PI_2),
            ellipse_arc(2, PI, 1.5 * PI),
            ellipse_arc(3, FRAC_PI_2, PI),
        );
        let (_, merged) = join_entities(&[(Handle::new(2), &b), (Handle::new(1), &a), (Handle::new(3), &c)])
            .expect("three contiguous pieces join");
        let [EntityType::Ellipse(arc)] = merged.as_slice() else {
            panic!("expected one ellipse arc");
        };
        assert!((arc.start_parameter - 0.0).abs() < 1e-12);
        assert!((arc.end_parameter - 1.5 * PI).abs() < 1e-12);
    }

    /// Two open splines sharing an endpoint join into one spline through the batch
    /// route and through a spline source, with the same control points.
    #[test]
    fn two_open_splines_join_the_same_from_either_entry_point() {
        fn spline(handle: u64, controls: &[(f64, f64)]) -> EntityType {
            let mut s = codec::entities::Spline::new();
            s.common.handle = Handle::new(handle);
            s.degree = 3;
            s.control_points = controls.iter().map(|&(x, y)| Vector3::new(x, y, 0.0)).collect();
            s.knots = kernel::geom2d::nurbs::clamped_uniform_knots(3, controls.len());
            EntityType::Spline(s)
        }
        let first = spline(51, &[(0.0, 0.0), (1.0, 2.0), (2.0, 1.0), (3.0, 0.0)]);
        let second = spline(52, &[(3.0, 0.0), (4.0, -2.0), (5.0, -1.0), (6.0, 1.0)]);
        let (removed, batch) = join_entities(&[(Handle::new(51), &first), (Handle::new(52), &second)])
            .expect("two splines sharing an endpoint join");
        assert_eq!(removed.len(), 2, "both splines are consumed");
        let [EntityType::Spline(batch_spline)] = batch.as_slice() else {
            panic!("expected one spline, got {batch:?}");
        };
        let (result, consumed) = join_to_source(&first, &[(Handle::new(52), &second)])
            .expect("the spline source joins the second spline");
        assert_eq!(consumed, vec![Handle::new(52)]);
        let EntityType::Spline(source_spline) = &result else {
            panic!("expected one spline, got {result:?}");
        };
        assert_eq!(batch_spline.control_points, source_spline.control_points);
        assert_eq!(batch_spline.knots, source_spline.knots);
    }

    #[test]
    fn elliptical_arcs_with_a_gap_are_not_joined() {
        use std::f64::consts::{FRAC_PI_2, PI};
        let (a, b) = (ellipse_arc(1, 0.0, FRAC_PI_2), ellipse_arc(2, PI, 1.5 * PI));
        assert!(join_entities(&[(Handle::new(1), &a), (Handle::new(2), &b)]).is_none());
    }
}

/// True when every vertex lies on one straight line (within tolerance).
fn is_collinear(verts: &[(DVec3, f64)], fuzz: f64) -> bool {
    if verts.len() < 3 {
        return true;
    }
    let dir = verts[1].0 - verts[0].0;
    if dir.length() < fuzz {
        return false;
    }
    let dir = dir.normalize();
    verts
        .windows(2)
        .all(|w| (w[1].0 - w[0].0).cross(dir).length() <= fuzz)
}


// ── Autocomplete registry ─────────────────────────────────
inventory::submit!(crate::command::CommandRegistration { names: &["JOIN"] });  // JoinCommand
