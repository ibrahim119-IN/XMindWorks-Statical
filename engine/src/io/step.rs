// STEP AP203 export.
//
// A kernel body is written from its own topology: one VERTEX_POINT per kernel
// vertex and one EDGE_CURVE per kernel edge, shared by every face that uses
// them, and each face on its analytic surface. Spline curves and surfaces are
// written as B-splines, rational ones with their weights and periodic ones in
// their exact clamped form. A body with a face or edge the writer cannot
// express exactly (a cone with no valid half-angle, an open shell carrying a
// void) is triangulated at the export tolerance instead and counted as
// faceted, so the caller can say so. A display mesh is written facet by facet,
// with its vertices welded by position, as it always was.
//
// Coordinates are written in millimetres, and the unit is declared through a
// complete AP203 GLOBAL_UNIT_ASSIGNED_CONTEXT.

use crate::scene::model::mesh_model::MeshModel;
use crate::scene::model::solid_model::{export_mesh, ExportSolid};
use kernel::brep::{Body, Curve3, EdgeKey, Surface, SurfaceKey, VertexKey};
use kernel::space::{NurbsCurve3, NurbsSurface3, Plane};
use std::collections::HashMap;
use std::fmt::Write as FmtWrite;

/// One solid: its welded points, and its triangles as point indices with the
/// normal each plane is placed with.
struct Solid {
    points: Vec<[f64; 3]>,
    triangles: Vec<([usize; 3], [f64; 3])>,
}

