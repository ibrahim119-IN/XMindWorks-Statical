//! Reading an ACIS document into kernel topology.
//!
//! Unsupported records remain attached through provenance and appear in
//! [`Loss`].

use opencadcodec::entities::acis::types::{
    SatBSplineSurface, SatBody, SatCoedge, SatConeSurface, SatDocument, SatEdge, SatEllipseCurve, SatFace, SatIntCurve,
    SatLoop, SatLump, SatPCurve, SatPlaneSurface, SatPoint, SatPointer, SatRecord, SatShell,
    SatSphereSurface, SatSplineSurface, SatStraightCurve, SatTorusSurface, SatVertex, Sense,
};
use crate::brep::{
    Body, Circle3, Coedge, Cone, Curve3, CurveKey, Cylinder, Edge, EdgeKey, Face, Line3, Loop,
    Lump, Provenance, Shell, SourceRef, Sphere, Surface, SurfaceKey, Torus, Vertex, VertexKey,
};
use crate::geom2d::{Curve as Curve2, NurbsCurve};
use crate::space::{NurbsCurve3, NurbsSurface3, Plane, Vec3};
use std::collections::{HashMap, HashSet};
use std::f64::consts::TAU;

/// What a lift could not represent.
///
/// Empty means the whole document is in the kernel's own terms and can be
/// edited freely. Anything listed is a node whose record is carried through
/// verbatim; an edit that touches one loses whatever the kernel does not
/// model about it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Loss {
    /// Records whose surface kind has no kernel equivalent, by index.
    pub surfaces: Vec<usize>,
    /// Records whose curve kind has no kernel equivalent, by index.
    pub curves: Vec<usize>,
    /// Records the pointer graph named but that are missing or malformed.
    pub broken: Vec<usize>,
}

impl Loss {
    /// Whether the document lifted completely.
    pub fn is_empty(&self) -> bool {
        self.surfaces.is_empty() && self.curves.is_empty() && self.broken.is_empty()
    }
}

/// Every body in the document, in the order they appear.
pub fn lift(document: &SatDocument) -> (Vec<Body>, Loss) {
    let mut loss = Loss::default();
    // The record index each body came from, so its own provenance is set:
    // `bodies()` hands back views without saying which record each was.
    let indices: Vec<Option<u32>> = document
        .records_of_type("body")
        .iter()
        .map(|record| index_of(record))
        .collect();
    let bodies = document
        .bodies()
        .into_iter()
        .enumerate()
        .filter_map(|(order, body)| {
            lift_one(document, &body, indices.get(order).copied().flatten(), &mut loss)
        })
        .collect();
    (bodies, loss)
}

/// One body, named by the record index of its `body` record.
pub fn lift_body(document: &SatDocument, record: usize) -> Option<(Body, Loss)> {
    let source = document.record(record)?;
    let body = SatBody::from_record(source)?;
    let mut loss = Loss::default();
    let lifted = lift_one(document, &body, index_of(source), &mut loss)?;
    Some((lifted, loss))
}

/// Everything already built, so a record shared by several nodes becomes one
/// node rather than several copies.
#[derive(Default)]
struct Seen {
    vertices: HashMap<u32, VertexKey>,
    edges: HashMap<u32, EdgeKey>,
    curves: HashMap<u32, CurveKey>,
    surfaces: HashMap<u32, SurfaceKey>,
}

fn lift_one(
    document: &SatDocument,
    source: &SatBody<'_>,
    at: Option<u32>,
    loss: &mut Loss,
) -> Option<Body> {
    let mut body = Body::new();
    body.provenance = match at {
        Some(index) => Provenance::Clean(SourceRef::new(index)),
        None => Provenance::Synthesized,
    };
    let mut seen = Seen::default();

    // Lumps, shells, faces and loops are each a linked list rather than an
    // array: the record holds the first, and every one holds the next. Each
    // walk ends at a null pointer; see `list_record` for broken lists.
    let mut lump_pointer = source.lump();
    let mut lumps = HashSet::new();
    while let Some(record) = list_record(document, lump_pointer, &mut lumps, loss) {
        let Some(source_lump) = SatLump::from_record(record) else {
            note_broken(loss, record);
            break;
        };
        let lump = body.lumps.insert(Lump {
            shells: Vec::new(),
            provenance: clean(record),
        });
        body.roots.push(lump);

        let mut shell_pointer = source_lump.shell();
        let mut shells = HashSet::new();
        while let Some(record) = list_record(document, shell_pointer, &mut shells, loss) {
            let Some(source_shell) = SatShell::from_record(record) else {
                note_broken(loss, record);
                break;
            };
            let shell = body.shells.insert(Shell {
                faces: Vec::new(),
                owner: lump,
                provenance: clean(record),
            });
            body.lumps.get_mut(lump)?.shells.push(shell);

            let mut face_pointer = source_shell.face();
            let mut faces = HashSet::new();
            while let Some(record) = list_record(document, face_pointer, &mut faces, loss) {
                let Some(source_face) = SatFace::from_record(record) else {
                    note_broken(loss, record);
                    break;
                };
                lift_face(document, &mut body, &mut seen, loss, &source_face, record, shell);
                face_pointer = source_face.next_face();
            }
            shell_pointer = source_shell.next_shell();
        }
        lump_pointer = source_lump.next_lump();
    }

    if body.roots.is_empty() {
        return None;
    }
    // The topology is stored in body space; the body's `transform` record
    // places it in the world (a moved solid only rewrites that record).
    let Some(record) = resolve_or_note(document, source.transform(), loss) else {
        return Some(body);
    };
    let placed = body_placement(record).and_then(|place| crate::brep::transform(&body, &place));
    if placed.is_none() {
        note_broken(loss, record);
    }
    placed
}

/// `world = scale * (p * M) + T`, from the 3x3 row matrix, the translation
/// and the scale at the head of a `transform` record. SAB groups the rows
/// and the translation as positions, and some writers put the whole payload
/// in one long string; all three forms are read.
fn body_placement(record: &SatRecord) -> Option<crate::brep::Placement> {
    if record.entity_type != "transform" {
        return None;
    }
    let mut values = Vec::with_capacity(13);
    for token in &record.tokens {
        if values.len() >= 13 {
            break;
        }
        if let Some((components, len)) = token.coordinate_components() {
            values.extend_from_slice(&components[..len]);
        } else if let Some(value) = token.as_float() {
            values.push(value);
        } else if let Some(value) = token.as_integer() {
            values.push(value as f64);
        } else if let Some(text) = token.as_string() {
            values.extend(text.split_ascii_whitespace().map_while(|word| word.parse::<f64>().ok()));
        }
    }
    if values.len() < 13 || !values[..13].iter().all(|value| value.is_finite()) || values[12] <= 0.0 {
        return None;
    }
    let scale = values[12];
    let row = |at: usize| [scale * values[at], scale * values[at + 1], scale * values[at + 2]];
    Some(crate::brep::Placement {
        x_axis: row(0),
        y_axis: row(3),
        z_axis: row(6),
        origin: [values[9], values[10], values[11]],
    })
}

