//! CPU-side hit-testing for wire geometry.
//!
//! All tests are performed in **screen space** — wire vertices are projected
//! to 2-D pixel coordinates, then compared against the cursor or selection box.
//! This matches the visual result the user sees.

use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

use codec::Handle;
use glam::Mat4;
use iced::{Point, Rectangle};

use crate::scene::model::hatch_model::HatchModel;
use crate::scene::model::mesh_model::MeshModel;
use crate::scene::model::wire_model::WireModel;
use crate::scene::pick::interaction_index::{wire_aabb_pad, CandidateWire, SegmentRef, WireSource};
use crate::scene::pick::exact_pick::{ExactAnswers, Region, ScreenPicks};
use crate::scene::view::camera::ndc_in_front;

/// Pick radius for one wire, in screen pixels.
///
/// A wire renders as a band `line_weight_px` wide, so testing every wire at the
/// configured base radius would leave the outer part of a heavy line
/// unselectable — the cursor would sit on solid ink and miss. Widening to the
/// rendered half-width keeps "looks like I'm on it" and "picks it" the same
/// thing at any zoom: both quantities are screen-space, so the relation holds
/// however far in the view is.
///
/// `lw_display` mirrors the wire shader's `select(0.5, half_width, ...)`
/// (`wire.wgsl`) — with lineweight display off the line collapses to 1 px, so
/// the pick band must collapse with it rather than stay secretly fat.
///
/// The standard weights all land under the threshold today (the widest, 2.11 mm,
/// renders 7.97 px half-width), so this only bites for out-of-range weights —
/// and it keeps the two sides from silently drifting apart if the display boost
/// in `view::render::lineweight_to_px` ever changes.
pub fn pick_tolerance_px(wire: &CandidateWire, lw_display: bool, base_radius_px: f32) -> f32 {
    let half_width = if lw_display {
        wire.metadata().line_weight_px * 0.5
    } else {
        0.5
    };
    base_radius_px.max(1.0).max(half_width)
}