/// What the writer is given: a kernel body, or a mesh written facet by facet.
#[derive(Clone, Copy)]
enum Item<'a> {
    Body(&'a Body),
    Mesh(&'a MeshModel),
}

/// A STEP export, and how much of it is approximate.
pub struct StepExport {
    /// The file text.
    pub text: String,
    /// Bodies written from their display facets, because the writer cannot
    /// express one of their faces or edges exactly.
    pub faceted: usize,
}

/// Build a STEP AP203 text representation from a slice of mesh models, with
/// coordinates in millimetres.
///
/// Returns `None` when there is nothing to export, or when a mesh is damaged: an
/// index past its vertices, an index count that is not whole triangles, or a
/// non-finite position. Writing the rest would leave holes with no warning.
pub fn build_step(meshes: &[&MeshModel]) -> Option<String> {
    build_step_in_units(meshes, 1.0)
}

/// Like [`build_step`], for coordinates in a drawing whose unit is `mm_per_unit`
/// millimetres (1000.0 for metres). The coordinates are scaled into millimetres,
/// so the declared unit is always millimetres. Returns `None` for a scale that is
/// not finite and positive.
pub fn build_step_in_units(meshes: &[&MeshModel], mm_per_unit: f64) -> Option<String> {
    let items: Vec<Item> = meshes.iter().map(|mesh| Item::Mesh(mesh)).collect();
    write_document(&items, mm_per_unit).map(|(text, _)| text)
}

/// The STEP file for the solids and surfaces of an export, in millimetres. A
/// body is written exactly where the writer can, and triangulated where it
/// cannot. `None` when there is nothing to write, a mesh is damaged, or a body
/// cannot be triangulated completely.
pub fn build_step_export(items: &[ExportSolid], mm_per_unit: f64) -> Option<StepExport> {
    let items: Vec<Item> = items
        .iter()
        .map(|item| match item {
            ExportSolid::Body(body) => Item::Body(body),
            ExportSolid::Mesh(mesh) => Item::Mesh(mesh),
        })
        .collect();
    write_document(&items, mm_per_unit).map(|(text, faceted)| StepExport { text, faceted })
}

/// The whole file: its shape items, the unit context they are expressed in, and
/// how many bodies went through their facets.
fn write_document(items: &[Item], mm_per_unit: f64) -> Option<(String, usize)> {
    if !(mm_per_unit.is_finite() && mm_per_unit > 0.0) {
        return None;
    }
    // STEP ids start at #1 and are handed out in the order they are written.
    let mut next_id: usize = 1;
    let mut alloc = || {
        let id = next_id;
        next_id += 1;
        id
    };
    let mut data = String::new();
    let mut shape_items: Vec<usize> = Vec::new();
    let mut faceted = 0;
    for item in items {
        match *item {
            Item::Body(body) => {
                if let Some(ids) = write_exact_body(&mut data, &mut alloc, body, mm_per_unit) {
                    shape_items.extend(ids);
                    continue;
                }
                let mesh = export_mesh(body)?;
                faceted += 1;
                shape_items.extend(write_mesh_solid(&mut data, &mut alloc, &mesh, mm_per_unit)?);
            }
            Item::Mesh(mesh) => {
                shape_items.extend(write_mesh_solid(&mut data, &mut alloc, mesh, mm_per_unit)?);
            }
        }
    }
    if shape_items.is_empty() {
        return None;
    }

    // The units and the context the shape is expressed in.
    let length_id = alloc();
    let angle_id = alloc();
    let solid_angle_id = alloc();
    let uncertainty_id = alloc();
    let context_id = alloc();
    let shape_id = alloc();
    writeln!(
        data,
        "#{length_id} = (LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.));"
    )
    .ok();
    writeln!(
        data,
        "#{angle_id} = (NAMED_UNIT(*)PLANE_ANGLE_UNIT()SI_UNIT($,.RADIAN.));"
    )
    .ok();
    writeln!(
        data,
        "#{solid_angle_id} = (NAMED_UNIT(*)SI_UNIT($,.STERADIAN.)SOLID_ANGLE_UNIT());"
    )
    .ok();
    writeln!(
        data,
        "#{uncertainty_id} = UNCERTAINTY_MEASURE_WITH_UNIT(LENGTH_MEASURE(1.E-6),#{length_id},'distance_accuracy_value','');"
    )
    .ok();
    writeln!(
        data,
        "#{context_id} = (GEOMETRIC_REPRESENTATION_CONTEXT(3)GLOBAL_UNCERTAINTY_ASSIGNED_CONTEXT((#{uncertainty_id}))GLOBAL_UNIT_ASSIGNED_CONTEXT((#{length_id},#{angle_id},#{solid_angle_id}))REPRESENTATION_CONTEXT('Context3D','3D'));"
    )
    .ok();
    let items: Vec<String> = shape_items.iter().map(|id| format!("#{id}")).collect();
    writeln!(
        data,
        "#{shape_id} = SHAPE_REPRESENTATION('TYREX_Shape',({}),#{context_id});",
        items.join(",")
    )
    .ok();

    let timestamp = chrono_timestamp(now_seconds());
    let text = format!(
        "ISO-10303-21;\n\
         HEADER;\n\
         FILE_DESCRIPTION(('Open CAD Studio STEP export'),'2;1');\n\
         FILE_NAME('','{timestamp}',(''),(''),'','TYREX CAD','');\n\
         FILE_SCHEMA(('CONFIG_CONTROL_DESIGN'));\n\
         ENDSEC;\n\
         DATA;\n\
         {data}\
         ENDSEC;\n\
         END-ISO-10303-21;\n"
    );
    Some((text, faceted))
}

/// Writes a mesh's solid, returning its item, or none for a mesh with no faces
/// left to write. `None` refuses a damaged mesh.
fn write_mesh_solid(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    mesh: &MeshModel,
    mm_per_unit: f64,
) -> Option<Vec<usize>> {
    Some(match collect_solid(mesh, mm_per_unit)? {
        Some(solid) => vec![write_solid(data, alloc, &solid)],
        None => Vec::new(),
    })
}

/// Millimetres in one drawing unit, for an AutoCAD INSUNITS code. `None` for a
/// unit this writer does not declare, so the caller can refuse the export rather
/// than guess. Unitless (0) is written as millimetres, as it always was.
pub fn millimetres_per_insunit(code: i32) -> Option<f64> {
    match code {
        0 | 4 => Some(1.0),
        1 => Some(25.4),
        2 => Some(304.8),
        5 => Some(10.0),
        6 => Some(1000.0),
        7 => Some(1_000_000.0),
        _ => None,
    }
}

/// One mesh as a welded solid. The outer `None` refuses the mesh as damaged; the
/// inner `None` is a mesh with no faces left to write.
fn collect_solid(mesh: &MeshModel, mm_per_unit: f64) -> Option<Option<Solid>> {
    let verts = &mesh.verts;
    let idx = &mesh.indices;
    if idx.len() % 3 != 0 {
        return None;
    }
    // Positions are stored as an f32 half plus a low residual so they stay
    // precise at survey coordinates; the sum is what the renderer draws.
    let position = |i: usize| -> [f64; 3] {
        let high = verts[i];
        let low = mesh.verts_low.get(i).copied().unwrap_or([0.0; 3]);
        [0, 1, 2].map(|k| (high[k] as f64 + low[k] as f64) * mm_per_unit)
    };
    let mut points: Vec<[f64; 3]> = Vec::new();
    let mut welded: HashMap<[u64; 3], usize> = HashMap::new();
    let mut triangles = Vec::with_capacity(idx.len() / 3);
    for corners in idx.chunks_exact(3) {
        let indices = [
            corners[0] as usize,
            corners[1] as usize,
            corners[2] as usize,
        ];
        if indices.iter().any(|&i| i >= verts.len()) {
            return None;
        }
        let positions = indices.map(|i| position(i));
        if positions.iter().flatten().any(|v| !v.is_finite()) {
            return None;
        }
        // Two corners are one point exactly when their positions are equal;
        // adding zero folds -0.0 into 0.0 so the bit patterns agree.
        let keys = positions.map(|p| p.map(|v| (v + 0.0).to_bits()));
        if keys[0] == keys[1] || keys[1] == keys[2] || keys[2] == keys[0] {
            // Two corners at one point: the facet has no area and would write a
            // zero-length edge, so it is not written as a face.
            continue;
        }
        let mut ids = [0usize; 3];
        for (slot, (key, point)) in keys.iter().zip(positions).enumerate() {
            ids[slot] = *welded.entry(*key).or_insert_with(|| {
                points.push(point);
                points.len() - 1
            });
        }

        // The face normal is the triangle's own. A smoothed vertex normal leans
        // off it, so it is used only when the triangle has no area of its own.
        let [a, b, c] = positions;
        let cross = cross(sub(b, a), sub(c, a));
        let normal = if norm(cross) > 0.0 {
            normalise(cross)
        } else {
            let own = mesh.normals.get(indices[0]).map(|n| n.map(f64::from))?;
            if own.iter().any(|v| !v.is_finite()) || norm(own) == 0.0 {
                return None;
            }
            normalise(own)
        };
        triangles.push((ids, normal));
    }
    if triangles.is_empty() {
        return Some(None);
    }
    Some(Some(Solid { points, triangles }))
}

/// Writes one solid's points, edges, faces and shell. Returns the id of its
/// MANIFOLD_SOLID_BREP.
fn write_solid(data: &mut String, alloc: &mut impl FnMut() -> usize, solid: &Solid) -> usize {
    let mut point_ids = Vec::with_capacity(solid.points.len());
    let mut vertex_ids = Vec::with_capacity(solid.points.len());
    for &[x, y, z] in &solid.points {
        let point_id = alloc();
        writeln!(
            data,
            "#{point_id} = CARTESIAN_POINT('',({x:.6},{y:.6},{z:.6}));"
        )
        .ok();
        let vertex_id = alloc();
        writeln!(data, "#{vertex_id} = VERTEX_POINT('',#{point_id});").ok();
        point_ids.push(point_id);
        vertex_ids.push(vertex_id);
    }

    // Each undirected edge is written once, running from its lower point index
    // to its higher one.
    let mut edge_curves: HashMap<(usize, usize), usize> = HashMap::new();
    for (corners, _) in &solid.triangles {
        for k in 0..3 {
            let key = edge_key(corners[k], corners[(k + 1) % 3]);
            if edge_curves.contains_key(&key) {
                continue;
            }
            let (start, end) = key;
            let direction = normalise(sub(solid.points[end], solid.points[start]));
            let direction_id = alloc();
            writeln!(data, "#{direction_id} = {};", direction_text(direction)).ok();
            let vector_id = alloc();
            writeln!(data, "#{vector_id} = VECTOR('',#{direction_id},1.);").ok();
            let line_id = alloc();
            writeln!(
                data,
                "#{line_id} = LINE('',#{},#{vector_id});",
                point_ids[start]
            )
            .ok();
            let curve_id = alloc();
            writeln!(
                data,
                "#{curve_id} = EDGE_CURVE('',#{},#{},#{line_id},.T.);",
                vertex_ids[start], vertex_ids[end]
            )
            .ok();
            edge_curves.insert(key, curve_id);
        }
    }

    let mut face_ids = Vec::with_capacity(solid.triangles.len());
    for (corners, normal) in &solid.triangles {
        let mut oriented = [0usize; 3];
        for k in 0..3 {
            let (from, to) = (corners[k], corners[(k + 1) % 3]);
            let key = edge_key(from, to);
            // The loop runs from `from` to `to`. The edge runs from the lower
            // index to the higher, so the loop reverses it when `from` is higher.
            let sense = if from == key.0 { ".T." } else { ".F." };
            oriented[k] = alloc();
            writeln!(
                data,
                "#{} = ORIENTED_EDGE('',*,*,#{},{sense});",
                oriented[k], edge_curves[&key]
            )
            .ok();
        }
        let loop_id = alloc();
        writeln!(
            data,
            "#{loop_id} = EDGE_LOOP('',(#{},#{},#{}));",
            oriented[0], oriented[1], oriented[2]
        )
        .ok();
        let bound_id = alloc();
        writeln!(data, "#{bound_id} = FACE_OUTER_BOUND('',#{loop_id},.T.);").ok();

        // The reference direction is the first side, which is nonzero because
        // the corners are distinct.
        let reference = normalise(sub(solid.points[corners[1]], solid.points[corners[0]]));
        let axis_id = alloc();
        writeln!(data, "#{axis_id} = {};", direction_text(*normal)).ok();
        let reference_id = alloc();
        writeln!(data, "#{reference_id} = {};", direction_text(reference)).ok();
        let placement_id = alloc();
        writeln!(
            data,
            "#{placement_id} = AXIS2_PLACEMENT_3D('',#{},#{axis_id},#{reference_id});",
            point_ids[corners[0]]
        )
        .ok();
        let plane_id = alloc();
        writeln!(data, "#{plane_id} = PLANE('',#{placement_id});").ok();
        let face_id = alloc();
        writeln!(
            data,
            "#{face_id} = ADVANCED_FACE('',(#{bound_id}),#{plane_id},.T.);"
        )
        .ok();
        face_ids.push(face_id);
    }

    let shell_id = alloc();
    let faces: Vec<String> = face_ids.iter().map(|id| format!("#{id}")).collect();
    writeln!(
        data,
        "#{shell_id} = CLOSED_SHELL('',({}));",
        faces.join(",")
    )
    .ok();
    let solid_id = alloc();
    writeln!(
        data,
        "#{solid_id} = MANIFOLD_SOLID_BREP('TYREX_Solid',#{shell_id});"
    )
    .ok();
    solid_id
}

/// Writes a kernel body from its own topology. Returns the items it made: a
/// MANIFOLD_SOLID_BREP for each closed lump and a SHELL_BASED_SURFACE_MODEL for
/// each open one. `None` when the body has anything this writer cannot express
/// exactly; what it wrote is taken back, so the caller can triangulate instead.
fn write_exact_body(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    mm_per_unit: f64,
) -> Option<Vec<usize>> {
    let mark = data.len();
    let written = write_exact_items(data, alloc, body, mm_per_unit);
    if written.is_none() {
        data.truncate(mark);
    }
    written
}

/// The ids of what a body's shared topology has written so far.
#[derive(Default)]
struct Shared {
    vertices: HashMap<VertexKey, usize>,
    edges: HashMap<EdgeKey, usize>,
    surfaces: HashMap<SurfaceKey, usize>,
}

fn write_exact_items(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    mm: f64,
) -> Option<Vec<usize>> {
    let mut shared = Shared::default();
    let mut items = Vec::new();
    for lump_key in &body.roots {
        let lump = body.lumps.get(*lump_key)?;
        // The first shell is the outside; any others are voids. The kernel stores
        // a void's faces pointing out of the material, which is how STEP reads
        // them, so the void shells are written as they are.
        let [outer_key, void_keys @ ..] = lump.shells.as_slice() else {
            return None;
        };
        let shell = body.shells.get(*outer_key)?;
        let closed = shell_is_closed(body, shell)?;
        if !void_keys.is_empty() && !closed {
            return None;
        }
        let shell_id = write_shell(data, alloc, body, shell, closed, mm, &mut shared)?;
        let mut void_ids = Vec::with_capacity(void_keys.len());
        for void_key in void_keys {
            let void = body.shells.get(*void_key)?;
            if !shell_is_closed(body, void)? {
                return None;
            }
            void_ids.push(write_shell(data, alloc, body, void, true, mm, &mut shared)?);
        }
        let item = if !void_ids.is_empty() {
            format!(
                "BREP_WITH_VOIDS('TYREX_Solid',#{shell_id},({}))",
                list(&void_ids)
            )
        } else if closed {
            format!("MANIFOLD_SOLID_BREP('TYREX_Solid',#{shell_id})")
        } else {
            format!("SHELL_BASED_SURFACE_MODEL('TYREX_Surface',(#{shell_id}))")
        };
        items.push(record(data, alloc, item));
    }
    (!items.is_empty()).then_some(items)
}

/// Whether every edge of the shell is used by exactly two coedges, so the shell
/// bounds a volume. `None` when a face or edge it names is missing.
fn shell_is_closed(body: &Body, shell: &kernel::brep::Shell) -> Option<bool> {
    for face in &shell.faces {
        for coedge in body.face_coedges(*face) {
            let edge = body.edges.get(body.coedges.get(coedge)?.edge)?;
            if edge.coedges.len() != 2 {
                return Some(false);
            }
        }
    }
    Some(true)
}

fn write_shell(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    shell: &kernel::brep::Shell,
    closed: bool,
    mm: f64,
    shared: &mut Shared,
) -> Option<usize> {
    if shell.faces.is_empty() {
        return None;
    }
    let mut faces = Vec::with_capacity(shell.faces.len());
    for face in &shell.faces {
        faces.push(write_face(data, alloc, body, *face, mm, shared)?);
    }
    let refs = list(&faces);
    let kind = if closed { "CLOSED_SHELL" } else { "OPEN_SHELL" };
    Some(record(data, alloc, format!("{kind}('',({refs}))")))
}

fn write_face(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    face_key: kernel::brep::FaceKey,
    mm: f64,
    shared: &mut Shared,
) -> Option<usize> {
    let face = body.faces.get(face_key)?;
    let surface = match shared.surfaces.get(&face.surface) {
        Some(id) => *id,
        None => {
            let id = write_surface(data, alloc, body.surfaces.get(face.surface)?, mm)?;
            shared.surfaces.insert(face.surface, id);
            id
        }
    };
    if face.loops.is_empty() {
        return None;
    }
    let mut bounds = Vec::with_capacity(face.loops.len());
    for (index, loop_key) in face.loops.iter().enumerate() {
        let ring = body.loops.get(*loop_key)?;
        if ring.coedges.is_empty() {
            return None;
        }
        let mut oriented = Vec::with_capacity(ring.coedges.len());
        for coedge_key in &ring.coedges {
            let coedge = body.coedges.get(*coedge_key)?;
            let edge = write_edge(data, alloc, body, coedge.edge, mm, shared)?;
            let sense = if coedge.forward { ".T." } else { ".F." };
            oriented.push(record(
                data,
                alloc,
                format!("ORIENTED_EDGE('',*,*,#{edge},{sense})"),
            ));
        }
        let loop_id = record(
            data,
            alloc,
            format!("EDGE_LOOP('',({}))", list(&oriented)),
        );
        // The first loop bounds the face; the others cut holes in it.
        let bound_kind = if index == 0 {
            "FACE_OUTER_BOUND"
        } else {
            "FACE_BOUND"
        };
        bounds.push(record(
            data,
            alloc,
            format!("{bound_kind}('',#{loop_id},.T.)"),
        ));
    }
    let sense = if face.forward { ".T." } else { ".F." };
    Some(record(
        data,
        alloc,
        format!("ADVANCED_FACE('',({}),#{surface},{sense})", list(&bounds)),
    ))
}

fn write_edge(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    edge_key: EdgeKey,
    mm: f64,
    shared: &mut Shared,
) -> Option<usize> {
    if let Some(id) = shared.edges.get(&edge_key) {
        return Some(*id);
    }
    let edge = body.edges.get(edge_key)?;
    // The kernel's edges run in their curve's direction, so the curve's sense
    // along the edge is always the forward one.
    if !(edge.end_parameter > edge.start_parameter) {
        return None;
    }
    let start = write_vertex(data, alloc, body, edge.start, mm, shared)?;
    let end = write_vertex(data, alloc, body, edge.end, mm, shared)?;
    let curve = write_curve(data, alloc, body.curves.get(edge.curve)?, mm)?;
    let id = record(
        data,
        alloc,
        format!("EDGE_CURVE('',#{start},#{end},#{curve},.T.)"),
    );
    shared.edges.insert(edge_key, id);
    Some(id)
}

fn write_vertex(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    body: &Body,
    vertex_key: VertexKey,
    mm: f64,
    shared: &mut Shared,
) -> Option<usize> {
    if let Some(id) = shared.vertices.get(&vertex_key) {
        return Some(*id);
    }
    let point = point_record(data, alloc, body.vertices.get(vertex_key)?.point, mm)?;
    let id = record(data, alloc, format!("VERTEX_POINT('',#{point})"));
    shared.vertices.insert(vertex_key, id);
    Some(id)
}

fn write_curve(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    curve: &Curve3,
    mm: f64,
) -> Option<usize> {
    match curve {
        Curve3::Line(line) => {
            let direction = unit_vector(line.direction)?;
            let origin = point_record(data, alloc, line.origin, mm)?;
            let direction = record(data, alloc, direction9(direction));
            let vector = record(data, alloc, format!("VECTOR('',#{direction},1.)"));
            Some(record(data, alloc, format!("LINE('',#{origin},#{vector})")))
        }
        Curve3::Circle(circle) => {
            let placement = frame_placement(data, alloc, &circle.plane, mm)?;
            let radius = real(circle.radius * mm);
            Some(record(
                data,
                alloc,
                format!("CIRCLE('',#{placement},{radius})"),
            ))
        }
        Curve3::Ellipse(ellipse) => {
            let placement = frame_placement(data, alloc, &ellipse.plane, mm)?;
            let major = real(ellipse.major_radius * mm);
            let minor = real(ellipse.minor_radius * mm);
            Some(record(
                data,
                alloc,
                format!("ELLIPSE('',#{placement},{major},{minor})"),
            ))
        }
        Curve3::Nurbs(curve) => write_bspline_curve(data, alloc, curve, mm),
        Curve3::PlanarSpline { plane, curve } => {
            write_planar_bspline_curve(data, alloc, plane, curve, mm)
        }
    }
}

/// A kernel NURBS curve. A periodic curve is first clamped to its domain by
/// knot insertion, which keeps the curve and its parameters, and is then written
/// as the B-spline that clamped form is. A rational curve is written with its
/// weights. Either way the curve is the kernel's own.
fn write_bspline_curve(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    curve: &NurbsCurve3,
    mm: f64,
) -> Option<usize> {
    let clamped;
    let curve = if curve.periodicity() {
        clamped = curve.clamped_ends()?;
        &clamped
    } else {
        curve
    };
    let mut points = Vec::with_capacity(curve.control_points().len());
    for point in curve.control_points() {
        points.push(control_point_record(data, alloc, *point, mm)?);
    }
    let weights = curve.is_rational().then(|| curve.weights());
    record_bspline_curve(
        data,
        alloc,
        curve.degree(),
        &points,
        curve.knots(),
        weights,
        curve.periodicity(),
    )
}

/// A spline curve lying in a plane, written in space as a B-spline curve: each
/// control point is mapped through the plane, and its weights kept.
fn write_planar_bspline_curve(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    plane: &kernel::space::Plane,
    curve: &kernel::geom2d::NurbsCurve,
    mm: f64,
) -> Option<usize> {
    let mut points = Vec::with_capacity(curve.control_points().len());
    for uv in curve.control_points() {
        points.push(control_point_record(data, alloc, plane.point_at(*uv), mm)?);
    }
    let weights = curve.is_rational().then(|| curve.weights());
    record_bspline_curve(
        data,
        alloc,
        curve.degree(),
        &points,
        curve.knots(),
        weights,
        false,
    )
}

/// The B-spline curve record of control points already written. Without weights
/// it is a B_SPLINE_CURVE_WITH_KNOTS; with them, the complex instance that
/// carries the same B-spline parts with a RATIONAL_B_SPLINE_CURVE beside them.
fn record_bspline_curve(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    degree: usize,
    points: &[usize],
    knots: &[f64],
    weights: Option<&[f64]>,
    closed: bool,
) -> Option<usize> {
    let (multiplicities, values) = unique_knots(knots)?;
    let body = match weights {
        None => format!(
            "B_SPLINE_CURVE_WITH_KNOTS('',{degree},({}),.UNSPECIFIED.,{},.F.,({}),({}),.UNSPECIFIED.)",
            list(points),
            logical(closed),
            ints(&multiplicities),
            reals(&values),
        ),
        Some(weights) => format!(
            "(BOUNDED_CURVE()B_SPLINE_CURVE({degree},({}),.UNSPECIFIED.,{},.F.)B_SPLINE_CURVE_WITH_KNOTS(({}),({}),.UNSPECIFIED.)CURVE()GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_CURVE(({}))REPRESENTATION_ITEM(''))",
            list(points),
            logical(closed),
            ints(&multiplicities),
            reals(&values),
            reals(weights),
        ),
    };
    Some(record(data, alloc, body))
}

/// A kernel NURBS surface, written as B_SPLINE_SURFACE_WITH_KNOTS, or as the
/// complex instance with a RATIONAL_B_SPLINE_SURFACE when it has weights. A
/// periodic direction is clamped first, exactly, as for a curve.
fn write_bspline_surface(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    surface: &NurbsSurface3,
    mm: f64,
) -> Option<usize> {
    let [u_closed, v_closed] = surface.periodicity();
    let exact = clamped_surface(surface)?;
    let (u_degree, v_degree) = exact.degrees();
    let (u_knots, v_knots) = exact.knots();
    // The kernel stores its control net as one row per u, each row along v.
    let mut rows = Vec::with_capacity(exact.control_points().len());
    for row in exact.control_points() {
        let mut ids = Vec::with_capacity(row.len());
        for point in row {
            ids.push(control_point_record(data, alloc, *point, mm)?);
        }
        rows.push(format!("({})", list(&ids)));
    }
    let (u_multiplicities, u_unique) = unique_knots(u_knots)?;
    let (v_multiplicities, v_unique) = unique_knots(v_knots)?;
    let weights = exact.weights();
    // Weights that are all equal make the surface polynomial, so only differing
    // weights need the rational form.
    let first = *weights.first()?.first()?;
    let rational = weights.iter().flatten().any(|w| (w - first).abs() > 1e-12);
    let body = if rational {
        let weight_rows: Vec<String> = weights
            .iter()
            .map(|row| format!("({})", reals(row)))
            .collect();
        format!(
            "(BOUNDED_SURFACE()B_SPLINE_SURFACE({u_degree},{v_degree},({}),.UNSPECIFIED.,{},{},.F.)B_SPLINE_SURFACE_WITH_KNOTS(({}),({}),({}),({}),.UNSPECIFIED.)GEOMETRIC_REPRESENTATION_ITEM()RATIONAL_B_SPLINE_SURFACE(({}))REPRESENTATION_ITEM(''))SURFACE()",
            rows.join(","),
            logical(u_closed),
            logical(v_closed),
            ints(&u_multiplicities),
            ints(&v_multiplicities),
            reals(&u_unique),
            reals(&v_unique),
            weight_rows.join(","),
        )
    } else {
        format!(
            "B_SPLINE_SURFACE_WITH_KNOTS('',{u_degree},{v_degree},({}),.UNSPECIFIED.,{},{},.F.,({}),({}),({}),({}),.UNSPECIFIED.)",
            rows.join(","),
            logical(u_closed),
            logical(v_closed),
            ints(&u_multiplicities),
            ints(&v_multiplicities),
            reals(&u_unique),
            reals(&v_unique),
        )
    };
    Some(record(data, alloc, body))
}

/// The surface with each periodic direction clamped to its domain by knot
/// insertion. Exact: the knot vectors and control net change, the surface does
/// not. A surface that is not periodic comes back as it is.
fn clamped_surface(surface: &NurbsSurface3) -> Option<NurbsSurface3> {
    let [u_closed, v_closed] = surface.periodicity();
    if !(u_closed || v_closed) {
        return Some(surface.clone());
    }
    let (u_degree, v_degree) = surface.degrees();
    let (u_knots, v_knots) = surface.knots();
    let mut net: Vec<Vec<[f64; 3]>> = surface.control_points().to_vec();
    let mut weights: Vec<Vec<f64>> = surface.weights().to_vec();
    let mut u_knots = u_knots.to_vec();
    let mut v_knots = v_knots.to_vec();
    if u_closed {
        // Each column is a curve in u, and they all share the u knots.
        let (knots, columns, column_weights) =
            clamp_curves(u_degree, &u_knots, transpose(&net), transpose(&weights))?;
        u_knots = knots;
        net = transpose(&columns);
        weights = transpose(&column_weights);
    }
    if v_closed {
        let (knots, rows, row_weights) = clamp_curves(v_degree, &v_knots, net, weights)?;
        v_knots = knots;
        net = rows;
        weights = row_weights;
    }
    NurbsSurface3::new_strict(u_degree, v_degree, net, u_knots, v_knots, weights)
}

/// Clamps a family of curves that share one knot vector. The knot insertion for
/// each depends only on that vector, so all of them come out with the same knots
/// and control count; a family that does not is refused rather than mixed.
fn clamp_curves(
    degree: usize,
    knots: &[f64],
    curves: Vec<Vec<[f64; 3]>>,
    weights: Vec<Vec<f64>>,
) -> Option<(Vec<f64>, Vec<Vec<[f64; 3]>>, Vec<Vec<f64>>)> {
    let mut clamped_knots: Option<Vec<f64>> = None;
    let mut out_points = Vec::with_capacity(curves.len());
    let mut out_weights = Vec::with_capacity(curves.len());
    for (points, curve_weights) in curves.into_iter().zip(weights) {
        let curve = NurbsCurve3::new_strict(degree, points, knots.to_vec(), curve_weights)?
            .clamped_ends()?;
        match &clamped_knots {
            Some(first) if first.as_slice() != curve.knots() => return None,
            Some(_) => {}
            None => clamped_knots = Some(curve.knots().to_vec()),
        }
        out_points.push(curve.control_points().to_vec());
        out_weights.push(curve.weights().to_vec());
    }
    Some((clamped_knots?, out_points, out_weights))
}

/// The rows of a grid as its columns.
fn transpose<T: Clone>(grid: &[Vec<T>]) -> Vec<Vec<T>> {
    let columns = grid.first().map_or(0, Vec::len);
    (0..columns)
        .map(|column| grid.iter().map(|row| row[column].clone()).collect())
        .collect()
}

/// The distinct values of a knot vector with their multiplicities, the form the
/// *_WITH_KNOTS entities take. `None` for an empty or non-finite vector.
fn unique_knots(knots: &[f64]) -> Option<(Vec<usize>, Vec<f64>)> {
    if knots.is_empty() || knots.iter().any(|knot| !knot.is_finite()) {
        return None;
    }
    let mut values: Vec<f64> = Vec::new();
    let mut counts: Vec<usize> = Vec::new();
    for &knot in knots {
        let repeats = values.last().is_some_and(|last| *last == knot);
        if repeats {
            *counts.last_mut()? += 1;
        } else {
            values.push(knot);
            counts.push(1);
        }
    }
    Some((counts, values))
}

/// `1,2,3` for a list of counts.
fn ints(values: &[usize]) -> String {
    values
        .iter()
        .map(|value| value.to_string())
        .collect::<Vec<_>>()
        .join(",")
}

/// `1.0000000000000000E0,2.0000000000000000E0` for a list of knots or weights.
fn reals(values: &[f64]) -> String {
    values
        .iter()
        .map(|value| precise(*value))
        .collect::<Vec<_>>()
        .join(",")
}

fn write_surface(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    surface: &Surface,
    mm: f64,
) -> Option<usize> {
    match surface {
        Surface::Plane(plane) => {
            let frame = Plane::orthonormal(plane.origin, plane.x_axis, plane.normal()?)?;
            let placement = frame_placement(data, alloc, &frame, mm)?;
            Some(record(data, alloc, format!("PLANE('',#{placement})")))
        }
        Surface::Cylinder(cylinder) => {
            let placement = frame_placement(data, alloc, &cylinder.base, mm)?;
            let radius = real(cylinder.radius * mm);
            Some(record(
                data,
                alloc,
                format!("CYLINDRICAL_SURFACE('',#{placement},{radius})"),
            ))
        }
        Surface::Sphere(sphere) => {
            let placement = frame_placement(data, alloc, &sphere.frame, mm)?;
            let radius = real(sphere.radius * mm);
            Some(record(
                data,
                alloc,
                format!("SPHERICAL_SURFACE('',#{placement},{radius})"),
            ))
        }
        Surface::Torus(torus) => {
            let placement = frame_placement(data, alloc, &torus.frame, mm)?;
            let major = real(torus.major_radius * mm);
            let minor = real(torus.minor_radius * mm);
            Some(record(
                data,
                alloc,
                format!("TOROIDAL_SURFACE('',#{placement},{major},{minor})"),
            ))
        }
        Surface::Cone(cone) => {
            // The kernel stores the radius at the base and a half-angle that is
            // positive when the cone narrows along the base normal, with the
            // radius falling by `tan(half_angle)` per unit of height. STEP's
            // CONICAL_SURFACE grows its radius along its placement axis by
            // `tan(semi_angle)` with a positive semi-angle, so a narrowing cone
            // is placed on the reversed normal. A base radius that is not
            // positive, or a half-angle outside (0, 90 degrees), is not written.
            let half = cone.half_angle;
            let slope_ok = half.is_finite() && half != 0.0 && half.abs() < std::f64::consts::FRAC_PI_2;
            if !(cone.radius.is_finite() && cone.radius > 0.0 && slope_ok) {
                return None;
            }
            let (frame, semi_angle) = if half > 0.0 {
                let reversed = Plane::orthonormal(
                    cone.base.origin,
                    cone.base.x_axis,
                    cone.base.normal()?.map(|c| -c),
                )?;
                (reversed, half)
            } else {
                (cone.base.clone(), -half)
            };
            let placement = frame_placement(data, alloc, &frame, mm)?;
            let radius = real(cone.radius * mm);
            Some(record(
                data,
                alloc,
                format!("CONICAL_SURFACE('',#{placement},{radius},{})", real(semi_angle)),
            ))
        }
        Surface::Nurbs(surface) => write_bspline_surface(data, alloc, surface, mm),
    }
}

/// An AXIS2_PLACEMENT_3D for a frame whose axes are unit and at right angles:
/// its origin, its normal as the axis, and its x axis as the reference.
fn frame_placement(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    frame: &Plane,
    mm: f64,
) -> Option<usize> {
    if !frame.is_orthonormal() {
        return None;
    }
    let normal = frame.normal()?;
    let location = point_record(data, alloc, frame.origin, mm)?;
    let axis = record(data, alloc, direction9(normal));
    let reference = record(data, alloc, direction9(frame.x_axis));
    Some(record(
        data,
        alloc,
        format!("AXIS2_PLACEMENT_3D('',#{location},#{axis},#{reference})"),
    ))
}

fn point_record(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    point: [f64; 3],
    mm: f64,
) -> Option<usize> {
    point_record_as(data, alloc, point, mm, real)
}

/// A spline's control point, at full precision. At the nanometre of `real` a
/// rational weight alone moves the curve past 1e-9 mm, so spline data keeps the
/// kernel's own doubles.
fn control_point_record(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    point: [f64; 3],
    mm: f64,
) -> Option<usize> {
    point_record_as(data, alloc, point, mm, precise)
}

fn point_record_as(
    data: &mut String,
    alloc: &mut impl FnMut() -> usize,
    point: [f64; 3],
    mm: f64,
    number: fn(f64) -> String,
) -> Option<usize> {
    let [x, y, z] = point.map(|v| v * mm);
    if ![x, y, z].iter().all(|v| v.is_finite()) {
        return None;
    }
    Some(record(
        data,
        alloc,
        format!(
            "CARTESIAN_POINT('',({},{},{}))",
            number(x),
            number(y),
            number(z)
        ),
    ))
}

/// Writes `body` as the next record and returns its id.
fn record(data: &mut String, alloc: &mut impl FnMut() -> usize, body: String) -> usize {
    let id = alloc();
    writeln!(data, "#{id} = {body};").ok();
    id
}

/// A real number at the precision exact writes use: nanometres at a millimetre.
fn real(value: f64) -> String {
    format!("{value:.9}")
}

/// A real number with every digit a double holds (17 significant), so the text
/// reads back as the same value. Spline data is written with it.
fn precise(value: f64) -> String {
    format!("{value:.16E}")
}

/// `.T.` or `.F.`, the STEP logical.
fn logical(value: bool) -> &'static str {
    if value {
        ".T."
    } else {
        ".F."
    }
}

