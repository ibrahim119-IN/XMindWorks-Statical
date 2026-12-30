// Point cloud extraction: PCEXTRACTEDGE, PCEXTRACTCORNER,
// PCEXTRACTCENTERLINE and PCEXTRACTSECTION (and -PCEXTRACTSECTION).
//
//   PCEXTRACTEDGE    Specify the first plane: / Specify the second plane:
//                    → a line where the two planes meet, over the points'
//                      extent along it.
//   PCEXTRACTCORNER  … / Specify the third plane: → a point where the
//                    three planes meet.
//   PCEXTRACTCENTERLINE  Select a cylindrical segment: → a line along the
//                    cylinder's axis, over its extent.
//   PCEXTRACTSECTION Select point cloud: → polylines (or lines) tracing the
//                    points on the kept side of a live section plane, seen
//                    on the plane; then
//                    Do you want to accept the results or change settings ?
//                    [Accept/Settings/Undo] <Settings>:
//                    (-PCEXTRACTSECTION creates them without asking.)
//
// Planes, cylinders and section lines come from structured (segmented)
// scans only; on an unstructured scan a plane or cylinder pick asks again
// and a section extracts nothing, as the reference does. On a
// structured scan a plane is found from the cloud points under the cursor:
// the front-most point in the pick aperture, a plane fitted to the points
// around it, then grown over the points on that plane connected to it.

use std::path::PathBuf;
use std::sync::Mutex;

use codec::entities::{LwPolyline, LwVertex, PointCloudExData};
use codec::types::{Color, Handle, Vector2, Vector3};
use codec::{EntityType, Line, Point as CadPoint};
use glam::{DMat3, DVec2, DVec3};
use rustc_hash::{FxHashMap, FxHashSet};

use crate::command::{CadCommand, CmdOption, CmdResult, InputKind, PointPickContext, WorkingPlane};
use crate::scene::model::point_cloud;
use crate::scene::model::wire_model::WireModel;

const INVALID_POINT: &str = "Invalid point.";
const SAME_AS_FIRST: &str = "The plane selected is the same as the first one.";
const SAME_AS_SECOND: &str = "The plane selected is the same as the second one.";
const NEAR_PARALLEL: &str = "Planes are near parallel, no edge or corner extracted.";
/// Reported by the extract commands while scan segmentation is not decoded.
const NO_SEGMENTATION: &str = "This scan has no segmentation; PCEXTRACT needs a structured scan.";

/// One point cloud a command reads (PT1-036): its handle, its scan file, and
/// what its drawing shows of it. Points are read from the scan when a command
/// needs them, at full resolution, rather than from the display's decimated set.
#[derive(Clone)]
pub struct CloudSource {
    pub handle: Handle,
    pub path: PathBuf,
    pub data: PointCloudExData,
    /// The scans and regions the drawing turns off (`point_cloud::hidden`).
    pub hidden: Vec<String>,
    /// The scans carry segmentation (see `point_cloud::load`).
    pub segmented: bool,
}

/// The point clouds a command reads.
#[derive(Clone, Default)]
pub struct Clouds(pub Vec<CloudSource>);

impl Clouds {
    /// Streams the points of every cloud: `keep` decides which are passed to
    /// `visit`, in the drawing's frame. A scan that cannot be read adds no
    /// points, as the display shows none of it.
    fn scan(&self, keep: &mut dyn FnMut(DVec3) -> bool, visit: &mut dyn FnMut(DVec3)) {
        for source in &self.0 {
            let _ = point_cloud::for_each_extraction_point(
                &source.path,
                &source.data,
                &source.hidden,
                &mut |p| keep(DVec3::from_array(p)),
                &mut |p| visit(DVec3::from_array(p)),
            );
        }
    }

    /// Whether the clouds carry segments (structured scans) to extract from.
    /// The scan format decoded so far has no segmentation records, so no scan
    /// is segmented and the extract commands refuse by name (PT1-031).
    fn segmented(&self) -> bool {
        self.0.iter().any(|source| source.segmented)
    }

    fn of(&self, handle: Handle) -> Option<Clouds> {
        let found: Vec<_> = self
            .0
            .iter()
            .filter(|source| source.handle == handle)
            .cloned()
            .collect();
        (!found.is_empty()).then_some(Clouds(found))
    }
}

// ── Fitting ───────────────────────────────────────────────────────────────

/// Eigenvalues (ascending) and unit eigenvectors of a symmetric 3×3 matrix
/// (Jacobi rotations).
fn eigen(m: DMat3) -> ([f64; 3], [DVec3; 3]) {
    let mut a = m.to_cols_array_2d();
    let mut v = DMat3::IDENTITY.to_cols_array_2d();
    for _ in 0..32 {
        let (mut p, mut q, mut off) = (0, 1, 0.0);
        for (i, j) in [(0, 1), (0, 2), (1, 2)] {
            if a[i][j].abs() > off {
                (p, q, off) = (i, j, a[i][j].abs());
            }
        }
        if off < 1e-18 {
            break;
        }
        let theta = (a[q][q] - a[p][p]) / (2.0 * a[p][q]);
        let t = (if theta >= 0.0 { 1.0 } else { -1.0 }) / (theta.abs() + (theta * theta + 1.0).sqrt());
        let (c, s) = (1.0 / (t * t + 1.0).sqrt(), t / (t * t + 1.0).sqrt());
        for k in 0..3 {
            let (akp, akq) = (a[k][p], a[k][q]);
            a[k][p] = c * akp - s * akq;
            a[k][q] = s * akp + c * akq;
        }
        for k in 0..3 {
            let (apk, aqk) = (a[p][k], a[q][k]);
            a[p][k] = c * apk - s * aqk;
            a[q][k] = s * apk + c * aqk;
        }
        for row in &mut v {
            let (vp, vq) = (row[p], row[q]);
            row[p] = c * vp - s * vq;
            row[q] = s * vp + c * vq;
        }
    }
    // `v[row][col]`: column j is eigenvector j, the loaded matrix's row j.
    let vm = DMat3::from_cols_array_2d(&v);
    let mut order = [0, 1, 2];
    order.sort_by(|&x, &y| a[x][x].total_cmp(&a[y][y]));
    (order.map(|k| a[k][k]), order.map(|k| vm.row(k).normalize_or_zero()))
}

/// Centroid and covariance of `points`.
fn moments(points: &[DVec3]) -> (DVec3, DMat3) {
    let n = points.len().max(1) as f64;
    let c = points.iter().copied().sum::<DVec3>() / n;
    let mut m = DMat3::ZERO;
    for p in points {
        let d = *p - c;
        m += DMat3::from_cols(d * d.x, d * d.y, d * d.z);
    }
    (c, m * (1.0 / n))
}

/// A planar region of the cloud.
#[derive(Clone)]
struct Plane {
    center: DVec3,
    normal: DVec3,
    /// Distance from the plane still counted on it.
    tolerance: f64,
    /// The region's points: every point of the scans on the plane that the
    /// region connects to the pick.
    region: Vec<DVec3>,
    /// The region reaches the edge of the points gathered around the pick, so
    /// it may run on past them (see `search`).
    reaches_edge: bool,
}

impl Plane {
    fn same_as(&self, other: &Plane) -> bool {
        self.normal.dot(other.normal).abs() > 5f64.to_radians().cos()
            && self.normal.dot(other.center - self.center).abs() < 2.0 * self.tolerance.max(other.tolerance)
    }
}

/// Where a pick lands on the clouds: the front-most point in the aperture, and
/// the drawing size of one pixel there. One pass over the scans keeps only the
/// points in the aperture (PT1-036).
fn surface_hit(clouds: &Clouds, context: &PointPickContext, pt: DVec3) -> Option<(DVec3, f64)> {
    let screen = |p: DVec3| crate::scene::pick::hit_test::world_to_screen(p, context.view, context.eye, context.bounds);
    let cursor = screen(pt);
    let radius = context.aperture_px.max(4.0);
    let mut hit: Option<DVec3> = None;
    clouds.scan(
        &mut |p| {
            let s = screen(p);
            (s.x - cursor.x).hypot(s.y - cursor.y) <= radius
        },
        &mut |p| {
            if hit.is_none_or(|h| p.distance_squared(context.eye) < h.distance_squared(context.eye))
            {
                hit = Some(p);
            }
        },
    );
    let hit = hit?;
    let right = context.view.row(0).truncate().as_dvec3().normalize_or(DVec3::X);
    let (a, b) = (screen(hit), screen(hit + right));
    let px_per_unit = (b.x - a.x).hypot(b.y - a.y) as f64;
    (px_per_unit > 0.0).then(|| (hit, 1.0 / px_per_unit))
}