fn lift_face(
    document: &SatDocument,
    body: &mut Body,
    seen: &mut Seen,
    loss: &mut Loss,
    source: &SatFace<'_>,
    record: &SatRecord,
    shell: crate::brep::ShellKey,
) -> Option<()> {
    let Some(surface_record) = resolve_or_note(document, source.surface(), loss) else {
        // A face with no surface cannot be drawn, so the face itself is lost.
        note_broken(loss, record);
        return None;
    };
    let reversed_v = analytic_surface_reversed(surface_record);
    let surface = match surface_of(document, body, seen, loss, source.surface()) {
        Some(surface) => surface,
        // Still counted as lost: the patch only stands in for the surface.
        None => body.surfaces.insert(boundary_patch(document, source)?),
    };
    let face = body.faces.insert(Face {
        surface,
        forward: ((source.sense() == Sense::Forward) != reversed_v) != cone_points_inward(surface_record),
        loops: Vec::new(),
        owner: shell,
        provenance: clean(record),
    });
    body.shells.get_mut(shell)?.faces.push(face);

    let mut loop_pointer = source.first_loop();
    let mut loops = HashSet::new();
    while let Some(record) = list_record(document, loop_pointer, &mut loops, loss) {
        let Some(source_loop) = SatLoop::from_record(record) else {
            note_broken(loss, record);
            break;
        };
        let ring = body.loops.insert(Loop {
            coedges: Vec::new(),
            owner: face,
            provenance: clean(record),
        });
        body.faces.get_mut(face)?.loops.push(ring);

        // A loop's coedges are a ring joined by next pointers, so the walk
        // stops when it comes back to where it started rather than at a null.
        let first = source_loop.first_coedge();
        let mut pointer = first;
        let mut coedges = Vec::new();
        let mut ring_records = HashSet::new();
        while let Some(record) = list_record(document, pointer, &mut ring_records, loss) {
            let Some(source_coedge) = SatCoedge::from_record(record) else {
                note_broken(loss, record);
                break;
            };
            let pcurve = read_pcurve(document, source_coedge.pcurve(), reversed_v);
            if let Some(edge) = edge_of(
                document,
                body,
                seen,
                loss,
                &source_coedge,
                surface,
                pcurve.as_ref(),
            ) {
                let edge_forward = resolve(document, source_coedge.edge())
                    .and_then(SatEdge::from_record)
                    .is_some_and(|source_edge| {
                        let Some(edge) = body.edges.get(edge) else {
                            return false;
                        };
                        if edge.start == edge.end {
                            return source_edge.sense() == Sense::Forward;
                        }
                        let source_start = resolve(document, source_edge.start_vertex())
                            .and_then(index_of);
                        let kernel_start = body
                            .vertices
                            .get(edge.start)
                            .and_then(|vertex| vertex.provenance.source())
                            .map(|source| source.index() as u32);
                        source_start.is_some() && source_start == kernel_start
                    });
                let forward = (source_coedge.sense() == Sense::Forward) == edge_forward;
                // A pcurve may run past its edge (a whole ellipse under an
                // arc), so it is cut down to the edge's span. One whose image
                // leaves the edge is worse than none: meshing trusts it over
                // the edge and chases a curve that is not there. Without it
                // the edge's own curve is used.
                let pcurve = pcurve.and_then(|pcurve| pcurve_on_edge(body, surface, edge, &pcurve));
                let coedge = body.coedges.insert(Coedge {
                    edge,
                    forward,
                    pcurve,
                    owner: ring,
                    provenance: clean(record),
                });
                body.edges.get_mut(edge)?.coedges.push(coedge);
                coedges.push(coedge);
            }
            pointer = source_coedge.next();
            if pointer == first || pointer.is_null() {
                break;
            }
        }
        body.loops.get_mut(ring)?.coedges = coedges;
        loop_pointer = source_loop.next_loop();
    }
    Some(())
}

/// The record a pointer names, for one walk down a list. A null pointer is the
/// normal end of the list. A pointer that names no record is recorded in
/// `loss.broken`. So is a pointer the walk has already followed, which makes
/// the list a cycle. Either way the walk ends, and `visited` holds the pointer
/// values followed so far, so the walk is bounded by the record count.
fn list_record<'a>(
    document: &'a SatDocument,
    pointer: SatPointer,
    visited: &mut HashSet<i32>,
    loss: &mut Loss,
) -> Option<&'a SatRecord> {
    let record = resolve_or_note(document, pointer, loss)?;
    if !visited.insert(pointer.0) {
        note_broken(loss, record);
        return None;
    }
    Some(record)
}

fn edge_of(
    document: &SatDocument,
    body: &mut Body,
    seen: &mut Seen,
    loss: &mut Loss,
    source_coedge: &SatCoedge<'_>,
    surface: SurfaceKey,
    pcurve: Option<&Curve2>,
) -> Option<EdgeKey> {
    let pointer = source_coedge.edge();
    let record = resolve_or_note(document, pointer, loss)?;
    let index = index_of(record)?;
    if let Some(key) = seen.edges.get(&index) {
        return Some(*key);
    }
    let source = SatEdge::from_record(record).or_else(|| {
        note_broken(loss, record);
        None
    })?;
    let fallback = pcurve
        .and_then(|pcurve| surface_curve(body.surfaces.get(surface)?, pcurve))
        .or_else(|| partner_surface_curve(document, source_coedge));
    let curve = curve_of(document, body, seen, loss, source.curve(), fallback)?;
    let source_start = vertex_of(document, body, seen, loss, source.start_vertex())?;
    let source_end = vertex_of(document, body, seen, loss, source.end_vertex())?;
    let edge_forward = source.sense() == Sense::Forward;
    let (start, end) = if edge_forward {
        (source_start, source_end)
    } else {
        (source_end, source_start)
    };
    // Open curves have an unambiguous span, so their vertices resolve stale
    // stored parameters. Closed curves keep the stored choice of arc.
    let ends = (body.vertices.get(start)?.point, body.vertices.get(end)?.point);
    let apart = Vec3::from(ends.0).distance(Vec3::from(ends.1)) > 1e-9;
    let mut stored_low = source.start_param();
    let mut stored_high = source.end_param();
    if stored_high < stored_low {
        std::mem::swap(&mut stored_low, &mut stored_high);
    }
    let range = match body.curves.get(curve) {
        Some(shape @ Curve3::Line(_)) if apart => {
            Some((shape.parameter_at(ends.0), shape.parameter_at(ends.1)))
        }
        Some(shape @ Curve3::Nurbs(nurbs))
            if start == end
                && nurbs.periodicity()
                && stored_high - stored_low >= (nurbs.domain().1 - nurbs.domain().0) * (1.0 - 1e-6) =>
        {
            let period = nurbs.domain().1 - nurbs.domain().0;
            let projected = shape.parameter_at(ends.0);
            let stored_gap = Vec3::from(shape.point_at(stored_low)).distance(Vec3::from(ends.0));
            let projected_gap = Vec3::from(shape.point_at(projected)).distance(Vec3::from(ends.0));
            let low = if projected_gap < stored_gap {
                projected
            } else {
                stored_low
            };
            ordered_periodic_range(low, low + period, period)
        }
        Some(shape @ Curve3::Nurbs(curve)) if apart && !curve.periodicity() => {
            Some((shape.parameter_at(ends.0), shape.parameter_at(ends.1)))
        }
        // An open piece of a periodic spline: the vertices fix where it runs,
        // the stored range only which turn. A reversed edge stores its range
        // negated (its parameter runs against the curve's), so read raw a
        // piece at [0, 1.18] evaluated at [-1.18, 0] and missed its vertices
        // by a whole unit (#1563).
        Some(shape @ Curve3::Nurbs(curve)) if apart => {
            let period = curve.domain().1 - curve.domain().0;
            let (near_low, near_high) = if edge_forward {
                (stored_low, stored_high)
            } else {
                (-stored_high, -stored_low)
            };
            let low = periodic_near(shape.parameter_at(ends.0), near_low, period);
            let high = periodic_near(shape.parameter_at(ends.1), near_high, period);
            ordered_periodic_range(low, high, period)
        }
        Some(shape @ (Curve3::Circle(_) | Curve3::Ellipse(_))) if apart => {
            let low = periodic_near(shape.parameter_at(ends.0), stored_low, TAU);
            let high = periodic_near(shape.parameter_at(ends.1), stored_high, TAU);
            ordered_periodic_range(low, high, TAU)
        }
        _ => Some((stored_low, stored_high)),
    };
    // A range that is not finite cannot place the edge, so the edge is refused
    // and its record is reported rather than built with infinite parameters.
    let Some((low, high)) = range.filter(|(low, high)| low.is_finite() && high.is_finite()) else {
        note_broken(loss, record);
        return None;
    };
    let key = body.edges.insert(Edge {
        curve,
        start_parameter: low,
        end_parameter: high,
        start,
        end,
        coedges: Vec::new(),
        provenance: clean(record),
    });
    seen.edges.insert(index, key);
    Some(key)
}