fn direction9(direction: [f64; 3]) -> String {
    let [x, y, z] = direction.map(real);
    format!("DIRECTION('',({x},{y},{z}))")
}

/// A unit vector along `vector`, `None` for a zero or non-finite one.
fn unit_vector(vector: [f64; 3]) -> Option<[f64; 3]> {
    let length = norm(vector);
    (length.is_finite() && length > 0.0).then(|| scale(vector, 1.0 / length))
}

/// `#a,#b,#c` for the ids of a list.
fn list(ids: &[usize]) -> String {
    ids.iter()
        .map(|id| format!("#{id}"))
        .collect::<Vec<_>>()
        .join(",")
}

fn edge_key(a: usize, b: usize) -> (usize, usize) {
    (a.min(b), a.max(b))
}

fn sub(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f64; 3], factor: f64) -> [f64; 3] {
    [a[0] * factor, a[1] * factor, a[2] * factor]
}

fn norm(a: [f64; 3]) -> f64 {
    a[0].hypot(a[1]).hypot(a[2])
}

/// Scales to unit length. The divisor is clamped above zero, so a vector that is
/// tiny but nonzero keeps its direction without overflowing.
fn normalise(a: [f64; 3]) -> [f64; 3] {
    scale(a, 1.0 / norm(a).max(f64::MIN_POSITIVE))
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn direction_text(direction: [f64; 3]) -> String {
    let [x, y, z] = direction;
    format!("DIRECTION('',({x:.6},{y:.6},{z:.6}))")
}

/// Seconds since the Unix epoch, now.
fn now_seconds() -> u64 {
    // `SystemTime::now` panics in the browser; ask the page's clock there. (#761)
    #[cfg(target_arch = "wasm32")]
    let secs = (js_sys::Date::now() / 1000.0) as u64;
    #[cfg(not(target_arch = "wasm32"))]
    let secs = {
        use std::time::{SystemTime, UNIX_EPOCH};
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    };
    secs
}

/// `YYYY-MM-DDTHH:MM:SS` in UTC for `secs` seconds since the Unix epoch.
fn chrono_timestamp(secs: u64) -> String {
    let (year, month, day) = civil_from_days((secs / 86_400) as i64);
    let rest = secs % 86_400;
    let (hh, mm, ss) = (rest / 3600, rest % 3600 / 60, rest % 60);
    format!("{year:04}-{month:02}-{day:02}T{hh:02}:{mm:02}:{ss:02}")
}

/// The proleptic Gregorian (year, month, day) that is `days` after 1970-01-01
/// (Howard Hinnant's civil-from-days).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let shifted = days + 719_468;
    let era = shifted.div_euclid(146_097);
    let day_of_era = shifted.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    // Months counted from March, so the leap day falls at the end of the year.
    let march_month = (5 * day_of_year + 2) / 153;
    let day = (day_of_year - (153 * march_month + 2) / 5 + 1) as u32;
    let month = if march_month < 10 {
        march_month + 3
    } else {
        march_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month as u32, day)
}