/// Grid cells of the neighbourhood index, in pixels at the pick: a sphere of
/// one search radius touches few of them.
const CELL_PX: f64 = 24.0;

/// How far a pick's search reaches, in pixels at the pick: the first pass
/// gathers `first_px`; a region that runs to the edge of that is searched
/// again out to `REACH_GROWTH` times as far, and past `limit_px` it is
/// reported as truncated (PT1-036).
#[derive(Clone, Copy)]
struct Reach {
    first_px: f64,
    limit_px: f64,
}

/// The reach of a pick: the first pass covers 384 pixels (the largest search
/// radius the plane and cylinder fits use), and no region is searched past
/// 16 times that (three passes at most).
const REACH: Reach = Reach {
    first_px: 384.0,
    limit_px: 6144.0,
};
const REACH_GROWTH: f64 = 4.0;

/// The cloud points inside a cube around a pick, held in a grid index. Every
/// point of the scans inside the cube is gathered by one pass; the fits
/// query the index, never the whole scan (PT1-036).
struct Neighbourhood {
    centre: DVec3,
    half: f64,
    cell: f64,
    cells: FxHashMap<Cell, Vec<DVec3>>,
}

impl Neighbourhood {
    /// One pass over the clouds: every point inside the cube of half-width
    /// `half` around `centre`, indexed in cells of `CELL_PX` pixels.
    fn gather(clouds: &Clouds, centre: DVec3, half: f64, pixel: f64) -> Self {
        #[cfg(test)]
        GATHERS.with(|count| count.set(count.get() + 1));
        let cell = CELL_PX * pixel;
        let (low, high) = (centre - DVec3::splat(half), centre + DVec3::splat(half));
        let mut cells: FxHashMap<Cell, Vec<DVec3>> = FxHashMap::default();
        clouds.scan(
            &mut |p| p.cmpge(low).all() && p.cmple(high).all(),
            &mut |p| cells.entry(cell_of(p, cell)).or_default().push(p),
        );
        Self {
            centre,
            half,
            cell,
            cells,
        }
    }

    fn points(&self) -> impl Iterator<Item = DVec3> + '_ {
        self.cells.values().flatten().copied()
    }

    /// The points within `radius` of `at`. `at` is the centre and `radius`
    /// fits inside the cube, so every point of that sphere was gathered.
    fn around(&self, at: DVec3, radius: f64) -> Vec<DVec3> {
        debug_assert!(at == self.centre && radius <= self.half);
        let low = cell_of(at - DVec3::splat(radius), self.cell);
        let high = cell_of(at + DVec3::splat(radius), self.cell);
        let mut found = Vec::new();
        for x in low.0..=high.0 {
            for y in low.1..=high.1 {
                for z in low.2..=high.2 {
                    if let Some(points) = self.cells.get(&(x, y, z)) {
                        found.extend(
                            points
                                .iter()
                                .copied()
                                .filter(|p| p.distance_squared(at) <= radius * radius),
                        );
                    }
                }
            }
        }
        found
    }

    /// Whether a flood cell of side `size` reaches the cube's edge. Its
    /// neighbours then run past what was gathered, so they may join it.
    fn reaches_edge(&self, cell: Cell, size: f64) -> bool {
        let low = self.centre - DVec3::splat(self.half);
        let high = self.centre + DVec3::splat(self.half);
        let c = [cell.0 as f64, cell.1 as f64, cell.2 as f64];
        (0..3).any(|k| (c[k] - 1.0) * size < low[k] || (c[k] + 2.0) * size > high[k])
    }
}