fn periodic_near(value: f64, reference: f64, period: f64) -> f64 {
    value + period * ((reference - value) / period).round()
}

/// Moves `high` up by whole periods, in one step, until it lies past `low`.
/// `None` when the period is not a positive finite number, either end is not
/// finite, or rounding leaves `high` short of `low`: the range cannot be placed.
fn ordered_periodic_range(low: f64, high: f64, period: f64) -> Option<(f64, f64)> {
    if !(period > 0.0 && period.is_finite() && low.is_finite() && high.is_finite()) {
        return None;
    }
    let whole = if high > low {
        0.0
    } else {
        ((low - high) / period).floor() + 1.0
    };
    let high = high + whole * period;
    (high.is_finite() && high > low).then_some((low, high))
}

fn vertex_of(
    document: &SatDocument,
    body: &mut Body,
    seen: &mut Seen,
    loss: &mut Loss,
    pointer: SatPointer,
) -> Option<VertexKey> {
    let record = resolve_or_note(document, pointer, loss)?;
    let index = index_of(record)?;
    if let Some(key) = seen.vertices.get(&index) {
        return Some(*key);
    }
    let source = SatVertex::from_record(record).or_else(|| {
        note_broken(loss, record);
        None
    })?;
    let point_record = resolve_or_note(document, source.point(), loss)?;
    let point = SatPoint::from_record(point_record).or_else(|| {
        note_broken(loss, point_record);
        None
    })?;
    let (x, y, z) = point.position();
    let key = body.vertices.insert(Vertex {
        point: [x, y, z],
        provenance: clean(record),
    });
    seen.vertices.insert(index, key);
    Some(key)
}

fn curve_of(
    document: &SatDocument,
    body: &mut Body,
    seen: &mut Seen,
    loss: &mut Loss,
    pointer: SatPointer,
    fallback: Option<Curve3>,
) -> Option<CurveKey> {
    let record = resolve_or_note(document, pointer, loss)?;
    let index = index_of(record)?;
    if let Some(key) = seen.curves.get(&index) {
        return Some(*key);
    }
    let curve = read_curve(document, record).or(fallback).or_else(|| {
        // Not a kind the kernel has; the edge still exists and its record is
        // carried through, but nothing here can evaluate it.
        loss.curves.push(index as usize);
        None
    })?;
    let key = body.curves.insert(curve);
    seen.curves.insert(index, key);
    Some(key)
}

fn surface_curve(surface: &Surface, pcurve: &Curve2) -> Option<Curve3> {
    let Surface::Nurbs(surface) = surface else {
        return None;
    };
    let ((u0, u1), (v0, v1)) = surface.domain();
    let domain = [[u0, u1], [v0, v1]];
    let side = pcurve.rectangle_side(domain)?;
    let fixed = side / 2;
    Some(Curve3::Nurbs(
        surface.isocurve(fixed, domain[fixed][side % 2])?,
    ))
}

fn partner_surface_curve(
    document: &SatDocument,
    source: &SatCoedge<'_>,
) -> Option<Curve3> {
    let partner = SatCoedge::from_record(resolve(document, source.partner())?)?;
    let owner_loop = SatLoop::from_record(resolve(document, partner.owner_loop())?)?;
    let face = SatFace::from_record(resolve(document, owner_loop.face())?)?;
    let surface_record = resolve(document, face.surface())?;
    let reversed_v = analytic_surface_reversed(surface_record);
    let surface = read_surface(document, surface_record)?;
    let pcurve = read_pcurve(document, partner.pcurve(), reversed_v)?;
    surface_curve(&surface, &pcurve)
}

fn read_curve(document: &SatDocument, record: &SatRecord) -> Option<Curve3> {
    if let Some(line) = SatStraightCurve::from_record(record) {
        let (x, y, z) = line.root_point();
        let (dx, dy, dz) = line.direction();
        return Some(Curve3::Line(Line3 {
            origin: [x, y, z],
            direction: [dx, dy, dz],
        }));
    }
    if let Some(ellipse) = SatEllipseCurve::from_record(record) {
        let (cx, cy, cz) = ellipse.center();
        let (nx, ny, nz) = ellipse.normal();
        let (mx, my, mz) = ellipse.major_axis();
        let radius = Vec3::new(mx, my, mz).length();
        let plane = Plane::orthonormal([cx, cy, cz], [mx, my, mz], [nx, ny, nz])?;
        // A ratio of one is a circle, which is the overwhelming majority; the
        // rest is an ellipse and the kernel keeps it as one.
        return Some(if (ellipse.ratio() - 1.0).abs() < 1e-12 {
            Curve3::Circle(Circle3 { plane, radius })
        } else {
            Curve3::Ellipse(crate::brep::Ellipse3 {
                plane,
                major_radius: radius,
                minor_radius: radius * ellipse.ratio(),
            })
        });
    }
    if let Some(spline) = SatIntCurve::from_record(record) {
        let closed = spline.is_closed_in(document);
        let (degree, mut knots, mut controls) = spline.bspline_in(document).or_else(|| {
            let (surface, pcurve, offset) = spline.support_in(document)?;
            supported_curve(surface, pcurve, offset)
        })?;
        // A reversed intcurve runs against its spline: it is c(t) = s(-t),
        // and the edges on it store parameters in that negated range. Read
        // as the spline alone, a rim ran the wrong way round its face and
        // the face's boundary no longer closed (#1538).
        if record.token_sense(1) == Sense::Reversed {
            controls.reverse();
            knots = knots.into_iter().rev().map(|knot| -knot).collect();
        }
        let mut points = Vec::with_capacity(controls.len());
        let mut weights = Vec::with_capacity(controls.len());
        for control in controls {
            let weight = control[3];
            if !weight.is_finite() || weight <= 0.0 {
                return None;
            }
            points.push([
                control[0] / weight,
                control[1] / weight,
                control[2] / weight,
            ]);
            weights.push(weight);
        }
        return Some(Curve3::Nurbs(NurbsCurve3::new_strict(
            degree, points, knots, weights,
        )?
        .with_periodicity(closed)));
    }
    None
}