/// Is `aabb` — a wire's world-space XY box — further than `tol` pixels from
/// `cursor` once projected, so the wire can be skipped without touching its
/// geometry?
///
/// Only sound in a flat (untilted) view, where a point's screen x/y depends on
/// its world x/y alone and the box therefore projects exactly. Callers must
/// check that themselves, and must skip the unbounded sentinel.
fn aabb_rejects(
    aabb: [f32; 4],
    cursor: Point,
    tol: f32,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> bool {
    // The stored box is rounded to f32; read it grown by that rounding so it
    // always encloses the f64 geometry (PK1-001).
    let pad = wire_aabb_pad(aabb);
    let [minx, miny, maxx, maxy] = aabb.map(f64::from);
    let (minx, miny, maxx, maxy) = (minx - pad, miny - pad, maxx + pad, maxy + pad);
    // Project all four corners — a plan view can be rotated about Z, so the
    // screen footprint isn't axis-aligned and the two diagonal corners alone
    // wouldn't bound it.
    let (mut sx0, mut sy0, mut sx1, mut sy1) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
    for (cx, cy) in [(minx, miny), (maxx, miny), (maxx, maxy), (minx, maxy)] {
        let s = world_to_screen(glam::DVec3::new(cx, cy, 0.0), view_rot, eye, bounds);
        // A corner behind the eye has no bounded footprint, so nothing is rejected.
        if !s.x.is_finite() || !s.y.is_finite() {
            return false;
        }
        sx0 = sx0.min(s.x);
        sx1 = sx1.max(s.x);
        sy0 = sy0.min(s.y);
        sy1 = sy1.max(s.y);
    }
    cursor.x < sx0 - tol || cursor.x > sx1 + tol || cursor.y < sy0 - tol || cursor.y > sy1 + tol
}

/// Depth of the first triangle in `tris` whose screen projection contains
/// `cursor`, as the mean NDC z of its corners; `None` when none do.
///
/// `tris` is a flat vertex list, 3 per triangle, and `tris_low` its
/// double-single residual — empty meaning an all-zero low half, per the
/// [`WireModel`] contract.
fn tris_hit_depth(
    cursor: Point,
    tris: &[[f32; 3]],
    tris_low: &[[f32; 3]],
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<f32> {
    tris_pairs_hit_depth(
        cursor,
        tris.len(),
        |k| Some((tris[k], tris_low.get(k).copied().unwrap_or([0.0; 3]))),
        view_rot,
        eye,
        bounds,
    )
}

/// [`tris_hit_depth`] over a candidate wire's fill or pick triangles, read through its view.
fn wire_tris_hit_depth(
    cursor: Point,
    wire: &CandidateWire,
    pick_only: bool,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<f32> {
    let count = if pick_only {
        wire.pick_count()
    } else {
        wire.fill_count()
    };
    tris_pairs_hit_depth(
        cursor,
        count,
        |k| {
            if pick_only {
                wire.pick_pair(k)
            } else {
                wire.fill_pair(k)
            }
        },
        view_rot,
        eye,
        bounds,
    )
}

/// The triangle walk of [`tris_hit_depth`]: `count` vertices, each read as a double-single pair.
fn tris_pairs_hit_depth(
    cursor: Point,
    count: usize,
    pair: impl Fn(usize) -> Option<([f32; 3], [f32; 3])>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<f32> {
    let mut t = 0;
    while t + 2 < count {
        let mut sp = [Point::ORIGIN; 3];
        let mut depth = 0.0f32;
        for j in 0..3 {
            let k = t + j;
            let (hi, lo) = pair(k)?;
            let world = glam::DVec3::new(
                hi[0] as f64 + lo[0] as f64,
                hi[1] as f64 + lo[1] as f64,
                hi[2] as f64 + lo[2] as f64,
            );
            let ndc = view_rot.project_point3((world - eye).as_vec3());
            sp[j] = Point::new(
                (ndc.x + 1.0) * 0.5 * bounds.width,
                (1.0 - ndc.y) * 0.5 * bounds.height,
            );
            depth += ndc.z;
        }
        t += 3;
        if point_in_polygon(cursor, &sp) {
            return Some(depth / 3.0);
        }
    }
    None
}

fn triangle_ref_hit_depth(
    cursor: Point,
    wire: &CandidateWire,
    start: usize,
    pick_only: bool,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<f32> {
    let count = if pick_only {
        wire.pick_count()
    } else {
        wire.fill_count()
    };
    if start + 3 > count {
        return None;
    }
    let mut tri = [[0.0; 3]; 3];
    let mut tri_low = [[0.0; 3]; 3];
    for corner in 0..3 {
        let (high, low) = if pick_only {
            wire.pick_pair(start + corner)?
        } else {
            wire.fill_pair(start + corner)?
        };
        tri[corner] = high;
        tri_low[corner] = low;
    }
    tris_hit_depth(cursor, &tri, &tri_low, view_rot, eye, bounds)
}

/// Screen-space area of the smallest SDF glyph quad containing `cursor`.
///
/// Block expansion batches same-style text runs into one [`WireModel`], so the
/// wire AABB is the union of every run and may span large empty gaps (notably
/// for XREFs). Glyph vertices retain the exact six-vertex quad boundaries after
/// batching, letting picking stay tight without splitting the GPU batch.
fn text_quad_hit_area(
    cursor: Point,
    verts: &[crate::scene::pipeline::text_gpu::TextVertex],
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<f32> {
    let mut best = f32::MAX;
    for quad in verts.chunks_exact(6) {
        // push_glyph_vertices emits BL, BR, TR, BL, TR, TL.
        let mut screen = [Point::ORIGIN; 4];
        for (dst, src) in screen.iter_mut().zip([0usize, 1, 2, 5]) {
            let v = quad[src];
            let world = glam::DVec3::new(
                v.pos[0] as f64 + v.pos_low[0] as f64,
                v.pos[1] as f64 + v.pos_low[1] as f64,
                v.pos[2] as f64 + v.pos_low[2] as f64,
            );
            *dst = world_to_screen(world, view_rot, eye, bounds);
        }
        // A glyph with a corner behind the eye is not drawn whole; it is not picked.
        if screen.iter().any(|p| !p.x.is_finite() || !p.y.is_finite()) {
            continue;
        }
        if point_in_polygon(cursor, &screen) {
            let (mut min_x, mut min_y, mut max_x, mut max_y) =
                (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
            for p in screen {
                min_x = min_x.min(p.x);
                min_y = min_y.min(p.y);
                max_x = max_x.max(p.x);
                max_y = max_y.max(p.y);
            }
            best = best.min((max_x - min_x) * (max_y - min_y));
        }
    }
    (best < f32::MAX).then_some(best)
}

// ── Single-click hit test ─────────────────────────────────────────────────

/// Return the `name` of the closest wire whose screen-space segments pass
/// within that wire's [`pick_tolerance_px`] of `cursor`.
///
/// Returns `None` when no wire is close enough.
pub fn click_hit<'a, W: WireSource + ?Sized>(
    cursor: Point,
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    lw_display: bool,
    base_radius_px: f32,
    draw_depth: &HashMap<u64, [f32; 2]>,
    picks: Option<&ScreenPicks<'_>>,
) -> Option<&'a str> {
    // Coincident edges (a rectangle side on an xline) sit at the same pixel
    // distance give or take float noise; within this band the front-most
    // entity in draw order wins instead of whichever was measured first. (#1439)
    const TIE_PX: f32 = 0.5;
    let front = |name: &str| {
        crate::scene::Scene::handle_from_wire_name(name)
            .and_then(|handle| draw_depth.get(&handle.value()))
            .map_or(f32::MIN, |depth| depth[0])
    };
    let beats = |d: f32, name: &str, best_dist: f32, best: Option<&str>| {
        if (d - best_dist).abs() > TIE_PX {
            return d < best_dist;
        }
        let (mine, theirs) = (front(name), best.map_or(f32::MIN, front));
        mine > theirs || (mine == theirs && d < best_dist)
    };
    // A click outside the pane rectangle (e.g. on the paper around a floating
    // viewport) must not reach geometry scissored out of the viewport.
    if cursor.x < 0.0 || cursor.x > bounds.width || cursor.y < 0.0 || cursor.y > bounds.height {
        return None;
    }
    // Each wire brings its own threshold now (a heavy line catches over its full
    // rendered width), so the running best can't double as the cut-off.
    let mut best_dist = f32::MAX;
    let mut best: Option<&str> = None;

    for wire in wires.iter().filter(|wire| wire.point_marker().is_some()) {
        let tolerance = pick_tolerance_px(&wire, lw_display, base_radius_px);
        let mut previous = None;
        for (index, (point, _)) in wire.point_pairs().enumerate() {
            if !point[0].is_finite() {
                previous = None;
                continue;
            }
            let screen = world_to_screen(
                wire_point_world(&wire, index, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            if let Some(start) = previous {
                let distance = dist_point_to_segment(cursor, start, screen);
                if distance < tolerance && beats(distance, wire.source_name(), best_dist, best) {
                    best_dist = distance;
                    best = Some(wire.source_name());
                }
            }
            previous = Some(screen);
        }
    }

    // A wire with an exact curve is judged by its distance to that curve, not
    // by its chords; the tessellated stroke passes below leave it alone.
    let mut decided: HashSet<&str> = HashSet::default();
    if let Some(picks) = picks {
        for wire in wires.iter() {
            if wire.metadata().snap_only || wire.point_marker().is_some() {
                continue;
            }
            let Some(distance) = picks.click_distance(&wire, cursor) else {
                continue;
            };
            decided.insert(wire.source_name());
            let distance = distance as f32;
            if distance < pick_tolerance_px(&wire, lw_display, base_radius_px)
                && beats(distance, wire.source_name(), best_dist, best)
            {
                best_dist = distance;
                best = Some(wire.source_name());
            }
        }
    }

    // World z only shifts the *screen* x/y when the view is tilted (orbit /
    // perspective). In the flat top-down ortho view — the case where hover lag
    // on large drawings actually bites — a wire's screen position depends only
    // on its world x/y, so its world-space AABB projects exactly and we can
    // reject wires nowhere near the cursor without projecting any of their
    // points (the dominant per-move cost on 100 k-wire drawings).
    let z_flat = view_rot.z_axis.x.abs() < 1e-9 && view_rot.z_axis.y.abs() < 1e-9;

    if let Some(segments) = wires.segments() {
        // The interaction index already narrowed long/batched wires to segments
        // touching the cursor aperture. Hover and click therefore project only
        // those local edges, not every point of every candidate wire.
        for segment in segments {
            let Some(wire) = wires.source_wire(segment.wire) else {
                continue;
            };
            if wire.metadata().snap_only || decided.contains(wire.source_name()) {
                continue;
            }
            if wire.point_marker().is_some() {
                continue;
            }
            let start = segment.start as usize;
            if start + 1 >= wire.point_count() {
                continue;
            }
            let p0 = world_to_screen(
                wire_point_world(&wire, start, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let p1 = world_to_screen(
                wire_point_world(&wire, start + 1, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let d = dist_point_to_segment(cursor, p0, p1);
            if d < pick_tolerance_px(&wire, lw_display, base_radius_px)
                && beats(d, wire.source_name(), best_dist, best)
            {
                best_dist = d;
                best = Some(wire.source_name());
            }
        }
    } else {
        // Q: lazy projection — no Vec allocation per wire; NaN resets the segment chain.
        for wire in wires.iter() {
            if wire.metadata().snap_only || decided.contains(wire.source_name()) {
                continue;
            }
            if wire.point_marker().is_some() {
                continue;
            }
            let tol = pick_tolerance_px(&wire, lw_display, base_radius_px);
            // Cheap AABB pre-reject (flat view only; never for the unbounded
            // sentinel used by previews / greeked text).
            if z_flat
                && wire.point_marker().is_none()
                && wire.aabb() != WireModel::UNBOUNDED_AABB
                && aabb_rejects(wire.aabb(), cursor, tol, view_rot, eye, bounds)
            {
                continue;
            }
            let mut prev: Option<Point> = None;
            for (i, ([px, _, _], _)) in wire.point_pairs().enumerate() {
                if px.is_nan() {
                    prev = None;
                    continue;
                }
                let cur = world_to_screen(
                    wire_point_world(&wire, i, view_rot, eye),
                    view_rot,
                    eye,
                    bounds,
                );
                if let Some(p0) = prev {
                    let d = dist_point_to_segment(cursor, p0, cur);
                    if d < tol && beats(d, wire.source_name(), best_dist, best) {
                        best_dist = d;
                        best = Some(wire.source_name());
                    }
                }
                prev = Some(cur);
            }
        }
    }

    if best.is_some() {
        return best;
    }

    // No edge close enough. Mesh entities (PolyfaceMesh / PolygonMesh / SubD
    // Mesh) carry their shaded faces as `fill_tris`; test those so a mesh is
    // selectable by clicking its surface — not only its thin edges — the way a
    // 3D solid is. Same projected-triangle containment as `mesh_click_hit`,
    // front-most wins.
    let mut best_fill: Option<(f32, &str)> = None;
    if let Some(triangles) = wires.fill_triangles() {
        for triangle in triangles {
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if let Some(depth) = triangle_ref_hit_depth(
                cursor,
                &wire,
                triangle.start as usize,
                false,
                view_rot,
                eye,
                bounds,
            ) {
                if best_fill.is_none_or(|(best, _)| depth < best) {
                    best_fill = Some((depth, wire.source_name()));
                }
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.fill_count() == 0 {
                continue;
            }
            if let Some(depth) = wire_tris_hit_depth(cursor, &wire, false, view_rot, eye, bounds) {
                if best_fill.is_none_or(|(best, _)| depth < best) {
                    best_fill = Some((depth, wire.source_name()));
                }
            }
        }
    }
    if let Some((_, n)) = best_fill {
        return Some(n);
    }

    // No fill of this wire's own either. `pick_tris` closes the surfaces that
    // `points` only bounds: a thickness wall (drawn as four edges with nothing
    // between them) and a wide polyline's band (drawn, but by the hatch
    // pipeline, so no fill hangs off this wire). Without them the cursor falls
    // through what plainly reads as solid. Front-most wins.
    //
    // Ranked below `fill_tris` because that geometry is this wire's own drawn
    // surface — where the two overlap, the nearer thing to the eye is decided
    // by depth, but a wire that has a real fill should win on it first.
    let mut best_wall: Option<(f32, &str)> = None;
    if let Some(triangles) = wires.pick_triangles() {
        for triangle in triangles {
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if let Some(depth) = triangle_ref_hit_depth(
                cursor,
                &wire,
                triangle.start as usize,
                true,
                view_rot,
                eye,
                bounds,
            ) {
                if best_wall.is_none_or(|(best, _)| depth < best) {
                    best_wall = Some((depth, wire.source_name()));
                }
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.pick_count() == 0 {
                continue;
            }
            // This runs on every hover that misses everything else — the common case
            // over empty space — and a wall is two triangles per base segment, so an
            // extruded circle alone is ~128 of them. Reject on the box first.
            if z_flat
                && wire.aabb() != WireModel::UNBOUNDED_AABB
                && aabb_rejects(wire.aabb(), cursor, 0.0, view_rot, eye, bounds)
            {
                continue;
            }
            if let Some(depth) = wire_tris_hit_depth(cursor, &wire, true, view_rot, eye, bounds) {
                if best_wall.is_none_or(|(best, _)| depth < best) {
                    best_wall = Some((depth, wire.source_name()));
                }
            }
        }
    }
    if let Some((_, n)) = best_wall {
        return Some(n);
    }

    // SDF text renders as glyph quads, not strokes. Test those exact quads:
    // block expansion may batch distant same-style text runs into one wire,
    // whose union AABB includes empty space between them (#438). Lowest
    // priority — real edges and fills above always win.
    let mut best_area = f32::MAX;
    let mut best_box: Option<&str> = None;
    if let Some(glyphs) = wires.glyphs() {
        for glyph in glyphs {
            let Some(wire) = wires.source_wire(glyph.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            let start = glyph.start as usize;
            let verts = wire.text_verts();
            let Some(vertices) = verts.get(start..start + 6) else {
                continue;
            };
            if let Some(area) = text_quad_hit_area(cursor, vertices, view_rot, eye, bounds) {
                if area < best_area {
                    best_area = area;
                    best_box = Some(wire.source_name());
                }
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.text_vertex_count() == 0 {
                continue;
            }
            let verts = wire.text_verts();
            if let Some(area) = text_quad_hit_area(cursor, &verts, view_rot, eye, bounds) {
                if area < best_area {
                    best_area = area;
                    best_box = Some(wire.source_name());
                }
            }
        }
    }
    best_box
}

/// Like `click_hit` but returns every wire within the click threshold,
/// nearest first. Used by selection cycling to step through overlapping
/// objects under the cursor.
pub fn click_hits_all<'a, W: WireSource + ?Sized>(
    cursor: Point,
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    lw_display: bool,
    base_radius_px: f32,
    picks: Option<&ScreenPicks<'_>>,
) -> Vec<&'a str> {
    if cursor.x < 0.0 || cursor.x > bounds.width || cursor.y < 0.0 || cursor.y > bounds.height {
        return Vec::new();
    }
    let mut hits: Vec<(f32, &str)> = Vec::new();
    let mut marker_hits: HashMap<&str, f32> = HashMap::default();
    for wire in wires.iter().filter(|wire| wire.point_marker().is_some()) {
        let tolerance = pick_tolerance_px(&wire, lw_display, base_radius_px);
        let mut previous = None;
        for (index, (point, _)) in wire.point_pairs().enumerate() {
            if !point[0].is_finite() {
                previous = None;
                continue;
            }
            let screen = world_to_screen(
                wire_point_world(&wire, index, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            if let Some(start) = previous {
                let distance = dist_point_to_segment(cursor, start, screen);
                if distance < tolerance {
                    marker_hits
                        .entry(wire.source_name())
                        .and_modify(|best| *best = best.min(distance))
                        .or_insert(distance);
                }
            }
            previous = Some(screen);
        }
    }
    hits.extend(marker_hits.into_iter().map(|(name, distance)| (distance, name)));
    // Wires with an exact curve are measured to it, as `click_hit` measures them.
    let mut decided: HashSet<&str> = HashSet::default();
    if let Some(picks) = picks {
        for wire in wires.iter() {
            if wire.metadata().snap_only || wire.point_marker().is_some() {
                continue;
            }
            let Some(distance) = picks.click_distance(&wire, cursor) else {
                continue;
            };
            decided.insert(wire.source_name());
            let distance = distance as f32;
            if distance < pick_tolerance_px(&wire, lw_display, base_radius_px) {
                hits.push((distance, wire.source_name()));
            }
        }
    }
    if let Some(segments) = wires.segments() {
        let mut best_by_wire: HashMap<u32, f32> = HashMap::default();
        for segment in segments {
            let Some(wire) = wires.source_wire(segment.wire) else {
                continue;
            };
            if wire.metadata().snap_only || decided.contains(wire.source_name()) {
                continue;
            }
            if wire.point_marker().is_some() {
                continue;
            }
            let start = segment.start as usize;
            if start + 1 >= wire.point_count() {
                continue;
            }
            let p0 = world_to_screen(
                wire_point_world(&wire, start, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let p1 = world_to_screen(
                wire_point_world(&wire, start + 1, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let d = dist_point_to_segment(cursor, p0, p1);
            if d < pick_tolerance_px(&wire, lw_display, base_radius_px) {
                best_by_wire
                    .entry(segment.wire)
                    .and_modify(|best| *best = best.min(d))
                    .or_insert(d);
            }
        }
        hits.extend(best_by_wire.into_iter().filter_map(|(wire_idx, distance)| {
            wires
                .source_wire(wire_idx)
                .map(|wire| (distance, wire.source_name()))
        }));
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only || decided.contains(wire.source_name()) {
                continue;
            }
            if wire.point_marker().is_some() {
                continue;
            }
            let tol = pick_tolerance_px(&wire, lw_display, base_radius_px);
            let mut prev: Option<Point> = None;
            let mut best_for_wire = tol;
            let mut hit = false;
            for (i, ([px, _, _], _)) in wire.point_pairs().enumerate() {
                if px.is_nan() {
                    prev = None;
                    continue;
                }
                let cur = world_to_screen(
                    wire_point_world(&wire, i, view_rot, eye),
                    view_rot,
                    eye,
                    bounds,
                );
                if let Some(p0) = prev {
                    let d = dist_point_to_segment(cursor, p0, cur);
                    if d < best_for_wire {
                        best_for_wire = d;
                        hit = true;
                    }
                }
                prev = Some(cur);
            }
            if hit {
                hits.push((best_for_wire, wire.source_name()));
            }
        }
    }
    // Filled mesh faces join the cycle too, matching `click_hit`. Ranked at
    // threshold distance because face depth is not comparable to edge distance.
    if let Some(triangles) = wires.fill_triangles() {
        let mut matched: HashSet<u32> = HashSet::default();
        for triangle in triangles {
            if matched.contains(&triangle.wire) {
                continue;
            }
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if hits.iter().any(|&(_, name)| name == wire.source_name()) {
                matched.insert(triangle.wire);
                continue;
            }
            if triangle_ref_hit_depth(
                cursor,
                &wire,
                triangle.start as usize,
                false,
                view_rot,
                eye,
                bounds,
            )
            .is_some()
            {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
                matched.insert(triangle.wire);
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.fill_count() == 0 || hits.iter().any(|&(_, name)| name == wire.source_name()) {
                continue;
            }
            if wire_tris_hit_depth(cursor, &wire, false, view_rot, eye, bounds).is_some()
            {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
            }
        }
    }

    // Thickness walls join the cycle so an extruded entity picked on its wall
    // can be stepped past to whatever sits behind it. Ranked at the threshold,
    // below every proximity hit — same convention the text boxes below use.
    //
    // A wall's own edges live on the same wire, so skip any wire the loop above
    // already caught: cycling must not offer one entity twice.
    if let Some(triangles) = wires.pick_triangles() {
        let mut matched: HashSet<u32> = HashSet::default();
        for triangle in triangles {
            if matched.contains(&triangle.wire) {
                continue;
            }
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if hits.iter().any(|&(_, name)| name == wire.source_name()) {
                matched.insert(triangle.wire);
                continue;
            }
            if triangle_ref_hit_depth(
                cursor,
                &wire,
                triangle.start as usize,
                true,
                view_rot,
                eye,
                bounds,
            )
            .is_some()
            {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
                matched.insert(triangle.wire);
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.pick_count() == 0 || hits.iter().any(|&(_, name)| name == wire.source_name()) {
                continue;
            }
            if wire_tris_hit_depth(cursor, &wire, true, view_rot, eye, bounds).is_some()
            {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
            }
        }
    }
    // SDF text: use the same exact glyph-quad test as `click_hit`; a batched
    // text wire's union AABB may cover empty space between distant runs (#438).
    // Ranked after real geometry (distance = the click threshold).
    if let Some(glyphs) = wires.glyphs() {
        let mut matched: HashSet<u32> = HashSet::default();
        for glyph in glyphs {
            if matched.contains(&glyph.wire) {
                continue;
            }
            let Some(wire) = wires.source_wire(glyph.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if hits.iter().any(|&(_, name)| name == wire.source_name()) {
                matched.insert(glyph.wire);
                continue;
            }
            let start = glyph.start as usize;
            let verts = wire.text_verts();
            let Some(vertices) = verts.get(start..start + 6) else {
                continue;
            };
            if text_quad_hit_area(cursor, vertices, view_rot, eye, bounds).is_some() {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
                matched.insert(glyph.wire);
            }
        }
    } else {
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            if wire.text_vertex_count() == 0 || hits.iter().any(|&(_, name)| name == wire.source_name()) {
                continue;
            }
            if text_quad_hit_area(cursor, &wire.text_verts(), view_rot, eye, bounds).is_some() {
                hits.push((base_radius_px.max(1.0), wire.source_name()));
            }
        }
    }
    // An entity is listed once, at its nearest distance: a bulged polyline is
    // several wires under one name (PK1-006).
    let mut nearest: HashMap<&str, f32> = HashMap::default();
    for (distance, name) in hits {
        nearest
            .entry(name)
            .and_modify(|best| *best = best.min(distance))
            .or_insert(distance);
    }
    let mut hits: Vec<(f32, &str)> = nearest.into_iter().map(|(name, d)| (d, name)).collect();
    hits.sort_by(|a, b| {
        a.0.partial_cmp(&b.0)
            .unwrap_or(std::cmp::Ordering::Equal)
            .then_with(|| a.1.cmp(b.1))
    });
    hits.into_iter().map(|(_, name)| name).collect()
}

type MeshPickItem<'a> = (
    Handle,
    &'a MeshModel,
    Option<codec::types::Transform>,
    [f64; 6],
);

type MeshEdgePickItem<'a> = (
    Handle,
    &'a [[f32; 3]],
    &'a [[f32; 3]],
    Option<codec::types::Transform>,
);

/// Return the closest solid whose actual B-rep feature edge passes through the
/// cursor aperture. Normal selection uses this path so a shaded body's broad
/// triangle faces do not turn its entire interior into a pick target. Commands
/// that deliberately acquire a face continue to use [`mesh_click_hit`].
pub(crate) fn mesh_edge_click_hit<'a>(
    cursor: Point,
    meshes: impl Iterator<Item = MeshEdgePickItem<'a>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    tolerance_px: f32,
) -> Option<Handle> {
    if cursor.x < 0.0
        || cursor.x > bounds.width
        || cursor.y < 0.0
        || cursor.y > bounds.height
    {
        return None;
    }
    let tolerance = tolerance_px.max(1.0);
    let mut best: Option<(f32, f32, Handle)> = None;
    for (handle, edges, edges_low, transform) in meshes {
        if edges.len() < 2 {
            continue;
        }
        let model = transform.map(codec_transform_matrix);
        if model.is_some_and(|matrix| {
            !matrix.is_finite() || matrix.determinant().abs() <= 1e-18
        }) {
            continue;
        }
        for pair_start in (0..edges.len() - 1).step_by(2) {
            let world_point = |index: usize| {
                let hi = edges[index];
                let low = edges_low.get(index).copied().unwrap_or([0.0; 3]);
                let local = glam::DVec3::new(
                    hi[0] as f64 + low[0] as f64,
                    hi[1] as f64 + low[1] as f64,
                    hi[2] as f64 + low[2] as f64,
                );
                model.map_or(local, |matrix| matrix.transform_point3(local))
            };
            let first = world_point(pair_start);
            let second = world_point(pair_start + 1);
            if !first.is_finite() || !second.is_finite() {
                continue;
            }
            let first_ndc = view_rot.project_point3((first - eye).as_vec3());
            let second_ndc = view_rot.project_point3((second - eye).as_vec3());
            if !first_ndc.is_finite() || !second_ndc.is_finite() {
                continue;
            }
            let to_screen = |point: glam::Vec3| {
                Point::new(
                    (point.x + 1.0) * 0.5 * bounds.width,
                    (1.0 - point.y) * 0.5 * bounds.height,
                )
            };
            let distance = dist_point_to_segment(
                cursor,
                to_screen(first_ndc),
                to_screen(second_ndc),
            );
            if distance > tolerance {
                continue;
            }
            let depth = (first_ndc.z + second_ndc.z) * 0.5;
            let replace = best.is_none_or(|(best_distance, best_depth, _)| {
                distance + 1e-4 < best_distance
                    || ((distance - best_distance).abs() <= 1e-4 && depth < best_depth)
            });
            if replace {
                best = Some((distance, depth, handle));
            }
        }
    }
    best.map(|(_, _, handle)| handle)
}

pub(crate) fn mesh_click_hit<'a>(
    cursor: Point,
    meshes: impl Iterator<Item = MeshPickItem<'a>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<Handle> {
    mesh_click_result(cursor, meshes, view_rot, eye, bounds).map(|(_, handle, _)| handle)
}

pub(crate) fn mesh_click_point<'a>(
    cursor: Point,
    meshes: impl Iterator<Item = MeshPickItem<'a>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<glam::DVec3> {
    mesh_click_result(cursor, meshes, view_rot, eye, bounds).map(|(_, _, point)| point)
}

/// The nearest mesh under the cursor and where the pick ray meets it.
pub(crate) fn mesh_click_handle_point<'a>(
    cursor: Point,
    meshes: impl Iterator<Item = MeshPickItem<'a>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<(Handle, glam::DVec3)> {
    mesh_click_result(cursor, meshes, view_rot, eye, bounds).map(|(_, handle, point)| (handle, point))
}

fn mesh_click_result<'a>(
    cursor: Point,
    meshes: impl Iterator<Item = MeshPickItem<'a>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<(f64, Handle, glam::DVec3)> {
    let profile = crate::perf::enabled().then(iced::time::Instant::now);
    let mut set_count = 0usize;
    let mut bound_hits = 0usize;
    let mut exact_triangles = 0usize;
    let ndc = glam::Vec3::new(
        cursor.x / bounds.width * 2.0 - 1.0,
        1.0 - cursor.y / bounds.height * 2.0,
        0.0,
    );
    let inverse_view = view_rot.inverse();
    let near = eye + inverse_view.project_point3(ndc).as_dvec3();
    let far = eye
        + inverse_view
            .project_point3(glam::Vec3::new(ndc.x, ndc.y, 1.0))
            .as_dvec3();
    let world_direction = (far - near).normalize_or_zero();
    if !near.is_finite() || !world_direction.is_finite() || world_direction.length_squared() < 1e-18
    {
        return None;
    }
    let mut best: Option<(f64, Handle, glam::DVec3)> = None;
    for (handle, mesh, transform, aabb) in meshes {
        set_count += 1;
        let Some((near_t, _)) = ray_aabb(near, world_direction, aabb) else {
            continue;
        };
        bound_hits += 1;
        exact_triangles += mesh.indices.len() / 3;
        if best.is_some_and(|(distance, _, _)| near_t > distance) {
            continue;
        }
        let model = transform.map(codec_transform_matrix);
        let (origin, direction) = if let Some(model) = model {
            if !model.is_finite() || model.determinant().abs() <= 1e-18 {
                continue;
            }
            let inverse = model.inverse();
            let origin = inverse.transform_point3(near);
            let direction = inverse.transform_vector3(world_direction).normalize_or_zero();
            (origin, direction)
        } else {
            (near, world_direction)
        };
        if direction.length_squared() < 1e-18 {
            continue;
        }
        let local_t = mesh
            .indices
            .chunks_exact(3)
            .filter_map(|triangle| {
                ray_triangle(
                    origin,
                    direction,
                    mesh_vert(
                        mesh.verts[triangle[0] as usize],
                        &mesh.verts_low,
                        triangle[0] as usize,
                    ),
                    mesh_vert(
                        mesh.verts[triangle[1] as usize],
                        &mesh.verts_low,
                        triangle[1] as usize,
                    ),
                    mesh_vert(
                        mesh.verts[triangle[2] as usize],
                        &mesh.verts_low,
                        triangle[2] as usize,
                    ),
                )
            })
            .min_by(f64::total_cmp);
        if let Some(local_t) = local_t {
            let local_hit = origin + direction * local_t;
            let world_hit = model.map_or(local_hit, |model| model.transform_point3(local_hit));
            let distance = (world_hit - near).dot(world_direction);
            if distance >= 0.0 && best.is_none_or(|(current, _, _)| distance < current) {
                best = Some((distance, handle, world_hit));
            }
        }
    }
    if let Some(started) = profile {
        crate::perf_record!(
            "[perf] mesh-ray {:>7.1}ms sets={} bounds={} source_triangles={}",
            started.elapsed().as_secs_f64() * 1000.0,
            set_count,
            bound_hits,
            exact_triangles,
        );
    }
    best
}

fn codec_transform_matrix(transform: codec::types::Transform) -> glam::DMat4 {
    let matrix = transform.matrix.m;
    glam::DMat4::from_cols_array(&[
        matrix[0][0], matrix[1][0], matrix[2][0], matrix[3][0],
        matrix[0][1], matrix[1][1], matrix[2][1], matrix[3][1],
        matrix[0][2], matrix[1][2], matrix[2][2], matrix[3][2],
        matrix[0][3], matrix[1][3], matrix[2][3], matrix[3][3],
    ])
}

fn ray_aabb(origin: glam::DVec3, direction: glam::DVec3, aabb: [f64; 6]) -> Option<(f64, f64)> {
    let mut near = 0.0_f64;
    let mut far = f64::INFINITY;
    for axis in 0..3 {
        let origin = origin[axis];
        let direction = direction[axis];
        if direction.abs() <= 1e-18 {
            if origin < aabb[axis] || origin > aabb[axis + 3] {
                return None;
            }
            continue;
        }
        let first = (aabb[axis] - origin) / direction;
        let second = (aabb[axis + 3] - origin) / direction;
        near = near.max(first.min(second));
        far = far.min(first.max(second));
        if far < near {
            return None;
        }
    }
    Some((near, far))
}

fn ray_triangle(
    origin: glam::DVec3,
    direction: glam::DVec3,
    a: glam::DVec3,
    b: glam::DVec3,
    c: glam::DVec3,
) -> Option<f64> {
    let edge1 = b - a;
    let edge2 = c - a;
    let cross = direction.cross(edge2);
    let determinant = edge1.dot(cross);
    if determinant.abs() <= 1e-12 {
        return None;
    }
    let inverse = determinant.recip();
    let offset = origin - a;
    let u = offset.dot(cross) * inverse;
    if !(0.0..=1.0).contains(&u) {
        return None;
    }
    let q = offset.cross(edge1);
    let v = direction.dot(q) * inverse;
    if v < 0.0 || u + v > 1.0 {
        return None;
    }
    let distance = edge2.dot(q) * inverse;
    (distance >= 0.0).then_some(distance)
}

/// Reconstruct a mesh vertex's absolute f64 position from its high/low pair —
/// without the low residual the f32 high alone is ~0.5 m off at UTM scale and
/// box / lasso / face selection lands on the wrong place.
#[inline]
fn mesh_vert(
    hi: [f32; 3],
    low: &[[f32; 3]],
    i: usize,
) -> glam::DVec3 {
    let l = low.get(i).copied().unwrap_or([0.0; 3]);
    glam::DVec3::new(
        hi[0] as f64 + l[0] as f64,
        hi[1] as f64 + l[1] as f64,
        hi[2] as f64 + l[2] as f64,
    )
}

/// Project a mesh's vertices to screen space.
fn project_mesh_verts(
    mesh: &MeshModel,
    transform: Option<codec::types::Transform>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<Point> {
    mesh.verts
        .iter()
        .enumerate()
        .map(|(i, &w)| {
            let point = mesh_vert(w, &mesh.verts_low, i);
            let point = transform.map_or(point, |transform| {
                let point = transform.apply(codec::types::Vector3::new(point.x, point.y, point.z));
                glam::DVec3::new(point.x, point.y, point.z)
            });
            let ndc = view_rot.project_point3((point - eye).as_vec3());
            Point::new(
                (ndc.x + 1.0) * 0.5 * bounds.width,
                (1.0 - ndc.y) * 0.5 * bounds.height,
            )
        })
        .collect()
}

/// True when any of `mesh`'s projected triangles contains one of `pts`
/// (used so a crossing box / lasso entirely inside a solid still selects it).
fn mesh_covers_any(proj: &[Point], indices: &[u32], pts: &[Point]) -> bool {
    let mut t = 0;
    while t + 2 < indices.len() {
        let tri = [
            proj[indices[t] as usize],
            proj[indices[t + 1] as usize],
            proj[indices[t + 2] as usize],
        ];
        t += 3;
        if pts.iter().any(|p| point_in_polygon(*p, &tri)) {
            return true;
        }
    }
    false
}

/// Whether any projected triangle edge crosses a segment of the closed `outline`.
/// A thin window can cross a smooth solid between its vertices, so the vertices
/// and corners alone do not decide a crossing (PK1-015).
fn mesh_edges_cross(proj: &[Point], indices: &[u32], outline: &[Point]) -> bool {
    let n = outline.len();
    let mut t = 0;
    while t + 2 < indices.len() {
        let tri = [
            proj[indices[t] as usize],
            proj[indices[t + 1] as usize],
            proj[indices[t + 2] as usize],
        ];
        t += 3;
        for k in 0..3 {
            let (a, b) = (tri[k], tri[(k + 1) % 3]);
            if (0..n).any(|j| segments_intersect(a, b, outline[j], outline[(j + 1) % n])) {
                return true;
            }
        }
    }
    false
}

/// Solid (mesh) handles caught by a rectangular selection box. Window mode
/// (`crossing == false`) needs every projected vertex inside the box;
/// crossing mode needs any vertex inside, or the box to sit inside the solid.
pub fn mesh_box_hit<'a>(
    a: Point,
    b: Point,
    crossing: bool,
    meshes: impl Iterator<
        Item = (
            Handle,
            &'a MeshModel,
            Option<codec::types::Transform>,
        ),
    >,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<Handle> {
    let (min_x, max_x) = (a.x.min(b.x), a.x.max(b.x));
    let (min_y, max_y) = (a.y.min(b.y), a.y.max(b.y));
    let in_box = |p: &Point| p.x >= min_x && p.x <= max_x && p.y >= min_y && p.y <= max_y;
    let corners = [
        Point::new(min_x, min_y),
        Point::new(max_x, min_y),
        Point::new(max_x, max_y),
        Point::new(min_x, max_y),
    ];
    let mut out = Vec::new();
    for (h, mesh, transform) in meshes {
        let proj = project_mesh_verts(mesh, transform, view_rot, eye, bounds);
        if proj.is_empty() {
            continue;
        }
        let hit = if crossing {
            proj.iter().any(in_box)
                || mesh_covers_any(&proj, &mesh.indices, &corners)
                || mesh_edges_cross(&proj, &mesh.indices, &corners)
        } else {
            proj.iter().all(in_box)
        };
        if hit {
            out.push(h);
        }
    }
    out
}

/// Solid (mesh) handles caught by a lasso polygon. Window mode needs every
/// projected vertex inside the lasso; crossing mode needs any vertex inside,
/// or the lasso to sit inside the solid.
pub fn mesh_poly_hit<'a>(
    poly: &[Point],
    crossing: bool,
    meshes: impl Iterator<
        Item = (
            Handle,
            &'a MeshModel,
            Option<codec::types::Transform>,
        ),
    >,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<Handle> {
    if poly.len() < 3 {
        return Vec::new();
    }
    let mut out = Vec::new();
    for (h, mesh, transform) in meshes {
        let proj = project_mesh_verts(mesh, transform, view_rot, eye, bounds);
        if proj.is_empty() {
            continue;
        }
        let hit = if crossing {
            proj.iter().any(|p| point_in_polygon(*p, poly))
                || mesh_covers_any(&proj, &mesh.indices, poly)
                || mesh_edges_cross(&proj, &mesh.indices, poly)
        } else {
            proj.iter().all(|p| point_in_polygon(*p, poly))
        };
        if hit {
            out.push(h);
        }
    }
    out
}

// ── Box / window selection ────────────────────────────────────────────────

fn projected_wire_triangle(
    wire: &CandidateWire,
    start: usize,
    pick_only: bool,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<[Point; 3]> {
    let count = if pick_only {
        wire.pick_count()
    } else {
        wire.fill_count()
    };
    if start + 3 > count {
        return None;
    }
    let mut corners = [glam::DVec3::ZERO; 3];
    for (offset, corner) in corners.iter_mut().enumerate() {
        let (high, low) = if pick_only {
            wire.pick_pair(start + offset)?
        } else {
            wire.fill_pair(start + offset)?
        };
        *corner = glam::DVec3::new(
            high[0] as f64 + low[0] as f64,
            high[1] as f64 + low[1] as f64,
            high[2] as f64 + low[2] as f64,
        );
    }
    Some(corners.map(|world| world_to_screen(world, view_rot, eye, bounds)))
}

fn projected_text_quad(
    wire: &CandidateWire,
    start: usize,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Option<[Point; 6]> {
    let verts = wire.text_verts();
    let vertices = verts.get(start..start + 6)?;
    Some(std::array::from_fn(|offset| {
        let vertex = vertices[offset];
        world_to_screen(
            glam::DVec3::new(
                vertex.pos[0] as f64 + vertex.pos_low[0] as f64,
                vertex.pos[1] as f64 + vertex.pos_low[1] as f64,
                vertex.pos[2] as f64 + vertex.pos_low[2] as f64,
            ),
            view_rot,
            eye,
            bounds,
        )
    }))
}

fn triangle_crosses_box(triangle: [Point; 3], corners: [Point; 4]) -> bool {
    let min_x = corners[0].x;
    let min_y = corners[0].y;
    let max_x = corners[2].x;
    let max_y = corners[2].y;
    let inside_box =
        |point: Point| point.x >= min_x && point.x <= max_x && point.y >= min_y && point.y <= max_y;
    triangle.iter().copied().any(inside_box)
        || corners
            .iter()
            .copied()
            .any(|corner| point_in_polygon(corner, &triangle))
        || (0..3).any(|tri_edge| {
            let a = triangle[tri_edge];
            let b = triangle[(tri_edge + 1) % 3];
            (0..4).any(|box_edge| {
                segments_intersect(a, b, corners[box_edge], corners[(box_edge + 1) % 4])
            })
        })
}

fn triangle_crosses_polygon(triangle: [Point; 3], poly: &[Point]) -> bool {
    triangle
        .iter()
        .copied()
        .any(|point| point_in_polygon(point, poly))
        || poly
            .iter()
            .copied()
            .any(|point| point_in_polygon(point, &triangle))
        || (0..3)
            .any(|edge| segment_crosses_polygon(triangle[edge], triangle[(edge + 1) % 3], poly))
}

/// Whether any fill or pick triangle of `wire` crosses the window, by the
/// predicate `crosses`. The indexed crossing paths test these triangles too, so
/// the tessellated crossing paths must, or the same window selects differently
/// below and above the index threshold.
fn wire_triangles_cross(
    wire: &CandidateWire,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    crosses: impl Fn([Point; 3]) -> bool,
) -> bool {
    [false, true].into_iter().any(|pick_only| {
        let count = if pick_only {
            wire.pick_count()
        } else {
            wire.fill_count()
        };
        (0..count).step_by(3).any(|start| {
            projected_wire_triangle(wire, start, pick_only, view_rot, eye, bounds)
                .is_some_and(|triangle| crosses(triangle))
        })
    })
}

fn indexed_box_crossing_hits<'a, W: WireSource + ?Sized>(
    wires: &'a W,
    corners: [Point; 4],
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::default();
    let inside = |point: Point| {
        point.x >= corners[0].x
            && point.x <= corners[2].x
            && point.y >= corners[0].y
            && point.y <= corners[2].y
    };
    let segment_hits = |a: Point, b: Point| {
        inside(a)
            || inside(b)
            || (0..4).any(|edge| segments_intersect(a, b, corners[edge], corners[(edge + 1) % 4]))
    };

    // One projection pair per segment, reading nothing but the wire, the view
    // and the box. Hoisted into a closure so the sequential and the parallel
    // path below run identical code.
    let hit_name = |segment: &SegmentRef| -> Option<&'a str> {
        let wire = wires.source_wire(segment.wire)?;
        if wire.metadata().snap_only {
            return None;
        }
        let start = segment.start as usize;
        if start + 1 >= wire.point_count() {
            return None;
        }
        let a = world_to_screen(
            wire_point_world(&wire, start, view_rot, eye),
            view_rot,
            eye,
            bounds,
        );
        let b = world_to_screen(
            wire_point_world(&wire, start + 1, view_rot, eye),
            view_rot,
            eye,
            bounds,
        );
        segment_hits(a, b).then_some(wire.source_name())
    };

    let mut wire_hit: Vec<bool> = Vec::new();
    fn mark(wire_hit: &mut Vec<bool>, wire: u32) {
        let index = wire as usize;
        if index >= wire_hit.len() {
            wire_hit.resize(index + 1, false);
        }
        wire_hit[index] = true;
    }
    fn already(wire_hit: &[bool], wire: u32) -> bool {
        wire_hit.get(wire as usize).copied().unwrap_or(false)
    }

    for segment in wires.segments().unwrap_or_default() {
        if already(&wire_hit, segment.wire) {
            continue;
        }
        if let Some(name) = hit_name(segment) {
            mark(&mut wire_hit, segment.wire);
            if seen.insert(name) {
                out.push(name);
            }
        }
    }
    for wire in wires.iter().filter(|wire| wire.point_marker().is_some()) {
        if !seen.contains(wire.source_name())
            && marker_segment_hit(&wire, view_rot, eye, bounds, |a, b| segment_hits(a, b))
            && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    for (triangles, pick_only) in [
        (wires.fill_triangles().unwrap_or_default(), false),
        (wires.pick_triangles().unwrap_or_default(), true),
    ] {
        for triangle in triangles {
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if already(&wire_hit, triangle.wire) {
                continue;
            }
            if projected_wire_triangle(
                &wire,
                triangle.start as usize,
                pick_only,
                view_rot,
                eye,
                bounds,
            )
            .is_some_and(|triangle| triangle_crosses_box(triangle, corners))
            {
                mark(&mut wire_hit, triangle.wire);
                if seen.insert(wire.source_name()) {
                    out.push(wire.source_name());
                }
            }
        }
    }
    for glyph in wires.glyphs().unwrap_or_default() {
        let Some(wire) = wires.source_wire(glyph.wire) else {
            continue;
        };
        if wire.metadata().snap_only {
            continue;
        }
        if already(&wire_hit, glyph.wire) {
            continue;
        }
        let Some(screen) =
            projected_text_quad(&wire, glyph.start as usize, view_rot, eye, bounds)
        else {
            continue;
        };
        if [0usize, 3].into_iter().any(|offset| {
            triangle_crosses_box(
                [screen[offset], screen[offset + 1], screen[offset + 2]],
                corners,
            )
        }) && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }

    // Degenerate point-only wires have no indexed segment or surface primitive.
    for wire in wires.iter() {
        if wire.metadata().snap_only {
            continue;
        }
        if wire.point_count() >= 2
            || wire.fill_count() > 0
            || wire.pick_count() > 0
            || wire.text_vertex_count() > 0
            || seen.contains(wire.source_name())
        {
            continue;
        }
        if wire.point_pairs().enumerate().any(|(index, (point, _))| {
            point[0].is_finite()
                && inside(world_to_screen(
                    wire_point_world(&wire, index, view_rot, eye),
                    view_rot,
                    eye,
                    bounds,
                ))
        }) && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    out
}

/// Wires the open polyline `fence` actually crosses.
///
/// The Fence selection mode draws a line through a drawing and takes whatever
/// it cuts. That is not the polygon test with `crossing` set: the polygon one
/// closes the point list back to its start and counts anything lying inside the
/// area that closure encloses, so a fence drawn past a group of objects would
/// sweep up everything behind it as well. Here the chain stays open and only a
/// real intersection counts. (#596)
pub fn poly_fence_hit<'a, W: WireSource + ?Sized>(
    fence: &[Point],
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    picks: Option<&ScreenPicks<'_>>,
) -> Vec<&'a str> {
    if fence.len() < 2 {
        return vec![];
    }
    // Exact curves decide what they can; the tessellation decides the rest.
    let exact = ExactAnswers::of(wires, picks, &Region::fence(fence));
    let mut out = exact.taken;
    out.extend(
        poly_fence_hit_tessellated(fence, wires, view_rot, eye, bounds)
            .into_iter()
            .filter(|name| !exact.decided.contains(name)),
    );
    out
}

/// The tessellated fence test. `fence` has at least two points.
fn poly_fence_hit_tessellated<'a, W: WireSource + ?Sized>(
    fence: &[Point],
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<&'a str> {
    let cuts = |a: Point, b: Point| {
        fence
            .windows(2)
            .any(|leg| segments_intersect(a, b, leg[0], leg[1]))
    };
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::default();
    // Indexed segments when the source has them (the same fast path the
    // polygon test uses), otherwise walk each wire's own points.
    if let Some(segments) = wires.segments() {
        for segment in segments {
            let Some(wire) = wires.source_wire(segment.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            let start = segment.start as usize;
            if start + 1 >= wire.point_count() || seen.contains(wire.source_name()) {
                continue;
            }
            let a = world_to_screen(
                wire_point_world(&wire, start, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let b = world_to_screen(
                wire_point_world(&wire, start + 1, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            if cuts(a, b) && seen.insert(wire.source_name()) {
                out.push(wire.source_name());
            }
        }
        for wire in wires.iter().filter(|wire| wire.point_marker().is_some()) {
            if !seen.contains(wire.source_name())
                && marker_segment_hit(&wire, view_rot, eye, bounds, |a, b| cuts(a, b))
                && seen.insert(wire.source_name())
            {
                out.push(wire.source_name());
            }
        }
        return out;
    }
    for wire in wires.iter() {
        if wire.metadata().snap_only {
            continue;
        }
        if wire.point_count() < 2 {
            continue;
        }
        let hit = (0..wire.point_count() - 1).any(|k| {
            let a = world_to_screen(
                wire_point_world(&wire, k, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            let b = world_to_screen(
                wire_point_world(&wire, k + 1, view_rot, eye),
                view_rot,
                eye,
                bounds,
            );
            cuts(a, b)
        });
        if hit && seen.insert(wire.source_name()) {
            out.push(wire.source_name());
        }
    }
    out
}

fn indexed_polygon_crossing_hits<'a, W: WireSource + ?Sized>(
    wires: &'a W,
    poly: &[Point],
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<&'a str> {
    let mut out = Vec::new();
    let mut seen: HashSet<&str> = HashSet::default();
    for segment in wires.segments().unwrap_or_default() {
        let Some(wire) = wires.source_wire(segment.wire) else {
            continue;
        };
        if wire.metadata().snap_only {
            continue;
        }
        let start = segment.start as usize;
        if start + 1 >= wire.point_count() {
            continue;
        }
        let a = world_to_screen(
            wire_point_world(&wire, start, view_rot, eye),
            view_rot,
            eye,
            bounds,
        );
        let b = world_to_screen(
            wire_point_world(&wire, start + 1, view_rot, eye),
            view_rot,
            eye,
            bounds,
        );
        if (point_in_polygon(a, poly)
            || point_in_polygon(b, poly)
            || segment_crosses_polygon(a, b, poly))
            && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    for wire in wires.iter().filter(|wire| wire.point_marker().is_some()) {
        if !seen.contains(wire.source_name())
            && marker_segment_hit(&wire, view_rot, eye, bounds, |a, b| {
                point_in_polygon(a, poly)
                    || point_in_polygon(b, poly)
                    || segment_crosses_polygon(a, b, poly)
            })
            && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    for (triangles, pick_only) in [
        (wires.fill_triangles().unwrap_or_default(), false),
        (wires.pick_triangles().unwrap_or_default(), true),
    ] {
        for triangle in triangles {
            let Some(wire) = wires.source_wire(triangle.wire) else {
                continue;
            };
            if wire.metadata().snap_only {
                continue;
            }
            if seen.contains(wire.source_name()) {
                continue;
            }
            if projected_wire_triangle(
                &wire,
                triangle.start as usize,
                pick_only,
                view_rot,
                eye,
                bounds,
            )
            .is_some_and(|triangle| triangle_crosses_polygon(triangle, poly))
                && seen.insert(wire.source_name())
            {
                out.push(wire.source_name());
            }
        }
    }
    for glyph in wires.glyphs().unwrap_or_default() {
        let Some(wire) = wires.source_wire(glyph.wire) else {
            continue;
        };
        if wire.metadata().snap_only {
            continue;
        }
        if seen.contains(wire.source_name()) {
            continue;
        }
        let Some(screen) =
            projected_text_quad(&wire, glyph.start as usize, view_rot, eye, bounds)
        else {
            continue;
        };
        if [0usize, 3].into_iter().any(|offset| {
            triangle_crosses_polygon(
                [screen[offset], screen[offset + 1], screen[offset + 2]],
                poly,
            )
        }) && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    for wire in wires.iter() {
        if wire.metadata().snap_only {
            continue;
        }
        if wire.point_count() >= 2
            || wire.fill_count() > 0
            || wire.pick_count() > 0
            || wire.text_vertex_count() > 0
            || seen.contains(wire.source_name())
        {
            continue;
        }
        if wire.point_pairs().enumerate().any(|(index, (point, _))| {
            point[0].is_finite()
                && point_in_polygon(
                    world_to_screen(
                        wire_point_world(&wire, index, view_rot, eye),
                        view_rot,
                        eye,
                        bounds,
                    ),
                    poly,
                )
        }) && seen.insert(wire.source_name())
        {
            out.push(wire.source_name());
        }
    }
    out
}

/// Return the names of wires selected by a completed rectangular selection box.
///
/// - **Window mode** (`crossing = false`, left→right drag):
///   ALL projected points must lie inside the box.
/// - **Crossing mode** (`crossing = true`, right→left drag):
///   ANY projected point inside the box, OR any wire segment crosses the box
///   boundary (so large entities like viewport frames are caught even when
///   no corner falls inside the selection rectangle).
pub fn box_hit<'a, W: WireSource + ?Sized>(
    corner_a: Point,
    corner_b: Point,
    crossing: bool,
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    picks: Option<&ScreenPicks<'_>>,
) -> Vec<&'a str> {
    // Clamp the selection box to the pane rectangle so it can't reach geometry
    // the GPU scissored out of a floating viewport (the hit-test wire set runs
    // past the visible rect). No-op in model space, where bounds is the canvas.
    let min = Point::new(corner_a.x.min(corner_b.x).max(0.0), corner_a.y.min(corner_b.y).max(0.0));
    let max = Point::new(
        corner_a.x.max(corner_b.x).min(bounds.width),
        corner_a.y.max(corner_b.y).min(bounds.height),
    );

    // Ignore zero-area boxes (including a box clamped entirely off-pane).
    if (max.x - min.x) < 1.0 || (max.y - min.y) < 1.0 {
        return vec![];
    }

    // Exact curves decide what they can; the tessellation decides the rest.
    let exact = ExactAnswers::of(wires, picks, &Region::boxed(min, max, crossing));
    let mut out = exact.taken;
    out.extend(
        box_hit_tessellated(wires, min, max, crossing, view_rot, eye, bounds)
            .into_iter()
            .filter(|name| !exact.decided.contains(name)),
    );
    out
}

/// The tessellated box test over the pane-clamped box `min`..`max`.
fn box_hit_tessellated<'a, W: WireSource + ?Sized>(
    wires: &'a W,
    min: Point,
    max: Point,
    crossing: bool,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<&'a str> {
    let (min_x, min_y, max_x, max_y) = (min.x, min.y, max.x, max.y);
    let inside = |sp: Point| sp.x >= min_x && sp.x <= max_x && sp.y >= min_y && sp.y <= max_y;

    // Box corners for segment-intersection tests (crossing mode only).
    let box_tl = Point { x: min_x, y: min_y };
    let box_tr = Point { x: max_x, y: min_y };
    let box_bl = Point { x: min_x, y: max_y };
    let box_br = Point { x: max_x, y: max_y };
    let box_corners = [box_tl, box_tr, box_br, box_bl];
    if crossing && wires.segments().is_some() {
        return indexed_box_crossing_hits(
            wires,
            box_corners,
            view_rot,
            eye,
            bounds,
        );
    }

    if crossing {
        let mut out = Vec::new();
        let mut seen = HashSet::default();
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            // Fallback: when wire has no line geometry (e.g. greek text emits
            // only fill_tris) treat the AABB rectangle as the hit-test shape
            // so low-LOD text stays selectable. See #19.
            let Some(samples) = WireSamples::new(&wire) else {
                continue;
            };
            let mut hit = false;
            let mut prev: Option<Point> = None;

            for i in 0..samples.count() {
                let Some([px, _, _]) = samples.high(i) else {
                    break;
                };
                if px.is_nan() {
                    prev = None;
                    continue;
                }
                let world = samples.world(i, view_rot, eye);
                let sp = world_to_screen(world, view_rot, eye, bounds);
                if inside(sp) {
                    hit = true;
                }
                if let Some(p0) = prev {
                    if !hit {
                        hit = segments_intersect(p0, sp, box_tl, box_tr)
                            || segments_intersect(p0, sp, box_tr, box_br)
                            || segments_intersect(p0, sp, box_br, box_bl)
                            || segments_intersect(p0, sp, box_bl, box_tl);
                    }
                }
                prev = Some(sp);
            }

            let mut glyph_crosses = false;
            for start in (0..wire.text_vertex_count()).step_by(6) {
                let Some(screen) = projected_text_quad(&wire, start, view_rot, eye, bounds) else {
                    continue;
                };
                if [0usize, 3].into_iter().any(|offset| {
                    triangle_crosses_box(
                        [screen[offset], screen[offset + 1], screen[offset + 2]],
                        box_corners,
                    )
                }) {
                    glyph_crosses = true;
                    break;
                }
            }

            if (hit
                || glyph_crosses
                || wire_triangles_cross(&wire, view_rot, eye, bounds, |triangle| {
                    triangle_crosses_box(triangle, box_corners)
                }))
                && seen.insert(wire.source_name())
            {
                out.push(wire.source_name());
            }
        }
        out
    } else {
        let mut qualified = Vec::new();
        let mut disqualified = HashSet::default();
        let mut seen = HashSet::default();

        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            let name = wire.source_name();
            if disqualified.contains(name) {
                continue;
            }

            let Some(samples) = WireSamples::new(&wire) else {
                continue;
            };
            let mut all_inside = true;
            let mut has_points = false;

            for i in 0..samples.count() {
                let Some([px, _, _]) = samples.high(i) else {
                    break;
                };
                if px.is_nan() {
                    continue;
                }
                has_points = true;
                let world = samples.world(i, view_rot, eye);
                let sp = world_to_screen(world, view_rot, eye, bounds);
                if !inside(sp) {
                    all_inside = false;
                    break;
                }
            }

            let glyphs_present = wire.text_vertex_count() > 0;
            let mut glyphs_inside = true;
            if all_inside && glyphs_present {
                for start in (0..wire.text_vertex_count()).step_by(6) {
                    let Some(screen) = projected_text_quad(&wire, start, view_rot, eye, bounds) else {
                        continue;
                    };
                    if !screen.iter().copied().all(inside) {
                        glyphs_inside = false;
                        break;
                    }
                }
            }

            let has_geom = has_points || glyphs_present;
            if !has_geom {
                continue;
            }

            if all_inside && glyphs_inside {
                if seen.insert(name) {
                    qualified.push(name);
                }
            } else {
                disqualified.insert(name);
            }
        }

        qualified.retain(|name| !disqualified.contains(name));
        qualified
    }
}

// ── Polygon / lasso selection ─────────────────────────────────────────────

/// Return the names of wires selected by a freehand polygon lasso.
///
/// - **Window mode** (`crossing = false`): ALL projected points inside polygon.
/// - **Crossing mode** (`crossing = true`): ANY point inside OR any wire
///   segment crosses a polygon edge.
pub fn poly_hit<'a, W: WireSource + ?Sized>(
    poly: &[Point],
    crossing: bool,
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    picks: Option<&ScreenPicks<'_>>,
) -> Vec<&'a str> {
    if poly.len() < 3 {
        return vec![];
    }
    // Exact curves decide what they can; the tessellation decides the rest.
    let exact = ExactAnswers::of(wires, picks, &Region::polygon(poly, crossing));
    let mut out = exact.taken;
    out.extend(
        poly_hit_tessellated(poly, crossing, wires, view_rot, eye, bounds)
            .into_iter()
            .filter(|name| !exact.decided.contains(name)),
    );
    out
}

/// The tessellated polygon test. `poly` has at least three points.
fn poly_hit_tessellated<'a, W: WireSource + ?Sized>(
    poly: &[Point],
    crossing: bool,
    wires: &'a W,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Vec<&'a str> {
    if crossing && wires.segments().is_some() {
        return indexed_polygon_crossing_hits(wires, poly, view_rot, eye, bounds);
    }

    if crossing {
        let mut out = Vec::new();
        let mut seen = HashSet::default();
        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            // Same AABB fallback as `box_hit`: when a wire has no line
            // geometry (e.g. greek-LOD text emits only fill_tris) treat the
            // AABB rectangle as the hit-test shape so low-LOD text stays
            // selectable. See #19.
            let Some(samples) = WireSamples::new(&wire) else {
                continue;
            };
            let mut hit = false;
            let mut prev: Option<Point> = None;

            for i in 0..samples.count() {
                let Some([px, _, _]) = samples.high(i) else {
                    break;
                };
                if px.is_nan() {
                    prev = None;
                    continue;
                }
                let world = samples.world(i, view_rot, eye);
                let sp = world_to_screen(world, view_rot, eye, bounds);
                if sp.x < 0.0 || sp.x > bounds.width || sp.y < 0.0 || sp.y > bounds.height {
                    prev = None;
                    continue;
                }
                if point_in_polygon(sp, poly) {
                    hit = true;
                }
                if !hit {
                    if let Some(p0) = prev {
                        if segment_crosses_polygon(p0, sp, poly) {
                            hit = true;
                        }
                    }
                }
                prev = Some(sp);
            }

            let mut glyph_crosses = false;
            for start in (0..wire.text_vertex_count()).step_by(6) {
                let Some(screen) = projected_text_quad(&wire, start, view_rot, eye, bounds) else {
                    continue;
                };
                if [0usize, 3].into_iter().any(|offset| {
                    triangle_crosses_polygon(
                        [screen[offset], screen[offset + 1], screen[offset + 2]],
                        poly,
                    )
                }) {
                    glyph_crosses = true;
                    break;
                }
            }

            if (hit
                || glyph_crosses
                || wire_triangles_cross(&wire, view_rot, eye, bounds, |triangle| {
                    triangle_crosses_polygon(triangle, poly)
                }))
                && seen.insert(wire.source_name())
            {
                out.push(wire.source_name());
            }
        }
        out
    } else {
        let mut qualified = Vec::new();
        let mut disqualified = HashSet::default();
        let mut seen = HashSet::default();

        for wire in wires.iter() {
            if wire.metadata().snap_only {
                continue;
            }
            let Some(samples) = WireSamples::new(&wire) else {
                continue;
            };
            let mut all_inside = true;
            let mut prev: Option<Point> = None;

            for i in 0..samples.count() {
                let Some([px, _, _]) = samples.high(i) else {
                    break;
                };
                if px.is_nan() {
                    prev = None;
                    continue;
                }
                let world = samples.world(i, view_rot, eye);
                let sp = world_to_screen(world, view_rot, eye, bounds);
                // Reject points the GPU scissored out of a floating viewport so
                // the lasso can't reach clipped geometry. No-op in model space.
                if sp.x < 0.0 || sp.x > bounds.width || sp.y < 0.0 || sp.y > bounds.height {
                    all_inside = false;
                    prev = None;
                    continue;
                }
                if !point_in_polygon(sp, poly) {
                    all_inside = false;
                }
                prev = Some(sp);
            }

            let glyphs_present = wire.text_vertex_count() > 0;
            let mut glyphs_inside = true;
            for start in (0..wire.text_vertex_count()).step_by(6) {
                let Some(screen) = projected_text_quad(&wire, start, view_rot, eye, bounds) else {
                    continue;
                };
                if !screen.iter().copied().all(|point| {
                    point.x >= 0.0
                        && point.x <= bounds.width
                        && point.y >= 0.0
                        && point.y <= bounds.height
                        && point_in_polygon(point, poly)
                }) {
                    glyphs_inside = false;
                    break;
                }
            }

            let has_geom = prev.is_some() || glyphs_present;
            if !has_geom {
                continue;
            }

            let name = wire.source_name();
            if all_inside && glyphs_inside {
                if seen.insert(name) {
                    qualified.push(name);
                }
            } else {
                disqualified.insert(name);
            }
        }

        qualified.retain(|name| !disqualified.contains(name));
        qualified
    }
}

// ── Helpers ───────────────────────────────────────────────────────────────

/// The screen position of a world point. A point at or behind the eye is not
/// drawn and has no screen position: it comes back non-finite, which every pick
/// comparison rejects (PK1-002).
pub(crate) fn world_to_screen(
    world: glam::DVec3,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> Point {
    let Some(ndc) = ndc_in_front(view_rot * (world - eye).as_vec3().extend(1.0)) else {
        return Point::new(f32::NAN, f32::NAN);
    };
    Point::new(
        (ndc.x + 1.0) * 0.5 * bounds.width,
        (1.0 - ndc.y) * 0.5 * bounds.height,
    )
}

/// The samples a box or poly walk reads for one wire: its points, read through the view, or
/// when it has none, the corners of its aabb. A wire with no points, glyphs or known aabb has
/// nothing to walk.
struct WireSamples<'w, 'a> {
    wire: &'w CandidateWire<'a>,
    /// The aabb corners of a wire with no points; empty otherwise.
    aabb_corners: Vec<[f32; 3]>,
}

impl<'w, 'a> WireSamples<'w, 'a> {
    fn new(wire: &'w CandidateWire<'a>) -> Option<Self> {
        if wire.point_count() > 0 || wire.text_vertex_count() > 0 {
            return Some(Self {
                wire,
                aabb_corners: Vec::new(),
            });
        }
        if wire.aabb() == WireModel::UNBOUNDED_AABB {
            return None;
        }
        let [ax, ay, bx, by] = wire.aabb();
        Some(Self {
            wire,
            aabb_corners: vec![
                [ax, ay, 0.0],
                [bx, ay, 0.0],
                [bx, by, 0.0],
                [ax, by, 0.0],
                [ax, ay, 0.0],
            ],
        })
    }

    fn count(&self) -> usize {
        if self.wire.point_count() > 0 {
            self.wire.point_count()
        } else {
            self.aabb_corners.len()
        }
    }

    /// Sample `index` as its high half, or `None` past the end.
    fn high(&self, index: usize) -> Option<[f32; 3]> {
        if self.wire.point_count() > 0 {
            self.wire.point_pair(index).map(|(high, _)| high)
        } else {
            self.aabb_corners.get(index).copied()
        }
    }

    /// Sample `index` in f64 world space, as the wire draws it. Only called for an index that
    /// `high` has returned.
    fn world(&self, index: usize, view_rot: Mat4, eye: glam::DVec3) -> glam::DVec3 {
        if self.wire.point_count() > 0 {
            return wire_point_world(self.wire, index, view_rot, eye);
        }
        let [x, y, z] = self.high(index).unwrap_or([0.0; 3]);
        glam::DVec3::new(x as f64 + 0.0, y as f64 + 0.0, z as f64 + 0.0)
    }
}

fn wire_point_world(
    wire: &CandidateWire,
    index: usize,
    view_rot: Mat4,
    eye: glam::DVec3,
) -> glam::DVec3 {
    let Some(marker) = wire.point_marker() else {
        return wire.point_world(index, 0.0);
    };
    let row_y = glam::DVec3::new(
        view_rot.x_axis.y as f64,
        view_rot.y_axis.y as f64,
        view_rot.z_axis.y as f64,
    );
    let projection_scale = row_y.length().max(1.0e-12);
    let relative = (marker.origin - eye).as_vec3().extend(1.0);
    let clip_w = (view_rot * relative).w.abs().max(1.0e-6);
    wire.point_world(index, 2.0 * clip_w as f64 / projection_scale)
}

fn marker_segment_hit(
    wire: &CandidateWire,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    mut hit: impl FnMut(Point, Point) -> bool,
) -> bool {
    let mut previous = None;
    for (index, (point, _)) in wire.point_pairs().enumerate() {
        if !point[0].is_finite() {
            previous = None;
            continue;
        }
        let screen = world_to_screen(
            wire_point_world(wire, index, view_rot, eye),
            view_rot,
            eye,
            bounds,
        );
        if previous.is_some_and(|start| hit(start, screen)) {
            return true;
        }
        previous = Some(screen);
    }
    false
}

/// Even-odd ray-casting test: is `p` inside the polygon?
///
/// Handles multi-path boundaries: NaN points (used as path separators by
/// hatches with islands / holes) reset the previous-vertex tracking so
/// that the ray-cast doesn't draw a spurious closing edge between the
/// end of one sub-path and the start of the next. Each sub-path with at
/// least 2 finite vertices contributes its segments to the parity flip.
fn point_in_polygon(p: Point, poly: &[Point]) -> bool {
    // Ray-cast crossing test for a single edge a→b.
    fn cross(p: Point, a: Point, b: Point, inside: &mut bool) {
        if (a.y > p.y) != (b.y > p.y) && p.x < (b.x - a.x) * (p.y - a.y) / (b.y - a.y) + a.x {
            *inside = !*inside;
        }
    }

    let mut inside = false;
    let mut prev: Option<Point> = None;
    let mut path_start: Option<Point> = None;
    // Vertices in the current sub-path. A boundary can be encoded either as a
    // ring (`[v0,v1,v2,v3]`, needs an implicit closing edge) or as an explicit
    // edge list (`[v0,v1, NaN, v1,v2, NaN, …]`, already closed). Only close a
    // sub-path that is a real ring (≥3 verts); closing a 2-point explicit edge
    // would add a degenerate back-edge that cancels its own crossing.
    let mut count = 0usize;
    let close =
        |prev: Option<Point>, path_start: Option<Point>, count: usize, inside: &mut bool| {
            if count >= 3 {
                if let (Some(pv), Some(sv)) = (prev, path_start) {
                    cross(p, pv, sv, inside);
                }
            }
        };
    for &pt in poly {
        if !pt.x.is_finite() || !pt.y.is_finite() {
            close(prev, path_start, count, &mut inside);
            prev = None;
            path_start = None;
            count = 0;
            continue;
        }
        if let Some(prev_v) = prev {
            cross(p, prev_v, pt, &mut inside);
        } else {
            path_start = Some(pt);
        }
        prev = Some(pt);
        count += 1;
    }
    close(prev, path_start, count, &mut inside);
    inside
}

/// Does segment `[a, b]` cross any edge of the polygon?
fn segment_crosses_polygon(a: Point, b: Point, poly: &[Point]) -> bool {
    let n = poly.len();
    for i in 0..n {
        let c = poly[i];
        let d = poly[(i + 1) % n];
        if segments_intersect(a, b, c, d) {
            return true;
        }
    }
    false
}

/// Do segments `[a,b]` and `[c,d]` intersect?
/// Whether segments `ab` and `cd` meet, touching included: an end on the other
/// segment, or a shared stretch when they are collinear (PK1-014). The orientations
/// are f64, so a segment that ends exactly on a box edge is not lost to rounding.
fn segments_intersect(a: Point, b: Point, c: Point, d: Point) -> bool {
    let p = |q: Point| (f64::from(q.x), f64::from(q.y));
    let (a, b, c, d) = (p(a), p(b), p(c), p(d));
    let cross = |o: (f64, f64), p: (f64, f64), q: (f64, f64)| {
        (p.0 - o.0) * (q.1 - o.1) - (p.1 - o.1) * (q.0 - o.0)
    };
    let d1 = cross(c, d, a);
    let d2 = cross(c, d, b);
    let d3 = cross(a, b, c);
    let d4 = cross(a, b, d);
    if d1 * d2 < 0.0 && d3 * d4 < 0.0 {
        return true;
    }
    // An end exactly on the other segment's line touches it when it lies within
    // that segment's extent. Collinear segments are caught here as well.
    let within = |p: (f64, f64), q: (f64, f64), r: (f64, f64)| {
        r.0 >= p.0.min(q.0) && r.0 <= p.0.max(q.0) && r.1 >= p.1.min(q.1) && r.1 <= p.1.max(q.1)
    };
    (d1 == 0.0 && within(c, d, a))
        || (d2 == 0.0 && within(c, d, b))
        || (d3 == 0.0 && within(a, b, c))
        || (d4 == 0.0 && within(a, b, d))
}

// ── Hatch hit-testing ─────────────────────────────────────────────────────

/// The front-most of the hatches under the cursor: the larger draw depth draws on
/// top, and a tie goes to the larger handle. Hash order plays no part (PK1-007).
fn keep_front_hatch(best: &mut Option<(f32, Handle)>, depth: f32, handle: Handle) {
    let better = match *best {
        None => true,
        Some((best_depth, best_handle)) => {
            depth > best_depth || (depth == best_depth && handle.value() > best_handle.value())
        }
    };
    if better {
        *best = Some((depth, handle));
    }
}

/// Return the Handle of the front-most hatch whose screen-space boundary polygon
/// contains `cursor`, in draw order.
pub fn click_hit_hatch(
    cursor: Point,
    hatches: &HashMap<Handle, HatchModel>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Option<Handle> {
    let mut best: Option<(f32, Handle)> = None;
    for (&handle, hatch) in hatches {
        if candidate_handles.is_some_and(|handles| !handles.contains(&handle)) {
            continue;
        }
        if hatch_contains_screen_point(hatch, cursor, view_rot, eye, bounds) {
            keep_front_hatch(&mut best, hatch.draw_depth, handle);
        }
    }
    best.map(|(_, handle)| handle)
}

/// Same as `click_hit_hatch` but tests block-internal hatches grouped by
/// their parent Insert handle. The insert holding the front-most matching hatch is
/// returned, so clicking a sub-hatch of a block selects the Insert, matching
/// AutoCAD's behaviour for block sub-entities.
pub fn click_hit_insert_hatch(
    cursor: Point,
    insert_hatches: &HashMap<Handle, Vec<HatchModel>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Option<Handle> {
    // The insert whose hatch is front-most under the cursor (PK1-007).
    let mut best: Option<(f32, Handle)> = None;
    let mut consider = |handle: Handle, hatches: &[HatchModel]| {
        for hatch in hatches {
            if hatch_contains_screen_point(hatch, cursor, view_rot, eye, bounds) {
                keep_front_hatch(&mut best, hatch.draw_depth, handle);
            }
        }
    };
    match candidate_handles {
        Some(handles) => {
            for handle in handles {
                if let Some(hatches) = insert_hatches.get(handle) {
                    consider(*handle, hatches);
                }
            }
        }
        None => {
            for (handle, hatches) in insert_hatches {
                consider(*handle, hatches);
            }
        }
    }
    best.map(|(_, handle)| handle)
}

fn hatch_contains_screen_point(
    hatch: &HatchModel,
    cursor: Point,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> bool {
    // A cursor outside the pane rectangle can't pick a hatch scissored out of a
    // floating viewport. No-op in model space (bounds is the canvas).
    if cursor.x < 0.0 || cursor.x > bounds.width || cursor.y < 0.0 || cursor.y > bounds.height {
        return false;
    }
    // boundary verts are stored as small f32 offsets from
    // `world_origin` (f64). Reconstruct offset-rel WCS before
    // projecting to screen.
    let (ox, oy) = (hatch.world_origin[0], hatch.world_origin[1]);
    let screen: Vec<Point> = hatch
        .boundary
        .iter()
        .map(|&[x, y]| {
            if x.is_finite() && y.is_finite() {
                world_to_screen(
                    glam::DVec3::new(x as f64 + ox, y as f64 + oy, 0.0),
                    view_rot,
                    eye,
                    bounds,
                )
            } else {
                // Preserve path separators for the NaN-aware
                // point_in_polygon ray-cast.
                Point::new(f32::NAN, f32::NAN)
            }
        })
        .collect();
    screen.len() >= 3 && point_in_polygon(cursor, &screen)
}

/// Return Handles of hatches selected by a completed rectangular selection box.
fn hatch_box_hit(
    corner_a: Point,
    corner_b: Point,
    crossing: bool,
    hatch: &HatchModel,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> bool {
    let min_x = corner_a.x.min(corner_b.x);
    let max_x = corner_a.x.max(corner_b.x);
    let min_y = corner_a.y.min(corner_b.y);
    let max_y = corner_a.y.max(corner_b.y);
    if (max_x - min_x) < 1.0 || (max_y - min_y) < 1.0 || hatch.boundary.is_empty() {
        return false;
    }
    let inside =
        |point: Point| point.x >= min_x && point.x <= max_x && point.y >= min_y && point.y <= max_y;
    let (ox, oy) = (hatch.world_origin[0], hatch.world_origin[1]);
    let screen: Vec<Point> = hatch
        .boundary
        .iter()
        .map(|&[x, y]| {
            if x.is_finite() && y.is_finite() {
                world_to_screen(
                    glam::DVec3::new(x as f64 + ox, y as f64 + oy, 0.0),
                    view_rot,
                    eye,
                    bounds,
                )
            } else {
                Point::new(f32::NAN, f32::NAN)
            }
        })
        .collect();
    if !screen
        .iter()
        .any(|point| point.x.is_finite() && point.y.is_finite())
    {
        return false;
    }
    if !crossing {
        return screen
            .iter()
            .filter(|point| point.x.is_finite() && point.y.is_finite())
            .copied()
            .all(inside);
    }
    let corners = [
        Point::new(min_x, min_y),
        Point::new(max_x, min_y),
        Point::new(max_x, max_y),
        Point::new(min_x, max_y),
    ];
    screen.iter().copied().any(inside)
        || screen
            .windows(2)
            .filter(|edge| {
                edge[0].x.is_finite()
                    && edge[0].y.is_finite()
                    && edge[1].x.is_finite()
                    && edge[1].y.is_finite()
            })
            .any(|edge| {
                (0..4).any(|side| {
                    segments_intersect(edge[0], edge[1], corners[side], corners[(side + 1) % 4])
                })
            })
        || corners
            .iter()
            .copied()
            .any(|corner| point_in_polygon(corner, &screen))
}

pub fn box_hit_hatch(
    corner_a: Point,
    corner_b: Point,
    crossing: bool,
    hatches: &HashMap<Handle, HatchModel>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Vec<Handle> {
    hatches
        .iter()
        .filter_map(|(&handle, hatch)| {
            if candidate_handles.is_some_and(|handles| !handles.contains(&handle)) {
                return None;
            }
            hatch_box_hit(corner_a, corner_b, crossing, hatch, view_rot, eye, bounds)
                .then_some(handle)
        })
        .collect()
}

pub fn box_hit_insert_hatch(
    corner_a: Point,
    corner_b: Point,
    crossing: bool,
    insert_hatches: &HashMap<Handle, Vec<HatchModel>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Vec<Handle> {
    let mut out = Vec::new();
    if let Some(handles) = candidate_handles {
        for handle in handles {
            if insert_hatches.get(handle).is_some_and(|hatches| {
                let test = |hatch: &HatchModel| {
                    hatch_box_hit(corner_a, corner_b, crossing, hatch, view_rot, eye, bounds)
                };
                if crossing {
                    hatches.iter().any(test)
                } else {
                    !hatches.is_empty() && hatches.iter().all(test)
                }
            }) {
                out.push(*handle);
            }
        }
    } else {
        for (handle, hatches) in insert_hatches {
            let test = |hatch: &HatchModel| {
                hatch_box_hit(corner_a, corner_b, crossing, hatch, view_rot, eye, bounds)
            };
            let hit = if crossing {
                hatches.iter().any(test)
            } else {
                !hatches.is_empty() && hatches.iter().all(test)
            };
            if hit {
                out.push(*handle);
            }
        }
    }
    out
}

/// Return Handles of hatches selected by a freehand polygon lasso.
fn hatch_polygon_hit(
    poly: &[Point],
    crossing: bool,
    hatch: &HatchModel,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
) -> bool {
    if poly.len() < 3 || hatch.boundary.is_empty() {
        return false;
    }
    let (ox, oy) = (hatch.world_origin[0], hatch.world_origin[1]);
    let screen: Vec<Point> = hatch
        .boundary
        .iter()
        .map(|&[x, y]| {
            if x.is_finite() && y.is_finite() {
                world_to_screen(
                    glam::DVec3::new(x as f64 + ox, y as f64 + oy, 0.0),
                    view_rot,
                    eye,
                    bounds,
                )
            } else {
                Point::new(f32::NAN, f32::NAN)
            }
        })
        .collect();
    if !screen
        .iter()
        .any(|point| point.x.is_finite() && point.y.is_finite())
    {
        return false;
    }
    if crossing {
        screen
            .iter()
            .copied()
            .any(|point| point_in_polygon(point, poly))
            || screen
                .windows(2)
                .filter(|edge| {
                    edge[0].x.is_finite()
                        && edge[0].y.is_finite()
                        && edge[1].x.is_finite()
                        && edge[1].y.is_finite()
                })
                .any(|edge| segment_crosses_polygon(edge[0], edge[1], poly))
            || poly
                .iter()
                .copied()
                .any(|point| point_in_polygon(point, &screen))
    } else {
        screen
            .iter()
            .filter(|point| point.x.is_finite() && point.y.is_finite())
            .all(|point| point_in_polygon(*point, poly))
    }
}

pub fn poly_hit_hatch(
    poly: &[Point],
    crossing: bool,
    hatches: &HashMap<Handle, HatchModel>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Vec<Handle> {
    hatches
        .iter()
        .filter_map(|(&handle, hatch)| {
            if candidate_handles.is_some_and(|handles| !handles.contains(&handle)) {
                return None;
            }
            hatch_polygon_hit(poly, crossing, hatch, view_rot, eye, bounds).then_some(handle)
        })
        .collect()
}

pub fn poly_hit_insert_hatch(
    poly: &[Point],
    crossing: bool,
    insert_hatches: &HashMap<Handle, Vec<HatchModel>>,
    view_rot: Mat4,
    eye: glam::DVec3,
    bounds: Rectangle,
    candidate_handles: Option<&HashSet<Handle>>,
) -> Vec<Handle> {
    let mut out = Vec::new();
    if let Some(handles) = candidate_handles {
        for handle in handles {
            if insert_hatches.get(handle).is_some_and(|hatches| {
                let test = |hatch: &HatchModel| {
                    hatch_polygon_hit(poly, crossing, hatch, view_rot, eye, bounds)
                };
                if crossing {
                    hatches.iter().any(test)
                } else {
                    !hatches.is_empty() && hatches.iter().all(test)
                }
            }) {
                out.push(*handle);
            }
        }
    } else {
        for (handle, hatches) in insert_hatches {
            let test = |hatch: &HatchModel| {
                hatch_polygon_hit(poly, crossing, hatch, view_rot, eye, bounds)
            };
            let hit = if crossing {
                hatches.iter().any(test)
            } else {
                !hatches.is_empty() && hatches.iter().all(test)
            };
            if hit {
                out.push(*handle);
            }
        }
    }
    out
}

/// Minimum distance from point `p` to line segment `[a, b]` in 2-D.
fn dist_point_to_segment(p: Point, a: Point, b: Point) -> f32 {
    let abx = b.x - a.x;
    let aby = b.y - a.y;
    let len2 = abx * abx + aby * aby;
    let t = if len2 < 1e-6 {
        0.0
    } else {
        let apx = p.x - a.x;
        let apy = p.y - a.y;
        ((apx * abx + apy * aby) / len2).clamp(0.0, 1.0)
    };
    let cx = a.x + t * abx;
    let cy = a.y + t * aby;
    let dx = p.x - cx;
    let dy = p.y - cy;
    (dx * dx + dy * dy).sqrt()
}

#[cfg(test)]
mod aabb_reject_tests {
    use super::*;

    fn wire(name: &str, pts: Vec<[f32; 3]>, aabb: [f32; 4]) -> WireModel {
        let mut w = WireModel::solid(name.to_string(), pts, [1.0; 4], false);
        w.aabb = aabb;
        w
    }

    /// PK1-001: a line at northing 3400000.1 has its stored f32 box at 3400000.0
    /// (rounded), 0.1 m off the geometry. At 100 px per metre the cursor on the
    /// line must still hit it, so the pre-reject must not trust the rounded box.
    #[test]
    fn utm_scale_line_is_hit_although_its_stored_box_is_rounded() {
        let mut line = WireModel::solid_f64(
            "5".to_string(),
            vec![[-2.0, 3_400_000.1, 0.0], [2.0, 3_400_000.1, 0.0]],
            [1.0; 4],
            false,
        );
        line.aabb = [-2.0, 3_400_000.0, 2.0, 3_400_000.0];
        let view = Mat4::from_diagonal(glam::Vec4::new(0.25, 1.0 / 3.0, 0.25, 1.0));
        let eye = glam::DVec3::new(0.0, 3_400_000.0, 0.0);
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(
            click_hit(
                Point::new(400.0, 290.0),
                std::slice::from_ref(&line),
                view,
                eye,
                bounds,
                true,
                8.0,
                &HashMap::default(),
                None,
            ),
            Some("5")
        );
    }

    /// A solid 20-unit square hatch at the origin with the given draw depth.
    fn square_hatch(draw_depth: f32) -> HatchModel {
        HatchModel { selection_root: None,
            pattern_base: None,
            custom_pattern: false,
            plot_viewport: None,
            plot_style_name: None,
            pattern_origin: None,
            render_instance: None,
            world_origin: [0.0, 0.0],
            boundary: std::sync::Arc::new(vec![
                [0.0, 0.0],
                [20.0, 0.0],
                [20.0, 20.0],
                [0.0, 20.0],
                [0.0, 0.0],
            ]),
            boundary_wcs: None,
            fill_plane: None,
            fill_plane_boundary: None,
            boundary_exterior: None,
            boundary_sources: None,
            boundary_paths: None,
            style: codec::entities::HatchStyleType::Normal,
            pattern: crate::scene::model::hatch_model::HatchPattern::Solid,
            name: "SOLID".into(),
            color: [0.2, 0.9, 0.2, 1.0],
            aci: 0,
            line_weight_px: 1.0,
            angle_offset: 0.0,
            scale: 1.0,
            draw_depth,
        }
    }

    /// PK1-007: over one point, the front-most hatch (larger draw depth) is picked
    /// whatever order the hatches are held in.
    #[test]
    fn a_click_on_overlapping_hatches_picks_the_front_most() {
        let view = Mat4::from_scale(glam::Vec3::splat(1.0 / 20.0));
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        for order in [[10u64, 20], [20, 10]] {
            let mut hatches = HashMap::default();
            for handle in order {
                let depth = if handle == 20 { 2.0 } else { 1.0 };
                hatches.insert(Handle::new(handle), square_hatch(depth));
            }
            assert_eq!(
                click_hit_hatch(
                    Point::new(150.0, 50.0),
                    &hatches,
                    view,
                    glam::DVec3::ZERO,
                    bounds,
                    None,
                ),
                Some(Handle::new(20)),
                "hatch insertion order {order:?}"
            );
        }
    }

    /// PK1-015: a thin window crossing a solid between its vertices selects it. The
    /// triangle's edge crosses the window, while no vertex and no window corner
    /// lies inside the other. Identity view: world (x,y) is at screen
    /// ((x+1)*100, (1-y)*100) for a 200x200 pane.
    #[test]
    fn crossing_window_selects_a_solid_whose_edges_it_crosses() {
        let mesh = MeshModel {
            name: String::new(),
            verts: vec![[-2.0, 0.01, 0.0], [2.0, 0.01, 0.0], [0.0, -0.8, 0.0]],
            verts_low: Vec::new(),
            normals: Vec::new(),
            indices: vec![0, 1, 2],
            triangle_material_handles: Vec::new(),
            triangle_colors: Vec::new(),
            color: [1.0; 4],
            selected: false,
        };
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let hits = mesh_box_hit(
            Point::new(40.0, 40.0),
            Point::new(160.0, 160.0),
            true,
            vec![(Handle::new(7), &mesh, None)].into_iter(),
            Mat4::IDENTITY,
            glam::DVec3::ZERO,
            bounds,
        );
        assert_eq!(hits, vec![Handle::new(7)]);
    }

    /// PK1-014: a line lying exactly along the top edge of a crossing window
    /// touches it, so the crossing selects it. Identity view: world (x,y) is at
    /// screen ((x+1)*100, (1-y)*100) for a 200x200 pane.
    #[test]
    fn crossing_window_selects_a_line_lying_along_its_top_edge() {
        let line = WireModel::solid(
            "5".to_string(),
            vec![[-1.0, 0.5, 0.0], [1.0, 0.5, 0.0]],
            [1.0; 4],
            false,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let wires = [line];
        let hits = box_hit(
            Point::new(50.0, 50.0),
            Point::new(150.0, 150.0),
            true,
            &wires,
            Mat4::IDENTITY,
            glam::DVec3::ZERO,
            bounds,
            None,
        );
        assert_eq!(hits, vec!["5"]);
    }

    /// PK1-006: an entity made of two wires near the cursor is listed once, and a
    /// wire far away is not listed at all. Identity view, cursor at world origin.
    #[test]
    fn click_hits_all_lists_an_entity_once_however_many_wires_it_has() {
        let near = wire("7", vec![[-0.02, 0.0, 0.0], [0.02, 0.0, 0.0]], [-0.02, 0.0, 0.02, 0.0]);
        let near_second =
            wire("7", vec![[-0.02, 0.01, 0.0], [0.02, 0.01, 0.0]], [-0.02, 0.01, 0.02, 0.01]);
        let far = wire("9", vec![[0.9, 0.9, 0.0], [0.95, 0.9, 0.0]], [0.9, 0.9, 0.95, 0.9]);
        let wires = [near, near_second, far];
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let hits = click_hits_all(
            Point::new(100.0, 100.0),
            &wires,
            Mat4::IDENTITY,
            glam::DVec3::ZERO,
            bounds,
            true,
            8.0,
            None,
        );
        assert_eq!(hits, vec!["7"]);
    }

    /// PK1-002: the view looks down -Z, so this line is behind the eye and is not
    /// drawn. A click where it would mirror to must not select it.
    #[test]
    fn a_wire_behind_the_eye_is_not_picked() {
        let behind = WireModel::solid_f64(
            "5".to_string(),
            vec![[0.0, 0.0, 5.0], [1.0, 0.0, 5.0]],
            [1.0; 4],
            false,
        );
        let view = glam::camera::rh::proj::directx::perspective(
            std::f32::consts::FRAC_PI_4,
            4.0 / 3.0,
            0.1,
            100.0,
        );
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 800.0,
            height: 600.0,
        };
        assert_eq!(
            click_hit(
                Point::new(400.0, 300.0),
                std::slice::from_ref(&behind),
                view,
                glam::DVec3::ZERO,
                bounds,
                true,
                8.0,
                &HashMap::default(),
                None,
            ),
            None
        );
    }

    // Identity ortho view: world (x,y) → screen ((x+1)*100, (1-y)*100) for a
    // 200×200 viewport. The view is flat (z_axis.xy == 0) so the AABB pre-reject
    // is active — these tests guard it against false negatives.
    #[test]
    fn aabb_reject_keeps_near_wire_drops_far() {
        let vp = Mat4::IDENTITY;
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let cursor = Point::new(100.0, 100.0); // world origin

        let near = wire(
            "5",
            vec![[-0.02, 0.0, 0.0], [0.02, 0.0, 0.0]],
            [-0.02, 0.0, 0.02, 0.0],
        );
        let far = wire(
            "9",
            vec![[0.9, 0.9, 0.0], [0.95, 0.9, 0.0]],
            [0.9, 0.9, 0.95, 0.9],
        );

        let eye = glam::DVec3::ZERO;
        assert_eq!(
            click_hit(
                cursor,
                std::slice::from_ref(&near),
                vp,
                eye,
                bounds,
                true,
                8.0,
                &HashMap::default(),
                None,
            ),
            Some("5")
        );
        assert_eq!(
            click_hit(
                cursor,
                std::slice::from_ref(&far),
                vp,
                eye,
                bounds,
                true,
                8.0,
                &HashMap::default(),
                None,
            ),
            None
        );
        // The far wire must be rejected without hiding the near one.
        assert_eq!(
            click_hit(cursor, &[far, near], vp, eye, bounds, true, 8.0, &HashMap::default(), None),
            Some("5")
        );
    }

    #[test]
    fn crossing_hits_glyphs_batched_with_distant_block_geometry() {
        use crate::scene::pipeline::text_gpu::TextVertex;

        let vertex = |x, y| TextVertex {
            pos: [x, y, 0.0],
            pos_low: [0.0; 3],
            uv: [0.0; 2],
            color: [1.0; 4],
            draw_depth: 0.0,
        };
        let mut block = wire(
            "479",
            vec![[0.75, 0.75, 0.0], [0.9, 0.75, 0.0]],
            [-0.1, -0.1, 0.9, 0.75],
        );
        block.text_verts = vec![
            vertex(-0.1, -0.1),
            vertex(0.1, -0.1),
            vertex(0.1, 0.1),
            vertex(-0.1, -0.1),
            vertex(0.1, 0.1),
            vertex(-0.1, 0.1),
        ];

        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let wires = std::slice::from_ref(&block);
        assert_eq!(
            box_hit(
                Point::new(85.0, 85.0),
                Point::new(115.0, 115.0),
                true,
                wires,
                Mat4::IDENTITY,
                glam::DVec3::ZERO,
                bounds,
                None,
            ),
            vec!["479"],
        );
        assert_eq!(
            poly_hit(
                &[
                    Point::new(85.0, 85.0),
                    Point::new(115.0, 85.0),
                    Point::new(115.0, 115.0),
                    Point::new(85.0, 115.0),
                ],
                true,
                wires,
                Mat4::IDENTITY,
                glam::DVec3::ZERO,
                bounds,
                None,
            ),
            vec!["479"],
        );
    }

    #[test]
    fn window_selection_multi_wire_entity_behavior() {
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        // In identity ortho view:
        // world (0.0, 0.0) -> screen (100.0, 100.0)
        // world (0.1, 0.1) -> screen (110.0, 90.0)
        // world (0.8, 0.8) -> screen (180.0, 20.0)
        let wire_arc = wire(
            "4F",
            vec![[0.0, 0.0, 0.0], [0.1, 0.1, 0.0]],
            [0.0, 0.0, 0.1, 0.1],
        );
        let wire_lines = wire(
            "4F",
            vec![[0.1, 0.1, 0.0], [0.8, 0.8, 0.0]],
            [0.1, 0.1, 0.8, 0.8],
        );
        let wires = [wire_arc, wire_lines];

        // Box enclosing ONLY wire_arc (screen 95..115, 85..105):
        let box_a = Point::new(95.0, 85.0);
        let box_b = Point::new(115.0, 105.0);
        let poly_small = [
            Point::new(95.0, 85.0),
            Point::new(115.0, 85.0),
            Point::new(115.0, 105.0),
            Point::new(95.0, 105.0),
        ];

        // Crossing mode selects "4F" because wire_arc is inside:
        assert_eq!(
            box_hit(box_a, box_b, true, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            vec!["4F"]
        );
        assert_eq!(
            poly_hit(&poly_small, true, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            vec!["4F"]
        );

        // Window mode MUST NOT select "4F" because wire_lines has a vertex at (0.8, 0.8) -> (180.0, 20.0) outside:
        assert_eq!(
            box_hit(box_a, box_b, false, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            Vec::<&str>::new()
        );
        assert_eq!(
            poly_hit(&poly_small, false, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            Vec::<&str>::new()
        );

        // Big box enclosing BOTH wire_arc and wire_lines (screen 50..190, 10..110):
        let big_a = Point::new(50.0, 10.0);
        let big_b = Point::new(190.0, 110.0);
        let poly_big = [
            Point::new(50.0, 10.0),
            Point::new(190.0, 10.0),
            Point::new(190.0, 110.0),
            Point::new(50.0, 110.0),
        ];

        // Window mode now selects "4F" once (deduplicated):
        assert_eq!(
            box_hit(big_a, big_b, false, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            vec!["4F"]
        );
        assert_eq!(
            poly_hit(&poly_big, false, &wires, Mat4::IDENTITY, glam::DVec3::ZERO, bounds, None),
            vec!["4F"]
        );
    }
}

#[cfg(test)]
mod crossing_fill_tests {
    use super::*;
    use crate::scene::pick::interaction_index::InteractionIndex;
    use std::sync::Arc;

    /// One filled 100 x 100 square at the origin, and nothing else.
    fn filled_square(name: &str) -> WireModel {
        let mut wire = WireModel::solid(name.to_string(), Vec::new(), [1.0; 4], false);
        let (a, b, c, d) = ([0.0, 0.0, 0.0], [100.0, 0.0, 0.0], [100.0, 100.0, 0.0], [0.0, 100.0, 0.0]);
        wire.pick_tris = vec![a, b, c, a, c, d];
        wire.pick_tris_low = vec![[0.0; 3]; 6];
        wire.aabb = [0.0, 0.0, 100.0, 100.0];
        wire
    }

    /// PK1-005: a crossing window wholly inside a filled area selects that wire
    /// the same way below and above the index threshold. The indexed path tests
    /// fill and pick triangles, so the tessellated path must too.
    #[test]
    fn crossing_window_inside_a_fill_gives_the_same_answer_on_both_paths() {
        let wires = Arc::new(vec![filled_square("7")]);
        // World 0..100 maps to screen 0..200 (x = screen / 2), eye at the centre.
        let view = Mat4::from_diagonal(glam::Vec4::new(0.02, 0.02, 1.0, 1.0));
        let eye = glam::DVec3::new(50.0, 50.0, 0.0);
        let bounds = Rectangle {
            x: 0.0,
            y: 0.0,
            width: 200.0,
            height: 200.0,
        };
        let (a, b) = (Point::new(40.0, 40.0), Point::new(60.0, 60.0));

        let tessellated = box_hit(a, b, true, wires.as_slice(), view, eye, bounds, None);

        let index = InteractionIndex::build(&wires);
        let candidates = index.query_xy_area(crate::scene::resident::ResidentWires::new(Arc::clone(&wires)), [-10.0, -10.0, 110.0, 110.0]);
        let indexed = box_hit(a, b, true, &candidates, view, eye, bounds, None);

        assert_eq!(indexed, vec!["7"], "a window inside a filled area selects it");
        assert_eq!(tessellated, indexed, "the tessellated path must agree with the indexed one");
    }
}