#[cfg(test)]
thread_local! {
    /// Test hook (PT1-036): the gathering passes this thread has run.
    static GATHERS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// A search that stopped at its limit before its region closed: how many
/// points were found and how far the search reached, in drawing units.
#[derive(Debug)]
struct Truncated {
    points: usize,
    limit: f64,
}

impl Truncated {
    fn message(&self, what: &str) -> String {
        format!(
            "{what} runs past the search limit of {} from the pick: {} points were found, so no geometry is extracted from part of it.",
            crate::entities::common::format_length(self.limit),
            self.points,
        )
    }
}

/// One detection in a search pass: its value, the region's size, and whether
/// the region reaches the pass's edge.
struct Found<T> {
    value: T,
    points: usize,
    reaches_edge: bool,
}

/// Detects the feature under a pick in a neighbourhood, passing again to a
/// wider one while its region reaches the edge, until the limit (PT1-036).
/// Each pass is one gathering of the scans.
fn search<T>(
    clouds: &Clouds,
    hit: DVec3,
    pixel: f64,
    reach: Reach,
    detect: impl Fn(&Neighbourhood, DVec3, f64) -> Option<Found<T>>,
) -> Result<Option<T>, Truncated> {
    let mut px = reach.first_px;
    loop {
        let nb = Neighbourhood::gather(clouds, hit, px * pixel, pixel);
        let Some(found) = detect(&nb, hit, pixel) else {
            return Ok(None);
        };
        if !found.reaches_edge {
            return Ok(Some(found.value));
        }
        if px * REACH_GROWTH > reach.limit_px {
            return Err(Truncated {
                points: found.points,
                limit: reach.limit_px * pixel,
            });
        }
        px *= REACH_GROWTH;
    }
}

/// The planar region under a pick within `reach`, or `None` where the points
/// there do not lie on a plane.
fn plane_at(
    clouds: &Clouds,
    hit: DVec3,
    pixel: f64,
    reach: Reach,
) -> Result<Option<Plane>, Truncated> {
    search(clouds, hit, pixel, reach, |nb, hit, pixel| {
        detect_plane(nb, hit, pixel).map(|plane| Found {
            points: plane.region.len(),
            reaches_edge: plane.reaches_edge,
            value: plane,
        })
    })
}

/// The planar region under a pick in a neighbourhood. Its fit is over every
/// gathered point near the pick, not a sample of it (PT1-036).
fn detect_plane(nb: &Neighbourhood, hit: DVec3, pixel: f64) -> Option<Plane> {
    let mut radius = 12.0 * pixel;
    let mut near = nb.around(hit, radius);
    while near.len() < 30 && radius < 200.0 * pixel {
        radius *= 2.0;
        near = nb.around(hit, radius);
    }
    if near.len() < 10 {
        return None;
    }
    let (center, m) = moments(&near);
    let (values, vectors) = eigen(m);
    // Flat: the spread off the plane is small beside the spread along it.
    if values[0] > 0.05 * values[1] {
        return None;
    }
    let mut plane = Plane {
        center,
        normal: vectors[0],
        tolerance: (3.0 * values[0].max(0.0).sqrt()).max(0.5 * pixel),
        region: Vec::new(),
        reaches_edge: false,
    };
    let cell = radius.max(2.0 * plane.tolerance);
    for _ in 0..2 {
        let (region, reaches_edge) = connected_region(nb, &plane, hit, cell);
        plane.region = region;
        plane.reaches_edge = reaches_edge;
        if plane.region.len() < 10 {
            return None;
        }
        let (c, m) = moments(&plane.region);
        let (values, vectors) = eigen(m);
        plane.center = c;
        plane.normal = vectors[0];
        plane.tolerance = (3.0 * values[0].max(0.0).sqrt()).max(0.5 * pixel).min(plane.tolerance * 2.0);
    }
    Some(plane)
}

type Cell = (i64, i64, i64);

fn cell_of(p: DVec3, size: f64) -> Cell {
    ((p.x / size).floor() as i64, (p.y / size).floor() as i64, (p.z / size).floor() as i64)
}

/// Grid cells reached from `start` through occupied neighbours (26-way).
fn flood(occupied: &FxHashSet<Cell>, start: Cell) -> FxHashSet<Cell> {
    let mut reached = FxHashSet::default();
    let mut stack = vec![start];
    while let Some(c) = stack.pop() {
        if !occupied.contains(&c) || !reached.insert(c) {
            continue;
        }
        for dx in -1..=1 {
            for dy in -1..=1 {
                for dz in -1..=1 {
                    stack.push((c.0 + dx, c.1 + dy, c.2 + dz));
                }
            }
        }
    }
    reached
}

/// The points of the neighbourhood on `plane` connected to `seed`, and whether
/// that connection reaches the neighbourhood's edge.
fn connected_region(
    nb: &Neighbourhood,
    plane: &Plane,
    seed: DVec3,
    cell: f64,
) -> (Vec<DVec3>, bool) {
    let on = |p: &DVec3| plane.normal.dot(*p - plane.center).abs() <= plane.tolerance;
    let occupied: FxHashSet<Cell> = nb
        .points()
        .filter(|p| on(p))
        .map(|p| cell_of(p, cell))
        .collect();
    let reached = flood(&occupied, cell_of(seed, cell));
    let reaches_edge = reached.iter().any(|c| nb.reaches_edge(*c, cell));
    let region: Vec<DVec3> = nb
        .points()
        .filter(|p| on(p) && reached.contains(&cell_of(*p, cell)))
        .collect();
    (region, reaches_edge)
}

/// A cylinder under a pick: the line along its axis over its extent, how many
/// of the neighbourhood's points lie on it, and whether its extent reaches the
/// neighbourhood's edge.
struct Cylinder {
    start: DVec3,
    end: DVec3,
    points: usize,
    reaches_edge: bool,
}

/// The cylinder under a pick within `reach`, or `None` where there is none.
fn cylinder_at(
    clouds: &Clouds,
    hit: DVec3,
    pixel: f64,
    reach: Reach,
) -> Result<Option<(DVec3, DVec3)>, Truncated> {
    search(clouds, hit, pixel, reach, |nb, hit, pixel| {
        detect_cylinder(nb, hit, pixel).map(|cylinder| Found {
            points: cylinder.points,
            reaches_edge: cylinder.reaches_edge,
            value: (cylinder.start, cylinder.end),
        })
    })
}

/// The cylinder under a pick in a neighbourhood: its axis, and the line along
/// it over the cylinder's extent, grown over the points on its surface.
fn detect_cylinder(nb: &Neighbourhood, hit: DVec3, pixel: f64) -> Option<Cylinder> {
    let radius = 30.0 * pixel;
    let near = nb.around(hit, radius);
    if near.len() < 30 {
        return None;
    }
    // Normals of small patches; the axis is the direction they all miss.
    let cell = radius / 5.0;
    let mut patches: FxHashMap<Cell, Vec<DVec3>> = FxHashMap::default();
    for p in &near {
        patches.entry(cell_of(*p, cell)).or_default().push(*p);
    }
    let mut spread = DMat3::ZERO;
    for points in patches.values().filter(|points| points.len() >= 6) {
        let (_, m) = moments(points);
        let (values, vectors) = eigen(m);
        if values[0] < 0.2 * values[1] {
            let n = vectors[0];
            spread += DMat3::from_cols(n * n.x, n * n.y, n * n.z);
        }
    }
    let (values, vectors) = eigen(spread);
    // A plane's normals all agree; a cylinder's turn about its axis.
    if values[2] <= 0.0 || values[1] < 0.05 * values[2] {
        return None;
    }
    let axis = vectors[0];
    let (e1, e2) = (vectors[1], vectors[2]);
    let flat: Vec<DVec2> = near.iter().map(|p| DVec2::new(e1.dot(*p - hit), e2.dot(*p - hit))).collect();
    let (centre, r, rms) = fit_circle(&flat)?;
    if rms > 0.25 * r || r > 10.0 * radius {
        return None;
    }
    let origin = hit + e1 * centre.x + e2 * centre.y;
    // Grow along the axis over the points on the surface, in steps of `cell`.
    let tolerance = (3.0 * rms).max(0.02 * r).max(0.5 * pixel);
    let surface: Vec<DVec3> = nb
        .points()
        .filter(|p| {
            let d = *p - origin;
            ((d - axis * d.dot(axis)).length() - r).abs() <= tolerance
        })
        .collect();
    let slices: FxHashSet<i64> = surface
        .iter()
        .map(|p| (axis.dot(p - origin) / cell).floor() as i64)
        .collect();
    let start = (axis.dot(hit - origin) / cell).floor() as i64;
    let reach = |step: i64| {
        let mut k = start;
        // Gaps up to two slices are bridged.
        while (1..=3).any(|g| slices.contains(&(k + step * g))) {
            k += step * (1..=3).find(|g| slices.contains(&(k + step * g))).unwrap_or(1);
        }
        k
    };
    let (low, high) = (reach(-1), reach(1));
    // Along the axis the neighbourhood runs to its cube's extent: a run that
    // ends within three slices of that extent may go on past it.
    let along = axis.dot(nb.centre - origin);
    let half = nb.half * (axis.x.abs() + axis.y.abs() + axis.z.abs());
    let margin = 3.0 * cell;
    let reaches_edge = low as f64 * cell <= along - half + margin
        || (high + 1) as f64 * cell >= along + half - margin;
    Some(Cylinder {
        start: origin + axis * (low as f64 * cell),
        end: origin + axis * ((high + 1) as f64 * cell),
        points: surface.len(),
        reaches_edge,
    })
}

/// Algebraic circle fit: centre, radius and RMS residual.
fn fit_circle(points: &[DVec2]) -> Option<(DVec2, f64, f64)> {
    // x² + y² + D x + E y + F = 0 in least squares.
    let mut m = DMat3::ZERO;
    let mut b = DVec3::ZERO;
    for p in points {
        let row = DVec3::new(p.x, p.y, 1.0);
        m += DMat3::from_cols(row * row.x, row * row.y, row * row.z);
        b += row * -(p.x * p.x + p.y * p.y);
    }
    if m.determinant().abs() < 1e-30 {
        return None;
    }
    let s = m.inverse() * b;
    let centre = DVec2::new(-s.x / 2.0, -s.y / 2.0);
    let r2 = centre.length_squared() - s.z;
    if r2 <= 0.0 {
        return None;
    }
    let r = r2.sqrt();
    let rms = (points.iter().map(|p| (p.distance(centre) - r).powi(2)).sum::<f64>() / points.len() as f64).sqrt();
    Some((centre, r, rms))
}

fn vector(p: DVec3) -> Vector3 {
    Vector3::new(p.x, p.y, p.z)
}

// ── PCEXTRACTEDGE / PCEXTRACTCORNER ────────────────────────────────────────

pub struct PlanesCommand {
    corner: bool,
    clouds: Clouds,
    context: Option<PointPickContext>,
    planes: Vec<Plane>,
}

impl PlanesCommand {
    pub fn new(corner: bool, clouds: Clouds) -> Self {
        Self { corner, clouds, context: None, planes: Vec::new() }
    }

    fn edge(&self) -> CmdResult {
        let (a, b) = (&self.planes[0], &self.planes[1]);
        let direction = a.normal.cross(b.normal).normalize();
        let rows = DMat3::from_cols(a.normal, b.normal, direction).transpose();
        let origin = rows.inverse()
            * DVec3::new(a.normal.dot(a.center), b.normal.dot(b.center), direction.dot((a.center + b.center) * 0.5));
        // Over the points of either plane next to the line; else where
        // both planes' points overlap along it.
        let width = 3.0 * a.tolerance.max(b.tolerance);
        let along = |p: &DVec3| direction.dot(*p - origin);
        let near: Vec<f64> = a
            .region
            .iter()
            .chain(&b.region)
            .filter(|p| {
                let d = **p - origin;
                (d - direction * d.dot(direction)).length() <= width
            })
            .map(along)
            .collect();
        let span = |points: &[DVec3]| {
            points.iter().map(along).fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(t), hi.max(t)))
        };
        let (low, high) = if near.len() >= 2 {
            near.iter().fold((f64::MAX, f64::MIN), |(lo, hi), t| (lo.min(*t), hi.max(*t)))
        } else {
            let ((a0, a1), (b0, b1)) = (span(&a.region), span(&b.region));
            if a0.max(b0) < a1.min(b1) { (a0.max(b0), a1.min(b1)) } else { (a0.min(b0), a1.max(b1)) }
        };
        let line = Line::from_points(vector(origin + direction * low), vector(origin + direction * high));
        CmdResult::CommitAndExit(EntityType::Line(line))
    }

    fn corner(&self) -> CmdResult {
        let [a, b, c] = [&self.planes[0], &self.planes[1], &self.planes[2]];
        let rows = DMat3::from_cols(a.normal, b.normal, c.normal).transpose();
        if rows.determinant().abs() < 5f64.to_radians().sin() {
            return CmdResult::CancelWithMessage(NEAR_PARALLEL.to_string());
        }
        let at = rows.inverse() * DVec3::new(a.normal.dot(a.center), b.normal.dot(b.center), c.normal.dot(c.center));
        CmdResult::CommitAndExit(EntityType::Point(CadPoint { location: vector(at), ..Default::default() }))
    }
}