/// The part of a pcurve that traces its edge on `surface`, to a small share
/// of the edge's size: cut between where it passes the edge's two ends
/// (either way round), with every sample on the edge's own span. The whole
/// pcurve is taken when it fits; one covering more than its edge (a whole
/// ellipse under an arc) is cut down. One drawn in another surface's
/// parameters gives `None`, and the edge's curve is used instead. The two
/// need not run at the same speed — a seam's pcurve is linear where its
/// circle is not.
fn pcurve_on_edge(
    body: &Body,
    surface: SurfaceKey,
    edge: EdgeKey,
    pcurve: &Curve2,
) -> Option<Curve2> {
    let surface = body.surfaces.get(surface)?;
    let edge = body.edges.get(edge)?;
    let curve = body.curves.get(edge.curve)?;
    let Curve2::Nurbs(nurbs) = pcurve else {
        return None;
    };
    let span = edge.end_parameter - edge.start_parameter;
    let along: Vec<Vec3> = (0..=64)
        .map(|i| Vec3::from(curve.point_at(edge.start_parameter + span * i as f64 / 64.0)))
        .collect();
    let size = along
        .iter()
        .step_by(8)
        .flat_map(|a| along.iter().step_by(8).map(move |b| a.distance(*b)))
        .fold(0.0, f64::max);
    let tolerance = 1e-3 * size + 1e-6;
    let image_of = |curve: &NurbsCurve, t: f64| {
        let uv = curve.point_at(t);
        Vec3::from(surface.point_at(uv[0], uv[1]))
    };
    const STEPS: usize = 256;
    let samples: Vec<Vec3> = (0..=STEPS)
        .map(|i| image_of(nurbs, i as f64 / STEPS as f64))
        .collect();
    // Every stretch of the pcurve that passes within tolerance of `target`
    // gives one candidate: its closest sample, refined between neighbours.
    let landings = |target: Vec3| {
        let mut found = Vec::new();
        let mut run: Option<(usize, f64)> = None;
        for (i, sample) in samples.iter().enumerate() {
            let distance = sample.distance(target);
            if distance <= tolerance {
                if run.is_none_or(|(_, best)| distance < best) {
                    run = Some((i, distance));
                }
            } else if let Some((best, _)) = run.take() {
                found.push(best);
            }
        }
        found.extend(run.map(|(best, _)| best));
        found
            .into_iter()
            .map(|i| {
                let (mut low, mut high) = (
                    i.saturating_sub(1) as f64 / STEPS as f64,
                    (i + 1).min(STEPS) as f64 / STEPS as f64,
                );
                for _ in 0..40 {
                    let (a, b) = (low + (high - low) / 3.0, high - (high - low) / 3.0);
                    if image_of(nurbs, a).distance(target) < image_of(nurbs, b).distance(target) {
                        high = b;
                    } else {
                        low = a;
                    }
                }
                (low + high) / 2.0
            })
            .collect::<Vec<_>>()
    };
    let on_edge = |point: Vec3| {
        along.windows(2).any(|pair| {
            let (a, b) = (pair[0], pair[1]);
            let ab = b - a;
            let t = ((point - a).dot(ab) / ab.dot(ab).max(f64::MIN_POSITIVE)).clamp(0.0, 1.0);
            point.distance(a + ab * t) <= tolerance
        })
    };
    let whole = |from: f64, to: f64| from < 1e-6 && to > 1.0 - 1e-6;
    let (starts, ends) = (landings(along[0]), landings(along[along.len() - 1]));
    let mut spans: Vec<(f64, f64)> = starts
        .iter()
        .flat_map(|start| ends.iter().map(move |end| (start.min(*end), start.max(*end))))
        .filter(|(from, to)| to - from > 1e-9)
        .collect();
    // The pcurve as written wins over any cut of it.
    spans.sort_by_key(|(from, to)| !whole(*from, *to));
    spans.into_iter().find_map(|(from, to)| {
        let trimmed = if whole(from, to) {
            nurbs.clone()
        } else {
            nurbs.trimmed(from, to)?
        };
        (1..16)
            .all(|i| on_edge(image_of(&trimmed, i as f64 / 16.0)))
            .then_some(Curve2::Nurbs(trimmed))
    })
}

fn read_pcurve(
    document: &SatDocument,
    pointer: SatPointer,
    reversed_v: bool,
) -> Option<Curve2> {
    let source = SatPCurve::from_record(resolve(document, pointer)?)?;
    let (degree, knots, controls) = source.bspline_in(document)?;
    let mut points = Vec::with_capacity(controls.len());
    let mut weights = Vec::with_capacity(controls.len());
    for control in controls {
        let weight = control[2];
        if !weight.is_finite() || weight <= 0.0 {
            return None;
        }
        points.push([control[0] / weight, control[1] / weight]);
        weights.push(weight);
    }
    let curve = Curve2::Nurbs(NurbsCurve::new_strict(degree, points, knots, weights)?);
    let curve = if reversed_v {
        curve.transformed(&crate::geom2d::Transform::scale(1.0, -1.0))?
    } else {
        curve
    };
    Some(curve)
}

fn analytic_surface_reversed(record: &SatRecord) -> bool {
    SatPlaneSurface::from_record(record)
        .map(|surface| surface.sense())
        .or_else(|| SatConeSurface::from_record(record).map(|surface| surface.sense()))
        .or_else(|| SatSphereSurface::from_record(record).map(|surface| surface.sense()))
        .or_else(|| SatTorusSurface::from_record(record).map(|surface| surface.sense()))
        .is_some_and(|sense| sense == Sense::Reversed)
}

/// A cone record with a negative cosine has its normal towards the axis (the
/// inner wall of a swept bend, for example). The kernel's cones and
/// cylinders always face away from the axis, so the face turns instead.
fn cone_points_inward(record: &SatRecord) -> bool {
    SatConeSurface::from_record(record).is_some_and(|cone| cone.cos_half_angle() < 0.0)
}

fn surface_of(
    document: &SatDocument,
    body: &mut Body,
    seen: &mut Seen,
    loss: &mut Loss,
    pointer: SatPointer,
) -> Option<SurfaceKey> {
    let record = resolve(document, pointer)?;
    let index = index_of(record)?;
    if let Some(key) = seen.surfaces.get(&index) {
        return Some(*key);
    }
    let surface = read_surface(document, record).or_else(|| {
        loss.surfaces.push(index as usize);
        None
    })?;
    let key = body.surfaces.insert(surface);
    seen.surfaces.insert(index, key);
    Some(key)
}