#[cfg(test)]
mod tests {
    use super::{
        build_step, build_step_export, build_step_in_units, chrono_timestamp,
        millimetres_per_insunit, norm, sub, write_curve, write_surface,
    };
    use crate::scene::model::mesh_model::MeshModel;
    use crate::scene::model::solid_model::ExportSolid;
    use kernel::brep::{Curve3, Surface};
    use kernel::space::{NurbsCurve3, NurbsSurface3};
    use std::collections::HashMap;

    fn triangle(verts: Vec<[f32; 3]>, verts_low: Vec<[f32; 3]>) -> MeshModel {
        MeshModel {
            name: String::new(),
            verts,
            verts_low,
            normals: Vec::new(),
            indices: vec![0, 1, 2],
            triangle_material_handles: Vec::new(),
            triangle_colors: Vec::new(),
            color: [1.0; 4],
            selected: false,
        }
    }

    /// Split an absolute position into the f32 pair the tessellator stores.
    fn split(point: [f64; 3]) -> ([f32; 3], [f32; 3]) {
        let high = point.map(|v| v as f32);
        let low = [0, 1, 2].map(|i| (point[i] - high[i] as f64) as f32);
        (high, low)
    }

    /// At survey coordinates the f32 half alone is 6 cm coarse: 500000.123
    /// is stored as 500000.125 plus a -0.002 residual. The export has to add
    /// the residual back, as the renderer does.
    #[test]
    fn the_entities_and_file_name_carry_the_product_name() {
        let mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            vec![[0.0, 0.0, 0.0]; 3],
        );
        let step = build_step(&[&mesh]).expect("step");
        assert!(step.contains("MANIFOLD_SOLID_BREP('TYREX_Solid'"), "{step}");
        assert!(step.contains("'TYREX CAD'"), "{step}");
        assert!(!step.contains("OpenCADStudio"), "{step}");
    }

    #[test]
    fn large_coordinates_keep_their_low_residual() {
        let (verts, verts_low): (Vec<_>, Vec<_>) = [
            [500000.123, 500010.456, 0.0],
            [500001.123, 500010.456, 0.0],
            [500000.123, 500011.456, 0.0],
        ]
        .into_iter()
        .map(split)
        .unzip();
        let step = build_step(&[&triangle(verts, verts_low)]).expect("step");
        assert!(
            step.contains("CARTESIAN_POINT('',(500000.123000,500010.456000,0.000000));"),
            "first vertex lost its residual:\n{}",
            step.lines()
                .find(|line| line.contains("CARTESIAN_POINT"))
                .unwrap_or("")
        );
    }

    /// Meshes without residuals (imported OBJ, legacy meshes) export as before.
    #[test]
    fn a_mesh_without_low_residuals_exports_its_positions() {
        let mesh = triangle(
            vec![[1.5, 2.0, 0.0], [2.5, 2.0, 0.0], [1.5, 3.0, 0.0]],
            Vec::new(),
        );
        let step = build_step(&[&mesh]).expect("step");
        assert!(step.contains("CARTESIAN_POINT('',(1.500000,2.000000,0.000000));"));
    }

    /// The direction each face's PLANE is placed with, read back through its
    /// AXIS2_PLACEMENT_3D. The export writes one face per triangle.
    fn plane_normals(step: &str) -> Vec<[f64; 3]> {
        let direction = |id: &str| -> [f64; 3] {
            let prefix = format!("{id} = DIRECTION('',(");
            let line = step
                .lines()
                .find(|line| line.starts_with(&prefix))
                .unwrap_or_else(|| panic!("no DIRECTION {id}"));
            let values: Vec<f64> = line[prefix.len()..]
                .trim_end_matches("));")
                .split(',')
                .map(|value| value.parse().expect("number"))
                .collect();
            [values[0], values[1], values[2]]
        };
        step.lines()
            .filter_map(|line| line.split_once(" = AXIS2_PLACEMENT_3D('',"))
            .map(|(_, refs)| {
                let refs: Vec<&str> = refs.trim_end_matches(");").split(',').collect();
                direction(refs[1])
            })
            .collect()
    }

    /// A curved surface shares smoothed normals across its facets, so a
    /// vertex normal leans away from the triangle. The face's PLANE has to be
    /// the triangle's own plane, or its corners do not lie on it.
    #[test]
    fn a_face_plane_follows_the_triangle_not_its_vertex_normal() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            Vec::new(),
        );
        let leaning = [
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        mesh.normals = vec![leaning; 3];
        let step = build_step(&[&mesh]).expect("step");
        assert_eq!(plane_normals(&step), vec![[0.0, 0.0, 1.0]]);
    }

    /// A small triangle still has a plane of its own. Its cross product is
    /// tiny (1e-18 here), far below f64::EPSILON, but it is not zero.
    #[test]
    fn a_small_triangle_keeps_its_own_plane() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1e-9, 0.0, 0.0], [0.0, 1e-9, 0.0]],
            Vec::new(),
        );
        let leaning = [
            std::f32::consts::FRAC_1_SQRT_2,
            0.0,
            std::f32::consts::FRAC_1_SQRT_2,
        ];
        mesh.normals = vec![leaning; 3];
        let step = build_step(&[&mesh]).expect("step");
        assert_eq!(plane_normals(&step), vec![[0.0, 0.0, 1.0]]);
    }

    /// A triangle with no area has no plane of its own, so it keeps the
    /// normal the mesh gives it rather than a zero direction.
    #[test]
    fn a_degenerate_triangle_keeps_its_vertex_normal() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [2.0, 0.0, 0.0]],
            Vec::new(),
        );
        mesh.normals = vec![[0.0, 1.0, 0.0]; 3];
        let step = build_step(&[&mesh]).expect("step");
        assert_eq!(plane_normals(&step), vec![[0.0, 1.0, 0.0]]);
    }

    /// A unit cube as twelve outward triangles, the way the tessellator gives it.
    fn unit_cube() -> MeshModel {
        let verts = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
            [1.0, 0.0, 1.0],
            [1.0, 1.0, 1.0],
            [0.0, 1.0, 1.0],
        ];
        let triangles: [[u32; 3]; 12] = [
            [0, 2, 1],
            [0, 3, 2], // bottom
            [4, 5, 6],
            [4, 6, 7], // top
            [0, 1, 5],
            [0, 5, 4], // front
            [3, 7, 6],
            [3, 6, 2], // back
            [0, 4, 7],
            [0, 7, 3], // left
            [1, 2, 6],
            [1, 6, 5], // right
        ];
        let mut mesh = triangle(verts, Vec::new());
        mesh.indices = triangles.iter().flatten().copied().collect();
        mesh
    }

    /// One record of a STEP data section: its id and the text after the `=`.
    fn records(step: &str) -> Vec<(usize, &str)> {
        step.lines()
            .filter_map(|line| {
                let line = line.strip_prefix('#')?.strip_suffix(';')?;
                let (id, body) = line.split_once(" = ")?;
                Some((id.parse().ok()?, body))
            })
            .collect()
    }

    fn count(step: &str, kind: &str) -> usize {
        records(step)
            .iter()
            .filter(|(_, body)| body.starts_with(kind))
            .count()
    }

    /// The ids a record refers to, in order.
    fn references(body: &str) -> Vec<usize> {
        let mut found = Vec::new();
        let mut rest = body;
        while let Some(at) = rest.find('#') {
            let digits: String = rest[at + 1..]
                .chars()
                .take_while(|c| c.is_ascii_digit())
                .collect();
            if let Ok(id) = digits.parse() {
                found.push(id);
            }
            rest = &rest[at + 1 + digits.len()..];
        }
        found
    }

    /// A closed cube shares its eight corners and eighteen edges between the
    /// twelve faces, and every edge is used by exactly two faces.
    #[test]
    fn a_closed_solid_shares_its_vertices_and_edges_between_faces() {
        let step = build_step(&[&unit_cube()]).expect("step");
        assert_eq!(count(&step, "VERTEX_POINT"), 8, "one per corner");
        assert_eq!(
            count(&step, "EDGE_CURVE"),
            18,
            "twelve edges and six diagonals"
        );
        assert_eq!(count(&step, "ADVANCED_FACE"), 12);
        let mut uses = std::collections::HashMap::new();
        for (_, body) in records(&step)
            .iter()
            .filter(|(_, body)| body.starts_with("ORIENTED_EDGE"))
        {
            *uses.entry(references(body)[0]).or_insert(0) += 1;
        }
        assert_eq!(uses.len(), 18);
        assert!(uses.values().all(|&n| n == 2), "{uses:?}");
    }

    /// The file's own references all resolve, the shape names a context, and
    /// that context names the length unit the coordinates are in.
    #[test]
    fn every_reference_resolves_and_the_shape_names_its_unit_context() {
        let step = build_step(&[&unit_cube()]).expect("step");
        let all = records(&step);
        let ids: std::collections::HashSet<usize> = all.iter().map(|(id, _)| *id).collect();
        for (id, body) in &all {
            for target in references(body) {
                assert!(ids.contains(&target), "#{id} refers to missing #{target}");
            }
        }
        let shape = all
            .iter()
            .find(|(_, body)| body.starts_with("SHAPE_REPRESENTATION"))
            .expect("a shape");
        let context = references(shape.1).into_iter().last().expect("a context");
        let context_body = all
            .iter()
            .find(|(id, _)| *id == context)
            .expect("context")
            .1;
        assert!(context_body.contains("GLOBAL_UNIT_ASSIGNED_CONTEXT"));
        let units = references(context_body);
        assert!(
            units.iter().any(|unit| all
                .iter()
                .any(|(id, body)| id == unit && body.contains("LENGTH_UNIT"))),
            "no length unit in the context"
        );
    }

    /// The volume the planar faces of a STEP text enclose, read back from the
    /// text: each face's loop is fanned from its first corner, in the order the
    /// loop runs, and the sum is the volume when the faces close and face out.
    fn planar_volume(step: &str) -> f64 {
        let all = records(step);
        let point = |id: usize| -> [f64; 3] {
            let body = all.iter().find(|(i, _)| *i == id).expect("point").1;
            let values: Vec<f64> = body
                .split(|c: char| c == '(' || c == ')' || c == ',')
                .filter_map(|part| part.parse().ok())
                .collect();
            [values[0], values[1], values[2]]
        };
        let vertex_point = |id: usize| -> usize {
            let body = all.iter().find(|(i, _)| *i == id).expect("vertex").1;
            references(body)[0]
        };
        let edge_ends = |id: usize| -> (usize, usize) {
            let refs = references(all.iter().find(|(i, _)| *i == id).expect("edge").1);
            (refs[0], refs[1])
        };
        let oriented = |id: usize| -> (usize, bool) {
            let body = all.iter().find(|(i, _)| *i == id).expect("oriented").1;
            (references(body)[0], body.contains(",.T.)"))
        };
        let mut volume = 0.0;
        for (_, body) in all
            .iter()
            .filter(|(_, body)| body.starts_with("ADVANCED_FACE"))
        {
            let bound = references(body)[0];
            let loop_id = references(all.iter().find(|(i, _)| *i == bound).expect("bound").1)[0];
            let mut polygon = Vec::new();
            for oriented_id in references(all.iter().find(|(i, _)| *i == loop_id).expect("loop").1)
            {
                let (edge, forward) = oriented(oriented_id);
                let (start, end) = edge_ends(edge);
                let vertex = if forward { start } else { end };
                polygon.push(point(vertex_point(vertex)));
            }
            // Fan from the first corner; the cube's faces are convex.
            for k in 1..polygon.len() - 1 {
                let (a, b, c) = (polygon[0], polygon[k], polygon[k + 1]);
                volume += super::cross(b, c)
                    .iter()
                    .zip(a)
                    .map(|(x, y)| x * y)
                    .sum::<f64>()
                    / 6.0;
            }
        }
        volume
    }

    /// The unit cube read back from its text has the volume of the cube.
    #[test]
    fn the_written_cube_reads_back_with_unit_volume() {
        let step = build_step(&[&unit_cube()]).expect("step");
        let volume = planar_volume(&step);
        assert!((volume - 1.0).abs() < 1e-9, "volume {volume}");
    }

    /// A kernel cube is written from its own topology: eight shared corners,
    /// twelve shared edges, six faces each on its plane, and every edge used by
    /// two faces. Read back, it has the volume of the cube.
    #[test]
    fn a_kernel_cube_is_written_with_shared_topology() {
        let body = kernel::brep::make::cuboid([0.0; 3], [1.0; 3]).expect("cube");
        let export = build_step_export(&[ExportSolid::Body(body)], 1.0).expect("export");
        let step = export.text;
        assert_eq!(export.faceted, 0, "a cube is written exactly");
        assert_eq!(count(&step, "VERTEX_POINT"), 8);
        let corners: std::collections::HashSet<usize> = records(&step)
            .iter()
            .filter(|(_, body)| body.starts_with("VERTEX_POINT"))
            .map(|(_, body)| references(body)[0])
            .collect();
        assert_eq!(corners.len(), 8, "eight distinct corner points");
        assert_eq!(count(&step, "EDGE_CURVE"), 12);
        assert_eq!(count(&step, "ADVANCED_FACE"), 6);
        assert_eq!(count(&step, "PLANE"), 6);
        assert_eq!(count(&step, "MANIFOLD_SOLID_BREP"), 1);
        assert_eq!(count(&step, "CLOSED_SHELL"), 1);
        let edge_curves: Vec<usize> = records(&step)
            .iter()
            .filter(|(_, body)| body.starts_with("EDGE_CURVE"))
            .map(|(id, _)| *id)
            .collect();
        for edge in edge_curves {
            let uses = records(&step)
                .iter()
                .filter(|(_, body)| {
                    body.starts_with("ORIENTED_EDGE") && references(body).contains(&edge)
                })
                .count();
            assert_eq!(uses, 2, "edge #{edge} is used by {uses} faces");
        }
        let volume = planar_volume(&step);
        assert!((volume - 1.0).abs() < 1e-9, "volume {volume}");
    }

    /// A kernel cylinder keeps its cylinder and circles: one cylindrical face,
    /// two planar caps, and each circular edge as a CIRCLE, with nothing faceted.
    #[test]
    fn a_kernel_cylinder_is_written_on_its_analytic_surfaces() {
        let body = crate::scene::model::solid_model::cylinder_solid([0.0; 3], 5.0, 10.0)
            .expect("cylinder");
        let export = build_step_export(&[ExportSolid::Body(body)], 1.0).expect("export");
        assert_eq!(export.faceted, 0);
        assert_eq!(count(&export.text, "CYLINDRICAL_SURFACE"), 1);
        assert_eq!(count(&export.text, "PLANE"), 2);
        assert_eq!(count(&export.text, "CIRCLE"), 2);
        assert_eq!(count(&export.text, "ADVANCED_FACE"), 3);
    }

    /// A kernel cone narrows to its apex, so its lateral face is one CONICAL_SURFACE
    /// placed on the reversed base normal with the half-angle as a positive
    /// semi-angle, and the body is written exactly, with nothing faceted.
    #[test]
    fn a_kernel_cone_is_written_on_its_conical_surface() {
        let body = kernel::brep::make::cone([0.0; 3], 5.0, 10.0).expect("cone");
        let export = build_step_export(&[ExportSolid::Body(body)], 1.0).expect("export");
        assert_eq!(export.faceted, 0, "a cone is written exactly");
        assert_eq!(count(&export.text, "CONICAL_SURFACE"), 1);
        assert_eq!(count(&export.text, "MANIFOLD_SOLID_BREP"), 1);
        let all = records(&export.text);
        let (_, cone) = all
            .iter()
            .find(|(_, body)| body.starts_with("CONICAL_SURFACE"))
            .expect("conical surface");
        let fields: Vec<&str> = cone.trim_end_matches(')').rsplitn(2, ',').collect();
        let semi_angle: f64 = fields[0].parse().expect("semi-angle");
        assert!(
            (semi_angle - (5.0_f64 / 10.0).atan()).abs() < 1e-9,
            "semi-angle {semi_angle} is the half-angle, positive"
        );
        let placement = references(cone)[0];
        let (_, placement) = all
            .iter()
            .find(|(id, _)| *id == placement)
            .expect("placement");
        let axis = references(placement)[1];
        let (_, direction) = all.iter().find(|(id, _)| *id == axis).expect("axis");
        let z: f64 = direction
            .split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-' || c == 'e'))
            .filter_map(|s| s.parse::<f64>().ok())
            .last()
            .expect("axis z");
        assert!((z + 1.0).abs() < 1e-9, "the reversed normal points down: {direction}");
    }

    /// A box with a box-shaped hole inside it is one lump with two shells: the
    /// outside and the void. It is written as BREP_WITH_VOIDS, with both shells
    /// closed and nothing faceted.
    #[test]
    fn a_body_with_an_inner_void_writes_brep_with_voids() {
        use crate::scene::model::solid_model::{boolean, Bool};
        let outer = kernel::brep::make::cuboid([0.0; 3], [10.0; 3]).expect("outer box");
        let inner = kernel::brep::make::cuboid([3.0; 3], [4.0; 3]).expect("inner box");
        let body = boolean(Bool::Subtract, &outer, &inner).expect("a box with a void");
        let export = build_step_export(&[ExportSolid::Body(body)], 1.0).expect("export");
        assert_eq!(export.faceted, 0, "a void is written exactly");
        assert_eq!(count(&export.text, "BREP_WITH_VOIDS"), 1, "{}", export.text);
        assert_eq!(count(&export.text, "CLOSED_SHELL"), 2, "the outside and the void");
        assert_eq!(count(&export.text, "MANIFOLD_SOLID_BREP"), 0);
    }

    /// A NURBS sheet is written from its own spline surface, B_SPLINE_SURFACE_WITH_KNOTS,
    /// and its spline boundary from B_SPLINE_CURVE_WITH_KNOTS, with nothing faceted.
    #[test]
    fn a_nurbs_sheet_writes_its_spline_surface_and_boundary() {
        use kernel::geom2d::{Curve, NurbsCurve};
        use kernel::space::{Parameterization, Plane};
        let profile = NurbsCurve::interpolate(
            &[[0.0, 0.0], [0.7, 0.15], [1.3, -0.1], [2.0, 0.0]],
            None,
            None,
            Parameterization::Chord,
        )
        .expect("a spline profile");
        let sheet = kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(profile)], [0.0, 0.0, 2.0])
            .expect("a NURBS sheet");
        let export = build_step_export(&[ExportSolid::Body(sheet)], 1.0).expect("export");
        assert_eq!(export.faceted, 0, "a NURBS sheet is written exactly");
        assert!(count(&export.text, "B_SPLINE_SURFACE_WITH_KNOTS") >= 1, "{}", export.text);
        assert!(count(&export.text, "B_SPLINE_CURVE_WITH_KNOTS") >= 1, "{}", export.text);
    }

    /// A kernel body in metres is written in millimetres: its corners are scaled
    /// by 1000, and its volume is 10^9 cubic millimetres.
    #[test]
    fn a_kernel_body_in_metres_is_written_in_millimetres() {
        let body = kernel::brep::make::cuboid([0.0; 3], [1.0; 3]).expect("cube");
        let export = build_step_export(&[ExportSolid::Body(body)], 1000.0).expect("export");
        let largest = export
            .text
            .lines()
            .filter(|line| line.contains("CARTESIAN_POINT"))
            .flat_map(|line| line.split(|c: char| !(c.is_ascii_digit() || c == '.' || c == '-')))
            .filter_map(|token| token.parse::<f64>().ok())
            .fold(0.0_f64, f64::max);
        assert!((largest - 1000.0).abs() < 1e-6, "largest coordinate {largest}");
        let volume = planar_volume(&export.text);
        assert!((volume - 1e9).abs() < 1e-3, "volume {volume}");
    }

    /// A drawing in metres is written in millimetres: the coordinates are scaled
    /// by 1000, and the context still declares the millimetre unit.
    #[test]
    fn a_drawing_in_metres_is_written_in_millimetres() {
        let mesh = triangle(
            vec![[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            Vec::new(),
        );
        let scale = millimetres_per_insunit(6).expect("metres");
        let step = build_step_in_units(&[&mesh], scale).expect("step");
        assert!(step.contains("CARTESIAN_POINT('',(1000.000000,0.000000,0.000000));"));
        assert!(step.contains("CARTESIAN_POINT('',(0.000000,1000.000000,0.000000));"));
        assert!(step.contains("LENGTH_UNIT()NAMED_UNIT(*)SI_UNIT(.MILLI.,.METRE.)"));
    }

    /// Only the INSUNITS codes the writer can declare have a scale. A unit it
    /// cannot convert is refused, not written as if it were millimetres.
    #[test]
    fn an_unsupported_drawing_unit_or_scale_is_refused() {
        assert_eq!(millimetres_per_insunit(4), Some(1.0));
        assert_eq!(millimetres_per_insunit(1), Some(25.4));
        assert_eq!(millimetres_per_insunit(3), None, "miles");
        let mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            Vec::new(),
        );
        assert!(build_step_in_units(&[&mesh], f64::NAN).is_none());
        assert!(build_step_in_units(&[&mesh], 0.0).is_none());
    }

    /// A triangle that names a vertex the mesh does not hold would drop a facet,
    /// so the export is refused rather than written with a hole.
    #[test]
    fn a_triangle_naming_a_missing_vertex_refuses_the_export() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
            Vec::new(),
        );
        mesh.indices = vec![0, 1, 2, 0, 1, 9];
        assert!(build_step(&[&mesh]).is_none());
    }

    /// An index list that is not whole triangles would drop its trailing indices
    /// silently, so the export is refused.
    #[test]
    fn a_ragged_index_list_refuses_the_export() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [1.0, 1.0, 0.0]],
            Vec::new(),
        );
        mesh.indices = vec![0, 1, 2, 0];
        assert!(build_step(&[&mesh]).is_none());
    }

    /// A position that is not finite cannot be written as a STEP real.
    #[test]
    fn a_non_finite_position_refuses_the_export() {
        let mesh = triangle(
            vec![[f32::INFINITY, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            Vec::new(),
        );
        assert!(build_step(&[&mesh]).is_none());
    }

    /// Two corners at one point make a facet with no area and a zero-length
    /// edge. It is not written as a face, and the rest of the mesh still is.
    #[test]
    fn a_facet_with_two_corners_at_one_point_is_not_written() {
        let mut mesh = triangle(
            vec![[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]],
            Vec::new(),
        );
        mesh.indices = vec![0, 1, 2, 0, 0, 1];
        let step = build_step(&[&mesh]).expect("step");
        assert_eq!(count(&step, "ADVANCED_FACE"), 1);
        assert_eq!(count(&step, "VERTEX_POINT"), 3);
    }

    /// The header date is a real UTC calendar date, and the time is the time of
    /// day, not a 30-day month.
    #[test]
    fn the_header_timestamp_is_a_real_utc_date() {
        assert_eq!(chrono_timestamp(1_791_849_600), "2026-10-13T00:00:00");
        assert_eq!(
            chrono_timestamp(1_791_849_600 + 86_399),
            "2026-10-13T23:59:59"
        );
        assert_eq!(chrono_timestamp(0), "1970-01-01T00:00:00");
        // 1970 is not a leap year: day 59 is 1 March.
        assert_eq!(chrono_timestamp(59 * 86_400), "1970-03-01T00:00:00");
        // 1972 is a leap year: day 59 of 1972 is 29 February, and its last day
        // is day 365 of that year.
        assert_eq!(
            chrono_timestamp((365 + 365 + 59) * 86_400),
            "1972-02-29T00:00:00"
        );
        assert_eq!(
            chrono_timestamp((365 + 365 + 365) * 86_400),
            "1972-12-31T00:00:00"
        );
    }

    /// One STEP parameter, as the reader below sees it.
    #[derive(Debug, Clone, PartialEq)]
    enum Param {
        Number(f64),
        Reference(usize),
        Text,
        Word(String),
        List(Vec<Param>),
        Part(String, Vec<Param>),
    }

    /// Reads the parameters of one STEP record, including complex instances
    /// such as `(BOUNDED_CURVE()B_SPLINE_CURVE(...)...)`.
    struct Reader<'a> {
        text: &'a [u8],
        at: usize,
    }

    impl Reader<'_> {
        fn take_while(&mut self, keep: impl Fn(u8) -> bool) -> &str {
            let start = self.at;
            while self.text.get(self.at).is_some_and(|c| keep(*c)) {
                self.at += 1;
            }
            std::str::from_utf8(&self.text[start..self.at]).expect("ascii")
        }

        fn value(&mut self) -> Param {
            while self
                .text
                .get(self.at)
                .is_some_and(|c| c.is_ascii_whitespace())
            {
                self.at += 1;
            }
            match self.text[self.at] {
                b'(' => {
                    self.at += 1;
                    Param::List(self.items())
                }
                b'#' => {
                    self.at += 1;
                    let digits = self.take_while(|c| c.is_ascii_digit());
                    Param::Reference(digits.parse().expect("a reference"))
                }
                b'\'' => {
                    self.at += 1;
                    self.take_while(|c| c != b'\'');
                    self.at += 1;
                    Param::Text
                }
                b'.' if self
                    .text
                    .get(self.at + 1)
                    .is_some_and(|c| c.is_ascii_alphabetic()) =>
                {
                    self.at += 1;
                    let word = self.take_while(|c| c != b'.').to_string();
                    self.at += 1;
                    Param::Word(format!(".{word}."))
                }
                c @ (b'$' | b'*') => {
                    self.at += 1;
                    Param::Word((c as char).to_string())
                }
                c if c.is_ascii_alphabetic() => {
                    let name = self
                        .take_while(|c| c.is_ascii_alphanumeric() || c == b'_')
                        .to_string();
                    if self.text.get(self.at) == Some(&b'(') {
                        self.at += 1;
                        Param::Part(name, self.items())
                    } else {
                        Param::Word(name)
                    }
                }
                _ => {
                    let text = self.take_while(|c| c.is_ascii_digit() || b".+-eE".contains(&c));
                    Param::Number(
                        text.parse()
                            .unwrap_or_else(|_| panic!("a number: {text:?}")),
                    )
                }
            }
        }

        /// The parameters up to the closing parenthesis, which is consumed.
        fn items(&mut self) -> Vec<Param> {
            let mut items = Vec::new();
            loop {
                match self.text.get(self.at) {
                    Some(&b')') => {
                        self.at += 1;
                        return items;
                    }
                    Some(c) if c.is_ascii_whitespace() || *c == b',' => self.at += 1,
                    Some(_) => items.push(self.value()),
                    None => panic!("an unterminated parameter list"),
                }
            }
        }
    }

    /// Every record of a file, with its parameters read.
    fn parse_records(text: &str) -> HashMap<usize, Param> {
        records(text)
            .into_iter()
            .map(|(id, body)| {
                let mut reader = Reader {
                    text: body.as_bytes(),
                    at: 0,
                };
                (id, reader.value())
            })
            .collect()
    }

    fn number(param: &Param) -> f64 {
        match param {
            Param::Number(value) => *value,
            other => panic!("not a number: {other:?}"),
        }
    }

    fn items(param: &Param) -> &[Param] {
        match param {
            Param::List(items) => items,
            other => panic!("not a list: {other:?}"),
        }
    }

    fn reference(param: &Param) -> usize {
        match param {
            Param::Reference(id) => *id,
            other => panic!("not a reference: {other:?}"),
        }
    }

    fn point(records: &HashMap<usize, Param>, id: usize) -> [f64; 3] {
        let Param::Part(name, args) = &records[&id] else {
            panic!("#{id} is not a point");
        };
        assert_eq!(name, "CARTESIAN_POINT");
        let xyz = items(&args[1]);
        [number(&xyz[0]), number(&xyz[1]), number(&xyz[2])]
    }

    /// The knot vector a list of multiplicities and distinct values makes.
    fn expand(multiplicities: &[Param], values: &[Param]) -> Vec<f64> {
        multiplicities
            .iter()
            .zip(values)
            .flat_map(|(count, value)| std::iter::repeat_n(number(value), number(count) as usize))
            .collect()
    }

    /// The parts a B-spline record is made of, named as the complex form names
    /// them. A simple entity (`B_SPLINE_CURVE_WITH_KNOTS('', ...)`) is split into
    /// the same parts, so one reader serves both forms.
    fn spline_parts(record: &Param) -> Vec<(String, Vec<Param>)> {
        match record {
            Param::List(parts) => parts
                .iter()
                .filter_map(|part| match part {
                    Param::Part(name, args) => Some((name.clone(), args.clone())),
                    _ => None,
                })
                .collect(),
            Param::Part(name, args) => {
                let args = &args[1..];
                match name.as_str() {
                    "B_SPLINE_CURVE_WITH_KNOTS" => vec![
                        ("B_SPLINE_CURVE".into(), args[..5].to_vec()),
                        ("B_SPLINE_CURVE_WITH_KNOTS".into(), args[5..].to_vec()),
                    ],
                    "B_SPLINE_SURFACE_WITH_KNOTS" => vec![
                        ("B_SPLINE_SURFACE".into(), args[..7].to_vec()),
                        ("B_SPLINE_SURFACE_WITH_KNOTS".into(), args[7..].to_vec()),
                    ],
                    other => panic!("not a B-spline: {other}"),
                }
            }
            other => panic!("not a B-spline: {other:?}"),
        }
    }

    fn part<'a>(parts: &'a [(String, Vec<Param>)], name: &str) -> Option<&'a [Param]> {
        parts
            .iter()
            .find(|(part, _)| part == name)
            .map(|(_, args)| args.as_slice())
    }

    /// A spline curve as the file holds it, and whether the file marks it closed.
    fn read_curve(records: &HashMap<usize, Param>, id: usize) -> (NurbsCurve3, bool) {
        let parts = spline_parts(&records[&id]);
        let base = part(&parts, "B_SPLINE_CURVE").expect("a B-spline curve");
        let knots = part(&parts, "B_SPLINE_CURVE_WITH_KNOTS").expect("its knots");
        let points: Vec<[f64; 3]> = items(&base[1])
            .iter()
            .map(|p| point(records, reference(p)))
            .collect();
        let weights = match part(&parts, "RATIONAL_B_SPLINE_CURVE") {
            Some(args) => items(&args[0]).iter().map(number).collect(),
            None => vec![1.0; points.len()],
        };
        let curve = NurbsCurve3::new_strict(
            number(&base[0]) as usize,
            points,
            expand(items(&knots[0]), items(&knots[1])),
            weights,
        )
        .expect("the written curve reads back");
        (curve, base[3] == Param::Word(".T.".into()))
    }

    /// A spline surface as the file holds it, and its closed flags in u and v.
    fn read_surface(records: &HashMap<usize, Param>, id: usize) -> (NurbsSurface3, [bool; 2]) {
        let parts = spline_parts(&records[&id]);
        let base = part(&parts, "B_SPLINE_SURFACE").expect("a B-spline surface");
        let knots = part(&parts, "B_SPLINE_SURFACE_WITH_KNOTS").expect("its knots");
        let net: Vec<Vec<[f64; 3]>> = items(&base[2])
            .iter()
            .map(|row| {
                items(row)
                    .iter()
                    .map(|p| point(records, reference(p)))
                    .collect()
            })
            .collect();
        let weights: Vec<Vec<f64>> = match part(&parts, "RATIONAL_B_SPLINE_SURFACE") {
            Some(args) => items(&args[0])
                .iter()
                .map(|row| items(row).iter().map(number).collect())
                .collect(),
            None => net.iter().map(|row| vec![1.0; row.len()]).collect(),
        };
        let surface = NurbsSurface3::new_strict(
            number(&base[0]) as usize,
            number(&base[1]) as usize,
            net,
            expand(items(&knots[0]), items(&knots[2])),
            expand(items(&knots[1]), items(&knots[3])),
            weights,
        )
        .expect("the written surface reads back");
        let closed = [&base[4], &base[5]].map(|flag| *flag == Param::Word(".T.".into()));
        (surface, closed)
    }

    /// Fifty parameters spread over `from..=to`, both ends included.
    fn fifty(from: f64, to: f64) -> Vec<f64> {
        (0..50)
            .map(|i| from + (to - from) * i as f64 / 49.0)
            .collect()
    }

    /// The largest distance between a curve read back and the kernel's own curve,
    /// over fifty parameters of the kernel's domain.
    fn curve_error(read: &NurbsCurve3, kernel: &NurbsCurve3) -> f64 {
        let (from, to) = kernel.domain();
        fifty(from, to)
            .into_iter()
            .map(|u| norm(sub(read.point_at_knot(u), kernel.point_at_knot(u))))
            .fold(0.0, f64::max)
    }

    /// The largest distance between a surface read back and the kernel's own
    /// surface, over ten by five parameters of its domain.
    fn surface_error(read: &NurbsSurface3, kernel: &NurbsSurface3) -> f64 {
        let ((u0, u1), (v0, v1)) = kernel.domain();
        let us = fifty(u0, u1);
        let vs = fifty(v0, v1);
        let mut worst: f64 = 0.0;
        for &u in us.iter().step_by(5) {
            for &v in vs.iter().step_by(10) {
                worst = worst.max(norm(sub(
                    read.point_at_knot(u, v),
                    kernel.point_at_knot(u, v),
                )));
            }
        }
        worst
    }

    /// A quarter circle as a rational spline, swept along z, is a cylinder patch
    /// held as a rational NURBS wall. It is written as a rational B-spline
    /// surface with its weights, nothing is faceted, and the surface read back
    /// is the kernel's own.
    #[test]
    fn a_rational_wall_is_written_as_a_rational_spline_surface() {
        use kernel::geom2d::{Curve, NurbsCurve};
        use kernel::space::Plane;
        let weight = std::f64::consts::FRAC_1_SQRT_2;
        let arc = NurbsCurve::new_strict(
            2,
            vec![[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![1.0, weight, 1.0],
        )
        .expect("a quarter circle");
        let sheet = kernel::brep::extrude_surface(Plane::XY, &[Curve::Nurbs(arc)], [0.0, 0.0, 2.0])
            .expect("a rational sheet");
        let wall = sheet
            .surfaces
            .iter()
            .find_map(|(_, surface)| match surface {
                Surface::Nurbs(nurbs) => Some(nurbs.clone()),
                _ => None,
            })
            .expect("a spline wall");
        assert!(
            wall.weights()
                .iter()
                .flatten()
                .any(|w| (w - 1.0).abs() > 1e-6),
            "the wall is rational"
        );
        let export = build_step_export(&[ExportSolid::Body(sheet)], 1.0).expect("export");
        assert_eq!(export.faceted, 0, "a rational wall is written exactly");
        let all = parse_records(&export.text);
        let (id, _) = records(&export.text)
            .into_iter()
            .find(|(_, body)| body.starts_with("(BOUNDED_SURFACE"))
            .expect("a rational B-spline surface");
        let (read, _) = read_surface(&all, id);
        assert!(
            read.weights()
                .iter()
                .flatten()
                .any(|w| (w - 1.0).abs() > 1e-6),
            "the weights are written"
        );
        let error = surface_error(&read, &wall);
        assert!(
            error < 1e-9,
            "read back, the wall is {error} mm from the kernel's"
        );
    }

    /// A rational spline lying in a plane is written in space as a rational
    /// B-spline curve, and read back it lies on the kernel's own curve.
    #[test]
    fn a_rational_planar_spline_is_written_as_a_rational_spline_curve() {
        use kernel::geom2d::NurbsCurve;
        use kernel::space::Plane;
        let weight = std::f64::consts::FRAC_1_SQRT_2;
        let arc = NurbsCurve::new_strict(
            2,
            vec![[1.0, 0.0], [1.0, 1.0], [0.0, 1.0]],
            vec![0.0, 0.0, 0.0, 1.0, 1.0, 1.0],
            vec![1.0, weight, 1.0],
        )
        .expect("a quarter circle");
        let plane =
            Plane::orthonormal([0.0, 0.0, 3.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]).expect("a plane");
        let curve = Curve3::PlanarSpline {
            plane: plane.clone(),
            curve: arc.clone(),
        };
        let mut data = String::new();
        let mut next = 1;
        let mut alloc = || {
            let id = next;
            next += 1;
            id
        };
        let id = write_curve(&mut data, &mut alloc, &curve, 1.0).expect("written");
        assert!(data.contains("RATIONAL_B_SPLINE_CURVE"), "{data}");
        let (read, closed) = read_curve(&parse_records(&data), id);
        assert!(!closed);
        let (from, to) = arc.domain();
        let error = fifty(from, to)
            .into_iter()
            .map(|u| {
                let on_curve = plane.point_at(arc.point_at_knot(u));
                norm(sub(read.point_at_knot(u), on_curve))
            })
            .fold(0.0, f64::max);
        assert!(
            error < 1e-9,
            "read back, the curve is {error} mm off its plane curve"
        );
    }

    /// A closed spline is periodic in the kernel. It is written as its clamped
    /// form: the same curve, on the same parameters, with the ends at the domain
    /// ends and the closed flag set. Nothing is refit or approximated.
    #[test]
    fn a_periodic_spline_curve_is_written_clamped_and_exactly() {
        let points = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.5],
            [3.0, 2.0, 0.0],
            [1.0, 3.0, -0.5],
            [-1.0, 2.0, 0.0],
            [-1.0, 0.0, 0.25],
        ];
        let weights = [1.0, 0.8, 1.3, 1.0, 0.7, 1.1];
        let curve = NurbsCurve3::from_weighted_control_polygon(3, &points, &weights, true)
            .expect("a closed spline");
        assert!(curve.periodicity(), "the kernel holds it periodic");
        let mut data = String::new();
        let mut next = 1;
        let mut alloc = || {
            let id = next;
            next += 1;
            id
        };
        let id = write_curve(&mut data, &mut alloc, &Curve3::Nurbs(curve.clone()), 1.0)
            .expect("written");
        let (read, closed) = read_curve(&parse_records(&data), id);
        assert!(closed, "a closed spline is marked closed");
        let knots = read.knots();
        let degree = read.degree();
        assert!(
            knots[..=degree].iter().all(|k| *k == knots[0]),
            "the start is clamped: {knots:?}"
        );
        let error = curve_error(&read, &curve);
        assert!(
            error < 1e-9,
            "read back, the curve is {error} mm from the kernel's"
        );
    }

    /// A surface periodic in u, a tube of rings, is written as its clamped form in
    /// u. Read back, it is the kernel's own surface, and its u flag is closed.
    #[test]
    fn a_periodic_spline_surface_is_written_clamped_and_exactly() {
        let rows: Vec<Vec<[f64; 3]>> = (0..6)
            .map(|i| {
                let angle = i as f64 * std::f64::consts::TAU / 6.0;
                (0..3)
                    .map(|j| {
                        let radius = 2.0 + j as f64 * 0.5;
                        [radius * angle.cos(), radius * angle.sin(), j as f64 * 0.7]
                    })
                    .collect()
            })
            .collect();
        let surface =
            NurbsSurface3::from_control_net(2, 2, rows, true, false).expect("a periodic surface");
        assert_eq!(surface.periodicity(), [true, false]);
        let mut data = String::new();
        let mut next = 1;
        let mut alloc = || {
            let id = next;
            next += 1;
            id
        };
        let id = write_surface(&mut data, &mut alloc, &Surface::Nurbs(surface.clone()), 1.0)
            .expect("written");
        let (read, closed) = read_surface(&parse_records(&data), id);
        assert_eq!(closed, [true, false]);
        let error = surface_error(&read, &surface);
        assert!(
            error < 1e-9,
            "read back, the surface is {error} mm from the kernel's"
        );
    }
}