impl CadCommand for PlanesCommand {
    fn name(&self) -> &'static str {
        if self.corner { "PCEXTRACTCORNER" } else { "PCEXTRACTEDGE" }
    }

    fn prompt(&self) -> String {
        match self.planes.len() {
            0 => "Specify the first plane:",
            1 => "Specify the second plane:",
            _ => "Specify the third plane:",
        }
        .to_string()
    }

    fn wants_point_pick_context(&self) -> bool {
        true
    }

    fn set_point_pick_context(&mut self, context: Option<PointPickContext>) {
        self.context = context;
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if !self.clouds.segmented() {
            return CmdResult::ReportError(NO_SEGMENTATION.to_string());
        }
        let Some(context) = self.context else {
            return CmdResult::NeedPoint;
        };
        let Some((hit, pixel)) = surface_hit(&self.clouds, &context, pt) else {
            return CmdResult::NeedPoint;
        };
        let plane = match plane_at(&self.clouds, hit, pixel, REACH) {
            Ok(Some(plane)) => plane,
            Ok(None) => return CmdResult::NeedPoint,
            Err(truncated) => return CmdResult::ReportError(truncated.message("The plane")),
        };
        if let Some(first) = self.planes.first() {
            if plane.same_as(first) {
                return CmdResult::ReportError(SAME_AS_FIRST.to_string());
            }
            if self.planes.get(1).is_some_and(|second| plane.same_as(second)) {
                return CmdResult::ReportError(SAME_AS_SECOND.to_string());
            }
            if self.planes.iter().any(|p| p.normal.dot(plane.normal).abs() > 5f64.to_radians().cos()) {
                return CmdResult::CancelWithMessage(NEAR_PARALLEL.to_string());
            }
        }
        self.planes.push(plane);
        match (self.corner, self.planes.len()) {
            (false, 2) => self.edge(),
            (true, 3) => self.corner(),
            _ => CmdResult::NeedPoint,
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::ReportError(INVALID_POINT.to_string())
    }
}

// ── PCEXTRACTCENTERLINE ────────────────────────────────────────────────────

pub struct CenterlineCommand {
    clouds: Clouds,
    context: Option<PointPickContext>,
}

impl CenterlineCommand {
    pub fn new(clouds: Clouds) -> Self {
        Self { clouds, context: None }
    }
}

impl CadCommand for CenterlineCommand {
    fn name(&self) -> &'static str {
        "PCEXTRACTCENTERLINE"
    }

    fn prompt(&self) -> String {
        "Select a cylindrical segment:".to_string()
    }

    fn wants_point_pick_context(&self) -> bool {
        true
    }

    fn set_point_pick_context(&mut self, context: Option<PointPickContext>) {
        self.context = context;
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        if !self.clouds.segmented() {
            return CmdResult::ReportError(NO_SEGMENTATION.to_string());
        }
        let Some(context) = self.context else {
            return CmdResult::NeedPoint;
        };
        let Some((hit, pixel)) = surface_hit(&self.clouds, &context, pt) else {
            return CmdResult::NeedPoint;
        };
        match cylinder_at(&self.clouds, hit, pixel, REACH) {
            Ok(Some((start, end))) => CmdResult::CommitAndExit(EntityType::Line(
                Line::from_points(vector(start), vector(end)),
            )),
            Ok(None) => CmdResult::NeedPoint,
            Err(truncated) => CmdResult::ReportError(truncated.message("The cylinder")),
        }
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::ReportError(INVALID_POINT.to_string())
    }
}

// ── PCEXTRACTSECTION ───────────────────────────────────────────────────────

/// A section object: a point on its plane, the direction it looks in (the
/// kept side) and the direction along its line. `live` is its live-section
/// state.
#[derive(Clone, Copy)]
pub struct Section {
    pub origin: DVec3,
    pub viewing: DVec3,
    pub tangent: DVec3,
    pub live: bool,
    /// The slice depth: the distance from the section line to its back line
    /// along the viewing direction. `None` without a back line, when every
    /// point on the viewing side is kept.
    pub depth: Option<f64>,
    /// A top or bottom height is set. The extraction does not apply heights.
    pub heights_set: bool,
}

/// The extraction settings (the reference's dialog defaults), kept for the
/// session.
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub perimeter: bool,
    pub max_points: usize,
    /// The layer the lines go on; `None` is the current layer.
    pub layer: Option<String>,
    /// The lines' colour (ACI; 256 ByLayer, 0 ByBlock).
    pub color: i16,
    pub polylines: bool,
    pub width: f64,
    pub min_length: f64,
    pub connect: f64,
    pub angle: f64,
    /// Show the result and ask to accept it (else create it at once).
    pub preview: bool,
}

const DEFAULTS: Settings = Settings {
    perimeter: false,
    max_points: 18_000,
    layer: None,
    color: 3,
    polylines: true,
    width: 0.0,
    min_length: 150.0,
    connect: 300.0,
    angle: 5.0,
    preview: true,
};

static SETTINGS: Mutex<Settings> = Mutex::new(DEFAULTS);

pub fn settings() -> Settings {
    SETTINGS.lock().map(|s| s.clone()).unwrap_or(DEFAULTS)
}

pub fn set_settings(settings: Settings) {
    if let Ok(mut stored) = SETTINGS.lock() {
        *stored = settings;
    }
}

/// The cloud and section a PCEXTRACTSECTION is extracting from while its
/// settings dialog is open.
static JOB: Mutex<Option<(Clouds, Section)>> = Mutex::new(None);

/// Whether an extraction waits for its settings dialog.
pub fn has_job() -> bool {
    JOB.lock().is_ok_and(|job| job.is_some())
}

pub fn drop_job() {
    if let Ok(mut job) = JOB.lock() {
        *job = None;
    }
}

const TOO_FEW: &str = "Too few points to process. No geometry extracted from point cloud.";
const HEIGHTS_NOT_APPLIED: &str =
    "The section's top and bottom heights are not applied by the extraction. Set both to 0 to extract.";
const BACK_LINE_BEHIND: &str =
    "The section's back line is not on its viewing side, so it sets no slice depth. Move it to the viewing side.";
const ACCEPT: &str = "Do you want to accept the results or change settings ? [Accept/Settings/Undo] <Settings>:";

/// The points a section keeps (PT1-033): on its viewing side and, with a back
/// line, within the slice depth from the section line to it. A section with a
/// top or bottom height, or a back line behind it, is refused by name rather
/// than cut with a limit it does not state.
///
/// The slice is read from the scans in full (PT1-036) in two passes: a count
/// of its points, then every `k`-th of them, with `k` chosen so at most
/// `max_points` are held.
fn section_points(
    cloud: &Clouds,
    section: &Section,
    max_points: usize,
) -> Result<Vec<DVec3>, &'static str> {
    // Without segmentation a section has no planes to cut: say so.
    if !cloud.segmented() {
        return Err(NO_SEGMENTATION);
    }
    if section.heights_set {
        return Err(HEIGHTS_NOT_APPLIED);
    }
    if section.depth.is_some_and(|depth| depth <= 0.0) {
        return Err(BACK_LINE_BEHIND);
    }
    let mut count = 0usize;
    cloud.scan(&mut |p| within_slice(section, p), &mut |_| count += 1);
    if count < 3 {
        return Err(TOO_FEW);
    }
    let step = count.div_ceil(max_points.max(1)).max(1);
    let mut kept = Vec::with_capacity(count.div_ceil(step));
    let mut seen = 0usize;
    cloud.scan(&mut |p| within_slice(section, p), &mut |p| {
        if seen % step == 0 {
            kept.push(p);
        }
        seen += 1;
    });
    Ok(kept)
}