fn read_surface(document: &SatDocument, record: &SatRecord) -> Option<Surface> {
    if let Some(plane) = SatPlaneSurface::from_record(record) {
        let (x, y, z) = plane.root_point();
        let (nx, ny, nz) = plane.normal();
        let (ux, uy, uz) = plane.u_direction();
        // The u direction is stored, so the frame comes from the file rather
        // than being invented — which is why the kernel's Plane takes axes.
        return Some(Surface::Plane(Plane::orthonormal(
            [x, y, z],
            [ux, uy, uz],
            [nx, ny, nz],
        )?));
    }
    if let Some(cone) = SatConeSurface::from_record(record) {
        let (cx, cy, cz) = cone.center();
        let (ax, ay, az) = cone.axis();
        let (mx, my, mz) = cone.major_axis();
        // The radius is the length of the major axis, not the `radius`
        // token — reading the token instead turns a disc into a ring.
        let radius = Vec3::new(mx, my, mz).length();
        let base = Plane::orthonormal([cx, cy, cz], [mx, my, mz], [ax, ay, az])?;
        // Only the ratio shapes the cone; a negative cosine flips the normal,
        // which `cone_points_inward` carries on the face.
        let (sine, cosine) = (cone.sin_half_angle(), cone.cos_half_angle());
        let (sine, cosine) = if cosine < 0.0 { (-sine, -cosine) } else { (sine, cosine) };
        return Some(if sine.abs() < 1e-12 {
            Surface::Cylinder(Cylinder { base, radius })
        } else {
            Surface::Cone(Cone {
                base,
                radius,
                half_angle: -sine.atan2(cosine),
            })
        });
    }
    if let Some(sphere) = SatSphereSurface::from_record(record) {
        let (cx, cy, cz) = sphere.center();
        let (ux, uy, uz) = sphere.u_direction();
        let (px, py, pz) = sphere.pole();
        return Some(Surface::Sphere(Sphere {
            frame: Plane::orthonormal([cx, cy, cz], [ux, uy, uz], [px, py, pz])?,
            radius: sphere.radius(),
        }));
    }
    if let Some(torus) = SatTorusSurface::from_record(record) {
        let (cx, cy, cz) = torus.center();
        let (nx, ny, nz) = torus.normal();
        let (ux, uy, uz) = torus.u_direction();
        return Some(Surface::Torus(Torus {
            frame: Plane::orthonormal([cx, cy, cz], [ux, uy, uz], [nx, ny, nz])?,
            major_radius: torus.major_radius(),
            minor_radius: torus.minor_radius(),
        }));
    }
    if let Some(spline) = SatSplineSurface::from_record(record) {
        let reversed = spline.sense() == Sense::Reversed;
        let surface = match spline.bspline(document) {
            Some(fitted) => nurbs_surface(fitted)?,
            None => {
                let (base, distance) = spline.offset_in(document)?;
                offset_surface(&nurbs_surface(base)?, distance)?
            }
        };
        return Some(Surface::Nurbs(surface.with_v_reversed(reversed)));
    }
    None
}

fn nurbs_surface(spline: SatBSplineSurface) -> Option<NurbsSurface3> {
    let closed = |value: &Option<String>| {
        value
            .as_deref()
            .is_some_and(|value| matches!(value, "closed" | "periodic"))
    };
    let (u_closed, v_closed) = (closed(&spline.u_closure), closed(&spline.v_closure));
    let mut points = vec![vec![[0.0; 3]; spline.control_count_v]; spline.control_count_u];
    let mut weights = vec![vec![1.0; spline.control_count_v]; spline.control_count_u];
    for v in 0..spline.control_count_v {
        for u in 0..spline.control_count_u {
            let control = spline.control_points[v * spline.control_count_u + u];
            let weight = control[3];
            if !weight.is_finite() || weight <= 0.0 {
                return None;
            }
            points[u][v] = [
                control[0] / weight,
                control[1] / weight,
                control[2] / weight,
            ];
            weights[u][v] = weight;
        }
    }
    Some(
        NurbsSurface3::new_strict(
            spline.degree_u,
            spline.degree_v,
            points,
            spline.u_knots,
            spline.v_knots,
            weights,
        )?
        .with_periodicity(u_closed, v_closed),
    )
}

/// An offset surface saved without its fitted spline: points pushed
/// `distance` along the base's normal on a grid, interpolated row by row and
/// then column by column. Evenly spaced samples interpolated at even
/// parameters keep the base's `(u, v)`, so the face's pcurves still apply.
fn offset_surface(base: &NurbsSurface3, distance: f64) -> Option<NurbsSurface3> {
    let ((u0, u1), (v0, v1)) = base.domain();
    let rows = base.control_points();
    let (u_count, v_count) = ((rows.len() * 4).max(16), (rows.first()?.len() * 4).max(4));
    let at = |i: usize, count: usize, low: f64, high: f64| low + (high - low) * i as f64 / count as f64;
    let grid = (0..=v_count)
        .map(|j| {
            let v = at(j, v_count, v0, v1);
            (0..=u_count)
                .map(|i| {
                    let u = at(i, u_count, u0, u1);
                    let point = Vec3::from(base.point_at_knot(u, v));
                    let normal = Vec3::from(base.normal_at_knot(u, v)?);
                    Some((point + normal * distance).to_array())
                })
                .collect::<Option<Vec<_>>>()
        })
        .collect::<Option<Vec<_>>>()?;
    let [u_closed, v_closed] = base.periodicity();
    Some(interpolate_grid(&grid, (u0, u1), (v0, v1))?.with_periodicity(u_closed, v_closed))
}

/// A cubic surface through an evenly spaced grid of points (rows run along
/// `u`, one per `v`), interpolated row by row and then column by column.
/// Evenly spaced samples interpolated at even parameters keep the grid's own
/// `(u, v)`, so parameters read off the source still apply.
fn interpolate_grid(
    grid: &[Vec<[f64; 3]>],
    (u0, u1): (f64, f64),
    (v0, v1): (f64, f64),
) -> Option<NurbsSurface3> {
    let fit = |points: &[[f64; 3]]| {
        NurbsCurve3::interpolate_fit(points, None, None, crate::space::Parameterization::Uniform)
    };
    let rows = grid.iter().map(|row| fit(row)).collect::<Option<Vec<_>>>()?;
    let u_knots = rows.first()?.knots().to_vec();
    let mut points = Vec::new();
    let mut v_knots = Vec::new();
    for i in 0..rows.first()?.control_points().len() {
        let column: Vec<[f64; 3]> = rows.iter().map(|row| row.control_points()[i]).collect();
        let fitted = fit(&column)?;
        v_knots = fitted.knots().to_vec();
        points.push(fitted.control_points().to_vec());
    }
    let rescale = |knots: Vec<f64>, low: f64, high: f64| -> Vec<f64> {
        let (first, last) = (knots[0], knots[knots.len() - 1]);
        knots
            .iter()
            .map(|knot| low + (knot - first) / (last - first) * (high - low))
            .collect()
    };
    let weights = vec![vec![1.0; points.first()?.len()]; points.len()];
    NurbsSurface3::new_strict(
        3,
        3,
        points,
        rescale(u_knots, u0, u1),
        rescale(v_knots, v0, v1),
        weights,
    )
}

/// A stand-in for a surface the kernel cannot evaluate — a vertex blend
/// saves no fitted spline, only its boundary — filled over the face's own
/// outer loop: the loop seen along its mean normal, and each point inside
/// it the mean-value blend of the loop's points. It meets the face's edges
/// exactly and is smooth between them, which is what drawing the face
/// needs.
// ponytail: mean-value fill, not the blend's own surface; its cross-boundary
// tangents differ from the neighbouring blends'. Evaluate the blend itself
// if the seams show.
fn boundary_patch(document: &SatDocument, source: &SatFace<'_>) -> Option<Surface> {
    let ring = SatLoop::from_record(resolve(document, source.first_loop())?)?;
    let mut boundary: Vec<Vec3> = Vec::new();
    let first = ring.first_coedge();
    let mut pointer = first;
    // The whole ring is kept, however many points it samples. A pointer seen
    // before ends the walk, so a malformed ring cannot run on.
    let mut walked = HashSet::from([first.0]);
    loop {
        let coedge = SatCoedge::from_record(resolve(document, pointer)?)?;
        let edge = SatEdge::from_record(resolve(document, coedge.edge())?)?;
        let curve = read_curve(document, resolve(document, edge.curve())?)?;
        let (low, high) = (edge.start_param(), edge.end_param());
        let mut piece: Vec<Vec3> = (0..=8)
            .map(|i| Vec3::from(curve.point_at(low + (high - low) * i as f64 / 8.0)))
            .collect();
        // Pieces are chained by their ends rather than by their senses.
        if let Some(last) = boundary.last() {
            if piece[8].distance(*last) < piece[0].distance(*last) {
                piece.reverse();
            }
            boundary.extend(&piece[1..]);
        } else {
            boundary.extend(piece);
        }
        pointer = coedge.next();
        if pointer == first || !walked.insert(pointer.0) {
            break;
        }
    }
    if boundary.len() > 2 && boundary[0].distance(boundary[boundary.len() - 1]) < 1e-9 {
        boundary.pop();
    }
    if boundary.len() < 3 {
        return None;
    }
    let centre = boundary.iter().fold(Vec3::ZERO, |sum, point| sum + *point)
        * (1.0 / boundary.len() as f64);
    let newell = (0..boundary.len()).fold(Vec3::ZERO, |sum, index| {
        let (a, b) = (boundary[index] - centre, boundary[(index + 1) % boundary.len()] - centre);
        sum + a.cross(b)
    });
    // The first piece may have been chained backwards, reversing the walk.
    let ahead = boundary[1] - boundary[0];
    let expected = {
        let coedge = SatCoedge::from_record(resolve(document, first)?)?;
        let edge = SatEdge::from_record(resolve(document, coedge.edge())?)?;
        let curve = read_curve(document, resolve(document, edge.curve())?)?;
        let start = Vec3::from(curve.point_at(edge.start_param()));
        let end = Vec3::from(curve.point_at(edge.end_param()));
        (end - start) * if coedge.sense() == edge.sense() { 1.0 } else { -1.0 }
    };
    let walked_backwards = ahead.dot(expected) < 0.0;
    let face_normal = if walked_backwards { -newell } else { newell };
    let normal = if source.sense() == Sense::Forward { face_normal } else { -face_normal };
    let plane = Plane::orthonormal(
        centre.to_array(),
        (boundary[0] - centre).to_array(),
        normal.to_array(),
    )?;
    let flat: Vec<[f64; 2]> = boundary
        .iter()
        .map(|point| {
            let offset = *point - centre;
            [
                offset.dot(Vec3::from(plane.x_axis)),
                offset.dot(Vec3::from(plane.y_axis)),
            ]
        })
        .collect();
    let (mut low, mut high) = ([f64::INFINITY; 2], [f64::NEG_INFINITY; 2]);
    for point in &flat {
        for axis in 0..2 {
            low[axis] = low[axis].min(point[axis]);
            high[axis] = high[axis].max(point[axis]);
        }
    }
    let margin = (high[0] - low[0]).max(high[1] - low[1]) * 0.02;
    let (low, high) = (low.map(|value| value - margin), high.map(|value| value + margin));
    const STEPS: usize = 24;
    let grid: Vec<Vec<[f64; 3]>> = (0..=STEPS)
        .map(|j| {
            let y = low[1] + (high[1] - low[1]) * j as f64 / STEPS as f64;
            (0..=STEPS)
                .map(|i| {
                    let x = low[0] + (high[0] - low[0]) * i as f64 / STEPS as f64;
                    mean_value_point(&flat, &boundary, [x, y]).to_array()
                })
                .collect()
        })
        .collect();
    Some(Surface::Nurbs(interpolate_grid(
        &grid,
        (low[0], high[0]),
        (low[1], high[1]),
    )?))
}

/// The blend of `values` at `point` by its mean-value coordinates in the
/// polygon `corners`: each corner weighted by the half-angle tangents of the
/// two sides it closes. Exact on the polygon, smooth inside it.
fn mean_value_point(corners: &[[f64; 2]], values: &[Vec3], point: [f64; 2]) -> Vec3 {
    let count = corners.len();
    let spokes: Vec<[f64; 2]> = corners
        .iter()
        .map(|corner| [corner[0] - point[0], corner[1] - point[1]])
        .collect();
    let lengths: Vec<f64> = spokes.iter().map(|spoke| spoke[0].hypot(spoke[1])).collect();
    if let Some(index) = lengths.iter().position(|length| *length < 1e-12) {
        return values[index];
    }
    let half_tangents: Vec<f64> = (0..count)
        .map(|index| {
            let (a, b) = (spokes[index], spokes[(index + 1) % count]);
            let cross = a[0] * b[1] - a[1] * b[0];
            let dot = a[0] * b[0] + a[1] * b[1];
            let product = lengths[index] * lengths[(index + 1) % count];
            if cross.abs() < 1e-15 * product {
                0.0
            } else {
                (product - dot) / cross
            }
        })
        .collect();
    let mut total = 0.0;
    let mut sum = Vec3::ZERO;
    for index in 0..count {
        let weight = (half_tangents[(index + count - 1) % count] + half_tangents[index]) / lengths[index];
        total += weight;
        sum = sum + values[index] * weight;
    }
    if total.abs() < 1e-300 {
        return values[0];
    }
    sum * (1.0 / total)
}