fn within_slice(section: &Section, p: DVec3) -> bool {
    let distance = section.viewing.dot(p - section.origin);
    distance >= 0.0 && section.depth.is_none_or(|depth| distance <= depth)
}

/// The point of a cell nearest its centroid. A trace vertex is a point the
/// scan holds, so the traced line stays on the points (PT1-032).
fn representative(points: &[DVec2]) -> DVec2 {
    let centroid = points.iter().copied().sum::<DVec2>() / points.len() as f64;
    points
        .iter()
        .copied()
        .min_by(|a, b| a.distance_squared(centroid).total_cmp(&b.distance_squared(centroid)))
        .unwrap_or(centroid)
}

/// Chains (plane coordinates) tracing the points seen on the section. The grid
/// is half the link tolerance at any extent (PT1-032).
fn trace(points: &[DVec2], s: &Settings) -> Vec<Vec<DVec2>> {
    let cell = (0.5 * s.connect).max(1e-9);
    let key = |p: DVec2| ((p.x / cell).floor() as i64, (p.y / cell).floor() as i64);
    let mut cells: FxHashMap<(i64, i64), Vec<DVec2>> = FxHashMap::default();
    for p in points {
        cells.entry(key(*p)).or_default().push(*p);
    }
    // The area the points cover: their cells, and gaps mostly surrounded
    // by them. Only its edges are traced — every edge, or for Perimeter
    // only the outer one.
    let ring = |(x, y): (i64, i64)| {
        [(-1, -1), (0, -1), (1, -1), (-1, 0), (1, 0), (-1, 1), (0, 1), (1, 1)].map(|(dx, dy)| (x + dx, y + dy))
    };
    let mut filled: FxHashSet<(i64, i64)> = cells.keys().copied().collect();
    let gaps: Vec<(i64, i64)> = cells
        .keys()
        .flat_map(|k| ring(*k))
        .filter(|c| !cells.contains_key(c) && ring(*c).iter().filter(|n| cells.contains_key(n)).count() >= 5)
        .collect();
    filled.extend(gaps);
    let outside = s.perimeter.then(|| {
        let (x0, x1) = cells.keys().fold((i64::MAX, i64::MIN), |(a, b), k| (a.min(k.0 - 1), b.max(k.0 + 1)));
        let (y0, y1) = cells.keys().fold((i64::MAX, i64::MIN), |(a, b), k| (a.min(k.1 - 1), b.max(k.1 + 1)));
        let mut reached = FxHashSet::default();
        let mut stack = vec![(x0, y0)];
        while let Some(c) = stack.pop() {
            if c.0 < x0 || c.0 > x1 || c.1 < y0 || c.1 > y1 || filled.contains(&c) || !reached.insert(c) {
                continue;
            }
            stack.extend([(c.0 + 1, c.1), (c.0 - 1, c.1), (c.0, c.1 + 1), (c.0, c.1 - 1)]);
        }
        reached
    });
    let mut keys: Vec<(i64, i64)> = cells
        .keys()
        .copied()
        .filter(|&(x, y)| {
            [(x + 1, y), (x - 1, y), (x, y + 1), (x, y - 1)]
                .iter()
                .any(|c| !filled.contains(c) && outside.as_ref().is_none_or(|o| o.contains(c)))
        })
        .collect();
    keys.sort_unstable();
    let index: FxHashMap<(i64, i64), usize> = keys.iter().enumerate().map(|(i, k)| (*k, i)).collect();
    let nodes: Vec<DVec2> = keys.iter().map(|k| representative(&cells[k])).collect();
    // Links within the connect tolerance, shortest first, each node joining
    // at most two and none closing a loop: chains. A cell is half the connect
    // tolerance, so every link lies within two cells.
    let reach = 2;
    let mut edges = Vec::new();
    for (i, &(x, y)) in keys.iter().enumerate() {
        for dx in -reach..=reach {
            for dy in -reach..=reach {
                if let Some(&j) = index.get(&(x + dx, y + dy)) {
                    let d = nodes[i].distance(nodes[j]);
                    if j > i && d <= s.connect {
                        edges.push((d, i, j));
                    }
                }
            }
        }
    }
    edges.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut root: Vec<usize> = (0..nodes.len()).collect();
    fn find(root: &mut [usize], mut i: usize) -> usize {
        while root[i] != i {
            root[i] = root[root[i]];
            i = root[i];
        }
        i
    }
    let mut links: Vec<Vec<usize>> = vec![Vec::new(); nodes.len()];
    for (_, i, j) in edges {
        if links[i].len() < 2 && links[j].len() < 2 {
            let (ri, rj) = (find(&mut root, i), find(&mut root, j));
            if ri != rj {
                root[ri] = rj;
                links[i].push(j);
                links[j].push(i);
            }
        }
    }
    let mut seen = vec![false; nodes.len()];
    let mut chains = Vec::new();
    for start in 0..nodes.len() {
        if seen[start] || links[start].len() != 1 {
            continue;
        }
        let (mut chain, mut previous, mut at) = (Vec::new(), usize::MAX, start);
        loop {
            seen[at] = true;
            chain.push(nodes[at]);
            match links[at].iter().find(|&&n| n != previous && !seen[n]) {
                Some(&next) => (previous, at) = (at, next),
                None => break,
            }
        }
        let chain = simplify(chain, s);
        if chain.len() >= 2 {
            chains.push(chain);
        }
    }
    chains
}

/// Straightens a chain: drops vertices off-line by under half a cell, then
/// those turning less than the collinear angle, then merges segments
/// shorter than the minimum length. Nothing under the minimum length is
/// kept.
fn simplify(chain: Vec<DVec2>, s: &Settings) -> Vec<DVec2> {
    fn douglas(points: &[DVec2], tolerance: f64, out: &mut Vec<DVec2>) {
        let (a, b) = (points[0], points[points.len() - 1]);
        let dir = (b - a).normalize_or_zero();
        let far = (1..points.len() - 1)
            .map(|i| (i, (points[i] - a).perp_dot(dir).abs()))
            .max_by(|x, y| x.1.total_cmp(&y.1));
        match far {
            Some((i, d)) if d > tolerance => {
                douglas(&points[..=i], tolerance, out);
                out.pop();
                douglas(&points[i..], tolerance, out);
            }
            _ => out.extend([a, b]),
        }
    }
    let mut out = Vec::new();
    douglas(&chain, 0.5 * s.min_length, &mut out);
    let turn = s.angle.to_radians();
    let mut k = 1;
    while k + 1 < out.len() {
        let (u, v) = (out[k] - out[k - 1], out[k + 1] - out[k]);
        if u.angle_to(v).abs() < turn || u.length() < s.min_length || v.length() < s.min_length {
            out.remove(k);
        } else {
            k += 1;
        }
    }
    let length: f64 = out.windows(2).map(|w| w[0].distance(w[1])).sum();
    if length < s.min_length { Vec::new() } else { out }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SectionStep {
    Select,
    Accept,
    Extract,
    MinLength,
    Connect,
    Angle,
    MaxPoints,
    Output,
}

pub struct SectionCommand {
    /// PCEXTRACTSECTION previews and asks; -PCEXTRACTSECTION does not.
    ask: bool,
    clouds: Clouds,
    sections: Vec<Section>,
    step: SectionStep,
    picked: bool,
    cloud: Option<Clouds>,
    section: Option<Section>,
    result: Vec<EntityType>,
}

impl SectionCommand {
    pub fn new(ask: bool, clouds: Clouds, sections: Vec<Section>) -> Self {
        Self {
            ask,
            clouds,
            sections,
            step: SectionStep::Select,
            picked: false,
            cloud: None,
            section: None,
            result: Vec::new(),
        }
    }

    /// The entities the settings give for the chosen cloud and section.
    fn extract(&self) -> Result<Vec<EntityType>, &'static str> {
        let (Some(cloud), Some(section)) = (&self.cloud, self.section) else {
            return Ok(Vec::new());
        };
        let s = settings();
        let kept = section_points(cloud, &section, s.max_points)?;
        let n = section.viewing;
        let plane = WorkingPlane::new(section.origin, section.tangent, n.cross(section.tangent));
        // The plane's own frame has the section's normal as Z.
        let plane = if plane.z.dot(n) < 0.0 {
            WorkingPlane::new(section.origin, -section.tangent, n.cross(-section.tangent))
        } else {
            plane
        };
        let flat: Vec<DVec2> = kept
            .into_iter()
            .map(|p| plane.to_local(p).truncate())
            .collect();
        let color = match s.color {
            256 => Color::ByLayer,
            0 => Color::ByBlock,
            index => Color::from_index(index),
        };
        let mut out = Vec::new();
        for chain in trace(&flat, &s) {
            if s.polylines {
                let mut pline = LwPolyline {
                    vertices: chain.iter().map(|p| LwVertex::new(Vector2::new(p.x, p.y))).collect(),
                    constant_width: s.width,
                    ..Default::default()
                };
                pline.common.color = color.clone();
                if let Some(layer) = &s.layer {
                    pline.common.layer = layer.clone();
                }
                out.push(plane.place_entity(EntityType::LwPolyline(pline)));
            } else {
                for w in chain.windows(2) {
                    let mut line = Line::from_points(
                        vector(plane.to_world(w[0].extend(0.0))),
                        vector(plane.to_world(w[1].extend(0.0))),
                    );
                    line.common.color = color.clone();
                    if let Some(layer) = &s.layer {
                        line.common.layer = layer.clone();
                    }
                    out.push(EntityType::Line(line));
                }
            }
        }
        Ok(out)
    }

    /// PCEXTRACTSECTION after its settings dialog: the waiting cloud and
    /// section, extracted with the settings.
    pub fn resume() -> Option<Self> {
        let (cloud, section) = JOB.lock().ok()?.take()?;
        let mut command = Self::new(true, Clouds::default(), Vec::new());
        command.cloud = Some(cloud);
        command.section = Some(section);
        command.step = SectionStep::Accept;
        Some(command)
    }

    /// Extracts; asks to accept when previewing, else creates.
    pub fn run(&mut self) -> CmdResult {
        match self.extract() {
            Err(message) => CmdResult::CancelWithMessage(message.to_string()),
            Ok(entities) if !self.ask || !settings().preview => {
                if entities.is_empty() { CmdResult::Cancel } else { CmdResult::CommitEntitiesAndExit(entities) }
            }
            Ok(entities) => {
                self.result = entities;
                self.step = SectionStep::Accept;
                CmdResult::InterimWire(self.preview())
            }
        }
    }

    fn preview(&self) -> WireModel {
        let mut points = Vec::new();
        for entity in &self.result {
            match entity {
                EntityType::LwPolyline(p) => {
                    let plane = ocs(p.normal);
                    points.extend(p.vertices.iter().map(|v| {
                        (plane * DVec3::new(v.location.x, v.location.y, p.elevation)).to_array()
                    }));
                }
                EntityType::Line(l) => points.extend([l.start, l.end].map(|v| [v.x, v.y, v.z])),
                _ => continue,
            }
            points.push([f64::NAN; 3]);
        }
        WireModel::solid_f64("pc_extract_section".into(), points, [0.0, 1.0, 0.0, 1.0], false)
    }

    fn setting_prompt(&self) -> String {
        let s = settings();
        match self.step {
            SectionStep::Extract => format!(
                "Extract [Entire cross section/Perimeter only] <{}>:",
                if s.perimeter { "Perimeter only" } else { "Entire cross section" }
            ),
            SectionStep::MinLength => format!("Minimum line length <{}>:", s.min_length),
            SectionStep::Connect => format!("Connect lines tolerance <{}>:", s.connect),
            SectionStep::Angle => format!("Collinear angle tolerance <{}>:", s.angle),
            SectionStep::MaxPoints => format!("Maximum points to process <{}>:", s.max_points),
            SectionStep::Output => format!(
                "Output geometry [Lines/2D Polylines] <{}>:",
                if s.polylines { "2D Polylines" } else { "Lines" }
            ),
            _ => String::new(),
        }
    }

    /// One settings answer; an empty one keeps the value.
    fn set(&mut self, text: &str) -> CmdResult {
        let text = text.trim();
        let number = crate::entities::common::parse_f64(text);
        let mut s = settings();
        let next = match self.step {
            SectionStep::Extract => {
                match text.to_ascii_uppercase().as_str() {
                    "" => {}
                    "E" | "ENTIRE" => s.perimeter = false,
                    "P" | "PERIMETER" => s.perimeter = true,
                    _ => return CmdResult::ReportError("Invalid option keyword.".to_string()),
                }
                SectionStep::MinLength
            }
            SectionStep::MinLength | SectionStep::Connect if !text.is_empty() => match number.filter(|v| *v > 0.0) {
                Some(v) if self.step == SectionStep::MinLength => {
                    s.min_length = v;
                    SectionStep::Connect
                }
                Some(v) => {
                    s.connect = v;
                    SectionStep::Angle
                }
                None => return CmdResult::ReportError("Requires a positive number.".to_string()),
            },
            SectionStep::MinLength => SectionStep::Connect,
            SectionStep::Connect => SectionStep::Angle,
            SectionStep::Angle if !text.is_empty() => match text.parse::<i64>() {
                Ok(v) if (0..=10).contains(&v) => {
                    s.angle = v as f64;
                    SectionStep::MaxPoints
                }
                _ => return CmdResult::ReportError("Colinear angle tolerance only accepts integer from 0 to 10.".to_string()),
            },
            SectionStep::Angle => SectionStep::MaxPoints,
            SectionStep::MaxPoints if !text.is_empty() => match text.parse::<usize>() {
                Ok(v) if v > 0 => {
                    s.max_points = v;
                    SectionStep::Output
                }
                _ => return CmdResult::ReportError("Requires a positive integer.".to_string()),
            },
            SectionStep::MaxPoints => SectionStep::Output,
            SectionStep::Output => {
                match text.to_ascii_uppercase().as_str() {
                    "" => {}
                    "L" | "LINES" => s.polylines = false,
                    "2" | "2D" | "P" | "POLYLINES" | "2D POLYLINES" => s.polylines = true,
                    _ => return CmdResult::ReportError("Invalid option keyword.".to_string()),
                }
                set_settings(s);
                return self.run();
            }
            _ => return CmdResult::NeedPoint,
        };
        set_settings(s);
        self.step = next;
        CmdResult::NeedPoint
    }
}

/// The dialog's pick buttons: a distance measured by two points on screen,
/// then the dialog again.
pub struct SectionDistanceCommand {
    /// Connect lines tolerance (else minimum line length).
    connect: bool,
    first: Option<DVec3>,
}

impl SectionDistanceCommand {
    pub fn new(connect: bool) -> Self {
        Self { connect, first: None }
    }
}

impl CadCommand for SectionDistanceCommand {
    fn name(&self) -> &'static str {
        "PCEXTRACTSECTION"
    }

    fn prompt(&self) -> String {
        if self.first.is_none() { "Specify first point:" } else { "Specify second point:" }.to_string()
    }

    fn on_point(&mut self, pt: DVec3) -> CmdResult {
        let Some(first) = self.first else {
            self.first = Some(pt);
            return CmdResult::NeedPoint;
        };
        let mut s = settings();
        let distance = first.distance(pt);
        if distance > 0.0 {
            if self.connect {
                s.connect = distance;
            } else {
                s.min_length = distance;
            }
            set_settings(s);
        }
        CmdResult::Dispatch("_PCSECTIONDLG".to_string())
    }

    fn on_enter(&mut self) -> CmdResult {
        CmdResult::Dispatch("_PCSECTIONDLG".to_string())
    }

    fn on_mouse_move(&mut self, pt: DVec3) -> Option<WireModel> {
        let first = self.first?;
        Some(WireModel::solid_f64("pc_section_distance".into(), vec![first.to_array(), pt.to_array()], [1.0, 1.0, 1.0, 1.0], false))
    }
}

/// The OCS axes of an entity normal (arbitrary axis algorithm) as columns.
fn ocs(normal: Vector3) -> DMat3 {
    let n = DVec3::new(normal.x, normal.y, normal.z).normalize_or(DVec3::Z);
    let ax = if n.x.abs() < 1.0 / 64.0 && n.y.abs() < 1.0 / 64.0 { DVec3::Y.cross(n) } else { DVec3::Z.cross(n) }.normalize();
    DMat3::from_cols(ax, n.cross(ax), n)
}