/// A procedural curve saved without its spline, rebuilt from its support
/// surface and pcurve: sampled evenly in the curve's own parameter and
/// interpolated with the samples at those same parameters, so an edge's
/// stored span still selects the right piece.
fn supported_curve(
    surface: SatBSplineSurface,
    pcurve: (usize, Vec<f64>, Vec<[f64; 3]>),
    offset: f64,
) -> Option<(usize, Vec<f64>, Vec<[f64; 4]>)> {
    let surface = nurbs_surface(surface)?;
    let (degree, knots, controls) = pcurve;
    let mut points = Vec::with_capacity(controls.len());
    let mut weights = Vec::with_capacity(controls.len());
    for control in controls {
        if !control[2].is_finite() || control[2] <= 0.0 {
            return None;
        }
        points.push([control[0] / control[2], control[1] / control[2]]);
        weights.push(control[2]);
    }
    let pcurve = NurbsCurve::new_strict(degree, points, knots, weights)?;
    let (start, end) = pcurve.domain();
    const SAMPLES: usize = 64;
    let samples: Vec<[f64; 3]> = (0..=SAMPLES)
        .map(|i| {
            let [u, v] = pcurve.point_at_knot(start + (end - start) * i as f64 / SAMPLES as f64);
            let point = Vec3::from(surface.point_at_knot(u, v));
            if offset == 0.0 {
                return Some(point.to_array());
            }
            Some((point + Vec3::from(surface.normal_at_knot(u, v)?) * offset).to_array())
        })
        .collect::<Option<_>>()?;
    let fitted = NurbsCurve3::interpolate_fit(
        &samples,
        None,
        None,
        crate::space::Parameterization::Uniform,
    )?;
    let (low, high) = fitted.domain();
    let knots = fitted
        .knots()
        .iter()
        .map(|knot| start + (knot - low) / (high - low) * (end - start))
        .collect();
    let controls = fitted
        .control_points()
        .iter()
        .map(|point| [point[0], point[1], point[2], 1.0])
        .collect();
    Some((3, knots, controls))
}

fn resolve(document: &SatDocument, pointer: SatPointer) -> Option<&SatRecord> {
    (!pointer.is_null()).then(|| document.resolve(pointer)).flatten()
}

/// [`resolve`], except that a non-null pointer naming no record is recorded in
/// `loss.broken`. A null pointer is simply absent and is not a loss.
fn resolve_or_note<'a>(
    document: &'a SatDocument,
    pointer: SatPointer,
    loss: &mut Loss,
) -> Option<&'a SatRecord> {
    let record = resolve(document, pointer);
    if record.is_none() {
        if let Some(index) = pointer.index() {
            loss.broken.push(index);
        }
    }
    record
}

fn index_of(record: &SatRecord) -> Option<u32> {
    u32::try_from(record.index).ok()
}

fn clean(record: &SatRecord) -> Provenance {
    match index_of(record) {
        Some(index) => Provenance::Clean(SourceRef::new(index)),
        // A record with no usable index cannot be written back as itself, so
        // it is treated as something this kernel made up — which forces a
        // rebuild rather than a copy of a record it cannot find.
        None => Provenance::Synthesized,
    }
}

fn note_broken(loss: &mut Loss, record: &SatRecord) {
    if let Some(index) = index_of(record) {
        loss.broken.push(index as usize);
    }
}

/// One span of a wire body, in the order the wire runs.
#[derive(Debug, Clone)]
pub struct WireSpan {
    /// The edge's curve (a line, circle, ellipse or spline).
    pub curve: Curve3,
    /// Where the span starts along the wire.
    pub start: [f64; 3],
    /// Where the span ends along the wire.
    pub end: [f64; 3],
    /// Whether the wire runs along the curve's own direction.
    pub along_curve: bool,
}