impl CadCommand for SectionCommand {
    fn name(&self) -> &'static str {
        if self.ask { "PCEXTRACTSECTION" } else { "-PCEXTRACTSECTION" }
    }

    fn prompt(&self) -> String {
        match self.step {
            SectionStep::Select => "Select point cloud:".to_string(),
            SectionStep::Accept => ACCEPT.to_string(),
            _ => self.setting_prompt(),
        }
    }

    fn options(&self) -> Vec<CmdOption> {
        match self.step {
            SectionStep::Accept => vec![
                CmdOption::new("Accept", "A"),
                CmdOption::new("Settings", "S"),
                CmdOption::new("Undo", "U"),
            ],
            SectionStep::Extract => vec![CmdOption::new("Entire cross section", "E"), CmdOption::new("Perimeter only", "P")],
            SectionStep::Output => vec![CmdOption::new("Lines", "L"), CmdOption::new("2D Polylines", "2D")],
            _ => Vec::new(),
        }
    }

    fn preserve_commit_style(&self) -> bool {
        true
    }

    fn input_kind(&self) -> InputKind {
        match self.step {
            SectionStep::Select => InputKind::Point,
            _ => InputKind::SingleToken,
        }
    }

    fn needs_entity_pick(&self) -> bool {
        self.step == SectionStep::Select
    }

    fn inject_before_entity_pick(&self) -> bool {
        true
    }

    fn inject_picked_entity(&mut self, entity: EntityType) {
        self.picked = matches!(
            &entity,
            EntityType::Extended(e) if matches!(e.data, codec::entities::ExtendedEntityData::PointCloudEx(_))
        );
    }

    fn on_entity_pick(&mut self, handle: Handle, _pt: DVec3) -> CmdResult {
        if !std::mem::take(&mut self.picked) {
            return CmdResult::NeedPoint;
        }
        // A live section plane is needed; the first one found is used.
        if self.sections.is_empty() {
            return CmdResult::CancelWithMessage("Section object not found.".to_string());
        }
        let Some(section) = self.sections.iter().find(|s| s.live).copied() else {
            return CmdResult::CancelWithMessage("Live section must be turned on for section object.".to_string());
        };
        let Some(cloud) = self.clouds.of(handle) else {
            return CmdResult::CancelWithMessage("The point cloud is not loaded.".to_string());
        };
        // PCEXTRACTSECTION asks its settings in the dialog first.
        if self.ask {
            if let Ok(mut job) = JOB.lock() {
                *job = Some((cloud, section));
            }
            return CmdResult::Dispatch("_PCSECTIONDLG".to_string());
        }
        self.cloud = Some(cloud);
        self.section = Some(section);
        self.run()
    }

    fn on_point(&mut self, _pt: DVec3) -> CmdResult {
        CmdResult::NeedPoint
    }

    fn on_text_input(&mut self, text: &str) -> Option<CmdResult> {
        Some(match self.step {
            SectionStep::Select => return None,
            SectionStep::Accept => match text.trim().to_ascii_uppercase().as_str() {
                "A" | "ACCEPT" => {
                    let entities = std::mem::take(&mut self.result);
                    if entities.is_empty() { CmdResult::Cancel } else { CmdResult::CommitEntitiesAndExit(entities) }
                }
                // Back to the settings dialog with the same cloud and section.
                "" | "S" | "SETTINGS" if self.ask => {
                    if let (Some(cloud), Some(section), Ok(mut job)) = (self.cloud.take(), self.section, JOB.lock()) {
                        *job = Some((cloud, section));
                    }
                    CmdResult::Dispatch("_PCSECTIONDLG".to_string())
                }
                "" | "S" | "SETTINGS" => {
                    self.step = SectionStep::Extract;
                    CmdResult::NeedPoint
                }
                "U" | "UNDO" => CmdResult::Cancel,
                _ => CmdResult::ReportError("Invalid option keyword.".to_string()),
            },
            _ => self.set(text),
        })
    }

    fn on_enter(&mut self) -> CmdResult {
        match self.step {
            SectionStep::Select => CmdResult::Cancel,
            _ => self.on_text_input("").unwrap_or(CmdResult::NeedPoint),
        }
    }

    fn on_mouse_move(&mut self, _pt: DVec3) -> Option<WireModel> {
        None
    }
}