/// The spans of the first wire in a wire body (a polyline the modeler keeps
/// as a body), from its open end, or from the coedge the wire names when it
/// is closed. The body's transform, if any, is applied.
pub fn lift_wire(document: &SatDocument) -> Option<Vec<WireSpan>> {
    let wire = document.wires().into_iter().next()?;
    let first = wire
        .record()
        .pointers()
        .into_iter()
        .find(|pointer| resolve(document, *pointer).is_some_and(|record| record.is_a("coedge")))?;
    let index = |pointer| resolve(document, pointer).and_then(index_of);
    // An open wire's first coedge is its own predecessor; a closed one is a
    // ring, walked from the coedge the wire names.
    let mut start = first;
    let mut visited = std::collections::HashSet::new();
    loop {
        visited.insert(index(start)?);
        let previous = SatCoedge::from_record(resolve(document, start)?)?.prev();
        match index(previous) {
            Some(at) if at != index(start)? && !visited.contains(&at) => start = previous,
            Some(at) if at != index(start)? => {
                start = first;
                break;
            }
            _ => break,
        }
    }
    let mut spans = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut pointer = start;
    while let Some(record) = resolve(document, pointer) {
        if !seen.insert(index_of(record)?) {
            break;
        }
        let coedge = SatCoedge::from_record(record)?;
        let edge = SatEdge::from_record(resolve(document, coedge.edge())?)?;
        let point = |pointer| -> Option<[f64; 3]> {
            let vertex = SatVertex::from_record(resolve(document, pointer)?)?;
            let (x, y, z) = SatPoint::from_record(resolve(document, vertex.point())?)?.position();
            Some([x, y, z])
        };
        // An edge runs from its start vertex to its end vertex and a reversed
        // coedge runs it backwards; either sense turns it against the curve.
        let coedge_forward = coedge.sense() == Sense::Forward;
        let (from, to) = (point(edge.start_vertex())?, point(edge.end_vertex())?);
        spans.push(WireSpan {
            curve: read_curve(document, resolve(document, edge.curve())?)?,
            start: if coedge_forward { from } else { to },
            end: if coedge_forward { to } else { from },
            along_curve: (edge.sense() == Sense::Forward) == coedge_forward,
        });
        pointer = coedge.next();
    }
    let placement = document
        .bodies()
        .first()
        .and_then(|body| resolve(document, body.transform()))
        .and_then(body_placement);
    if let Some(place) = placement {
        let scale = place.scale()?;
        for span in &mut spans {
            span.start = place.point(span.start);
            span.end = place.point(span.end);
            span.curve = match &span.curve {
                Curve3::Line(line) => Curve3::Line(Line3 {
                    origin: place.point(line.origin),
                    direction: place.vector(line.direction),
                }),
                Curve3::Circle(circle) => Curve3::Circle(Circle3 {
                    plane: Plane::from_axes(
                        place.point(circle.plane.origin),
                        place.vector(circle.plane.x_axis),
                        place.vector(circle.plane.y_axis),
                    ),
                    radius: circle.radius * scale,
                }),
                _ => return None,
            };
        }
    }
    (!spans.is_empty()).then_some(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::acis::append;
    use crate::brep::{make, revolve};
    use crate::geom2d::Line as Line2;
    use opencadcodec::entities::acis::types::SatToken;
    use std::f64::consts::FRAC_PI_2;

    /// Bodies written by the kernel and read back from their SAT text, so each
    /// test starts from what the app would load from a file.
    fn parsed(bodies: &[Body]) -> SatDocument {
        let mut document = SatDocument::new();
        for body in bodies {
            append(body, &mut document).unwrap();
        }
        SatDocument::parse(&document.to_sat_string()).unwrap()
    }

    fn cube_at(origin: [f64; 3]) -> Body {
        make::cuboid(origin, [1.0; 3]).unwrap()
    }

    /// The index of the first record of this type.
    fn first_of(document: &SatDocument, entity_type: &str) -> i32 {
        document.records_of_type(entity_type)[0].index
    }

    /// The pointer held in token `slot` of the record at `index`.
    fn pointer_at(document: &SatDocument, index: i32, slot: usize) -> i32 {
        document.record(index as usize).unwrap().token_pointer(slot).unwrap().0
    }

    fn record_mut(document: &mut SatDocument, index: i32) -> &mut SatRecord {
        document.records.iter_mut().find(|record| record.index == index).unwrap()
    }

    /// Writes a pointer into token `slot` of a record (`-1` is null).
    fn point(document: &mut SatDocument, index: i32, slot: usize, target: i32) {
        record_mut(document, index).tokens[slot] = SatToken::Pointer(SatPointer::new(target));
    }

    #[test]
    fn an_intact_body_lifts_without_loss() {
        let document = parsed(&[cube_at([0.0; 3])]);
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(loss.is_empty(), "{loss:?}");
        assert_eq!(bodies[0].faces.len(), 6);
    }

    #[test]
    fn a_lump_list_that_returns_to_a_lump_ends_there_and_is_reported() {
        let mut document = parsed(&[cube_at([0.0; 3])]);
        let lump = first_of(&document, "lump");
        point(&mut document, lump, 1, lump);
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(loss.broken.contains(&(lump as usize)), "{loss:?}");
    }

    #[test]
    fn a_face_list_that_returns_to_a_face_ends_there_and_is_reported() {
        let mut document = parsed(&[cube_at([0.0; 3])]);
        let shell = first_of(&document, "shell");
        let face = pointer_at(&document, shell, 3);
        point(&mut document, face, 1, face);
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(loss.broken.contains(&(face as usize)), "{loss:?}");
    }

    #[test]
    fn a_coedge_ring_that_never_returns_to_its_first_coedge_is_reported() {
        let mut document = parsed(&[cube_at([0.0; 3])]);
        let loop_index = first_of(&document, "loop");
        // The ring is first -> b -> c -> b. Neither b nor c has an edge, so
        // only the first coedge is built and the walk must stop on the repeat.
        let first = pointer_at(&document, loop_index, 2);
        let b = pointer_at(&document, first, 1);
        let c = pointer_at(&document, b, 1);
        point(&mut document, c, 1, b);
        point(&mut document, b, 4, -1);
        point(&mut document, c, 4, -1);
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(loss.broken.contains(&(b as usize)), "{loss:?}");
    }

    #[test]
    fn a_face_list_that_names_a_missing_record_is_reported_not_silently_cut() {
        let mut document = parsed(&[cube_at([0.0; 3])]);
        let shell = first_of(&document, "shell");
        let face = pointer_at(&document, shell, 3);
        point(&mut document, face, 1, 999);
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(loss.broken.contains(&999), "{loss:?}");
    }

    #[test]
    fn an_arc_edge_with_an_infinite_stored_range_is_refused_not_spun_on() {
        // A quarter turn leaves two arc rims, the periodic fix-up input this
        // must not loop on with a non-finite stored range.
        let corners = [[0.0, 0.0], [3.0, 0.0], [3.0, 6.0], [0.0, 6.0]];
        let profile: Vec<Curve2> = (0..4)
            .map(|index| {
                Curve2::Line(Line2 {
                    start: corners[index],
                    end: corners[(index + 1) % 4],
                })
            })
            .collect();
        let half_plane = Plane::orthonormal([0.0; 3], [1.0, 0.0, 0.0], [0.0, -1.0, 0.0]).unwrap();
        let body = revolve(half_plane, &profile, [0.0; 3], [0.0, 0.0, 1.0], FRAC_PI_2).unwrap();
        let mut document = parsed(&[body]);
        let edges: Vec<i32> = document.records_of_type("edge").iter().map(|record| record.index).collect();
        for index in edges {
            let tokens = &mut record_mut(&mut document, index).tokens;
            tokens[2] = SatToken::Float(f64::INFINITY);
            tokens[4] = SatToken::Float(f64::INFINITY);
        }
        let (bodies, loss) = lift(&document);
        assert_eq!(bodies.len(), 1);
        assert!(!loss.broken.is_empty(), "{loss:?}");
    }

    /// The number of coedges in a face's first loop.
    fn first_loop_length(document: &SatDocument, face: &SatFace<'_>) -> usize {
        let Some(ring) = resolve(document, face.first_loop()).and_then(SatLoop::from_record) else {
            return 0;
        };
        let first = ring.first_coedge();
        let mut pointer = first;
        let mut count = 0;
        while let Some(record) = resolve(document, pointer) {
            count += 1;
            let Some(coedge) = SatCoedge::from_record(record) else {
                break;
            };
            pointer = coedge.next();
            if pointer == first || count > document.record_count() {
                break;
            }
        }
        count
    }

    #[test]
    fn a_long_face_boundary_is_patched_whole_not_cut_short() {
        // A 600-sided outline with eight spikes, 45 degrees apart. A walk cut
        // short drops about 53 degrees of the outline, which always holds a
        // spike, so that spike's direction would not reach out to it.
        let spikes: Vec<usize> = (0..8).map(|k| k * 75).collect();
        let corners: Vec<[f64; 2]> = (0..600)
            .map(|index| {
                let angle = TAU * index as f64 / 600.0;
                let radius = if spikes.contains(&index) { 20.0 } else { 10.0 };
                [radius * angle.cos(), radius * angle.sin()]
            })
            .collect();
        let profile: Vec<Curve2> = (0..600)
            .map(|index| {
                Curve2::Line(Line2 {
                    start: corners[index],
                    end: corners[(index + 1) % 600],
                })
            })
            .collect();
        let body = crate::brep::extrude(Plane::XY, &profile, [0.0, 0.0, 1.0]).unwrap();
        let document = parsed(&[body]);
        let cap = document
            .records_of_type("face")
            .into_iter()
            .find(|record| {
                SatFace::from_record(record)
                    .is_some_and(|face| first_loop_length(&document, &face) == 600)
            })
            .unwrap();
        let face = SatFace::from_record(cap).unwrap();
        let Some(Surface::Nurbs(patch)) = boundary_patch(&document, &face) else {
            panic!("a stand-in patch for the long boundary");
        };
        let ((u0, u1), (v0, v1)) = patch.domain();
        let surface = Surface::Nurbs(patch);
        let samples: Vec<[f64; 3]> = (0..=40)
            .flat_map(|i| (0..=40).map(move |j| (i, j)))
            .map(|(i, j)| {
                surface.point_at(
                    u0 + (u1 - u0) * i as f64 / 40.0,
                    v0 + (v1 - v0) * j as f64 / 40.0,
                )
            })
            .collect();
        // Each spike's direction must reach out to it (radius 20), not stop at
        // the base outline (radius 10).
        for k in 0..8 {
            let angle = TAU * (k * 75) as f64 / 600.0;
            let reach = samples
                .iter()
                .map(|p| p[0] * angle.cos() + p[1] * angle.sin())
                .fold(f64::NEG_INFINITY, f64::max);
            assert!(reach > 17.0, "spike {k} reached only {reach}, of 20");
        }
    }

    #[test]
    fn two_bodies_each_keep_their_own_record() {
        let document = parsed(&[cube_at([0.0; 3]), cube_at([5.0, 0.0, 0.0])]);
        let records: Vec<u32> = document
            .records_of_type("body")
            .iter()
            .map(|record| record.index as u32)
            .collect();
        let (bodies, loss) = lift(&document);
        assert!(loss.is_empty(), "{loss:?}");
        assert_eq!(bodies.len(), 2);
        for (body, record) in bodies.iter().zip(records) {
            assert_eq!(body.provenance, Provenance::Clean(SourceRef::new(record)));
        }
    }
}