inventory::submit!(crate::command::CommandRegistration {
    names: &["PCEXTRACTEDGE", "PCEXTRACTCORNER", "PCEXTRACTCENTERLINE", "PCEXTRACTSECTION", "-PCEXTRACTSECTION"]
});

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    /// A cloud with no scan behind it: for the refusals that come before any read.
    fn clouds(segmented: bool) -> Clouds {
        Clouds(vec![CloudSource {
            handle: Handle::new(1),
            path: PathBuf::from("no-such-scan.rcs"),
            data: point_cloud::test_data(),
            hidden: Vec::new(),
            segmented,
        }])
    }

    /// A scan file of one node holding these points, in millimetres from the
    /// node's cube at the origin: the synthetic scan's layout with each
    /// record's packed position replaced.
    fn scan_file(name: &str, points_mm: &[[u32; 3]]) -> PathBuf {
        let mut bytes = point_cloud::rcs::synthetic_scan(&[points_mm.len()]);
        let records_at = 0x160 + points_mm.len() * 4;
        for (k, [x, y, z]) in points_mm.iter().enumerate() {
            let packed = u64::from(*x) | (u64::from(*y) << 18) | (u64::from(*z) << 36);
            let at = records_at + k * 16;
            bytes[at..at + 8].copy_from_slice(&packed.to_le_bytes());
        }
        let dir = std::env::temp_dir().join(format!("tyrex-pc-extract-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(format!("{name}.rcs"));
        std::fs::write(&path, bytes).unwrap();
        path
    }

    /// A segmented cloud read from the scan at `path`, with the placement and
    /// crops a drawn cloud has.
    fn cloud_at(path: &Path) -> Clouds {
        Clouds(vec![CloudSource {
            handle: Handle::new(1),
            path: path.to_path_buf(),
            data: point_cloud::test_data(),
            hidden: Vec::new(),
            segmented: true,
        }])
    }

    /// Points on the plane z = 1 m + x / 10 over a square of `side_mm`, one
    /// every `step_mm`: a plane whose normal is (-0.1, 0, 1).
    fn planar_grid(side_mm: u32, step_mm: u32) -> Vec<[u32; 3]> {
        let mut points = Vec::new();
        for x in (0..side_mm).step_by(step_mm as usize) {
            for y in (0..side_mm).step_by(step_mm as usize) {
                points.push([x, y, 1000 + x / 10]);
            }
        }
        points
    }

    /// PT1-033: a section with a back line keeps only the points within its
    /// slice depth of the section line, not the whole half-space behind it.
    #[test]
    fn a_section_keeps_only_the_points_within_its_slice_depth() {
        // A 10 m deep cloud on the viewing side (+X) of a section line at the origin.
        let points: Vec<[u32; 3]> = (0..=100).map(|i| [i * 100, 0, 0]).collect();
        let clouds = cloud_at(&scan_file("slice-depth", &points));
        let section = Section {
            origin: DVec3::ZERO,
            viewing: DVec3::X,
            tangent: DVec3::Y,
            live: false,
            depth: Some(1.0),
            heights_set: false,
        };
        let kept = section_points(&clouds, &section, usize::MAX).expect("the slice keeps points");
        assert_eq!(kept.len(), 11, "the points from 0 to 1 m");
        assert!(
            kept.iter().all(|p| (0.0..=1.0).contains(&p.x)),
            "every kept point is within 1 m of the section line"
        );
        let whole = Section { depth: None, ..section };
        assert_eq!(
            section_points(&clouds, &whole, usize::MAX)
                .expect("no back line keeps the viewing side")
                .len(),
            101,
            "without a back line the whole viewing side is kept"
        );
    }

    /// PT1-036: a slice of many points is sampled evenly to the limit, with
    /// the whole slice read from the scan first.
    #[test]
    fn a_section_of_many_points_is_sampled_evenly_to_its_limit() {
        let points: Vec<[u32; 3]> = (0..=100).map(|i| [i * 100, 0, 0]).collect();
        let clouds = cloud_at(&scan_file("slice-sample", &points));
        let whole = Section {
            origin: DVec3::ZERO,
            viewing: DVec3::X,
            tangent: DVec3::Y,
            live: false,
            depth: None,
            heights_set: false,
        };
        let sampled = section_points(&clouds, &whole, 10).expect("the slice keeps points");
        assert!(
            sampled.len() <= 10 && sampled.len() >= 5,
            "{} points",
            sampled.len()
        );
        assert_eq!(
            sampled[0],
            DVec3::ZERO,
            "the first point of the slice is kept"
        );
    }

    /// PT1-033: a top or bottom height, or a back line behind the section, is
    /// refused by name rather than cut without the limit.
    #[test]
    fn a_section_with_heights_or_a_back_line_behind_it_is_refused_by_name() {
        let points: Vec<[u32; 3]> = (0..=10).map(|i| [i * 100, 0, 0]).collect();
        let clouds = cloud_at(&scan_file("slice-refused", &points));
        let base = Section {
            origin: DVec3::ZERO,
            viewing: DVec3::X,
            tangent: DVec3::Y,
            live: false,
            depth: None,
            heights_set: false,
        };
        let heights = Section {
            heights_set: true,
            ..base
        };
        assert_eq!(
            section_points(&clouds, &heights, usize::MAX).err(),
            Some(HEIGHTS_NOT_APPLIED)
        );
        let behind = Section {
            depth: Some(-1.0),
            ..base
        };
        assert_eq!(
            section_points(&clouds, &behind, usize::MAX).err(),
            Some(BACK_LINE_BEHIND)
        );
    }

    /// PT1-032: a traced line stays within its tolerance of the points it came
    /// from over a 500 m line, with no grid floor at that extent.
    #[test]
    fn a_traced_line_over_500_m_stays_within_its_tolerance_of_its_points() {
        // 2000 points along a 500 m line (metres), each jittered by up to 1 mm across it.
        let points: Vec<DVec2> = (0..2000)
            .map(|i| DVec2::new(i as f64 * 0.25, ((i * 7919) % 1000) as f64 / 999.0 * 0.002 - 0.001))
            .collect();
        // The simplify tolerance is half the minimum length: 0.01 m.
        let s = Settings { min_length: 0.02, connect: 0.3, ..DEFAULTS };
        let chains = trace(&points, &s);
        assert_eq!(chains.len(), 1, "the line traces as one chain");
        for vertex in chains.iter().flatten() {
            assert!(vertex.y.abs() <= 0.01, "a vertex is {:.4} m off the line", vertex.y);
        }
    }

    /// PT1-031: a pick on a scan with no segmentation is refused by name on
    /// every pick, with or without a pick context, rather than prompting
    /// again with no reason given.
    #[test]
    fn a_pick_on_an_unsegmented_scan_is_refused_by_name() {
        let refused = |result: CmdResult| {
            matches!(result, CmdResult::ReportError(ref message) if message.contains("no segmentation"))
        };
        let mut edge = PlanesCommand::new(false, clouds(false));
        assert!(refused(edge.on_point(DVec3::ZERO)), "PCEXTRACTEDGE names the missing segmentation");
        let mut corner = PlanesCommand::new(true, clouds(false));
        assert!(refused(corner.on_point(DVec3::ZERO)), "PCEXTRACTCORNER names the missing segmentation");
        let mut centerline = CenterlineCommand::new(clouds(false));
        assert!(refused(centerline.on_point(DVec3::ZERO)), "PCEXTRACTCENTERLINE names the missing segmentation");
    }

    /// PT1-031: a segmented cloud is not refused for its segmentation (with no
    /// pick context the command asks for a point again, as before).
    #[test]
    fn a_segmented_cloud_is_not_refused_for_its_segmentation() {
        let mut edge = PlanesCommand::new(false, clouds(true));
        assert!(matches!(edge.on_point(DVec3::ZERO), CmdResult::NeedPoint));
    }

    /// The pick and the one-metre-per-pixel scale of the planar scans below:
    /// the hit lies on the plane, 3 m up at 20 m along.
    fn planar_pick() -> (DVec3, f64) {
        (DVec3::new(20.0, 20.0, 3.0), 0.05)
    }

    /// PT1-036: the same pick gives the same plane at POINTCLOUDDENSITY 1 and
    /// 100, within 0.1 degree of the true plane, and at density 1, where the
    /// display holds only part of the scan, the fit uses more points than the
    /// display set does.
    #[test]
    fn the_plane_fit_reads_the_scan_not_the_display_set() {
        let path = scan_file("density-plane", &planar_grid(40_000, 500));
        let clouds = cloud_at(&path);
        let (hit, pixel) = planar_pick();
        let truth = DVec3::new(-0.1, 0.0, 1.0).normalize();
        let mut normals = Vec::new();
        for density in [1, 100] {
            let mut document = codec::CadDocument::new();
            crate::io::set_drawing_variable(&mut document, "POINTCLOUDPOINTMAX", "1000000");
            crate::io::set_drawing_variable(&mut document, "POINTCLOUDLOD", "1");
            crate::io::set_drawing_variable(
                &mut document,
                "POINTCLOUDDENSITY",
                &density.to_string(),
            );
            let stride = point_cloud::display_stride(&document, &path).expect("a display stride");
            let displayed = point_cloud::shown(&path, stride)
                .expect("the display set")
                .positions
                .len();
            let plane = plane_at(&clouds, hit, pixel, REACH)
                .expect("no truncation")
                .expect("a plane");
            if density == 1 {
                assert!(
                    plane.region.len() > displayed,
                    "the fit uses {} points, the display set holds {displayed}",
                    plane.region.len()
                );
            }
            let off = plane
                .normal
                .dot(truth)
                .abs()
                .clamp(0.0, 1.0)
                .acos()
                .to_degrees();
            assert!(
                off < 0.1,
                "density {density}: the normal is {off} degrees from the plane"
            );
            normals.push(plane.normal);
        }
        let apart = normals[0]
            .dot(normals[1])
            .abs()
            .clamp(0.0, 1.0)
            .acos()
            .to_degrees();
        assert!(apart < 0.1, "density 1 and 100 differ by {apart} degrees");
    }

    /// PT1-036: a region that runs past the first reach is searched again, and
    /// gives the same plane as an unbounded search over the whole scan.
    #[test]
    fn a_grow_past_the_first_reach_is_searched_again_and_matches_the_unbounded_fit() {
        let path = scan_file("grow-plane", &planar_grid(40_000, 500));
        let clouds = cloud_at(&path);
        let (hit, pixel) = planar_pick();
        // The first reach is 384 px at 0.05 m, a 19.2 m half-width; the 40 m plane runs past it.
        GATHERS.with(|count| count.set(0));
        let grown = plane_at(&clouds, hit, pixel, REACH)
            .expect("no truncation")
            .expect("a plane");
        assert_eq!(
            GATHERS.with(|count| count.get()),
            2,
            "the first reach runs to its edge, the second closes it"
        );
        GATHERS.with(|count| count.set(0));
        let unbounded = Reach {
            first_px: 1.0e7,
            limit_px: 1.0e7,
        };
        let whole = plane_at(&clouds, hit, pixel, unbounded)
            .expect("no truncation")
            .expect("a plane");
        assert_eq!(
            GATHERS.with(|count| count.get()),
            1,
            "the unbounded search gathers once"
        );
        assert_eq!(grown.region.len(), whole.region.len(), "the same region");
        assert!(
            grown.normal.dot(whole.normal).abs() > 1.0 - 1e-12,
            "the same plane"
        );
        assert!(
            !grown.reaches_edge,
            "the grown region closes inside its reach"
        );
    }

    /// PT1-036: a region that runs past the search limit is reported as
    /// truncated with its size, and no plane is made from part of it.
    #[test]
    fn a_region_past_the_search_limit_is_reported_with_its_size() {
        let path = scan_file("limit-plane", &planar_grid(40_000, 500));
        let clouds = cloud_at(&path);
        let (hit, pixel) = planar_pick();
        let no_growth = Reach {
            first_px: 384.0,
            limit_px: 384.0,
        };
        let truncated = match plane_at(&clouds, hit, pixel, no_growth) {
            Err(truncated) => truncated,
            Ok(_) => panic!("a region past the limit is not a plane"),
        };
        assert!(truncated.points > 0, "the points found are counted");
        let message = truncated.message("The plane");
        assert!(message.contains(&truncated.points.to_string()), "{message}");
        assert!(message.contains("search limit"), "{message}");
    }
}
